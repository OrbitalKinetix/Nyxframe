import Combine
import CoreTransferable
import Foundation
import PhotosUI
import SwiftUI
import UIKit
import UniformTypeIdentifiers

/// Lets a picked video be received as a file on disk instead of `Data` —
/// `FileRepresentation` copies straight from the Photos library to a temp
/// file without ever materializing the whole video in memory, which is what
/// makes multi-GB video uploads possible at all on a memory-constrained
/// device. Images stay on the simpler `Data`-based path since they're
/// realistically never anywhere near this size.
struct PickedVideoFile: Transferable {
    let url: URL

    static var transferRepresentation: some TransferRepresentation {
        FileRepresentation(contentType: .movie) { file in
            SentTransferredFile(file.url)
        } importing: { received in
            let copy = FileManager.default.temporaryDirectory.appendingPathComponent("picked-\(UUID().uuidString)-\(received.file.lastPathComponent)")
            if FileManager.default.fileExists(atPath: copy.path) {
                try FileManager.default.removeItem(at: copy)
            }
            try FileManager.default.copyItem(at: received.file, to: copy)
            return Self(url: copy)
        }
    }
}

/// One file waiting to be uploaded, kept on disk in the temp directory.
struct PickedUpload: Identifiable, Equatable {
    let id = UUID()
    let fileURL: URL
    let fileName: String
    let mimeType: String
    let isVideo: Bool
    let size: Int
    /// Small preview for the file strip (images only).
    var preview: UIImage?
    /// Custom thumbnail for a video, as JPEG (nil = automatic).
    var customThumbnail: Data?

    static func == (a: PickedUpload, b: PickedUpload) -> Bool { a.id == b.id && a.customThumbnail == b.customThumbnail }
}

/// What each file gets its own copy of. Stored (as JSON) in the Rust
/// bulk-upload queue, `UploadBatch`, which tracks which files are filled in.
struct UploadFileDetails: Codable, Equatable {
    var title = ""
    var description = ""
    var categoryName = ""
    /// Comma separated, up to three.
    var subcategories = ""
    /// Up to six more categories, by name.
    var extraCategories: [String] = []
    var tags = ""
    var isAdult = false
    var sourceURL = ""
    /// Videos: cut from / to, as typed ("1:15"); checked by the core's `uploadEdits`.
    var trimStart: String?
    var trimEnd: String?
    /// Turn clockwise: 0, 90, 180, 270.
    var rotate: Int?

    var subcategoryList: [String] {
        subcategories.split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    var json: String {
        (try? JSONEncoder().encode(self)).flatMap { String(data: $0, encoding: .utf8) } ?? "{}"
    }

    static func from(json: String?) -> UploadFileDetails? {
        guard let data = json?.data(using: .utf8) else { return nil }
        return try? JSONDecoder().decode(UploadFileDetails.self, from: data)
    }
}

/// The shared choices of the last upload (visibility, comments,
/// downloads, AI fill-in, category), used as the next upload's starting
/// point.
struct LastUploadSettings: Codable {
    var visibility = "public"
    var commentsEnabled = true
    var downloadsEnabled = true
    var autoAI = true
    var categoryName = ""

    private static let key = "lastUploadSettings"

    static func load() -> LastUploadSettings {
        guard let data = UserDefaults.standard.data(forKey: key),
              let saved = try? JSONDecoder().decode(LastUploadSettings.self, from: data)
        else { return LastUploadSettings() }
        return saved
    }

    func save() {
        if let data = try? JSONEncoder().encode(self) { UserDefaults.standard.set(data, forKey: Self.key) }
    }
}

@MainActor
final class UploadViewModel: ObservableObject {
    /// The Photos picker's selection (several at once for a bulk upload).
    @Published var pickerItems: [PhotosPickerItem] = []
    @Published private(set) var files: [PickedUpload] = []
    /// The file whose details are on screen.
    @Published private(set) var current = 0
    /// Bumped whenever the queue's filled-in state changes, so views re-read it.
    @Published private(set) var batchVersion = 0
    @Published var isLoadingFiles = false

