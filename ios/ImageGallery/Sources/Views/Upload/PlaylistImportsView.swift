import SwiftUI

/// Upload → Playlists: follow a YouTube playlist; the server downloads each
/// video and posts it under its own title, in the categories set here. The
/// calls and rules are Rust (core playlists.rs / nyxframe-forms); this is
/// the form and the list.
struct PlaylistImportsView: View {
    @Binding var mode: String
    /// Existing category names, for the suggestion chips.
    let categoryNames: [String]

    @State private var playlists: [PlaylistImport] = []
    @State private var isLoading = false
    @State private var errorMessage: String?
    @State private var notice: String?

    // The form (adding, or editing `editing`).
    @State private var editing: PlaylistImport?
    @State private var url = ""
    @State private var categories: [String] = [""]
    @State private var subcategories: [String] = [""]
    @State private var tags = ""
    @State private var visibility = "public"
    @State private var importExisting = true
    @State private var isAdult = false
    @State private var commentsEnabled = true
    @State private var downloadsEnabled = true
    @State private var checkEvery: Int64 = 60
    @State private var skipShorts = false
    @State private var minMinutes = ""
    @State private var maxMinutes = ""
    @State private var includeWords = ""
    @State private var excludeWords = ""
    @State private var titleRemove = ""
    @State private var addToCollection = false
    @State private var notifyOwner = true
    @State private var isSaving = false
    @State private var expanded: Set<Int64> = []
    @State private var items: [Int64: [PlaylistImportItem]] = [:]

    private var maxCategories: Int { Int(formMaxCategories()) }
    private var maxSubcategories: Int { Int(formMaxSubcategories()) }

