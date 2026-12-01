import SwiftUI
import UniformTypeIdentifiers

// Site-owner admin (the website's /admin). Every call is in the Rust core
// (rust/core/src/admin.rs); these views only show and collect.

extension AdminReport: Identifiable {}
extension FlaggedMedia: Identifiable {}
extension AuditEntry: Identifiable {}
extension Incident: Identifiable {}
extension MusicTrack: Identifiable {}
extension StorageUser: Identifiable {
    public var id: Int64 { userId }
}

/// The admin table of contents.
struct AdminHomeView: View {
    var body: some View {
        List {
            Section("People") {
                link("Users", "person.3") { AdminUsersView() }
            }
            Section("Moderation") {
                link("Reports", "flag") { AdminReportsView() }
                link("Flagged media", "eye.trianglebadge.exclamationmark") { AdminFlaggedView() }
                link("Audit log", "list.bullet.rectangle") { AdminAuditLogView() }
            }
            Section("Site") {
                link("Announcement & maintenance", "megaphone") { AdminSiteSettingsView() }
                link("Incidents", "waveform.path.ecg") { AdminIncidentsView() }
                link("Storage", "internaldrive") { AdminStorageView() }
                link("Background music", "music.note.list") { AdminMusicView() }
            }
            .nyxRow()
        }
        .navigationTitle("Admin")
        .navigationBarTitleDisplayMode(.inline)
        .nyxScreen()
    }

    private func link<D: View>(_ title: String, _ icon: String, @ViewBuilder _ destination: @escaping () -> D) -> some View {
        NavigationLink {
            destination()
        } label: {
            Label(title, systemImage: icon)
        }
        .nyxRow()
    }
}

// MARK: - shared bits

private struct AdminBadge: View {
    var text: String
    var color: Color
    var body: some View {
        Text(text)
            .font(.caption2.weight(.bold))
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(color.opacity(0.18), in: Capsule())
            .foregroundStyle(color)
    }
}

private struct AdminThumb: View {
    var url: String?
    var body: some View {
        AsyncImage(url: url.flatMap(URL.init(string:))) { image in
            image.resizable().scaledToFill()
        } placeholder: {
            Rectangle().fill(Nyx.dim.opacity(0.3))
        }
        .frame(width: 64, height: 64)
        .clipShape(RoundedRectangle(cornerRadius: 8))
    }
}

private struct ErrorLine: View {
    var message: String?
    var body: some View {
        if let message {
            Text(message).foregroundStyle(Nyx.ember).font(.footnote)
        }
    }
}

/// "2026-11-08T01:02:03" -> "8 Nov 2026, 01:02".
private func shortDate(_ raw: String) -> String {
    let s = raw.replacingOccurrences(of: " ", with: "T")
    let formats = ["yyyy-MM-dd'T'HH:mm:ss.SSSSSS", "yyyy-MM-dd'T'HH:mm:ss.SSS", "yyyy-MM-dd'T'HH:mm:ss", "yyyy-MM-dd"]
    let parser = DateFormatter()
    parser.locale = Locale(identifier: "en_US_POSIX")
    parser.timeZone = TimeZone(identifier: "UTC")
    let trimmed = String(s.prefix(26)).replacingOccurrences(of: "Z", with: "")
    for f in formats {
        parser.dateFormat = f
        if let d = parser.date(from: trimmed) {
            return d.formatted(date: .abbreviated, time: .shortened)
        }
    }
    return raw
}

// MARK: - reports

struct AdminReportsView: View {
    @State private var status = "open"
    @State private var reports: [AdminReport] = []
    @State private var isLoading = false
    @State private var hasMore = false
    @State private var errorMessage: String?
    @State private var working: Int64?

    private let pageSize: UInt32 = 50

