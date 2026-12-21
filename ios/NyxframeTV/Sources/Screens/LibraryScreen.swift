import SwiftUI

/// Library, redesigned as Your Shelf (2026-12-08): a sidebar of shelves --
/// continue watching (with how far you got), your queue, notes you left at
/// a moment, liked, following, collections -- and the chosen one beside
/// it, plus who's watching (viewer profiles) in the corner. The shelves,
/// their wording and every request are the Rust core's (`shelf_sections`,
/// `tv_shelf_page`, `shelf_notes`, `tv_collections`, `profiles`).
struct LibraryScreen: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var navigator: TVNavigator
    @State private var section: ShelfSection = .resume
    @State private var items: [MediaItem] = []
    @State private var progress: [Int64: Double] = [:]
    @State private var notes: [ShelfNote] = []
    @State private var myCollections: [CollectionSummary] = []
    @State private var publicCollections: [CollectionSummary] = []
    @State private var profiles: ProfileList?
    @State private var pinFor: ViewerProfile?
    @State private var pin = ""
    @State private var isLoading = false
    @State private var isLoadingMore = false
    @State private var reachedEnd = false
    @State private var errorMessage: String?
    @State private var generation = 0
    /// The section/user the grid was last loaded for (a return visit refreshes in place).
    @State private var loadedKey: String?
    @State private var playing: ChannelsScreen.Tuned?

    private let pageSize: UInt32 = 48
    private let entries = shelfSections()
    private var entry: ShelfEntry { entries.first { $0.section == section } ?? entries[0] }
    private let columns = Array(repeating: GridItem(.flexible(), spacing: 40, alignment: .top), count: 3)

    var body: some View {
        HStack(alignment: .top, spacing: 0) {
            sidebar
                .frame(width: 460)
                .background(TVTheme.panel.opacity(0.55))
            ScrollView {
                VStack(alignment: .leading, spacing: 36) {
                    HStack(alignment: .firstTextBaseline) {
                        Label(entry.title, systemImage: entry.symbol).font(.system(size: 52, weight: .heavy))
                        if !items.isEmpty, section != .notes, section != .collections {
                            Text("\(items.count)\(reachedEnd ? "" : "+")").font(TVTheme.kicker).foregroundStyle(TVTheme.mist)
                        }
                    }
                    content
                }
                .padding(.horizontal, 60)
                .padding(.vertical, 40)
            }
        }
        .tvScreenBackground()
        // Coming back from a video runs this again: refresh in place then, without emptying the
        // grid (emptying it dropped focus onto the sidebar).
        .task(id: "\(String(describing: section))|\(session.currentUser?.id ?? 0)") {
            let key = "\(String(describing: section))|\(session.currentUser?.id ?? 0)"
            await load(clear: key != loadedKey)
            loadedKey = key
        }
        .task(id: session.currentUser?.id) {
            profiles = session.currentUser == nil ? nil : try? await NyxCoreBridge.shared.profiles()
        }
        .fullScreenCover(item: $playing) { t in TVMediaPlayerLoader(mediaId: t.id, startAt: max(1, t.offset)) }
        .alert("Enter PIN", isPresented: Binding(get: { pinFor != nil }, set: { if !$0 { pinFor = nil } })) {
            SecureField("PIN", text: $pin)
            Button("Switch") { if let p = pinFor { switchTo(p, pin: pin) }; pin = "" }
            Button("Cancel", role: .cancel) { pin = "" }
        }
    }

    // MARK: Sidebar

    private var sidebar: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("YOUR SHELF").font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.cyan)
            Text("Library").font(.system(size: 52, weight: .heavy)).padding(.bottom, 12)
            ForEach(entries, id: \.section) { e in
                Button { section = e.section } label: {
                    HStack(spacing: 16) {
                        TVSlant(lean: 6).fill(section == e.section ? AnyShapeStyle(TVPrism.aurora) : AnyShapeStyle(Color.clear)).frame(width: 14, height: 36)
                        Image(systemName: e.symbol).frame(width: 36)
                        Text(e.title).font(.headline).lineLimit(1)
                        Spacer()
                        if e.needsSignIn, session.currentUser == nil { Image(systemName: "lock.fill").font(.caption).foregroundStyle(.secondary) }
                    }
                    .foregroundStyle(section == e.section ? TVTheme.cyan : .primary)
                    .frame(maxWidth: .infinity, alignment: .leading)
                }
                .buttonStyle(.plain)
            }
            Spacer()
            if let profiles, profiles.profiles.count > 1 {
                Text("WHO'S WATCHING").font(TVTheme.kicker).foregroundStyle(TVTheme.mist)
                ForEach(profiles.profiles, id: \.id) { p in
                    Button { switchTo(p, pin: nil) } label: {
                        HStack(spacing: 14) {
                            Text(p.avatar.isEmpty ? String(p.name.prefix(1)).uppercased() : p.avatar)
                                .font(.headline.weight(.heavy))
                                .frame(width: 52, height: 52)
                                .background(Color(hex: p.color), in: Circle())
                                .overlay(Circle().stroke(p.current ? AnyShapeStyle(TVPrism.aurora) : AnyShapeStyle(Color.white.opacity(0.2)), lineWidth: 3))
                            Text(p.name).font(.callout).lineLimit(1)
                            if p.rating == "kids" { Text("Kids").font(.caption2.bold()).foregroundStyle(.secondary) } else if p.rating == "teen" { Text("Teen").font(.caption2.bold()).foregroundStyle(.secondary) }
                            Spacer()
                            if p.current { Image(systemName: "checkmark").foregroundStyle(TVTheme.cyan) }
                        }
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .padding(.horizontal, 36)
        .padding(.vertical, 40)
        .focusSection()
    }

    private func switchTo(_ p: ViewerProfile, pin: String?) {
        Task {
            guard let result = try? await NyxCoreBridge.shared.switchProfile(profileId: p.id, pin: pin) else { return }
            switch result {
            case .needsPin:
                pinFor = p
            case .switched:
                WatchingPreferences.profileId = p.id
                if p.id == 0 { NyxCoreBridge.shared.setProfile(profileId: nil) }
                profiles = try? await NyxCoreBridge.shared.profiles()
                await load()
            }
        }
    }

    // MARK: Content

    @ViewBuilder
    private var content: some View {
        if entry.needsSignIn && session.currentUser == nil {
            TVSignInPrompt(reason: entry.empty)
        } else if isLoading && items.isEmpty && notes.isEmpty && myCollections.isEmpty && publicCollections.isEmpty {
            TVLoadingView()
        } else if let errorMessage, items.isEmpty {
            TVMessageView(systemImage: "wifi.exclamationmark", title: "Couldn't load \(entry.title.lowercased())", message: errorMessage) { Task { await load() } }
        } else {
            switch section {
            case .notes: notesView
            case .collections: collectionsView
            default: gridView
            }
        }
    }

    @ViewBuilder
    private var gridView: some View {
        if items.isEmpty {
            TVMessageView(systemImage: entry.symbol, title: "Nothing here yet", message: entry.empty)
        } else {
            LazyVGrid(columns: columns, alignment: .leading, spacing: 40) {
                ForEach(items) { item in
                    TVMediaCard(item: item, progress: progress[Int64(item.id)]) { navigator.openMedia(item, in: items) }
                        .onAppear { Task { await loadMore(after: item) } }
                }
            }
            .focusSection()
            if isLoadingMore { ProgressView().frame(maxWidth: .infinity) }
        }
    }

    @ViewBuilder
    private var notesView: some View {
        if notes.isEmpty {
            TVMessageView(systemImage: entry.symbol, title: "No notes yet", message: entry.empty)
        } else {
            VStack(spacing: 18) {
                ForEach(notes, id: \.id) { n in
                    Button { playing = ChannelsScreen.Tuned(id: Int(n.mediaId), offset: n.at) } label: {
                        HStack(spacing: 24) {
                            CachedAsyncImage(url: URL(string: n.thumbUrl)) { phase in
                                if case .success(let image) = phase { image.resizable().scaledToFill() } else { TVTheme.panel }
                            }
                            .frame(width: 240, height: 135)
                            .clipShape(RoundedRectangle(cornerRadius: 10))
                            .overlay(alignment: .bottomTrailing) {
                                Text(playerFormatTime(seconds: n.at)).font(.caption.monospacedDigit().bold())
                                    .padding(.horizontal, 8).padding(.vertical, 3)
                                    .background(.black.opacity(0.75), in: RoundedRectangle(cornerRadius: 6)).padding(8)
                            }
                            VStack(alignment: .leading, spacing: 6) {
                                Text(n.label.isEmpty ? "Note at \(playerFormatTime(seconds: n.at))" : n.label).font(.headline).lineLimit(2)
                                Text(n.title).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                            }
                            Spacer()
                            Image(systemName: "play.fill").foregroundStyle(.secondary)
                        }
                        .padding(14)
                    }
                    .buttonStyle(TVPrismCardStyle())
                }
            }
            .focusSection()
        }
    }

    @ViewBuilder
    private var collectionsView: some View {
        if myCollections.isEmpty && publicCollections.isEmpty {
            TVMessageView(systemImage: "folder", title: "No collections yet", message: entry.empty)
        } else {
            if !myCollections.isEmpty { collectionRow("Your collections", myCollections) }
            if !publicCollections.isEmpty { collectionRow("Community collections", publicCollections) }
        }
    }

    private func collectionRow(_ title: String, _ rows: [CollectionSummary]) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            TVSectionHeader(title: title)
            LazyVGrid(columns: columns, alignment: .leading, spacing: 40) {
                ForEach(rows) { collection in
                    TVCollectionCard(collection: collection, width: nil) { navigator.push(.collection(collection.id)) }
                }
            }
        }
        .focusSection()
    }

    // MARK: Loading (every request goes through the core)

    private func load(clear: Bool = true) async {
        generation += 1
        let gen = generation
        errorMessage = nil
        isLoading = true
        defer { if gen == generation { isLoading = false } }
        if clear {
            items = []
            notes = []
        }
        reachedEnd = false
        let core = NyxCoreBridge.shared
        switch section {
        case .collections:
            let signedIn = session.currentUser != nil
            async let everyone = try? core.tvCollections(mine: false)
            let mine: [CollectionSummary] = signedIn ? ((try? await core.tvCollections(mine: true)).map(TVDecode.collections) ?? []) : []
            let all = (await everyone).map(TVDecode.collections) ?? []
            guard gen == generation else { return }
            myCollections = mine
            let mineIds = Set(mine.map(\.id))
            publicCollections = all.filter { !mineIds.contains($0.id) }
        case .notes:
            guard session.currentUser != nil else { return }
            do {
                let n = try await core.shelfNotes()
                guard gen == generation else { return }
                notes = n
            } catch {
                guard gen == generation else { return }
                errorMessage = error.coreMessage
            }
        default:
            guard session.currentUser != nil else { return }
            do {
                let page = TVDecode.media(try await core.tvShelfPage(section: section, offset: 0, limit: pageSize))
                guard gen == generation else { return }
                items = page
                reachedEnd = page.count < Int(pageSize) || section == .resume || section == .queue
                await loadProgress(page)
            } catch {
                guard gen == generation else { return }
                errorMessage = error.coreMessage
            }
        }
    }

    private func loadMore(after item: MediaItem) async {
        guard !reachedEnd, !isLoadingMore, !isLoading, items.suffix(6).contains(where: { $0.id == item.id }) else { return }
        let gen = generation
        isLoadingMore = true
        defer { isLoadingMore = false }
        guard let bytes = try? await NyxCoreBridge.shared.tvShelfPage(section: section, offset: UInt32(items.count), limit: pageSize), gen == generation else { return }
        let page = TVDecode.media(bytes)
        let known = Set(items.map(\.id))
        items.append(contentsOf: page.filter { !known.contains($0.id) })
        reachedEnd = page.count < Int(pageSize)
        await loadProgress(page)
    }

    /// How far into each card's video this profile got (one request a page).
    private func loadProgress(_ page: [MediaItem]) async {
        let ids = page.filter(\.isVideo).map { Int64($0.id) }
        guard !ids.isEmpty else { return }
        for p in await NyxCoreBridge.shared.cardProgress(ids: ids) { progress[p.id] = p.fraction }
    }
}