    private var placementProblem: String? {
        let cats = categories.filter { !$0.trimmingCharacters(in: .whitespaces).isEmpty }
        let subs = subcategories.filter { !$0.trimmingCharacters(in: .whitespaces).isEmpty }
        if cats.isEmpty { return nil }
        if categories.first?.trimmingCharacters(in: .whitespaces).isEmpty ?? true { return "Pick the main category first." }
        return formPlacementError(categories: cats, subcategories: subs)
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                NyxMasthead(kicker: "Submission · \(Nyx.dateline())", title: "Playlists", subtitle: "Follow a YouTube playlist or channel. Videos are posted with their own titles, and each one is checked for new videos on its schedule. Every link you add stays saved.", size: 40) { EmptyView() }
                    .padding(.horizontal, -16)
                NyxSegmented(selection: $mode, options: [("files", "Files"), ("playlists", "Playlists")])

                if let errorMessage {
                    Label(errorMessage, systemImage: "exclamationmark.triangle.fill").font(.footnote).foregroundStyle(Nyx.ember)
                }
                if let notice {
                    Label(notice, systemImage: "checkmark.circle.fill").font(.footnote).foregroundStyle(Nyx.mist)
                }

                form

                UploadCardSection("Your playlists", "list.bullet.rectangle") {
                    if active.isEmpty {
                        Text(isLoading ? "Loading…" : "No playlists yet.").font(.footnote).foregroundStyle(Nyx.mist)
                    } else {
                        rowButton("Check all now") {
                            let n = try await NyxCoreBridge.shared.checkAllPlaylistImports()
                            notice = "Checking \(n) playlist\(n == 1 ? "" : "s") now."
                        }
                    }
                    ForEach(active, id: \.id) { p in
                        playlistRow(p)
                        if p.id != active.last?.id { Rectangle().fill(Nyx.hairline).frame(height: 1) }
                    }
                }

                if !saved.isEmpty {
                    UploadCardSection("Saved playlists", "archivebox") {
                        Text("Playlists you removed. Restore one to pick up where it left off.").font(.caption).foregroundStyle(Nyx.mist)
                        ForEach(saved, id: \.id) { p in
                            VStack(alignment: .leading, spacing: 6) {
                                Text(p.title).font(.headline).foregroundStyle(Nyx.ink).lineLimit(2)
                                Text("\(p.sourceKind == "channel" ? "Channel" : "Playlist") · \(p.categoryNames.joined(separator: ", ")) · \(p.doneCount) posted").font(.caption).foregroundStyle(Nyx.mist)
                                HStack(spacing: 8) {
                                    rowButton("Restore") { try await NyxCoreBridge.shared.restorePlaylistImport(playlistId: p.id); notice = "Restored. It's checked for new videos now." }
                                    rowButton("Delete for good") { try await NyxCoreBridge.shared.deletePlaylistImportForever(playlistId: p.id) }
                                }
                            }
                        }
                    }
                }
            }
            .padding()
        }
        .nyxScreen()
        .refreshable { await load() }
        .task {
            await load()
            // Keep counts moving while something is importing.
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 15_000_000_000)
                if active.contains(where: { $0.enabled && ($0.pendingCount > 0 || $0.lastCheckedAt == nil) }) { await load() }
            }
        }
    }

    private var active: [PlaylistImport] { playlists.filter { $0.archivedAt == nil } }
    private var saved: [PlaylistImport] { playlists.filter { $0.archivedAt != nil } }

    private static let schedules: [(Int64, String)] = [(15, "Every 15 minutes"), (30, "Every 30 minutes"), (60, "Every hour"), (180, "Every 3 hours"), (360, "Every 6 hours"), (720, "Every 12 hours"), (1440, "Once a day")]

    // MARK: Form

    private var form: some View {
        VStack(alignment: .leading, spacing: 16) {
            UploadCardSection(editing == nil ? "Add a playlist" : "Edit \(editing?.title ?? "playlist")", "link") {
                if editing == nil {
                    TextField("Playlist or channel link (youtube.com/@name)", text: $url)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                        .textFieldStyle(NyxFieldStyle())
                } else {
                    Text(editing?.url ?? "").font(.footnote).foregroundStyle(Nyx.mist).lineLimit(1)
                }
            }

            UploadCardSection("Categories", "square.grid.2x2") {
                ForEach(categories.indices, id: \.self) { i in
                    nameField(i == 0 ? "Main category" : "Also list in…", text: binding(cats: true, i))
                }
                suggestionChips
                Text("The main one plus up to \(maxCategories - 1) more. Leave extra ones empty if you don't need them.").font(.caption).foregroundStyle(Nyx.mist)
            }

            UploadCardSection("Subcategories", "list.number") {
                ForEach(subcategories.indices, id: \.self) { i in
                    nameField("Subcategory \(i + 1)", text: binding(cats: false, i))
                }
                Text("Up to \(maxSubcategories), under the main category.").font(.caption).foregroundStyle(Nyx.mist)
                if let placementProblem {
                    Label(placementProblem, systemImage: "exclamationmark.triangle.fill").font(.footnote).foregroundStyle(Nyx.ember)
                }
            }

            UploadCardSection("Settings", "gearshape") {
                TextField("Tags (comma separated)", text: $tags).textFieldStyle(NyxFieldStyle())
                VisibilityCardPicker(visibility: $visibility)
                if editing == nil {
                    Toggle("Import videos already in it", isOn: $importExisting)
                }
                Toggle("18+", isOn: $isAdult)
                Toggle("Comments enabled", isOn: $commentsEnabled)
                Toggle("Downloads enabled", isOn: $downloadsEnabled)
            }

            UploadCardSection("Schedule & filters", "clock.arrow.circlepath") {
                Picker("Check for new videos", selection: $checkEvery) {
                    ForEach(Self.schedules, id: \.0) { Text($0.1).tag($0.0) }
                }
                Toggle("Skip Shorts", isOn: $skipShorts)
                HStack {
                    TextField("Shortest (min)", text: $minMinutes).keyboardType(.numberPad).textFieldStyle(NyxFieldStyle())
                    TextField("Longest (min)", text: $maxMinutes).keyboardType(.numberPad).textFieldStyle(NyxFieldStyle())
                }
                TextField("Title must include one of (comma separated)", text: $includeWords).textFieldStyle(NyxFieldStyle())
                TextField("Skip titles with (comma separated)", text: $excludeWords).textFieldStyle(NyxFieldStyle())
            }

            UploadCardSection("Titles & extras", "textformat") {
                TextField("Remove from titles (comma separated)", text: $titleRemove).textFieldStyle(NyxFieldStyle())
                Toggle("Add to a collection", isOn: $addToCollection)
                Toggle("Notify me", isOn: $notifyOwner)
            }

            Button {
                Task { await save() }
            } label: {
                Text(isSaving ? (editing == nil ? "Reading the playlist…" : "Saving…") : (editing == nil ? "Start importing" : "Save"))
            }
            .buttonStyle(NyxPrimaryButtonStyle())
            .disabled(isSaving || placementProblem != nil || categories.first?.trimmingCharacters(in: .whitespaces).isEmpty != false || (editing == nil && url.trimmingCharacters(in: .whitespaces).isEmpty))
            if editing != nil {
                Button("Cancel") { setEditing(nil) }.frame(maxWidth: .infinity)
            } else {
                Text(isSaving ? "Reading the playlist. Once it's added you can leave; the downloads run on the server." : "Every video is checked against the whole site first: one that's already on Nyxframe isn't posted again.")
                    .font(.caption).foregroundStyle(Nyx.mist)
            }
        }
    }

    private func nameField(_ placeholder: String, text: Binding<String>) -> some View {
        TextField(placeholder, text: text).textFieldStyle(NyxFieldStyle()).autocorrectionDisabled()
    }

    /// Existing categories matching the first unfilled category field.
    private var suggestionChips: some View {
        let slot = categories.firstIndex { !categoryNames.contains($0) } ?? 0
        let used = categories.enumerated().filter { $0.offset != slot }.map(\.element)
        let pool = categoryNames.filter { name in !used.contains { formSameName(a: $0, b: name) } }
        let picks = formRank(query: categories.indices.contains(slot) ? categories[slot] : "", options: pool, limit: 12).map { pool[Int($0)] }
        return ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 6) {
                ForEach(picks, id: \.self) { name in
                    Button { binding(cats: true, slot).wrappedValue = name } label: { NyxTag(text: name) }.buttonStyle(.plain)
                }
            }
        }
    }

    /// A field in a growing list (`cats`: categories, else subcategories):
    /// the filled ones plus one empty, up to the limit.
    private func binding(cats: Bool, _ i: Int) -> Binding<String> {
        Binding(get: {
            let list = cats ? categories : subcategories
            return list.indices.contains(i) ? list[i] : ""
        }, set: { value in
            var list = cats ? categories : subcategories
            while list.count <= i { list.append("") }
            list[i] = String(value.prefix(80))
            let limit = cats ? maxCategories : maxSubcategories
            let blank = { (s: String) in s.trimmingCharacters(in: .whitespaces).isEmpty }
            // One empty field at the end, never more.
            while list.count > 1, blank(list[list.count - 1]), blank(list[list.count - 2]) { list.removeLast() }
            if let last = list.last, !blank(last), list.count < limit { list.append("") }
            if cats { categories = list } else { subcategories = list }
        })
    }

    private func setEditing(_ p: PlaylistImport?) {
        editing = p
        url = ""
        let grow = { (list: [String], limit: Int) -> [String] in list.count < limit ? list + [""] : list }
        categories = grow(p?.categoryNames ?? [], maxCategories)
        if categories.isEmpty { categories = [""] }
        subcategories = grow(p?.subcategoryNames ?? [], maxSubcategories)
        tags = p?.tags ?? ""
        visibility = p?.visibility ?? "public"
        importExisting = true
        isAdult = p?.isAdult ?? false
        commentsEnabled = p?.commentsEnabled ?? true
        downloadsEnabled = p?.downloadsEnabled ?? true
        checkEvery = p?.checkEveryMinutes ?? 60
        skipShorts = p?.skipShorts ?? false
        minMinutes = p?.minSeconds.map { String($0 / 60) } ?? ""
        maxMinutes = p?.maxSeconds.map { String($0 / 60) } ?? ""
        includeWords = p?.includeWords.joined(separator: ", ") ?? ""
        excludeWords = p?.excludeWords.joined(separator: ", ") ?? ""
        titleRemove = p?.titleRemove.joined(separator: ", ") ?? ""
        addToCollection = p?.addToCollection ?? false
        notifyOwner = p?.notifyOwner ?? true
    }

    private var settings: PlaylistImportSettings {
        let clean = { (l: [String]) in l.map { formCleanText(text: $0) }.filter { !$0.isEmpty } }
        let list = { (text: String) in text.split(separator: ",").map { formCleanText(text: String($0)) }.filter { !$0.isEmpty } }
        let secs = { (text: String) -> Int64? in Int64(text.trimmingCharacters(in: .whitespaces)).flatMap { $0 > 0 ? $0 * 60 : nil } }
        return PlaylistImportSettings(
            categoryNames: clean(categories), subcategoryNames: clean(subcategories), tags: tags, visibility: visibility,
            isAdult: isAdult, commentsEnabled: commentsEnabled, downloadsEnabled: downloadsEnabled,
            checkEveryMinutes: checkEvery, minSeconds: secs(minMinutes), maxSeconds: secs(maxMinutes), skipShorts: skipShorts,
            includeWords: list(includeWords), excludeWords: list(excludeWords), titleRemove: list(titleRemove),
            addToCollection: addToCollection, notifyOwner: notifyOwner
        )
    }

    private func save() async {
        isSaving = true
        errorMessage = nil
        notice = nil
        defer { isSaving = false }
        do {
            if let editing {
                try await NyxCoreBridge.shared.updatePlaylistImport(playlistId: editing.id, settings: settings)
                notice = "Saved. New videos use these settings."
            } else {
                let added = try await NyxCoreBridge.shared.addPlaylistImport(url: url, settings: settings, importExisting: importExisting)
                notice = "“\(added.playlist?.title ?? "Playlist")” \(added.restored ? "restored" : "added"): \(added.videos) video\(added.videos == 1 ? "" : "s") found, \(added.queued) queued. The server takes it from here, so you can leave this screen."
            }
            Haptics.light()
            setEditing(nil)
            await load()
        } catch {
            errorMessage = error.coreMessage
        }
    }

    // MARK: List

    private func playlistRow(_ p: PlaylistImport) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .firstTextBaseline) {
                Text(p.title).font(.headline).foregroundStyle(Nyx.ink).lineLimit(2)
                Spacer()
                Text(!p.enabled ? "PAUSED" : p.pendingCount > 0 ? "IMPORTING" : "WATCHING")
                    .font(Nyx.mono(10, weight: .bold)).foregroundStyle(p.enabled ? Color.accentColor : Nyx.mist)
            }
            Text(([p.categoryNames.joined(separator: ", ")] + (p.subcategoryNames.isEmpty ? [] : [p.subcategoryNames.joined(separator: " › ")])).joined(separator: " › "))
                .font(.caption).foregroundStyle(Nyx.mist).lineLimit(2)
            Text(playlistImportSummary(p: p)).font(.footnote).foregroundStyle(Nyx.ink)
            Text("\(p.sourceKind == "channel" ? "Channel" : "Playlist") · checked \(Self.schedules.first { $0.0 == p.checkEveryMinutes }?.1.lowercased() ?? "every hour")\(p.skipShorts ? " · no Shorts" : "")\(p.addToCollection ? " · collection" : "")")
                .font(.caption).foregroundStyle(Nyx.mist)
            if let e = p.lastError {
                Text(e).font(.caption).foregroundStyle(Nyx.ember).lineLimit(3)
            }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    rowButton(expanded.contains(p.id) ? "Hide videos" : "Videos") { await toggleItems(p) }
                    rowButton("Check now") { try await NyxCoreBridge.shared.checkPlaylistImport(playlistId: p.id, retryFailed: false); notice = "Checking the playlist now." }
                    if p.failedCount > 0 {
                        rowButton("Retry failed") { try await NyxCoreBridge.shared.checkPlaylistImport(playlistId: p.id, retryFailed: true); notice = "Failed videos will be tried again." }
                    }
                    rowButton("Edit") { setEditing(p) }
                    rowButton(p.enabled ? "Pause" : "Resume") { try await NyxCoreBridge.shared.setPlaylistImportEnabled(playlistId: p.id, enabled: !p.enabled) }
                    rowButton("Remove (keeps it saved)") {
                        try await NyxCoreBridge.shared.removePlaylistImport(playlistId: p.id)
                        if editing?.id == p.id { setEditing(nil) }
                    }
                }
            }
            if expanded.contains(p.id) {
                ForEach(items[p.id] ?? [], id: \.videoId) { it in
                    HStack(alignment: .firstTextBaseline, spacing: 8) {
                        Text(label(it.status)).font(Nyx.mono(10, weight: .bold)).foregroundStyle(it.status == "failed" ? Nyx.ember : Nyx.mist).frame(width: 92, alignment: .leading)
                        VStack(alignment: .leading, spacing: 2) {
                            if let m = it.mediaId {
                                NavigationLink(it.title) { MediaDetailView(mediaId: Int(m)) }.font(.footnote)
                            } else {
                                Text(it.title).font(.footnote).foregroundStyle(Nyx.ink)
                            }
                            if let e = it.error, it.status != "done" {
                                Text(e).font(.caption2).foregroundStyle(Nyx.mist).lineLimit(2)
                            }
                            HStack(spacing: 12) {
                                if it.status == "pending" { itemButton(p, it, "front", "Next") }
                                if it.status == "pending" || it.status == "failed" { itemButton(p, it, "skip", "Skip") }
                                if it.status == "failed" || it.status == "skipped" { itemButton(p, it, "retry", it.status == "skipped" ? "Import" : "Retry") }
                            }
                        }
                    }
                }
            }
        }
        .padding(.vertical, 4)
    }

    private func itemButton(_ p: PlaylistImport, _ it: PlaylistImportItem, _ action: String, _ title: String) -> some View {
        Button(title) {
            Task {
                do {
                    try await NyxCoreBridge.shared.playlistImportItemAction(playlistId: p.id, videoId: it.videoId, action: action)
                    items[p.id] = (try? await NyxCoreBridge.shared.playlistImportItems(playlistId: p.id)) ?? items[p.id]
                    await load()
                } catch {
                    errorMessage = error.coreMessage
                }
            }
        }
        .font(.caption.weight(.semibold))
        .buttonStyle(.plain)
        .foregroundStyle(Color.accentColor)
    }

    private func label(_ status: String) -> String {
        switch status {
        case "done": return "POSTED"
        case "pending": return "WAITING"
        case "downloading": return "DOWNLOADING"
        case "failed": return "FAILED"
        default: return "SKIPPED"
        }
    }

    private func rowButton(_ title: String, action: @escaping () async throws -> Void) -> some View {
        Button(title) {
            Task {
                do {
                    try await action()
                    await load()
                } catch {
                    errorMessage = error.coreMessage
                }
            }
        }
        .buttonStyle(CinemaPillStyle())
    }

    private func toggleItems(_ p: PlaylistImport) async {
        if expanded.contains(p.id) {
            expanded.remove(p.id)
            return
        }
        expanded.insert(p.id)
        items[p.id] = (try? await NyxCoreBridge.shared.playlistImportItems(playlistId: p.id)) ?? []
    }

    private func load() async {
        isLoading = true
        defer { isLoading = false }
        do {
            playlists = try await NyxCoreBridge.shared.playlistImports()
            for id in expanded {
                items[id] = (try? await NyxCoreBridge.shared.playlistImportItems(playlistId: id)) ?? items[id]
            }
            errorMessage = nil
        } catch {
            errorMessage = error.coreMessage
        }
    }
}
