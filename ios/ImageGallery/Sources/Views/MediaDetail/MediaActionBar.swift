import SwiftUI

/// The pill row under a post's title, as on the website: like (with the
/// count), save, collect, share and a menu with the rest.
struct MediaActionBar: View {
    let media: MediaItem
    let isTogglingLike: Bool
    let isTogglingBookmark: Bool
    let onLike: () -> Void
    let onBookmark: () -> Void
    let onReport: () -> Void
    let onOpenOriginal: () -> Void
    let onDownload: () -> Void
    /// Videos: "Save offline" (Rust core OfflineLibrary); its label shows
    /// the saved state ("Saved offline", "Saving 40%").
    var offlineLabel: String? = nil
    var onSaveOffline: (() -> Void)? = nil
    /// Videos: "Continue on another device…" (handoff).
    var onHandoff: (() -> Void)? = nil
    /// Someone else's public post: "Repost to my channel…".
    var onRepost: (() -> Void)? = nil

    @State private var likeBounce = false
    @State private var showingCollect = false

    var body: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                Button(action: onLike) {
                    Label("\(media.likeCount ?? 0)", systemImage: media.likedByMe == true ? "heart.fill" : "heart")
                }
                .buttonStyle(CinemaPillStyle(prominent: media.likedByMe == true))
                .scaleEffect(likeBounce ? 1.1 : 1.0)
                .disabled(isTogglingLike)
                .accessibilityLabel(media.likedByMe == true ? "Unlike" : "Like")

                Button(action: onBookmark) {
                    Label(media.bookmarkedByMe == true ? "Saved" : "Save", systemImage: media.bookmarkedByMe == true ? "bookmark.fill" : "bookmark")
                }
                .buttonStyle(CinemaPillStyle(active: media.bookmarkedByMe == true))
                .disabled(isTogglingBookmark)

                Button { showingCollect = true } label: {
                    Label("Collect", systemImage: "square.stack")
                }
                .buttonStyle(CinemaPillStyle())

                if let downloadUrl = media.downloadUrl, let url = URL(string: downloadUrl) {
                    ShareLink(item: url) { Label("Share", systemImage: "square.and.arrow.up") }
                        .buttonStyle(CinemaPillStyle())
                }

                Menu {
                    Button(action: onOpenOriginal) { Label("Open original", systemImage: "arrow.up.forward.square") }
                    Button(action: onDownload) { Label("Download to device", systemImage: "square.and.arrow.down") }
                    if let onSaveOffline {
                        Button(action: onSaveOffline) { Label(offlineLabel ?? "Save offline", systemImage: "arrow.down.circle") }
                    }
                    if let onRepost {
                        Button(action: onRepost) { Label("Repost to my channel…", systemImage: "arrow.2.squarepath") }
                    }
                    if let onHandoff {
                        Button(action: onHandoff) { Label("Continue on another device…", systemImage: "laptopcomputer.and.iphone") }
                    }
                    Button(role: .destructive, action: onReport) { Label("Report", systemImage: "flag") }
                } label: {
                    Image(systemName: "ellipsis")
                        .frame(width: 18, height: 18)
                }
                .buttonStyle(CinemaPillStyle())
                .accessibilityLabel("More options")
            }
        }
        .sheet(isPresented: $showingCollect) {
            CollectSheet(mediaId: media.id)
                .presentationDetents([.medium, .large])
        }
        .onChange(of: media.likedByMe) { _ in
            withAnimation(.spring(response: 0.22, dampingFraction: 0.4)) { likeBounce = true }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.18) {
                withAnimation(.spring(response: 0.22, dampingFraction: 0.6)) { likeBounce = false }
            }
        }
    }
}

/// Add or remove a post from your collections, or start a new one with it.
struct CollectSheet: View {
    let mediaId: Int
    @Environment(\.dismiss) private var dismiss
    @State private var collections: [CollectionSummary] = []
    @State private var contains: Set<Int> = []
    @State private var newName = ""
    @State private var errorMessage: String?
    @State private var loaded = false

    private let api = GalleryAPIClient.shared

    var body: some View {
        NavigationStack {
            List {
                Section {
                    HStack {
                        TextField("New collection", text: $newName)
                        Button("Create") { Task { await create() } }
                            .disabled(newName.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                }
                .nyxRow()
                Section {
                    if loaded && collections.isEmpty {
                        Text("No collections yet.").foregroundStyle(Nyx.mist)
                    }
                    ForEach(collections) { c in
                        Button { Task { await toggle(c) } } label: {
                            HStack {
                                Text(c.name).font(.system(size: 16, weight: .medium, design: .serif)).foregroundStyle(Nyx.ink)
                                Spacer()
                                Image(systemName: contains.contains(c.id) ? "checkmark.circle.fill" : "circle")
                                    .foregroundStyle(contains.contains(c.id) ? Color.accentColor : Nyx.dim)
                            }
                        }
                    }
                } header: {
                    Text("YOUR COLLECTIONS").font(Nyx.eyebrow).tracking(1.8).foregroundStyle(Nyx.mist)
                }
                .nyxRow()
                if let errorMessage {
                    Text(errorMessage).foregroundStyle(Nyx.ember).font(.footnote).listRowBackground(Color.clear)
                }
            }
            .nyxScreen()
            .navigationTitle("Collect")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .task { await load() }
        }
    }

    private func load() async {
        let mine = ((try? await api.collections(mine: true)) ?? []).filter { $0.isSmart != true }
        collections = mine
        var found: Set<Int> = []
        for c in mine {
            if let detail = try? await api.collectionDetail(id: c.id), (detail.media ?? []).contains(where: { $0.id == mediaId }) {
                found.insert(c.id)
            }
        }
        contains = found
        loaded = true
    }

    private func toggle(_ c: CollectionSummary) async {
        let on = !contains.contains(c.id)
        do {
            try await api.setCollectionItem(collectionId: c.id, mediaId: mediaId, saved: on)
            if on { contains.insert(c.id) } else { contains.remove(c.id) }
            Haptics.light()
        } catch {
            errorMessage = error.localizedDescription
        }
    }

    private func create() async {
        let name = newName.trimmingCharacters(in: .whitespaces)
        do {
            let c = try await api.createCollection(name: name, description: nil, isPublic: true, isSmart: false, filter: DiscoverFilterPayload())
            try await api.setCollectionItem(collectionId: c.id, mediaId: mediaId, saved: true)
            newName = ""
            collections.insert(c, at: 0)
            contains.insert(c.id)
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}
