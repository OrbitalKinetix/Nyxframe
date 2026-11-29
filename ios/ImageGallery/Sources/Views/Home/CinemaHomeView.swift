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
            VStack(alignment: .leading, spacing: 34) {
                masthead

                if let hero {
                    CinemaHero(item: hero)
                } else if !loaded {
                    RoundedRectangle(cornerRadius: Nyx.Radius.hero, style: .continuous)
                        .fill(LinearGradient(colors: [Nyx.panel, Nyx.glow.opacity(0.4)], startPoint: .top, endPoint: .bottom))
                        .frame(height: 480)
                        .padding(.horizontal, 16)
                        .redacted(reason: .placeholder)
                }
                SiteAnnouncementBanner()
                    .padding(.horizontal, 16)
                if let errorMessage, trending.isEmpty, fresh.isEmpty {
                    InlineErrorView(message: errorMessage) { await load() }
                }
                sections
                if loaded {
                    NyxRule(label: "End of issue")
                        .padding(.horizontal, 20)
                        .padding(.top, 4)
                }
            }
            .padding(.top, 4)
            .padding(.bottom, 30)
        }
        .nyxScreen()
        .toolbar(.hidden, for: .navigationBar)
        .refreshable { await load() }
        .task {
            guard !loaded else { return }
            await load()
        }
    }

    /// Numbered sections; only the ones with posts take a number, so the
    /// issue always counts 01, 02, 03 … without gaps.
    @ViewBuilder
    private var sections: some View {
        let order = sectionOrder
        ForEach(order, id: \.self) { key in
            let n = (order.firstIndex(of: key) ?? 0) + 1
            switch key {
            case "resume":
                CinemaRow(title: "Continue watching", items: resume, width: 250, index: n, kicker: "Pick up") { CinemaSeeAll { ContinueWatchingGrid() } }
            case "trending":
                CinemaChartRow(title: "Trending now", items: trending, index: n, kicker: "The chart") { CinemaSeeAll { TrendingView() } }
            case "following":
                CinemaRow(title: "From people you follow", items: following, index: n, kicker: "Your circle") { CinemaSeeAll { FollowingLikedView(mode: .following) } }
            case "fresh":
                VStack(alignment: .leading, spacing: 14) {
                    NyxIndexHeader(index: n, kicker: "Just in", title: "New arrivals") { CinemaSeeAll { FeedView() } }
                    NyxMosaic(items: Array(fresh.prefix(6)), startIndex: 1)
                }
            case "videos":
                CinemaRow(title: "Videos", items: videos, width: 260, index: n, kicker: "Screening room")
            case "popular":
                CinemaRow(title: "Most viewed", items: popular, tall: true, index: n, kicker: "All-time")
            default:
                if let row = categoryRows.first(where: { "cat-\($0.0.id)" == key }) {
                    CinemaRow(title: row.0.name, items: row.1, index: n, kicker: "Department") { CinemaSeeAll { CategoryBrowserView() } }
                }
            }
            // The community server card, after the second section (or the
            // only one) -- same spot as the website's front page.
            if key == order[min(1, order.count - 1)] {
                CommunityCard().padding(.horizontal, 16)
            }
        }
    }

    private var sectionOrder: [String] {
        var keys: [String] = []
        if !resume.isEmpty { keys.append("resume") }
        if !trending.isEmpty { keys.append("trending") }
        if !following.isEmpty { keys.append("following") }
        if !fresh.isEmpty { keys.append("fresh") }
        if !videos.isEmpty { keys.append("videos") }
        keys += categoryRows.map { "cat-\($0.0.id)" }
        if !popular.isEmpty { keys.append("popular") }
        return keys
    }

    /// Wordmark row (search, upload, avatar), then the dateline and a big
    /// serif greeting -- the cover of tonight's issue.
    private var masthead: some View {
        VStack(alignment: .leading, spacing: 18) {
            HStack(spacing: 10) {
                NyxWordmark(size: 22)
                Spacer()
                NavigationLink { SearchView() } label: { NyxOrb(systemImage: "magnifyingglass", size: 38) }
                    .accessibilityLabel("Search")
                Button(action: onCreate) { NyxOrb(systemImage: "plus", size: 38) }
                    .accessibilityLabel("Upload")
                Button(action: onOpenYou) {
                    CinemaAvatar(url: session.currentUser?.avatarUrl, name: session.currentUser?.displayName ?? session.currentUser?.username ?? "?", size: 34, ring: true)
                }
                .accessibilityLabel("You")
            }
            .padding(.horizontal, 20)

            let moon = MoonPhase.current()
            NyxMasthead(kicker: "\(Nyx.dateline()) · \(moon.name)", title: greeting, subtitle: greetingLine, size: 46) {
                Image(systemName: moon.symbol)
                    .font(.system(size: 13))
                    .foregroundStyle(Nyx.mist)
            }
        }
        .padding(.top, 6)
    }

    private var greeting: String {
        let hour = Calendar.current.component(.hour, from: Date())
        switch hour {
        case 5..<12: return "Good morning"
        case 12..<17: return "Good afternoon"
        case 17..<22: return "Good evening"
        default: return "Still up"
        }
    }

    private var greetingLine: String {
        let name = session.currentUser?.displayName?.nilIfEmpty ?? session.currentUser?.username
        return name.map { "Tonight's selection for \($0)." } ?? "Tonight's selection."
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
            VStack(alignment: .leading, spacing: 22) {
                NyxMasthead(kicker: "Library · Pick up", title: "Continue watching", size: 36)
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 160), spacing: 14)], spacing: 20) {
                    ForEach(items) { CinemaGridCard(item: $0) }
                }
                .padding(.horizontal, 16)
                if loaded && items.isEmpty {
                    NyxEmptyState(title: "Nothing in progress", systemImage: "play.circle", hint: "Videos you start show up here.")
                }
            }
            .padding(.vertical, 12)
        }
        .nyxScreen()
        .navigationBarTitleDisplayMode(.inline)
        .task {
            items = (try? await GalleryAPIClient.shared.continueWatching(limit: 60)) ?? []
            loaded = true
        }
    }
}
