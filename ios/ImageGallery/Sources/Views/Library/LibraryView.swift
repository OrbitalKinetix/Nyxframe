import SwiftUI

/// Library: everything you've kept, as rows -- the same page as the
/// website's My Library. Continue watching, saved, liked, people you
/// follow, your uploads and your collections, with shortcuts on top.
struct LibraryView: View {
    @State private var resume: [MediaItem] = []
    @State private var saved: [MediaItem] = []
    @State private var liked: [MediaItem] = []
    @State private var following: [MediaItem] = []
    @State private var mine: [MediaItem] = []
    @State private var collections: [CollectionSummary] = []
    @State private var loaded = false

    private let api = GalleryAPIClient.shared

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 34) {
                NyxMasthead(kicker: "Your archive", title: "Library", subtitle: "Pick up where you left off.") {
                    HStack(spacing: 8) {
                        NavigationLink { OfflineView() } label: { NyxOrb(systemImage: "arrow.down.circle", size: 34) }
                            .accessibilityLabel("Offline videos")
                        NavigationLink { SearchView() } label: { NyxOrb(systemImage: "magnifyingglass", size: 34) }
                            .accessibilityLabel("Search")
                    }
                }

                shortcuts

                let rows = sectionKeys
                ForEach(rows, id: \.self) { key in
                    let n = (rows.firstIndex(of: key) ?? 0) + 1
                    switch key {
                    case "resume": CinemaRow(title: "Continue watching", items: resume, width: 250, index: n, kicker: "In progress") { CinemaSeeAll { ContinueWatchingGrid() } }
                    case "saved": CinemaRow(title: "Saved", items: saved, index: n, kicker: "Bookmarks")
                    case "liked": CinemaRow(title: "Liked", items: liked, tall: true, index: n, kicker: "Hearts") { CinemaSeeAll { FollowingLikedView(mode: .liked) } }
                    case "following": CinemaRow(title: "From people you follow", items: following, index: n, kicker: "Your circle") { CinemaSeeAll { FollowingLikedView(mode: .following) } }
                    case "mine": CinemaRow(title: "Your uploads", items: mine, index: n, kicker: "Studio") { CinemaSeeAll { StudioView() } }
                    default: collectionsRow(index: n)
                    }
                }

                if loaded && resume.isEmpty && saved.isEmpty && liked.isEmpty && following.isEmpty && mine.isEmpty && collections.isEmpty {
                    NyxEmptyState(title: "An empty shelf", systemImage: "books.vertical", hint: "Like, save or watch something and it shows up here.")
                }
            }
            .padding(.top, 8)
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

    private var sectionKeys: [String] {
        var keys: [String] = []
        if !resume.isEmpty { keys.append("resume") }
        if !saved.isEmpty { keys.append("saved") }
        if !liked.isEmpty { keys.append("liked") }
        if !following.isEmpty { keys.append("following") }
        if !mine.isEmpty { keys.append("mine") }
        if !collections.isEmpty { keys.append("collections") }
        return keys
    }

    /// The index: six cards in a 3×2 grid, each a numbered drawer.
    private var shortcuts: some View {
        LazyVGrid(columns: Array(repeating: GridItem(.flexible(), spacing: 10), count: 3), spacing: 10) {
            shortcut(1, "Collections", "square.stack") { CollectionsListView() }
            shortcut(2, "Liked", "heart") { FollowingLikedView(mode: .liked) }
            shortcut(3, "Following", "person.2") { FollowingLikedView(mode: .following) }
            shortcut(4, "Trending", "flame") { TrendingView() }
            shortcut(5, "Categories", "square.grid.2x2") { CategoryBrowserView() }
            shortcut(6, "Studio", "film") { StudioView() }
        }
        .padding(.horizontal, 16)
    }

    private func shortcut<D: View>(_ n: Int, _ title: String, _ icon: String, @ViewBuilder destination: @escaping () -> D) -> some View {
        NavigationLink(destination: destination) {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    Text(Nyx.index(n)).font(Nyx.mono(10, weight: .bold)).foregroundStyle(Color.accentColor)
                    Spacer()
                    Image(systemName: icon).font(.system(size: 15, weight: .semibold)).foregroundStyle(Nyx.ink)
                }
                Text(title)
                    .font(.system(size: 15, weight: .semibold, design: .serif))
                    .foregroundStyle(Nyx.ink)
                    .lineLimit(1)
                    .minimumScaleFactor(0.8)
            }
            .padding(12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .nyxGlass(radius: Nyx.Radius.card)
        }
        .buttonStyle(NyxPressStyle())
    }

    private func collectionsRow(index: Int) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            NyxIndexHeader(index: index, kicker: "Curated", title: "Collections") { CinemaSeeAll { CollectionsListView() } }
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: 14) {
                    ForEach(collections) { c in
                        NavigationLink { CollectionDetailView(collectionId: c.id) } label: { CollectionTile(collection: c) }
                            .buttonStyle(NyxPressStyle())
                    }
                }
                .padding(.horizontal, 20)
                .padding(.top, 4)
            }
        }
    }

    private func load() async {
        async let r = api.continueWatching(limit: 12)
        async let s = api.savedFeed(limit: 20)
        async let l = api.likedFeed(limit: 20)
        async let f = api.followingFeed(limit: 20)
        async let m = api.myMedia(includeDeleted: false)
        async let c = api.collections(mine: true)
        resume = (try? await r) ?? resume
        saved = (try? await s) ?? saved
        liked = (try? await l) ?? liked
        following = (try? await f) ?? following
        mine = Array(((try? await m) ?? mine).prefix(20))
        collections = (try? await c) ?? collections
        loaded = true
    }
}