    /// The on-screen file's details.
    @Published var details = UploadFileDetails()

    // Shared by every file in the upload. Start from the last upload's
    // choices (saved on submit), like the website's upload form.
    @Published var visibility = LastUploadSettings.load().visibility
    @Published var commentsEnabled = LastUploadSettings.load().commentsEnabled
    @Published var downloadsEnabled = LastUploadSettings.load().downloadsEnabled
    @Published var autoAI = LastUploadSettings.load().autoAI
    @Published var scheduleEnabled = false
    @Published var publishAt = Date().addingTimeInterval(3600)

    @Published var categories: [CategorySummary] = []
    /// True while files are being handed to `BackgroundUploadManager`; the
    /// transfers themselves run on independent of this screen.
    @Published var isUploading = false
    /// Progress of the uploads this screen most recently queued (0...1).
    @Published var uploadProgress: Double = 0
    @Published var errorMessage: String?
    @Published var possibleDuplicates: [DuplicateMatch] = []
    @Published var isAnalyzing = false
    /// Keep pictures' camera info and location (removed by default).
    @Published var keepMetadata = false
    /// "This upload uses 1.4 GB (8.6 GB left after)" (empty = no limit).
    @Published private(set) var quotaLine = ""
    /// Posts that are an exact copy of a picked file (asked before sending).
    @Published var exactCopies: [UploadDuplicate] = []
    /// Your uploads of the last day (the Recent uploads sheet).
    @Published private(set) var recentJobs: [UploadJob] = []
    private var quota: UploadQuota?
    /// Set once the person chose "Upload anyway".
    private var copiesConfirmed = false

    /// Most files one bulk upload takes.
    static let maxFiles = 20

    private let api = GalleryAPIClient.shared
    private var batch: UploadBatch?
    /// Details typed for a file but not yet marked done (switching files
    /// keeps them).
    private var drafts: [UUID: UploadFileDetails] = [:]
    private var progressCancellable: AnyCancellable?
    private var queuedIDs: [String] = []

    private var maxClientUploadBytes: Int { ServerConfig.shared.maxUploadBytes }

    /// The analyze preview is one plain request (no chunked variant), and
    /// the tunnel refuses single bodies over ~100MB.
    private static let analyzeLimitBytes = 60 * 1024 * 1024

    var hasFiles: Bool { !files.isEmpty }
    var isBulk: Bool { files.count > 1 }
    var currentFile: PickedUpload? { files.indices.contains(current) ? files[current] : nil }

    func isFilled(_ index: Int) -> Bool {
        _ = batchVersion
        return batch?.isFilled(index: UInt32(index)) ?? false
    }

    var filledCount: Int {
        _ = batchVersion
        return Int(batch?.filledCount() ?? 0)
    }

    /// The first problem with the on-screen file's placement (the shared
    /// Rust rules: at most three categories, none named twice).
    var placementError: String? {
        let extras = details.extraCategories.filter { !$0.trimmingCharacters(in: .whitespaces).isEmpty }
        return formPlacementError(categories: [details.categoryName] + extras, subcategories: details.subcategoryList)
    }

    var currentIsComplete: Bool {
        !details.title.trimmingCharacters(in: .whitespaces).isEmpty && placementError == nil
    }

    func loadCategories() async {
        categories = (try? await api.categories()) ?? []
    }

    // MARK: Picking

    func handlePickerSelection() async {
        let items = pickerItems
        guard !items.isEmpty else { return }
        pickerItems = []
        errorMessage = nil
        isLoadingFiles = true
        defer { isLoadingFiles = false }
        var added: [PickedUpload] = []
        for item in items {
            guard files.count + added.count < Self.maxFiles else {
                errorMessage = "Up to \(Self.maxFiles) files at a time."
                break
            }
            do {
                if let file = try await load(item) { added.append(file) }
            } catch {
                errorMessage = "Could not read a file: \(error.localizedDescription)"
            }
        }
        append(added)
    }

