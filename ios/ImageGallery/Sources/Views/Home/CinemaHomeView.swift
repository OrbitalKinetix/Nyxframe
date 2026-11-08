import SwiftUI

/// Home: the website's front page on the phone. A featured hero, then
/// rows -- continue watching, trending, people you follow, new arrivals,
/// videos, the busiest categories and the most viewed.
struct CinemaHomeView: View {
    var onOpenYou: () -> Void
    var onCreate: () -> Void

    @EnvironmentObject private var session: SessionStore
    @State private var hero: MediaItem?
    @State private var resume: [MediaItem] = []
    @State private var trending: [MediaItem] = []
    @State private var following: [MediaItem] = []
    @State private var fresh: [MediaItem] = []
    @State private var videos: [MediaItem] = []
    @State private var popular: [MediaItem] = []
    @State private var categoryRows: [(CategorySummary, [MediaItem])] = []
    @State private var loaded = false
    @State private var errorMessage: String?

    private let api = GalleryAPIClient.shared

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 30) {
                if let hero {
                    CinemaHero(item: hero)
                } else if !loaded {
                    Nyx.panel.frame(height: 460).redacted(reason: .placeholder)
                } else {
                    Color.clear.frame(height: 90)
                }
                SiteAnnouncementBanner()
                    .padding(.horizontal, 16)
                if let errorMessage, trending.isEmpty, fresh.isEmpty {
                    InlineErrorView(message: errorMessage) { await load() }
                        .padding(.horizontal, 16)
                }
                CinemaRow(title: "Continue watching", items: resume) { CinemaSeeAll { ContinueWatchingGrid() } }
                CinemaRow(title: "Trending now", items: trending) { CinemaSeeAll { TrendingView() } }
                CinemaRow(title: "From people you follow", items: following) { CinemaSeeAll { FollowingLikedView(mode: .following) } }
                CinemaRow(title: "New arrivals", items: fresh) { CinemaSeeAll { FeedView() } }
                CinemaRow(title: "Videos", items: videos)
                ForEach(categoryRows, id: \.0.id) { row in
                    CinemaRow(title: row.0.name, items: row.1) { CinemaSeeAll { CategoryBrowserView() } }
                }
                CinemaRow(title: "Most viewed", items: popular, tall: true)
            }
            .padding(.bottom, 30)
        }
        .ignoresSafeArea(edges: .top)
        .nyxScreen()
        .overlay(alignment: .top) { header }
        .toolbar(.hidden, for: .navigationBar)
        .refreshable { await load() }
        .task {
            guard !loaded else { return }
            await load()
        }
    }

    /// Wordmark, search, upload and the account avatar over the hero.
    private var header: some View {
        HStack(spacing: 14) {
            (Text("NYX").foregroundColor(.white) + Text("FRAME").foregroundColor(Color.accentColor))
                .font(.system(size: 21, weight: .bold))
                .tracking(0.6)
            Spacer()
            NavigationLink { SearchView() } label: {
                Image(systemName: "magnifyingglass").font(.system(size: 18, weight: .semibold))
            }
            .accessibilityLabel("Search")
            Button(action: onCreate) {
                Image(systemName: "plus.app").font(.system(size: 19, weight: .semibold))
            }
            .accessibilityLabel("Upload")
            Button(action: onOpenYou) {
                CinemaAvatar(url: session.currentUser?.avatarUrl, name: session.currentUser?.displayName ?? session.currentUser?.username ?? "?", size: 32)
            }
            .accessibilityLabel("You")
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .padding(.bottom, 10)
        .background(LinearGradient(colors: [Nyx.skyTop.opacity(0.85), .clear], startPoint: .top, endPoint: .bottom).ignoresSafeArea(edges: .top))
    }

    private func load() async {
        errorMessage = nil
        async let t = api.trendingMedia(days: 14, limit: 18)
        async let n = api.listMedia(sort: "new", limit: 20)
        async let v = api.listMedia(mediaKind: "video", sort: "new", limit: 18)
        async let p = api.listMedia(sort: "views", limit: 18)
        async let f = api.followingFeed(limit: 18)
        async let r = api.continueWatching(limit: 12)
        async let c = api.categories()
        do {
            trending = try await t
            fresh = try await n
        } catch {
            if !error.isCancellation { errorMessage = error.localizedDescription }
        }
        videos = (try? await v) ?? videos
        popular = (try? await p) ?? popular
        following = (try? await f) ?? following
        resume = (try? await r) ?? resume
        hero = (trending + fresh).first { $0.isVideo && $0.locked != true } ?? trending.first ?? fresh.first
        let cats = ((try? await c) ?? []).prefix(12)
        var rows: [(CategorySummary, [MediaItem])] = []
        await withTaskGroup(of: (Int, CategorySummary, [MediaItem]).self) { group in
            for (i, cat) in cats.enumerated() {
                group.addTask { (i, cat, (try? await GalleryAPIClient.shared.listMedia(categoryId: cat.id, sort: "new", limit: 18)) ?? []) }
            }
            var found: [(Int, CategorySummary, [MediaItem])] = []
            for await row in group where row.2.count >= 4 { found.append(row) }
            rows = found.sorted { $0.0 < $1.0 }.prefix(4).map { ($0.1, $0.2) }
        }
        categoryRows = rows
        loaded = true
    }
}

/// Every video you've started, as a grid.
struct ContinueWatchingGrid: View {
    @State private var items: [MediaItem] = []
    @State private var loaded = false

    var body: some View {
        ScrollView {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 160), spacing: 12)], spacing: 18) {
                ForEach(items) { CinemaPoster(item: $0, width: 170) }
            }
            .padding(16)
            if loaded && items.isEmpty {
                Text("Videos you start show up here.").foregroundStyle(Nyx.mist).padding(.top, 60)
            }
        }
        .nyxScreen()
        .navigationTitle("Continue watching")
        .task {
            items = (try? await GalleryAPIClient.shared.continueWatching(limit: 60)) ?? []
            loaded = true
        }
    }
}
