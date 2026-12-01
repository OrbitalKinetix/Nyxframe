import SwiftUI

/// Home on Apple TV: the website's front page at ten feet. A full-bleed
/// featured post with Play and Details, then shelves -- continue watching,
/// trending, new arrivals, videos, the busiest categories and most viewed.
struct TVHomeScreen: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var navigator: TVNavigator
    @State private var hero: MediaItem?
    @State private var shelves: [TVHomeShelf] = []
    @State private var loaded = false
    @State private var errorMessage: String?
    @State private var joiningParty = false
    @State private var featuredIndex = 0
    @FocusState private var marqueeFocus: TVMarquee.Focus?
    private var marqueeFocused: Bool { marqueeFocus != nil }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 50) {
                if let hero { heroView(hero) }
                if let errorMessage, shelves.isEmpty {
                    TVMessageView(systemImage: "wifi.exclamationmark", title: "Couldn't load Nyxframe", message: errorMessage) { Task { await load() } }
                }
                ForEach(Array(shelves.enumerated()), id: \.element.key) { n, shelf in
                    TVMediaShelf(title: shelf.title, items: shelf.media, index: n + 1, onSelect: open)
                    if n == min(1, shelves.count - 1) {
                        TVCommunityCard().focusSection()
                    }
                }
                .padding(.horizontal, 80)
                if !loaded { TVLoadingView(label: "Loading…").frame(maxWidth: .infinity) }
            }
            .padding(.bottom, 60)
        }
        .ignoresSafeArea(edges: .top)
        .tvScreenBackground()
        .task {
            guard !loaded else { return }
            await load()
        }
        // Signing in or out changes Continue watching.
        .onChange(of: session.currentUser?.id) { _, _ in Task { await load() } }
        .sheet(isPresented: $joiningParty) {
            TVJoinPartySheet(name: session.currentUser?.displayName ?? session.currentUser?.username ?? "Apple TV")
        }
    }

    // MARK: Marquee (the featured strip)

    /// The hero plus the next few from the first shelf: the marquee turns
    /// through them every 12 s while focus is elsewhere.
    private var featured: [MediaItem] {
        guard let hero else { return [] }
        let rest = (shelves.first?.media ?? []).filter { $0.id != hero.id && $0.locked != true }
        return [hero] + rest.prefix(4)
    }

    private func heroView(_ item: MediaItem) -> some View {
        let list = featured
        let current = list.indices.contains(featuredIndex) ? list[featuredIndex] : item
        return TVMarquee(
            item: current,
            position: featuredIndex,
            count: list.count,
            onPlay: { open(current, in: shelves.first?.media ?? [current]) },
            onChannel: { navigator.push(.user(current.username ?? "")) },
            onParty: { joiningParty = true },
            focus: $marqueeFocus
        )
        .task(id: marqueeFocused) {
            // Turn while nobody is looking at it; hold still while focused.
            while !marqueeFocused, list.count > 1, !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 12_000_000_000)
                guard !Task.isCancelled, !marqueeFocused else { return }
                withAnimation(.easeInOut(duration: 0.6)) { featuredIndex = (featuredIndex + 1) % list.count }
                if let next = list.dropFirst(featuredIndex + 1).first { TVImagePrefetch.ahead(of: next, in: list, count: 1) }
            }
        }
    }

    private func open(_ item: MediaItem, in list: [MediaItem]) {
        navigator.openMedia(item, in: list)
    }

    /// Every shelf in one request (`/api/tv/home`, built in parallel on the
    /// server; the core keeps the last good copy for a dropped connection).
    private func load() async {
        errorMessage = nil
        do {
            let data = try await NyxCoreBridge.shared.tvHome()
            let bundle = try TVHomeBundle.decoder.decode(TVHomeBundle.self, from: Data(data))
            hero = bundle.hero ?? bundle.shelves.first?.media.first
            shelves = bundle.shelves
            if let hero { await TVPlaybackPlans.shared.prefetch(hero) }
        } catch {
            errorMessage = error.coreMessage
        }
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

/// "Marquee": the featured post as a lit screen on the right, framed and
/// tilted toward the viewer with its own colours glowing around it, and an
/// editorial column on the left -- kicker, title, credits, actions -- on a
/// clean dark field, so the title never sits on top of the thumbnail's own
/// lettering. The backdrop is the same picture, dimmed far back.
struct TVMarquee: View {
    let item: MediaItem
    let position: Int
    let count: Int
    let onPlay: () -> Void
    let onChannel: () -> Void
    let onParty: () -> Void
    /// Which button has focus (the marquee holds still while one does).
    var focus: FocusState<Focus?>.Binding

    enum Focus: Hashable { case play, channel, party }

    var body: some View {
        GeometryReader { geo in
            let screenW = min(geo.size.width * 0.52, 1040)
            ZStack(alignment: .leading) {
                // Backdrop: the picture far back, then night over it.
                TVMediaThumbnail(item: item)
                    .frame(width: geo.size.width, height: geo.size.height)
                    .clipped()
                    .opacity(0.28)
                LinearGradient(stops: [
                    .init(color: TVTheme.base, location: 0.0),
                    .init(color: TVTheme.base.opacity(0.92), location: 0.42),
                    .init(color: TVTheme.base.opacity(0.55), location: 0.75),
                    .init(color: TVTheme.base.opacity(0.75), location: 1.0),
                ], startPoint: .leading, endPoint: .trailing)
                LinearGradient(colors: [.clear, TVTheme.base], startPoint: .center, endPoint: .bottom)

                HStack(alignment: .center, spacing: 70) {
                    credits
                        .frame(maxWidth: .infinity, alignment: .leading)
                    screen(width: screenW)
                }
                .padding(.leading, 80)
                .padding(.trailing, 70)
                .padding(.top, 90)
                .padding(.bottom, 40)
            }
        }
        .frame(height: 780)
        .focusSection()
        .id(item.id)
        .transition(.opacity)
    }

    private var credits: some View {
        VStack(alignment: .leading, spacing: 22) {
            HStack(spacing: 14) {
                Text("FEATURED").foregroundStyle(TVTheme.ember)
                if count > 1 {
                    Text("\(TVTheme.index(position + 1)) / \(TVTheme.index(count))").foregroundStyle(TVTheme.mist)
                }
            }
            .font(TVTheme.kicker)
            .tracking(4)
            Text(item.title?.nilIfEmpty ?? "Untitled")
                .font(.system(size: 64, weight: .heavy))
                .lineLimit(3)
                .minimumScaleFactor(0.7)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 18) {
                if let name = item.displayName ?? item.username {
                    Text(name).foregroundStyle(TVTheme.star)
                }
                Text("·").foregroundStyle(TVTheme.mist)
                Text("\((item.views ?? 0).compactString) views")
                if let c = item.categoryName {
                    Text("·")
                    Text(c.uppercased()).tracking(2)
                }
            }
            .font(.system(size: 26, weight: .semibold, design: .monospaced))
            .foregroundStyle(TVTheme.mist)
            .lineLimit(1)
            if let d = item.description?.nilIfEmpty {
                Text(d).font(.callout).foregroundStyle(TVTheme.mist).lineLimit(2)
            }
            HStack(spacing: 22) {
                Button(action: onPlay) {
                    Label(item.isVideo ? "Play" : "View", systemImage: "play.fill").padding(.horizontal, 10)
                }
                .tint(TVTheme.accent)
                .focused(focus, equals: .play)
                Button(action: onChannel) { Label("Channel", systemImage: "person.crop.circle") }
                    .disabled(item.username == nil)
                    .focused(focus, equals: .channel)
                Button(action: onParty) { Label("Join a Party", systemImage: "person.3.fill") }
                    .focused(focus, equals: .party)
            }
            .padding(.top, 6)
            if count > 1 {
                HStack(spacing: 10) {
                    ForEach(0..<count, id: \.self) { i in
                        Capsule()
                            .fill(i == position ? TVTheme.ember : TVTheme.mist.opacity(0.35))
                            .frame(width: i == position ? 44 : 14, height: 6)
                    }
                }
                .padding(.top, 8)
                .accessibilityHidden(true)
            }
        }
    }

    /// The lit screen: framed, tilted a few degrees, glowing in the
    /// picture's own colours (a blurred copy behind it -- drawn once,
    /// nothing animates per frame).
    private func screen(width: CGFloat) -> some View {
        let height = width * 9 / 16
        return ZStack {
            TVMediaThumbnail(item: item)
                .frame(width: width, height: height)
                .clipped()
                .blur(radius: 50)
                .opacity(0.75)
                .scaleEffect(1.08)
            TVMediaThumbnail(item: item)
                .frame(width: width, height: height)
                .clipShape(RoundedRectangle(cornerRadius: 28, style: .continuous))
                .overlay(
                    RoundedRectangle(cornerRadius: 28, style: .continuous)
                        .strokeBorder(LinearGradient(colors: [TVTheme.star.opacity(0.55), TVTheme.violet.opacity(0.4), TVTheme.ember.opacity(0.5)], startPoint: .topLeading, endPoint: .bottomTrailing), lineWidth: 3)
                )
                .shadow(color: .black.opacity(0.55), radius: 30, y: 24)
        }
        .frame(width: width, height: height)
        .rotation3DEffect(.degrees(-7), axis: (x: 0, y: 1, z: 0), perspective: 0.6)
        .accessibilityHidden(true)
    }
}