    /// Files picked in the Files app: their names become title prefills.
    func importFiles(_ urls: [URL]) {
        errorMessage = nil
        var added: [PickedUpload] = []
        for url in urls {
            guard files.count + added.count < Self.maxFiles else {
                errorMessage = "Up to \(Self.maxFiles) files at a time."
                break
            }
            let scoped = url.startAccessingSecurityScopedResource()
            defer { if scoped { url.stopAccessingSecurityScopedResource() } }
            let copy = FileManager.default.temporaryDirectory.appendingPathComponent("picked-\(UUID().uuidString)-\(url.lastPathComponent)")
            do {
                try FileManager.default.copyItem(at: url, to: copy)
            } catch {
                errorMessage = "Could not read \(url.lastPathComponent): \(error.localizedDescription)"
                continue
            }
            let type = UTType(filenameExtension: url.pathExtension)
            let isVideo = type?.conforms(to: .movie) ?? false
            guard isVideo || (type?.conforms(to: .image) ?? false) else {
                try? FileManager.default.removeItem(at: copy)
                errorMessage = "\(url.lastPathComponent) isn't a photo or video."
                continue
            }
            guard let file = makeUpload(at: copy, name: url.lastPathComponent, isVideo: isVideo, mime: type?.preferredMIMEType) else { continue }
            drafts[file.id] = UploadFileDetails(title: formTitleFromFilename(name: url.lastPathComponent))
            added.append(file)
        }
        append(added)
    }

    private func load(_ item: PhotosPickerItem) async throws -> PickedUpload? {
        let isVideo = item.supportedContentTypes.contains { $0.conforms(to: .movie) }
        if isVideo {
            guard let picked = try await item.loadTransferable(type: PickedVideoFile.self) else {
                errorMessage = "Could not read a video. Try picking it again."
                return nil
            }
            return makeUpload(at: picked.url, name: picked.url.lastPathComponent, isVideo: true, mime: "video/mp4")
        }
        // The picker hands over JPEG for HEIC photos (`.compatible`); GIFs,
        // PNGs and WebPs stay as they are.
        guard let data = try await item.loadTransferable(type: Data.self) else {
            errorMessage = "Could not read a photo. Try picking it again."
            return nil
        }
        let (ext, mime) = Self.imageType(of: data)
        let url = FileManager.default.temporaryDirectory.appendingPathComponent("picked-\(UUID().uuidString).\(ext)")
        try data.write(to: url)
        return makeUpload(at: url, name: "upload.\(ext)", isVideo: false, mime: mime)
    }

    private func makeUpload(at url: URL, name: String, isVideo: Bool, mime: String?) -> PickedUpload? {
        let size = (try? FileManager.default.attributesOfItem(atPath: url.path)[.size] as? Int) ?? 0
        if size > maxClientUploadBytes {
            try? FileManager.default.removeItem(at: url)
            errorMessage = "\(name) is too large to upload (over \(maxClientUploadBytes / (1024 * 1024))MB)."
            return nil
        }
        var preview: UIImage?
        if !isVideo, let image = UIImage(contentsOfFile: url.path) {
            preview = image.preparingThumbnail(of: CGSize(width: 240, height: 240)) ?? image
        }
        return PickedUpload(fileURL: url, fileName: name, mimeType: mime ?? (isVideo ? "video/mp4" : "image/jpeg"), isVideo: isVideo, size: size, preview: preview)
    }

    /// Extension and MIME type from an image's first bytes.
    static func imageType(of data: Data) -> (String, String) {
        let b = [UInt8](data.prefix(12))
        if b.starts(with: [0x89, 0x50, 0x4E, 0x47]) { return ("png", "image/png") }
        if b.starts(with: [0x47, 0x49, 0x46]) { return ("gif", "image/gif") }
        if b.count >= 12, Array(b[0...3]) == [0x52, 0x49, 0x46, 0x46], Array(b[8...11]) == [0x57, 0x45, 0x42, 0x50] { return ("webp", "image/webp") }
        return ("jpg", "image/jpeg")
    }