    var body: some View {
        List {
            Group {
                Picker("Show", selection: $status) {
                    Text("Open").tag("open")
                    Text("Reviewed").tag("reviewed")
                    Text("Dismissed").tag("dismissed")
                    Text("All").tag("")
                }
                .pickerStyle(.segmented)
                .listRowBackground(Color.clear)

                ErrorLine(message: errorMessage)

                ForEach(reports) { report in
                    row(report)
                        .onAppear {
                            if report.id == reports.last?.id, hasMore, !isLoading { Task { await load(reset: false) } }
                        }
                }
                if isLoading {
                    ProgressView().frame(maxWidth: .infinity)
                } else if reports.isEmpty {
                    Text("No reports here.").foregroundStyle(Nyx.mist)
                }
            }
            .nyxRow()
        }
        .navigationTitle("Reports")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load(reset: true) }
        .task(id: status) { await load(reset: true) }
        .nyxScreen()
    }

    private func row(_ r: AdminReport) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 12) {
                AdminThumb(url: r.mediaThumbUrl)
                VStack(alignment: .leading, spacing: 3) {
                    HStack(spacing: 6) {
                        Text(r.mediaTitle).font(.subheadline.weight(.semibold)).lineLimit(2)
                        if r.mediaDeleted { AdminBadge(text: "Removed", color: .red) }
                    }
                    Text("by \(r.mediaOwner) · reported by \(r.reporter)").font(.caption).foregroundStyle(Nyx.mist)
                    Text(r.reason.capitalized).font(.caption.weight(.semibold))
                    if !r.details.isEmpty {
                        Text(r.details).font(.caption).foregroundStyle(Nyx.mist).lineLimit(4)
                    }
                    Text(shortDate(r.createdAt)).font(.caption2).foregroundStyle(Nyx.dim)
                }
            }
            if r.status == "open" {
                HStack {
                    Button("Dismiss") { Task { await resolve(r, "dismissed", delete: false) } }
                        .buttonStyle(.bordered)
                    Button("Reviewed") { Task { await resolve(r, "reviewed", delete: false) } }
                        .buttonStyle(.bordered)
                    if !r.mediaDeleted {
                        Button("Remove post", role: .destructive) { Task { await resolve(r, "reviewed", delete: true) } }
                            .buttonStyle(.bordered)
                    }
                }
                .font(.caption.weight(.semibold))
                .disabled(working == r.id)
            } else {
                AdminBadge(text: r.status.capitalized, color: Nyx.violet)
            }
        }
        .padding(.vertical, 4)
    }

    private func resolve(_ r: AdminReport, _ newStatus: String, delete: Bool) async {
        working = r.id
        defer { working = nil }
        do {
            try await NyxCoreBridge.shared.adminResolveReport(reportId: r.id, status: newStatus, deleteMedia: delete)
            Haptics.light()
            await load(reset: true)
        } catch {
            errorMessage = error.coreMessage
        }
    }

    private func load(reset: Bool) async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            let page = try await NyxCoreBridge.shared.adminReports(status: status, offset: reset ? 0 : UInt32(reports.count), limit: pageSize)
            reports = reset ? page : reports + page
            hasMore = page.count == Int(pageSize)
        } catch {
            errorMessage = error.coreMessage
        }
    }
}

// MARK: - flagged media

struct AdminFlaggedView: View {
    @State private var items: [FlaggedMedia] = []
    @State private var isLoading = false
    @State private var errorMessage: String?
    @State private var working: Int64?

    var body: some View {
        List {
            Group {
                Section {
                    ErrorLine(message: errorMessage)
                    ForEach(items) { m in
                        VStack(alignment: .leading, spacing: 8) {
                            HStack(spacing: 12) {
                                AdminThumb(url: m.thumbUrl)
                                VStack(alignment: .leading, spacing: 3) {
                                    Text(m.title).font(.subheadline.weight(.semibold)).lineLimit(2)
                                    Text("\(m.owner) · \(m.mediaKind)").font(.caption).foregroundStyle(Nyx.mist)
                                    Text(shortDate(m.createdAt)).font(.caption2).foregroundStyle(Nyx.dim)
                                }
                            }
                            HStack {
                                Button("Publish") { Task { await decide(m, "clear") } }.buttonStyle(.bordered)
                                Button("Publish as 18+") { Task { await decide(m, "adult") } }.buttonStyle(.bordered).tint(Nyx.ember)
                            }
                            .font(.caption.weight(.semibold))
                            .disabled(working == m.id)
                        }
                        .padding(.vertical, 4)
                    }
                    if isLoading {
                        ProgressView().frame(maxWidth: .infinity)
                    } else if items.isEmpty {
                        Text("Nothing is waiting for review.").foregroundStyle(Nyx.mist)
                    }
                } footer: {
                    Text("Posts the automatic content check held back. Publishing as 18+ hides them from viewers who haven't opted in.")
                }
            }
            .nyxRow()
        }
        .navigationTitle("Flagged media")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task { await load() }
        .nyxScreen()
    }

