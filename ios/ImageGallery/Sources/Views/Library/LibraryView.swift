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
            VStack(alignment: .leading, spacing: 28) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("My Library").font(Nyx.display(32))
                    Text("Pick up where you left off.").font(.subheadline).foregroundStyle(Nyx.mist)
                }
                .padding(.horizontal, 16)

                shortcuts

                CinemaRow(title: "Continue watching", items: resume) { CinemaSeeAll { ContinueWatchingGrid() } }
                CinemaRow(title: "Saved", items: saved)
                CinemaRow(title: "Liked", items: liked) { CinemaSeeAll { FollowingLikedView(mode: .liked) } }
                CinemaRow(title: "From people you follow", items: following) { CinemaSeeAll { FollowingLikedView(mode: .following) } }
                CinemaRow(title: "Your uploads", items: mine) { CinemaSeeAll { StudioView() } }
                collectionsRow

                if loaded && resume.isEmpty && saved.isEmpty && liked.isEmpty && following.isEmpty && mine.isEmpty && collections.isEmpty {
                    Text("Like, save or watch something and it shows up here.")
                        .font(.callout)
                        .foregroundStyle(Nyx.mist)
                        .frame(maxWidth: .infinity)
                        .padding(.top, 40)
                }
            }
            .padding(.top, 8)
            .padding(.bottom, 30)
        }
        .nyxScreen()
        .navigationTitle("")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                NavigationLink { SearchView() } label: { Image(systemName: "magnifyingglass") }
                    .accessibilityLabel("Search")
            }
        }
        .refreshable { await load() }
        .task {
            guard !loaded else { return }
            await load()
        }
    }

    private var shortcuts: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                shortcut("Collections", "square.stack") { CollectionsListView() }
                shortcut("Liked", "heart") { FollowingLikedView(mode: .liked) }
                shortcut("Following", "person.2") { FollowingLikedView(mode: .following) }
                shortcut("Trending", "flame") { TrendingView() }
                shortcut("Categories", "square.grid.2x2") { CategoryBrowserView() }
                shortcut("Studio", "film") { StudioView() }
            }
            .padding(.horizontal, 16)
        }
    }

    private func shortcut<D: View>(_ title: String, _ icon: String, @ViewBuilder destination: @escaping () -> D) -> some View {
        NavigationLink(destination: destination) {
            Label(title, systemImage: icon)
        }
        .buttonStyle(CinemaPillStyle())
    }

    @ViewBuilder
    private var collectionsRow: some View {
        if !collections.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Text("Collections").font(.title3.weight(.bold))
                    Spacer()
                    CinemaSeeAll { CollectionsListView() }
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(Nyx.mist)
                }
                .padding(.horizontal, 16)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(spacing: 12) {
                        ForEach(collections) { c in
                            NavigationLink { CollectionDetailView(collectionId: c.id) } label: { CollectionTile(collection: c) }
                                .buttonStyle(NyxPressStyle())
                        }
                    }
                    .padding(.horizontal, 16)
                }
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
    var width: CGFloat = 200

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            ZStack(alignment: .bottomLeading) {
                Group {
                    if let cover = collection.coverUrl, let url = URL(string: cover) {
                        CachedAsyncImage(url: url) { phase in
                            if case .success(let image) = phase { image.resizable().scaledToFill() } else { blank }
                        }
                    } else {
                        blank
                    }
                }
                .frame(width: width, height: width * 3 / 4)
                .clipped()
                if collection.isSmart == true {
                    Label("Smart", systemImage: "wand.and.stars")
                        .font(.caption2.weight(.bold))
                        .padding(.horizontal, 8)
                        .padding(.vertical, 4)
                        .background(.black.opacity(0.7), in: Capsule())
                        .foregroundStyle(Nyx.ember)
                        .padding(8)
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            .background(
                RoundedRectangle(cornerRadius: 14, style: .continuous)
                    .fill(Nyx.panel)
                    .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous).strokeBorder(Nyx.hairline))
                    .offset(x: 6, y: -6)
            )
            .padding(.top, 6)
            Text(collection.name).font(.subheadline.weight(.semibold)).lineLimit(1)
            if let who = collection.displayName ?? collection.username {
                Text("by \(who)").font(.caption).foregroundStyle(Nyx.dim).lineLimit(1)
            }
        }
        .frame(width: width, alignment: .leading)
    }

    private var blank: some View {
        ZStack {
            Nyx.panel
            Image(systemName: "square.stack").font(.title2).foregroundStyle(Nyx.dim)
        }
    }
}