/// A collection as a stacked card: cover, item badge, name.
struct CollectionTile: View {
    let collection: CollectionSummary
    /// Fixed width for rails; nil fills the grid column.
    var width: CGFloat? = 200

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ZStack(alignment: .topLeading) {
                Group {
                    if let cover = collection.coverUrl, let url = URL(string: cover) {
                        CachedAsyncImage(url: url) { phase in
                            if case .success(let image) = phase { image.resizable().scaledToFill() } else { blank }
                        }
                    } else {
                        blank
                    }
                }
                .frame(width: width, height: width.map { $0 * 3 / 4 })
                .frame(maxWidth: width == nil ? .infinity : nil)
                .aspectRatio(width == nil ? 4 / 3 : nil, contentMode: .fit)
                .clipped()
                if collection.isSmart == true {
                    Label("SMART", systemImage: "wand.and.stars")
                        .font(Nyx.mono(9, weight: .bold))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .background(Capsule().fill(.black.opacity(0.6)))
                        .overlay(Capsule().strokeBorder(Nyx.ember.opacity(0.7)))
                        .foregroundStyle(Nyx.ember)
                        .padding(8)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous).strokeBorder(Nyx.hairline))
            // Two cards fanned out behind the cover -- a stack of prints.
            .background(
                ZStack {
                    RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous)
                        .fill(Nyx.glowAlt.opacity(0.6))
                        .rotationEffect(.degrees(5))
                        .offset(x: 8, y: -4)
                    RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous)
                        .fill(Nyx.glow.opacity(0.8))
                        .overlay(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous).strokeBorder(Nyx.hairline))
                        .rotationEffect(.degrees(2.5))
                        .offset(x: 4, y: -2)
                }
            )
            .padding(.top, 6)
            Text(collection.name)
                .font(.system(size: 16, weight: .semibold, design: .serif))
                .foregroundStyle(Nyx.ink)
                .lineLimit(1)
            if let who = collection.displayName ?? collection.username {
                Text("BY \(who.uppercased())").font(Nyx.mono(10)).foregroundStyle(Nyx.dim).lineLimit(1)
            }
        }
        .frame(width: width, alignment: .leading)
        .frame(maxWidth: width == nil ? .infinity : nil, alignment: .leading)
    }

    private var blank: some View {
        ZStack {
            LinearGradient(colors: [Nyx.panel, Nyx.glow.opacity(0.5)], startPoint: .topLeading, endPoint: .bottomTrailing)
            Image(systemName: "square.stack").font(.title2).foregroundStyle(Nyx.mist)
        }
    }
}
