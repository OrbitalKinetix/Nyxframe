import SwiftUI

/// Home on Apple TV -- "Prism" (2026-12-20, after "Tonight"). The wordmark
/// and tonight's line at the top, then a marquee of slanted panels: the one
/// in focus opens wide in full colour, the rest wait narrow and grey. Under
/// it the picked post's creator in a ring, its title and actions; then the
/// featured creators (ringed avatars that open into cards), premieres, what's
/// on air, and the shelves. The backdrop follows focus anywhere on the page.
/// Which panels and creators show is the Rust core's call (`tv_prism.rs`).
struct TVHomeScreen: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var navigator: TVNavigator
    @EnvironmentObject private var tabs: TVTabRouter
    @State private var shelves: [TVHomeShelf] = []
    @State private var marquee: [MarqueePanel] = []
    @State private var creators: [FeaturedCreator] = []
    @State private var picked = 0
    @State private var premieres: [TonightPremiere] = []
    @State private var onAir: [ChannelNow] = []
    @State private var loaded = false
    @State private var errorMessage: String?
    @State private var joiningParty = false
    /// What focus is on in the shelves (set at once), and what the backdrop
    /// shows (a beat later, so sweeping along a row doesn't load every one).
    @State private var focused: MediaItem?
    @State private var shown: MediaItem?
    @State private var tuned: ChannelsScreen.Tuned?
    @State private var now = Date()

    var body: some View {
        ZStack(alignment: .top) {
            backdrop
            ScrollView {
                VStack(alignment: .leading, spacing: 50) {
                    masthead
                    if !marquee.isEmpty {
                        TVMarquee(panels: marquee, selected: $picked) { open($0) }
                        feature
                    }
                    if let errorMessage, shelves.isEmpty {
                        TVMessageView(systemImage: "wifi.exclamationmark", title: "Couldn't load Nyxframe", message: errorMessage) { Task { await load() } }
                    }
                    TVCreatorRow(title: "Featured creators", creators: creators) { navigator.push(.user($0.username)) }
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
            // Settle before swapping the backdrop.
            try? await Task.sleep(nanoseconds: 280_000_000)
            guard !Task.isCancelled, let focused else { return }
            withAnimation(.easeInOut(duration: 0.35)) { shown = focused }
        }
        .onChange(of: picked) { _, _ in
            // Back on the marquee: the backdrop is the panel again.
            focused = nil
            withAnimation(.easeInOut(duration: 0.35)) { shown = nil }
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

    // MARK: Top

    private var panel: MarqueePanel? { marquee.indices.contains(picked) ? marquee[picked] : marquee.first }

    private var backdropURL: URL? {
        if let shown, shown.locked != true, shown.requiresAdultBlur != true { return shown.thumbUrl.flatMap(URL.init(string:)) }
        return panel.flatMap { URL(string: $0.thumbUrl) }
    }

    /// The picked picture, blurred far back behind the top of the screen.
    private var backdrop: some View {
        ZStack {
            if let url = backdropURL {
                CachedAsyncImage(url: url) { phase in
                    if case .success(let image) = phase { image.resizable().scaledToFill() } else { Color.clear }
                }
                .id(url)
                .blur(radius: 40)
                .opacity(0.55)
                .transition(.opacity)
            }
        }
        .frame(maxWidth: .infinity)
        .frame(height: 900)
        .clipped()
        .overlay(LinearGradient(colors: [TVTheme.skyTop.opacity(0.35), TVTheme.skyTop.opacity(0.8), TVTheme.skyTop], startPoint: .top, endPoint: .bottom))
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

    /// Wordmark left (level with the tab bar), tonight's line under it.
    private var masthead: some View {
        let l = line
        return VStack(alignment: .leading, spacing: 14) {
            TVWordmark(size: 50, tileOnly: true)
            HStack(spacing: 16) {
                Text("NYXFRAME ·").font(TVTheme.kicker.weight(.black)).tracking(4)
                Text(l.title.uppercased()).font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.cyan)
                Text(l.subtitle).font(.callout).foregroundStyle(TVTheme.mist).lineLimit(1)
            }
        }
        .padding(.top, 54)
    }

    /// The picked panel's creator in a ring, its title and actions.
    @ViewBuilder
    private var feature: some View {
        if let p = panel {
            HStack(alignment: .center, spacing: 34) {
                TVRingAvatar(url: p.avatarUrl, name: p.creator, size: 132, fill: 0.72, lit: true)
                VStack(alignment: .leading, spacing: 10) {
                    Text(p.creator).font(.system(size: 30, weight: .heavy)).foregroundStyle(TVTheme.cyan).lineLimit(1)
                    Text(p.title).font(.system(size: 58, weight: .black)).italic().lineLimit(1)
                        .frame(maxWidth: 1350, alignment: .leading)
                    if !p.kicker.isEmpty {
                        Text(p.kicker.uppercased()).font(TVTheme.kicker).tracking(2).foregroundStyle(TVTheme.mist).lineLimit(1)
                    }
                    if let d = p.description {
                        Text(d).font(.callout).foregroundStyle(TVTheme.star.opacity(0.8)).lineLimit(1)
                            .frame(maxWidth: 1350, alignment: .leading)
                    }
                }
            }
            .animation(.easeInOut(duration: 0.25), value: p.id)
            HStack(spacing: 26) {
                Button { open(p) } label: { Label(p.isVideo ? "Watch" : "Open", systemImage: p.isVideo ? "play.fill" : "photo") }
                    .tvChip(prominent: true)
                if let user = p.username {
                    Button { navigator.push(.user(user)) } label: { Label("Creator", systemImage: "person.crop.circle") }.tvChip()
                }
                Button { joiningParty = true } label: { Label("Join a party", systemImage: "person.3.fill") }.tvChip()
                Button { tabs.selection = .channels } label: { Label("Channels", systemImage: "tv") }.tvChip()
            }
            .focusSection()
        }
    }

    private func open(_ p: MarqueePanel) {
        navigator.push(.media(id: Int(p.id), siblings: marquee.map { Int($0.id) }))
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
                        .buttonStyle(TVPrismCardStyle())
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
                    ForEach(Array(onAir.enumerated()), id: \.element.slug) { i, ch in
                        let g = channelGuide(channel: ch, index: UInt32(i))
                        Button { tune(ch.slug) } label: {
                            VStack(alignment: .leading, spacing: 8) {
                                ZStack(alignment: .topLeading) {
                                    CachedAsyncImage(url: URL(string: ch.current.thumbUrl)) { phase in
                                        if case .success(let image) = phase { image.resizable().scaledToFill() } else { TVTheme.panel }
                                    }
                                    .frame(width: 340, height: 191)
                                    .clipped()
                                    HStack(spacing: 8) {
                                        Text("LIVE").font(.caption2.weight(.heavy)).padding(.horizontal, 10).padding(.vertical, 3)
                                            .background(Color.red, in: TVSlant(lean: 6))
                                        Text(g.number).font(.caption2.weight(.heavy).monospaced())
                                            .padding(.horizontal, 10).padding(.vertical, 3)
                                            .background(Color.black.opacity(0.6), in: TVSlant(lean: 6))
                                    }
                                    .padding(10)
                                }
                                // Time left sits low on the picture, clear of the cut corner up top.
                                .overlay(alignment: .bottomTrailing) {
                                    Text(g.left).font(.caption2.weight(.semibold)).lineLimit(1).fixedSize()
                                        .padding(.horizontal, 10).padding(.vertical, 3)
                                        .background(Color.black.opacity(0.65), in: TVSlant(lean: 6))
                                        .padding(10)
                                }
                                TVLiveBar(progress: g.progress).frame(height: 4).padding(.horizontal, 14)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(ch.title.uppercased()).font(.callout.weight(.black)).tracking(1).foregroundStyle(TVTheme.cyan).lineLimit(1)
                                    Text(ch.current.title).font(.caption2).foregroundStyle(.secondary).lineLimit(1)
                                }
                                .padding(.horizontal, 14).padding(.bottom, 12)
                            }
                            .frame(width: 340)
                        }
                        .buttonStyle(TVPrismCardStyle())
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
            let origin = LiveConfigService.shared.currentOrigin
            shelves = bundle.shelves
            marquee = tonightMarquee(homeJson: data, baseUrl: origin, count: 5)
            creators = featuredCreators(homeJson: data, baseUrl: origin, limit: 12)
            picked = min(picked, max(0, marquee.count - 1))
            premieres = tonightPremieres(homeJson: data, baseUrl: origin)
            if let hero = bundle.hero { await TVPlaybackPlans.shared.prefetch(hero) }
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