    private func append(_ added: [PickedUpload]) {
        guard !added.isEmpty else { return }
        let wasEmpty = files.isEmpty
        if !wasEmpty { stashCurrent() }
        let old = batch
        files += added
        let fresh = UploadBatch(count: UInt32(files.count))
        if let old {
            for i in 0..<Int(old.len()) where old.isFilled(index: UInt32(i)) {
                fresh.save(index: UInt32(i), details: old.details(index: UInt32(i)) ?? "{}")
            }
        }
        batch = fresh
        batchVersion += 1
        show(wasEmpty ? 0 : files.count - added.count)
    }

    // MARK: Moving between files

    /// Keep what's typed for the on-screen file (without marking it done).
    private func stashCurrent() {
        guard let file = currentFile else { return }
        let index = UInt32(current)
        if let batch, batch.isFilled(index: index) {
            // Already done: keep it done with the edits, unless they made
            // it incomplete.
            if currentIsComplete {
                batch.save(index: index, details: details.json)
            } else {
                batch.clear(index: index)
                drafts[file.id] = details
            }
            batchVersion += 1
        } else {
            drafts[file.id] = details
        }
    }

    private func show(_ index: Int) {
        guard files.indices.contains(index) else { return }
        current = index
        _ = batch?.select(index: UInt32(index))
        let file = files[index]
        details = drafts[file.id] ?? UploadFileDetails.from(json: batch?.details(index: UInt32(index))) ?? Self.freshDetails()
        possibleDuplicates = []
    }

    func select(_ index: Int) {
        guard index != current else { return }
        stashCurrent()
        show(index)
    }

    /// Mark the on-screen file done and go to the next one still to fill
    /// in. Returns false when something is missing.
    @discardableResult
    func finishCurrent() -> Bool {
        guard let batch, let file = currentFile else { return false }
        guard currentIsComplete else {
            errorMessage = placementError ?? "Give this file a title."
            return false
        }
        errorMessage = nil
        drafts[file.id] = nil
        let next = batch.advance(details: details.json)
        batchVersion += 1
        if let next { show(Int(next)) }
        Haptics.light()
        return true
    }

    /// Copy the previous file's categories, subcategories and tags.
    func reusePlacement() {
        guard current > 0 else { return }
        let prevFile = files[current - 1]
        guard let prev = drafts[prevFile.id] ?? UploadFileDetails.from(json: batch?.details(index: UInt32(current - 1))) else { return }
        details.categoryName = prev.categoryName
        details.subcategories = prev.subcategories
        details.extraCategories = prev.extraCategories
        if details.tags.isEmpty { details.tags = prev.tags }
        details.isAdult = prev.isAdult
        Haptics.light()
    }

    func remove(_ index: Int) {
        guard files.indices.contains(index) else { return }
        stashCurrent()
        let file = files.remove(at: index)
        drafts[file.id] = nil
        try? FileManager.default.removeItem(at: file.fileURL)
        batch?.remove(index: UInt32(index))
        batchVersion += 1
        if files.isEmpty {
            reset()
        } else {
            let keep = index < current ? current - 1 : min(current, files.count - 1)
            current = -1
            show(keep)
        }
    }

    func setCustomThumbnail(_ jpeg: Data?) {
        guard files.indices.contains(current) else { return }
        files[current].customThumbnail = jpeg
    }

    // MARK: AI

