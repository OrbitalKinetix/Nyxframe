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

    private func heroView(_ item: MediaItem) -> some View {
        ZStack(alignment: .bottomLeading) {
            TVMediaThumbnail(item: item)
                .frame(maxWidth: .infinity)
                .frame(height: 760)
                .clipped()
            LinearGradient(stops: [
                .init(color: .clear, location: 0.3),
                .init(color: TVTheme.base.opacity(0.85), location: 0.75),
                .init(color: TVTheme.base, location: 1),
            ], startPoint: .top, endPoint: .bottom)
            LinearGradient(colors: [TVTheme.base.opacity(0.85), .clear], startPoint: .leading, endPoint: .center)
            VStack(alignment: .leading, spacing: 18) {
                Text("FEATURED THIS WEEK").font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.ember)
                Text(item.title?.nilIfEmpty ?? "Untitled")
                    .font(.system(size: 76, weight: .heavy))
                    .lineLimit(2)
                    .frame(maxWidth: 1100, alignment: .leading)
                HStack(spacing: 22) {
                    Text(item.displayName ?? item.username ?? "")
                    Text("\(item.views ?? 0) views")
                    if let c = item.categoryName { Text(c) }
                }
                .font(.callout)
                .foregroundStyle(TVTheme.mist)
                if let d = item.description, !d.isEmpty {
                    Text(d).font(.callout).foregroundStyle(.secondary).lineLimit(2).frame(maxWidth: 1000, alignment: .leading)
                }
                HStack(spacing: 24) {
                    Button { open(item, in: shelves.first?.media ?? [item]) } label: {
                        Label(item.isVideo ? "Play" : "View", systemImage: "play.fill")
                    }
                    Button { navigator.push(.user(item.username ?? "")) } label: {
                        Label("Channel", systemImage: "person.crop.circle")
                    }
                    .disabled(item.username == nil)
                    Button { joiningParty = true } label: {
                        Label("Join a Party", systemImage: "person.3.fill")
                    }
                }
                .padding(.top, 8)
            }
            .padding(.horizontal, 80)
            .padding(.bottom, 60)
        }
        .focusSection()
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