    private func decide(_ m: FlaggedMedia, _ decision: String) async {
        working = m.id
        defer { working = nil }
        do {
            try await NyxCoreBridge.shared.adminResolveFlagged(mediaId: m.id, decision: decision)
            items.removeAll { $0.id == m.id }
            Haptics.light()
        } catch {
            errorMessage = error.coreMessage
        }
    }

    private func load() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            items = try await NyxCoreBridge.shared.adminFlaggedMedia(offset: 0, limit: 200)
        } catch {
            errorMessage = error.coreMessage
        }
    }
}

// MARK: - audit log

struct AdminAuditLogView: View {
    @State private var entries: [AuditEntry] = []
    @State private var isLoading = false
    @State private var hasMore = false
    @State private var errorMessage: String?

    private let pageSize: UInt32 = 50

    var body: some View {
        List {
            Group {
                ErrorLine(message: errorMessage)
                ForEach(entries) { e in
                    VStack(alignment: .leading, spacing: 3) {
                        HStack {
                            Text(e.action.replacingOccurrences(of: "_", with: " ").capitalized).font(.subheadline.weight(.semibold))
                            Spacer()
                            Text(shortDate(e.createdAt)).font(.caption2).foregroundStyle(Nyx.dim)
                        }
                        Text(target(e)).font(.caption).foregroundStyle(Nyx.mist)
                        if !e.detail.isEmpty {
                            Text(e.detail).font(.caption).foregroundStyle(Nyx.mist).lineLimit(3)
                        }
                    }
                    .padding(.vertical, 2)
                    .onAppear {
                        if e.id == entries.last?.id, hasMore, !isLoading { Task { await load(reset: false) } }
                    }
                }
                if isLoading {
                    ProgressView().frame(maxWidth: .infinity)
                } else if entries.isEmpty {
                    Text("No admin actions yet.").foregroundStyle(Nyx.mist)
                }
            }
            .nyxRow()
        }
        .navigationTitle("Audit log")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load(reset: true) }
        .task { await load(reset: true) }
        .nyxScreen()
    }

    private func target(_ e: AuditEntry) -> String {
        var t = e.actor
        if !e.targetType.isEmpty {
            t += " → \(e.targetType.replacingOccurrences(of: "_", with: " "))"
            if let id = e.targetId { t += " #\(id)" }
        }
        return t
    }

    private func load(reset: Bool) async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            let page = try await NyxCoreBridge.shared.adminAuditLog(offset: reset ? 0 : UInt32(entries.count), limit: pageSize)
            entries = reset ? page : entries + page
            hasMore = page.count == Int(pageSize)
        } catch {
            errorMessage = error.coreMessage
        }
    }
}

// MARK: - site settings

struct AdminSiteSettingsView: View {
    @State private var settings = SiteSettings(announcementMessage: "", announcementLevel: "info", announcementActive: false, maintenanceMode: false, maintenanceMessage: "")
    @State private var loaded = false
    @State private var isSaving = false
    @State private var errorMessage: String?
    @State private var saved = false

    var body: some View {
        Form {
            Group {
                Section {
                    Toggle("Show the banner", isOn: $settings.announcementActive)
                    Picker("Level", selection: $settings.announcementLevel) {
                        Text("Info").tag("info")
                        Text("Warning").tag("warning")
                        Text("Critical").tag("critical")
                    }
                    TextField("Message", text: $settings.announcementMessage, axis: .vertical)
                        .lineLimit(2...6)
                } header: {
                    Text("Announcement")
                } footer: {
                    Text("Shown at the top of the website and on the apps' Home.")
                }
                Section {
                    Toggle("Maintenance mode", isOn: $settings.maintenanceMode)
                    TextField("Maintenance message", text: $settings.maintenanceMessage, axis: .vertical)
                        .lineLimit(2...6)
                } header: {
                    Text("Maintenance")
                }
                ErrorLine(message: errorMessage)
            }
            .nyxRow()
        }
        .disabled(!loaded || isSaving)
        .navigationTitle("Announcement")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .navigationBarTrailing) {
                Button(saved ? "Saved" : "Save") { Task { await save() } }
                    .disabled(!loaded || isSaving)
            }
        }
        .task {
            guard !loaded else { return }
            do {
                settings = try await NyxCoreBridge.shared.siteSettings()
                loaded = true
            } catch {
                errorMessage = error.coreMessage
            }
        }
        .onChange(of: settings) { _ in saved = false }
        .nyxScreen()
    }

    private func save() async {
        isSaving = true
        errorMessage = nil
        defer { isSaving = false }
        do {
            settings = try await NyxCoreBridge.shared.adminUpdateSiteSettings(settings: settings)
            saved = true
            Haptics.light()
        } catch {
            errorMessage = error.coreMessage
        }
    }
}