/// Every post in one collection.
struct CollectionDetailScreen: View {
    let collectionId: Int
    @EnvironmentObject private var navigator: TVNavigator
    @State private var detail: CollectionDetailResponse?
    @State private var errorMessage: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 40) {
                if let detail {
                    HStack(alignment: .bottom) {
                        VStack(alignment: .leading, spacing: 10) {
                            Text(detail.collection.name).font(.system(size: 56, weight: .heavy))
                            if let description = detail.collection.description?.nilIfEmpty {
                                Text(description).foregroundStyle(.secondary)
                            }
                            if let owner = detail.collection.displayName ?? detail.collection.username {
                                Text("By \(owner)").font(.caption).foregroundStyle(.secondary)
                            }
                        }
                        Spacer()
                        let stills = (detail.media ?? []).filter { !$0.isVideo && $0.locked != true }
                        if !stills.isEmpty {
                            Button {
                                navigator.push(.slideshow(items: stills))
                            } label: {
                                Label("Slideshow", systemImage: "play.rectangle.on.rectangle")
                            }
                        }
                    }
                    .focusSection()
                    if let media = detail.media, !media.isEmpty {
                        TVMediaGrid(items: media) { item, all in navigator.openMedia(item, in: all) }
                    } else {
                        TVMessageView(systemImage: "folder", title: "This collection is empty")
                    }
                } else if let errorMessage {
                    TVMessageView(systemImage: "exclamationmark.triangle", title: "Couldn't open this collection", message: errorMessage) {
                        Task { await load() }
                    }
                } else {
                    TVLoadingView()
                }
            }
            .padding(.horizontal, 80)
            .padding(.vertical, 40)
        }
        .tvScreenBackground()
        .task { await load() }
    }

    private func load() async {
        errorMessage = nil
        do {
            detail = try await GalleryAPIClient.shared.collectionDetail(id: collectionId)
        } catch {
            if !error.isCancellation { errorMessage = error.localizedDescription }
        }
    }
}