    /// Pre-submit AI autofill for the on-screen file. Only fills fields
    /// that are still empty.
    func analyze() async {
        guard let file = currentFile else {
            errorMessage = "Choose a photo or video first."
            return
        }
        if file.size > Self.analyzeLimitBytes {
            errorMessage = "This file is too large to analyze here — go ahead and upload it; AI metadata still runs automatically."
            return
        }
        isAnalyzing = true
        errorMessage = nil
        defer { isAnalyzing = false }
        let index = current
        do {
            let response = try await api.analyzeMedia(fileURL: file.fileURL, fileName: file.fileName, mimeType: file.mimeType, titleHint: details.title, descriptionHint: details.description, tagsHint: details.tags)
            guard index == current else { return }
            possibleDuplicates = (response.possibleDuplicates ?? []) + (response.possibleSiteDuplicates ?? [])
            guard let analysis = response.analysis else { return }
            if details.title.isEmpty { details.title = analysis.title ?? "" }
            if details.description.isEmpty { details.description = analysis.description ?? "" }
            if details.categoryName.isEmpty { details.categoryName = analysis.categoryName ?? "" }
            if details.subcategories.isEmpty {
                let subs = analysis.subcategoryNames ?? analysis.subcategoryName.map { [$0] } ?? []
                details.subcategories = subs.prefix(3).joined(separator: ", ")
            }
            if details.tags.isEmpty, let suggested = analysis.tags, !suggested.isEmpty {
                details.tags = suggested.joined(separator: ", ")
            }
            if analysis.isAdult == true { details.isAdult = true }
        } catch {
            if !error.isCancellation { errorMessage = error.localizedDescription }
        }
    }

    // MARK: Upload

    /// Hands every file to `BackgroundUploadManager` in the order they
    /// were picked, once each one is filled in. Returns true when they're
    /// queued (the transfers carry on in the background).
    func submit() async -> Bool {
        guard let batch, !files.isEmpty else {
            errorMessage = "Choose a photo or video first."
            return false
        }
        // Trim points that don't make sense stop here (the server would drop them).
        let edits = uploadEdits(trimStart: details.trimStart ?? "", trimEnd: details.trimEnd ?? "", rotate: Int32(details.rotate ?? 0))
        if let problem = edits.error {
            errorMessage = problem
            return false
        }
        // Exact copies of something already posted: ask once before sending.
        if !copiesConfirmed {
            isUploading = true
            var found: [UploadDuplicate] = []
            for file in files {
                found += await NyxCoreBridge.shared.uploadPrecheck(path: file.fileURL.path)
            }
            isUploading = false
            if !found.isEmpty {
                exactCopies = found
                return false
            }
        }
        copiesConfirmed = false
        // The on-screen file counts as done when it's complete.
        guard currentIsComplete else {
            errorMessage = placementError ?? "Give this file a title."
            return false
        }
        batch.save(index: UInt32(current), details: details.json)
        drafts[files[current].id] = nil
        batchVersion += 1
        guard batch.allFilled() else {
            let missing = files.count - Int(batch.filledCount())
            errorMessage = "Fill in \(missing) more file\(missing == 1 ? "" : "s") first."
            if let next = (0..<files.count).first(where: { !batch.isFilled(index: UInt32($0)) }) { select(next) }
            return false
        }
        errorMessage = nil
        isUploading = true
        uploadProgress = 0
        LastUploadSettings(
            visibility: visibility, commentsEnabled: commentsEnabled, downloadsEnabled: downloadsEnabled, autoAI: autoAI,
            categoryName: details.categoryName
        ).save()
        let publishAtString = scheduleEnabled ? ISO8601DateFormatter().string(from: publishAt) : nil
        var ids: [String] = []
        for index in batch.order().map({ Int($0) }) {
            let file = files[index]
            let d = UploadFileDetails.from(json: batch.details(index: UInt32(index))) ?? UploadFileDetails()
            var fields = GalleryAPIClient.UploadFields(
                title: d.title,
                description: d.description,
                categoryId: nil,
                categoryName: d.categoryName,
                tags: d.tags,
                isAdult: d.isAdult,
                visibility: visibility,
                commentsEnabled: commentsEnabled,
                downloadsEnabled: downloadsEnabled,
                autoAI: autoAI,
                publishAt: publishAtString
            )
            fields.subcategoryNames = d.subcategoryList
            fields.extraCategoryNames = d.extraCategories
            fields.sourceURL = d.sourceURL
            let e = uploadEdits(trimStart: file.isVideo ? (d.trimStart ?? "") : "", trimEnd: file.isVideo ? (d.trimEnd ?? "") : "", rotate: Int32(d.rotate ?? 0))
            fields.trimStart = e.trimStart
            fields.trimEnd = e.trimEnd
            fields.rotate = Int(e.rotate)
            fields.keepMetadata = keepMetadata
            // A custom thumbnail goes up first (small, foreground); its
            // token rides along and the server attaches it to the post.
            if file.isVideo, let thumbnail = file.customThumbnail {
                do {
                    fields.thumbnailToken = try await api.stageUploadThumbnail(jpegData: thumbnail)
                } catch {
                    errorMessage = "Couldn't upload the thumbnail for “\(d.title)”: \(error.localizedDescription)"
                    isUploading = false
                    return false
                }
            }
            let id = await BackgroundUploadManager.shared.enqueue(sourceURL: file.fileURL, filename: file.fileName, mimeType: file.mimeType, fields: fields)
            ids.append(id)
        }
        observeProgress(ids: ids)
        Task { NyxCoreBridge.shared.clearCache(prefix: "/api/me/media") }
        Haptics.light()
        return true
    }