// MARK: - incidents

struct AdminIncidentsView: View {
    @State private var incidents: [Incident] = []
    @State private var isLoading = false
    @State private var errorMessage: String?
    @State private var newTitle = ""
    @State private var newDescription = ""
    @State private var newSeverity = "minor"
    @State private var isCreating = false

    var body: some View {
        List {
            Group {
                Section("Open an incident") {
                    TextField("Title", text: $newTitle)
                    TextField("What's happening (optional)", text: $newDescription, axis: .vertical).lineLimit(2...5)
                    Picker("Severity", selection: $newSeverity) {
                        Text("Minor").tag("minor")
                        Text("Major").tag("major")
                        Text("Critical").tag("critical")
                    }
                    Button(isCreating ? "Opening…" : "Open incident") { Task { await create() } }
                        .disabled(newTitle.trimmingCharacters(in: .whitespaces).isEmpty || isCreating)
                }
                ErrorLine(message: errorMessage)
                Section("Status page") {
                    ForEach(incidents) { inc in
                        HStack(alignment: .top) {
                            VStack(alignment: .leading, spacing: 3) {
                                HStack(spacing: 6) {
                                    Text(inc.title).font(.subheadline.weight(.semibold))
                                    AdminBadge(text: inc.severity.capitalized, color: inc.severity == "critical" ? .red : inc.severity == "major" ? .orange : Nyx.violet)
                                }
                                if !inc.description.isEmpty {
                                    Text(inc.description).font(.caption).foregroundStyle(Nyx.mist).lineLimit(3)
                                }
                                Text(shortDate(inc.startedAt)).font(.caption2).foregroundStyle(Nyx.dim)
                            }
                            Spacer()
                            if inc.resolved {
                                AdminBadge(text: "Resolved", color: .green)
                            } else {
                                Button("Resolve") { Task { await resolve(inc) } }
                                    .buttonStyle(.bordered)
                                    .font(.caption.weight(.semibold))
                            }
                        }
                        .padding(.vertical, 2)
                    }
                    if isLoading {
                        ProgressView().frame(maxWidth: .infinity)
                    } else if incidents.isEmpty {
                        Text("No incidents.").foregroundStyle(Nyx.mist)
                    }
                }
            }
            .nyxRow()
        }
        .navigationTitle("Incidents")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task { await load() }
        .nyxScreen()
    }

    private func create() async {
        isCreating = true
        errorMessage = nil
        defer { isCreating = false }
        do {
            _ = try await NyxCoreBridge.shared.adminCreateIncident(title: newTitle.trimmingCharacters(in: .whitespaces), description: newDescription, severity: newSeverity)
            newTitle = ""
            newDescription = ""
            Haptics.light()
            await load()
        } catch {
            errorMessage = error.coreMessage
        }
    }

    private func resolve(_ inc: Incident) async {
        do {
            try await NyxCoreBridge.shared.adminResolveIncident(incidentId: inc.id)
            await load()
        } catch {
            errorMessage = error.coreMessage
        }
    }

    private func load() async {
        isLoading = true
        defer { isLoading = false }
        do {
            incidents = try await NyxCoreBridge.shared.incidents()
        } catch {
            errorMessage = error.coreMessage
        }
    }
}

// MARK: - storage

struct AdminStorageView: View {
    @State private var report: StorageReport?
    @State private var isLoading = false
    @State private var errorMessage: String?
    @State private var confirmPurge = false
    @State private var purgeResult: String?

