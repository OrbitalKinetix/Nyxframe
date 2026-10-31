import SwiftUI

/// Home on Apple TV: the website's front page at ten feet. A full-bleed
/// featured post with Play and Details, then shelves -- continue watching,
/// trending, new arrivals, videos, the busiest categories and most viewed.
struct TVHomeScreen: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var navigator: TVNavigator
    @State private var hero: MediaItem?
    @State private var resume: [MediaItem] = []
    @State private var trending: [MediaItem] = []
    @State private var fresh: [MediaItem] = []
    @State private var videos: [MediaItem] = []
    @State private var popular: [MediaItem] = []
    @State private var categoryRows: [(String, [MediaItem])] = []
    @State private var loaded = false
    @State private var errorMessage: String?

    private let api = GalleryAPIClient.shared

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 50) {
                if let hero { heroView(hero) }
                if let errorMessage, trending.isEmpty, fresh.isEmpty {
                    TVMessageView(systemImage: "wifi.exclamationmark", title: "Couldn't load Nyxframe", message: errorMessage) { Task { await load() } }
                }
                Group {
                    TVMediaShelf(title: "Continue watching", items: resume, onSelect: open)
                    TVMediaShelf(title: "Trending now", items: trending, onSelect: open)
                    TVMediaShelf(title: "New arrivals", items: fresh, onSelect: open)
                    TVMediaShelf(title: "Videos", items: videos, onSelect: open)
                    ForEach(categoryRows, id: \.0) { row in
                        TVMediaShelf(title: row.0, items: row.1, onSelect: open)
                    }
                    TVMediaShelf(title: "Most viewed", items: popular, onSelect: open)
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
                Text("FEATURED THIS WEEK").font(.caption.weight(.heavy)).tracking(3).foregroundStyle(TVTheme.ember)
                Text(item.title?.nilIfEmpty ?? "Untitled")
                    .font(.system(size: 72, weight: .bold))
                    .lineLimit(2)
                    .frame(maxWidth: 1100, alignment: .leading)
                HStack(spacing: 22) {
                    Text(item.displayName ?? item.username ?? "")
                    Text("\(item.views ?? 0) views")
                    if let c = item.categoryName { Text(c) }
                }
                .font(.callout)
                .foregroundStyle(.secondary)
                if let d = item.description, !d.isEmpty {
                    Text(d).font(.callout).foregroundStyle(.secondary).lineLimit(2).frame(maxWidth: 1000, alignment: .leading)
                }
                HStack(spacing: 24) {
                    Button { open(item, in: trending + fresh) } label: {
                        Label(item.isVideo ? "Play" : "View", systemImage: "play.fill")
                    }
                    Button { navigator.push(.user(item.username ?? "")) } label: {
                        Label("Channel", systemImage: "person.crop.circle")
                    }
                    .disabled(item.username == nil)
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

    private func load() async {
        errorMessage = nil
        async let t = api.trendingMedia(days: 14, limit: 20)
        async let n = api.listMedia(sort: "new", limit: 20)
        async let v = api.listMedia(mediaKind: "video", sort: "new", limit: 20)
        async let p = api.listMedia(sort: "views", limit: 20)
        async let c = api.categories()
        do {
            trending = try await t
            fresh = try await n
        } catch {
            errorMessage = error.localizedDescription
        }
        videos = (try? await v) ?? []
        popular = (try? await p) ?? []
        if session.currentUser != nil {
            resume = (try? await api.continueWatching(limit: 12)) ?? []
        }
        hero = (trending + fresh).first { $0.isVideo && $0.locked != true } ?? trending.first ?? fresh.first
        var rows: [(String, [MediaItem])] = []
        for cat in ((try? await c) ?? []).prefix(10) where rows.count < 4 {
            let items = (try? await api.listMedia(categoryId: cat.id, sort: "new", limit: 20)) ?? []
            if items.count >= 4 { rows.append((cat.name, items)) }
        }
        categoryRows = rows
        loaded = true
    }
}