    /// "Upload anyway" after the exact-copy question.
    func confirmCopies() async -> Bool {
        exactCopies = []
        copiesConfirmed = true
        return await submit()
    }

    /// Storage line for the files picked now.
    func refreshQuota() async {
        if quota == nil { quota = try? await NyxCoreBridge.shared.uploadQuota() }
        guard let quota else { return }
        quotaLine = files.isEmpty ? "" : uploadQuotaLine(quota: quota, bytes: Int64(files.reduce(0) { $0 + $1.size }))
    }

    func loadRecentJobs() async {
        recentJobs = (try? await NyxCoreBridge.shared.uploadJobs()) ?? []
    }

    func retry(_ job: UploadJob) async {
        do {
            try await NyxCoreBridge.shared.retryUploadJob(jobId: job.id)
            Haptics.light()
        } catch {
            errorMessage = error.localizedDescription
        }
        await loadRecentJobs()
    }

    /// Average progress of the queued uploads while this screen is open.
    private func observeProgress(ids: [String]) {
        queuedIDs = ids
        progressCancellable = BackgroundUploadManager.shared.$progress
            .receive(on: DispatchQueue.main)
            .sink { [weak self] byId in
                guard let self else { return }
                let live = self.queuedIDs.compactMap { byId[$0] }
                if live.isEmpty {
                    self.isUploading = false
                    self.progressCancellable = nil
                } else {
                    let done = Double(self.queuedIDs.count - live.count)
                    self.uploadProgress = (done + live.reduce(0, +)) / Double(self.queuedIDs.count)
                    self.isUploading = true
                }
            }
    }

    /// Clears the form and removes the temp copies (BackgroundUploadManager
    /// keeps its own copy of anything queued).
    /// A new file's details: blank, in the last upload's category. With AI
    /// fill-in on the category stays empty so the AI can pick one.
    static func freshDetails() -> UploadFileDetails {
        var d = UploadFileDetails()
        let last = LastUploadSettings.load()
        if !last.autoAI { d.categoryName = last.categoryName }
        return d
    }

    func reset() {
        for file in files { try? FileManager.default.removeItem(at: file.fileURL) }
        files = []
        drafts = [:]
        batch = nil
        batchVersion += 1
        current = 0
        details = Self.freshDetails()
        pickerItems = []
        scheduleEnabled = false
        possibleDuplicates = []
        exactCopies = []
        copiesConfirmed = false
        quotaLine = ""
    }
}