    var body: some View {
        List {
            Group {
                ErrorLine(message: errorMessage)
                if let r = report {
                    Section("Media") {
                        stat("Posts", "\(r.totalItems)")
                        stat("Originals", formatBytes(bytes: r.totalBytes))
                    }
                    Section {
                        stat("Cache files", "\(r.cacheTotalFiles)")
                        stat("Cache size", formatBytes(bytes: r.cacheTotalBytes))
                        stat("Left over from deleted posts", "\(r.orphanCount) · \(formatBytes(bytes: r.orphanBytes))")
                        Button("Delete left-over cache files", role: .destructive) { confirmPurge = true }
                            .disabled(r.orphanCount == 0)
                        if let purgeResult { Text(purgeResult).font(.footnote).foregroundStyle(Nyx.mist) }
                    } header: {
                        Text("Caches")
                    } footer: {
                        Text("Thumbnails, previews and video renditions. Left-over files belong to posts that no longer exist and are older than a day.")
                    }
                    Section("Biggest uploaders") {
                        ForEach(r.byUser) { u in
                            HStack {
                                VStack(alignment: .leading) {
                                    Text(u.displayName).font(.subheadline.weight(.semibold))
                                    Text("@\(u.username) · \(u.itemCount) posts").font(.caption).foregroundStyle(Nyx.mist)
                                }
                                Spacer()
                                Text(formatBytes(bytes: u.totalBytes)).font(.subheadline.monospacedDigit())
                            }
                        }
                    }
                } else if isLoading {
                    HStack {
                        ProgressView()
                        Text("Scanning the caches…").foregroundStyle(Nyx.mist)
                    }
                }
            }
            .nyxRow()
        }
        .navigationTitle("Storage")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task { if report == nil { await load() } }
        .confirmationDialog("Delete left-over cache files?", isPresented: $confirmPurge, titleVisibility: .visible) {
            Button("Delete", role: .destructive) { Task { await purge() } }
        } message: {
            Text("Only cache files of deleted posts are removed. Originals are never touched.")
        }
        .nyxScreen()
    }

    private func stat(_ label: String, _ value: String) -> some View {
        HStack {
            Text(label)
            Spacer()
            Text(value).foregroundStyle(Nyx.mist).monospacedDigit()
        }
    }

    private func purge() async {
        do {
            let r = try await NyxCoreBridge.shared.adminPurgeOrphans()
            purgeResult = "Removed \(r.removed) files, freed \(formatBytes(bytes: r.freedBytes))."
            await load()
        } catch {
            errorMessage = error.coreMessage
        }
    }

    private func load() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            report = try await NyxCoreBridge.shared.adminStorage()
        } catch {
            errorMessage = error.coreMessage
        }
    }
}

// MARK: - background music

struct AdminMusicView: View {
    @State private var library: MusicLibrary?
    @State private var isLoading = false
    @State private var errorMessage: String?
    @State private var linkURL = ""
    @State private var importCount = 3
    @State private var importNote: String?
    @State private var picking = false
    @State private var uploading = false

