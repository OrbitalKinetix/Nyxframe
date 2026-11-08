import SwiftUI

struct CollectionsListView: View {
    @State private var collections: [CollectionSummary] = []
    @State private var isLoading = true
    @State private var showMineOnly = false
    @State private var showingNewCollection = false
    @State private var errorMessage: String?
    @State private var suggestions: [CollectionSuggestion] = []
    @State private var creatingSuggestionTag: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                NyxMasthead(kicker: "Curated", title: "Collections", subtitle: "Sets of work, hand-picked or kept up to date by a search.")
                NyxSegmented(selection: $showMineOnly, options: [(false, "Everyone"), (true, "Mine")])
                    .padding(.horizontal, 20)
                if let errorMessage {
                    InlineErrorView(message: errorMessage) { await load() }
                }
                if showMineOnly && !suggestions.isEmpty {
                    suggestionShelf
                }
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 150), spacing: 16)], alignment: .leading, spacing: 22) {
                    ForEach(collections) { collection in
                        CollectionRow(collection: collection)
                    }
                }
                .padding(.horizontal, 16)
            }
            .padding(.vertical, 8)
        }
        .navigationBarTitleDisplayMode(.inline)
        .nyxScreen()
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    showingNewCollection = true
                } label: {
                    Image(systemName: "plus")
                }
                .accessibilityLabel("New collection")
            }
        }
        .sheet(isPresented: $showingNewCollection) {
            NewCollectionView { _ in
                Task { await load() }
            }
        }
        .overlay {
            if isLoading {
                ProgressView()
            } else if collections.isEmpty && errorMessage == nil {
                ContentUnavailableCompat(title: "No collections yet", systemImage: "folder")
            }
        }
        .onChange(of: showMineOnly) { _ in
            Task { await load() }
        }
        .refreshable { await load() }
        .task { await load() }
    }

    /// Tag-based suggestions (your own collections only): tap to create a
    /// smart collection that keeps itself filled.
    private var suggestionShelf: some View {
        VStack(alignment: .leading, spacing: 12) {
            NyxIndexHeader(kicker: "Suggested", title: "Start a smart collection")
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 10) {
                    ForEach(suggestions) { suggestion in
                        Button {
                            Task { await createSuggestedCollection(suggestion) }
                        } label: {
                            HStack(spacing: 10) {
                                if let urlString = suggestion.thumbUrl, let url = URL(string: urlString) {
                                    CachedAsyncImage(url: url) { phase in
                                        if case .success(let image) = phase {
                                            image.resizable().scaledToFill()
                                        } else {
                                            Nyx.panel
                                        }
                                    }
                                    .frame(width: 40, height: 40)
                                    .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
                                }
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(suggestion.tag.capitalized)
                                        .font(.system(size: 15, weight: .semibold, design: .serif))
                                        .foregroundStyle(Nyx.ink)
                                    Text("\(suggestion.count) POSTS").font(Nyx.mono(9)).foregroundStyle(Nyx.mist)
                                }
                                if creatingSuggestionTag == suggestion.tag {
                                    ProgressView()
                                } else {
                                    Image(systemName: "plus.circle.fill").foregroundStyle(Color.accentColor)
                                }
                            }
                            .padding(10)
                            .nyxGlass(radius: Nyx.Radius.card)
                        }
                        .buttonStyle(NyxPressStyle())
                        .disabled(creatingSuggestionTag != nil)
                    }
                }
                .padding(.horizontal, 16)
            }
        }
    }

    private func load() async {
        isLoading = true
        defer { isLoading = false }
        do {
            collections = try await GalleryAPIClient.shared.collections(mine: showMineOnly)
            errorMessage = nil
        } catch {
            errorMessage = "Couldn't load collections: \(error.localizedDescription)"
        }
        if showMineOnly {
            suggestions = (try? await GalleryAPIClient.shared.collectionSuggestions()) ?? []
        } else {
            suggestions = []
        }
    }

    private func createSuggestedCollection(_ suggestion: CollectionSuggestion) async {
        creatingSuggestionTag = suggestion.tag
        defer { creatingSuggestionTag = nil }
        do {
            let filter = DiscoverFilterPayload(mediaKind: nil, categoryId: nil, subcategoryId: nil, q: suggestion.tag, uploader: nil, minSize: nil, maxSize: nil, dateFrom: nil, dateTo: nil, adult: nil, sort: nil)
            _ = try await GalleryAPIClient.shared.createCollection(name: suggestion.tag.capitalized, description: nil, isPublic: true, isSmart: true, filter: filter)
            suggestions.removeAll { $0.tag == suggestion.tag }
            await load()
            Haptics.success()
        } catch {
            errorMessage = "Couldn't create collection: \(error.localizedDescription)"
            Haptics.error()
        }
    }
}

