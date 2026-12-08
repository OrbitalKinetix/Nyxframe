import SwiftUI

/// Home on Apple TV, redesigned as "Tonight" (2026-12-08). The top of the
/// screen is a spotlight that follows focus: move along any row and the
/// backdrop, title and details become that post's, so the whole screen
/// previews what you're about to pick. Above the rows, a line written for
/// the time of day and what's waiting (from the Rust core), then premieres
/// counting down and what's on air on Nyx Channels right now, then the
/// shelves -- continue watching, your queue, pinned searches, trending...
struct TVHomeScreen: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var navigator: TVNavigator
    @EnvironmentObject private var tabs: TVTabRouter
    @State private var hero: MediaItem?
    @State private var shelves: [TVHomeShelf] = []
    @State private var premieres: [TonightPremiere] = []
    @State private var onAir: [ChannelNow] = []
    @State private var loaded = false
    @State private var errorMessage: String?
    @State private var joiningParty = false
    /// What focus is on (set at once), and what the spotlight shows (a
    /// beat later, so sweeping along a row doesn't load every backdrop).
    @State private var focused: MediaItem?
    @State private var shown: MediaItem?
    @State private var tuned: ChannelsScreen.Tuned?
    @State private var now = Date()

    var body: some View {
        ZStack(alignment: .top) {
            backdrop
            ScrollView {
                VStack(alignment: .leading, spacing: 46) {
                    spotlight
                    if let errorMessage, shelves.isEmpty {
                        TVMessageView(systemImage: "wifi.exclamationmark", title: "Couldn't load Nyxframe", message: errorMessage) { Task { await load() } }
                    }
                    if !premieres.isEmpty { premiereRow }
                    if !onAir.isEmpty { onAirRow }
                    ForEach(Array(shelves.enumerated()), id: \.element.key) { n, shelf in
                        TVMediaShelf(title: shelf.title, items: shelf.media, index: n + 1, onFocus: { focused = $0 }, onSelect: open)
                        if n == min(1, shelves.count - 1) {
                            TVCommunityCard().focusSection()
                        }
                    }
                    if !loaded { TVLoadingView(label: "Loading…").frame(maxWidth: .infinity) }
                }
                .padding(.horizontal, 80)
                .padding(.bottom, 60)
            }
        }
        .ignoresSafeArea(edges: .top)
        .tvScreenBackground()
        .task {
            guard !loaded else { return }
            await load()
        }
        .task(id: focused?.id) {
            // Settle before swapping the spotlight.
            try? await Task.sleep(nanoseconds: 280_000_000)
            guard !Task.isCancelled, let focused else { return }
            withAnimation(.easeInOut(duration: 0.35)) { shown = focused }
        }
        .task {
            // Countdowns tick once a minute.
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 60_000_000_000)
                now = Date()
            }
        }
        .onChange(of: session.currentUser?.id) { _, _ in Task { await load() } }
        .sheet(isPresented: $joiningParty) {
            TVJoinPartySheet(name: session.currentUser?.displayName ?? session.currentUser?.username ?? "Apple TV")
        }
        .fullScreenCover(item: $tuned) { t in
            TVMediaPlayerLoader(mediaId: t.id, startAt: max(1, t.offset))
        }
    }

    // MARK: Spotlight

    private var spot: MediaItem? { shown ?? hero }

    /// The spotlit post, full width behind the top of the screen.
    private var backdrop: some View {
        ZStack {
            if let url = spot?.thumbUrl.flatMap(URL.init(string:)), spot?.locked != true {
                CachedAsyncImage(url: url) { phase in
                    if case .success(let image) = phase { image.resizable().scaledToFill() } else { Color.clear }
                }
                .id(url)
                .transition(.opacity)
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: 760)
        .clipped()
        .overlay(LinearGradient(colors: [TVTheme.skyTop.opacity(0.2), TVTheme.skyTop.opacity(0.75), TVTheme.skyTop], startPoint: .top, endPoint: .bottom))
        .overlay(LinearGradient(colors: [TVTheme.skyTop.opacity(0.85), .clear], startPoint: .leading, endPoint: .center))
        .ignoresSafeArea()
        .allowsHitTesting(false)
    }

    private var line: TonightLine {
        let hour = UInt32(Calendar.current.component(.hour, from: now))
        let name = session.currentUser.map { $0.displayName ?? $0.username }
        let count = { (key: String) in UInt32(shelves.first { $0.key == key }?.media.count ?? 0) }
        let today = UInt32(premieres.filter { $0.at - now.timeIntervalSince1970 < 86_400 }.count)
        return tonightLine(hour: hour, name: name, resumeCount: count("resume"), queueCount: count("queue"), premieresToday: today)
    }

    private var spotlight: some View {
        let l = line
        return VStack(alignment: .leading, spacing: 18) {
            Text(l.title.uppercased()).font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.ember)
            Text(l.subtitle).font(.title3).foregroundStyle(TVTheme.mist)
            Spacer(minLength: 40)
            if let item = spot {
                Text(kicker(item).uppercased()).font(.caption.weight(.heavy)).tracking(3).foregroundStyle(TVTheme.cyan)
                Text(item.title?.nilIfEmpty ?? "Untitled")
                    .font(.system(size: 66, weight: .heavy))
                    .lineLimit(2)
                    .frame(maxWidth: 1300, alignment: .leading)
                if let d = item.description?.nilIfEmpty {
                    Text(d).font(.callout).foregroundStyle(.secondary).lineLimit(2).frame(maxWidth: 1100, alignment: .leading)
                }
                HStack(spacing: 24) {
                    Button { open(item, in: shelfOf(item)) } label: { Label(item.isVideo ? "Play" : "Open", systemImage: item.isVideo ? "play.fill" : "photo") }
                    if let user = item.username {
                        Button { navigator.push(.user(user)) } label: { Label(item.displayName ?? user, systemImage: "person.crop.circle") }
                    }
                    Button { joiningParty = true } label: { Label("Join a party", systemImage: "person.3.fill") }
                    Button { tabs.selection = .channels } label: { Label("Channels", systemImage: "tv") }
                }
                .padding(.top, 8)
                .focusSection()
            } else {
                Text("Nyxframe").font(.system(size: 66, weight: .heavy))
            }
        }
        .frame(height: 640, alignment: .bottomLeading)
        .padding(.top, 70)
    }

    private func kicker(_ item: MediaItem) -> String {
        [item.categoryName, item.displayName ?? item.username, item.views.map { "\($0.compactString) views" }].compactMap { $0?.nilIfEmpty }.joined(separator: " · ")
    }

    // MARK: Premieres + on air

    private var premiereRow: some View {
        VStack(alignment: .leading, spacing: 16) {
            TVSectionHeader(title: "Premiering soon")
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: 36) {
                    ForEach(premieres, id: \.id) { p in
                        Button { navigator.push(.media(id: Int(p.id), siblings: [])) } label: {
                            ZStack(alignment: .bottomLeading) {
                                CachedAsyncImage(url: p.thumbUrl.flatMap(URL.init(string:))) { phase in
                                    if case .success(let image) = phase { image.resizable().scaledToFill() } else { TVTheme.panel }
                                }
                                .frame(width: 420, height: 236)
                                .clipped()
                                LinearGradient(colors: [.clear, .black.opacity(0.9)], startPoint: .center, endPoint: .bottom)
                                VStack(alignment: .leading, spacing: 4) {
                                    Text(countdownText(seconds: p.at - now.timeIntervalSince1970).uppercased())
                                        .font(.caption.weight(.heavy)).tracking(2).foregroundStyle(TVTheme.ember)
                                    Text(p.title).font(.headline).lineLimit(1)
                                    Text(p.creator).font(.caption2).foregroundStyle(.secondary)
                                }
                                .padding(16)
                            }
                            .frame(width: 420, height: 236)
                        }
                        .buttonStyle(.card)
                    }
                }
                .padding(.vertical, 24)
            }
            .scrollClipDisabled()
        }
        .focusSection()
    }

    private var onAirRow: some View {
        VStack(alignment: .leading, spacing: 16) {
            TVSectionHeader(title: "On air now")
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: 36) {
                    ForEach(onAir, id: \.slug) { ch in
                        Button { tune(ch.slug) } label: {
                            VStack(alignment: .leading, spacing: 8) {
                                ZStack(alignment: .topLeading) {
                                    CachedAsyncImage(url: URL(string: ch.current.thumbUrl)) { phase in
                                        if case .success(let image) = phase { image.resizable().scaledToFill() } else { TVTheme.panel }
                                    }
                                    .frame(width: 340, height: 191)
                                    .clipped()
                                    Text("LIVE").font(.caption2.weight(.heavy)).padding(.horizontal, 8).padding(.vertical, 3)
                                        .background(Color.red, in: RoundedRectangle(cornerRadius: 5)).padding(10)
                                }
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(ch.title).font(.callout.weight(.bold)).lineLimit(1)
                                    Text(ch.current.title).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                                }
                                .padding(.horizontal, 14).padding(.bottom, 12)
                            }
                            .frame(width: 340)
                        }
                        .buttonStyle(.card)
                    }
                }
                .padding(.vertical, 24)
            }
            .scrollClipDisabled()
        }
        .focusSection()
    }

    private func tune(_ slug: String) {
        Task {
            guard let now = try? await NyxCoreBridge.shared.channelNow(slug: slug) else { return }
            tuned = ChannelsScreen.Tuned(id: Int(now.current.id), offset: now.current.offset)
        }
    }

    // MARK: Data

    private func shelfOf(_ item: MediaItem) -> [MediaItem] {
        shelves.first { $0.media.contains { $0.id == item.id } }?.media ?? [item]
    }

    private func open(_ item: MediaItem, in list: [MediaItem]) {
        navigator.openMedia(item, in: list)
    }

    /// Every shelf in one request (`/api/tv/home`, built in parallel on the
    /// server; the core keeps the last good copy for a dropped connection),
    /// and the channels alongside.
    private func load() async {
        errorMessage = nil
        async let channels = try? NyxCoreBridge.shared.channels()
        do {
            let data = try await NyxCoreBridge.shared.tvHome()
            let bundle = try TVHomeBundle.decoder.decode(TVHomeBundle.self, from: data)
            hero = bundle.hero ?? bundle.shelves.first?.media.first
            shelves = bundle.shelves
            premieres = tonightPremieres(homeJson: data, baseUrl: LiveConfigService.shared.currentOrigin)
            if let hero { await TVPlaybackPlans.shared.prefetch(hero) }
        } catch {
            errorMessage = error.coreMessage
        }
        onAir = Array((await channels ?? []).prefix(8))
        loaded = true
    }
}

/// `/api/tv/home`.
struct TVHomeBundle: Decodable {
    var hero: MediaItem?
    var shelves: [TVHomeShelf]

    static let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()
}

struct TVHomeShelf: Decodable {
    var key: String
    var title: String
    var media: [MediaItem]
}