    var body: some View {
        List {
            Group {
                ErrorLine(message: errorMessage)
                if let lib = library {
                    Section {
                        TextField("YouTube / SoundCloud link or playlist", text: $linkURL)
                            .keyboardType(.URL)
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                        if linkURL.contains("list=") || linkURL.contains("/playlist") || linkURL.contains("/sets/") {
                            Stepper("Tracks from the playlist: \(importCount)", value: $importCount, in: 1...max(1, min(25, Int(lib.maxTracks) - lib.tracks.count)))
                        }
                        Button("Import link") { Task { await importLink() } }
                            .disabled(!linkURL.hasPrefix("http") || lib.tracks.count >= Int(lib.maxTracks))
                        Button {
                            picking = true
                        } label: {
                            Label(uploading ? "Uploading…" : "Upload an audio file", systemImage: "square.and.arrow.up")
                        }
                        .disabled(uploading || lib.tracks.count >= Int(lib.maxTracks))
                        if let importNote { Text(importNote).font(.footnote).foregroundStyle(Nyx.mist) }
                    } header: {
                        Text("Add music")
                    } footer: {
                        Text("Links up to 4 hours long (mixes welcome). Files up to 95 MB: MP3, M4A, WAV, OGG, FLAC. Every track is levelled so none is louder than the next.")
                    }
                    if !lib.imports.isEmpty {
                        Section("Imports") {
                            ForEach(Array(lib.imports.enumerated()), id: \.offset) { _, job in
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(job.title.isEmpty ? job.url : job.title).font(.subheadline).lineLimit(1)
                                    Text(job.state == "failed" ? "Failed — \(job.error)" : Self.stateLabel(job.state))
                                        .font(.caption)
                                        .foregroundStyle(job.state == "failed" ? Color.red : Nyx.mist)
                                }
                            }
                        }
                    }
                    Section {
                        ForEach(lib.tracks) { t in
                            VStack(alignment: .leading, spacing: 2) {
                                Text(t.title).font(.subheadline.weight(.semibold))
                                Text([t.artist.isEmpty ? nil : t.artist, t.processing ? "converting…" : Self.length(t.durationSeconds), formatBytes(bytes: t.fileSize), t.uploadedBy.isEmpty ? nil : "by \(t.uploadedBy)"].compactMap { $0 }.joined(separator: " · "))
                                    .font(.caption)
                                    .foregroundStyle(Nyx.mist)
                            }
                            .swipeActions {
                                Button("Delete", role: .destructive) { Task { await delete(t) } }
                            }
                        }
                        if lib.tracks.isEmpty {
                            Text("No background music yet.").foregroundStyle(Nyx.mist)
                        }
                    } header: {
                        Text("Tracks (\(lib.tracks.count) of \(lib.maxTracks))")
                    } footer: {
                        Text("Swipe a track to delete it.")
                    }
                } else if isLoading {
                    ProgressView().frame(maxWidth: .infinity)
                }
            }
            .nyxRow()
        }
        .navigationTitle("Background music")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task { await load() }
        // While something imports or converts, refresh every 4 s.
        .task(id: library?.busy == true) {
            while library?.busy == true, !Task.isCancelled {
                try? await Task.sleep(for: .seconds(4))
                await load(quiet: true)
            }
        }
        .fileImporter(isPresented: $picking, allowedContentTypes: [.audio]) { result in
            if case .success(let url) = result { Task { await upload(url) } }
        }
        .nyxScreen()
    }

    private static func stateLabel(_ s: String) -> String {
        switch s {
        case "queued": return "Waiting"
        case "listing": return "Reading the playlist"
        case "downloading": return "Downloading"
        case "converting": return "Converting"
        default: return "Added"
        }
    }

    private static func length(_ secs: Double) -> String? {
        guard secs > 0 else { return nil }
        let s = Int(secs)
        return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s % 3600 / 60, s % 60) : String(format: "%d:%02d", s / 60, s % 60)
    }

    private func delete(_ t: MusicTrack) async {
        do {
            try await NyxCoreBridge.shared.adminDeleteMusic(trackId: t.id)
            await load()
        } catch {
            errorMessage = error.coreMessage
        }
    }

    private func importLink() async {
        do {
            try await NyxCoreBridge.shared.adminImportMusic(url: linkURL.trimmingCharacters(in: .whitespaces), count: UInt32(importCount))
            importNote = "Importing… progress shows below."
            linkURL = ""
            await load(quiet: true)
        } catch {
            errorMessage = error.coreMessage
        }
    }

    private func upload(_ url: URL) async {
        uploading = true
        defer { uploading = false }
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        // Copy out of the picker's sandbox so the core can stream it.
        let tmp = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString + "-" + url.lastPathComponent)
        do {
            try FileManager.default.copyItem(at: url, to: tmp)
            defer { try? FileManager.default.removeItem(at: tmp) }
            try await NyxCoreBridge.shared.adminUploadMusic(filePath: tmp.path, fileName: url.lastPathComponent, title: "")
            importNote = "Uploaded \(url.lastPathComponent); converting now."
            await load(quiet: true)
        } catch {
            errorMessage = error.coreMessage
        }
    }

    private func load(quiet: Bool = false) async {
        if !quiet { isLoading = true; errorMessage = nil }
        defer { isLoading = false }
        do {
            library = try await NyxCoreBridge.shared.adminMusic()
        } catch {
            if !quiet { errorMessage = error.coreMessage }
        }
    }
}