/// Split out of `CollectionsListView.body` — a single `var body` combining
/// this row's nested optionals with the list's own modifier chain was slow
/// enough to trip Swift's type-checker timeout ("unable to type-check this
/// expression in reasonable time").
private struct CollectionRow: View {
    let collection: CollectionSummary

    var body: some View {
        NavigationLink(destination: CollectionDetailView(collectionId: collection.id)) {
            VStack(alignment: .leading, spacing: 4) {
                CollectionTile(collection: collection, width: nil)
                if let description = collection.description, !description.isEmpty {
                    Text(description)
                        .font(.caption)
                        .foregroundStyle(Nyx.mist)
                        .lineLimit(2)
                        .multilineTextAlignment(.leading)
                }
            }
        }
        .buttonStyle(NyxPressStyle())
    }
}

struct CollectionDetailView: View {
    let collectionId: Int
    @State private var collection: CollectionSummary?
    @State private var media: [MediaItem] = []
    @State private var isLoading = true
    @State private var errorMessage: String?
    @State private var isDownloading = false
    @State private var downloadURL: URL?
    @State private var showingDownloadShare = false
    @EnvironmentObject private var session: SessionStore


    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                NyxMasthead(
                    kicker: collection?.isSmart == true ? "Smart collection · \(media.count) works" : "Collection · \(media.count) works",
                    title: collection?.name ?? "Collection",
                    subtitle: collection?.description?.nilIfEmpty
                )
                if let errorMessage {
                    InlineErrorView(message: errorMessage) { await load() }
                }
                NyxMediaGrid(items: media)
            }
            .padding(.vertical, 8)
        }
        .navigationBarTitleDisplayMode(.inline)
        .nyxScreen()
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Button {
                    Task { await downloadCollection() }
                } label: {
                    if isDownloading {
                        ProgressView()
                    } else {
                        Image(systemName: "arrow.down.circle")
                    }
                }
                .accessibilityLabel("Download collection")
                .disabled(isDownloading || media.isEmpty)
            }
        }
        .overlay {
            if isLoading {
                ProgressView()
            } else if media.isEmpty && errorMessage == nil {
                ContentUnavailableCompat(title: "No media in this collection", systemImage: "folder")
            }
        }
        .sheet(isPresented: $showingDownloadShare) {
            if let downloadURL {
                ShareSheet(activityItems: [downloadURL])
            }
        }
        .refreshable { await load() }
        .task { await load() }
    }

    private func load() async {
        isLoading = true
        defer { isLoading = false }
        do {
            let response = try await GalleryAPIClient.shared.collectionDetail(id: collectionId)
            collection = response.collection
            media = response.media ?? []
            errorMessage = nil
        } catch {
            errorMessage = "Couldn't load this collection: \(error.localizedDescription)"
        }
    }

    private func downloadCollection() async {
        isDownloading = true
        defer { isDownloading = false }
        do {
            let data = try await GalleryAPIClient.shared.downloadCollection(id: collectionId)
            let safeName = (collection?.name ?? "collection").replacingOccurrences(of: "[^A-Za-z0-9-_ ]", with: "", options: .regularExpression)
            let url = FileManager.default.temporaryDirectory.appendingPathComponent("\(safeName.isEmpty ? "collection" : safeName).zip")
            try data.write(to: url)
            downloadURL = url
            showingDownloadShare = true
            Haptics.success()
        } catch {
            errorMessage = "Couldn't download this collection: \(error.localizedDescription)"
            Haptics.error()
        }
    }
}
