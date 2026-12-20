import Foundation
import Network

/// Offline videos for SwiftUI. All the work (queue, resumable downloads,
/// storage limit, revalidation) is the Rust core's `OfflineLibrary`; this
/// only mirrors its items into `@Published` state on the main thread.
@MainActor
final class OfflineStore: ObservableObject {
    static let shared = OfflineStore()

    @Published private(set) var items: [OfflineItem] = []
    @Published private(set) var usageBytes: UInt64 = 0

    let library: OfflineLibrary
    private let relay = Relay()
    private let path = NWPathMonitor()

    private init() {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0]
            .appendingPathComponent("Offline", isDirectory: true)
        library = OfflineLibrary(core: NyxCoreBridge.shared, directory: dir.path)
        relay.store = self
        library.setListener(listener: relay)
        reload()
        // "Only on Wi-Fi": the core waits while the connection is cellular or metered.
        let lib = library
        path.pathUpdateHandler = { p in lib.setConditionsOk(ok: p.status == .satisfied && !p.isExpensive && !p.isConstrained) }
        path.start(queue: DispatchQueue(label: "nyx.offline.path"))
        library.resume()
    }

    var smart: Bool {
        get { library.smart() }
        set { library.setSmart(on: newValue); objectWillChange.send() }
    }

    var wifiOnly: Bool {
        get { library.wifiOnly() }
        set { library.setWifiOnly(on: newValue); objectWillChange.send() }
    }

    /// Where a saved video was left while offline (sent later by `flushProgress`).
    func recordProgress(_ mediaId: Int64, position: Double, duration: Double) {
        library.recordProgress(mediaId: mediaId, positionSeconds: position, durationSeconds: duration)
    }

    /// Played to the end: smart downloads swap it for the next from Up next.
    func finishedWatching(_ mediaId: Int64) async {
        if await library.finishedWatching(mediaId: mediaId) > 0 || library.smart() { reload() }
    }

    /// Videos queued from the TV or the website, and progress watched offline.
    func catchUp() async {
        if await library.pullQueue() > 0 { reload() }
        _ = await library.flushProgress()
    }

    func reload() {
        items = library.items()
        usageBytes = library.usageBytes()
    }

    func item(_ mediaId: Int) -> OfflineItem? {
        items.first { $0.mediaId == Int64(mediaId) }
    }

    /// The saved file to play instead of streaming, if this video is saved.
    func localURL(_ mediaId: Int) -> URL? {
        library.localPath(mediaId: Int64(mediaId)).map { URL(fileURLWithPath: $0) }
    }

    func save(_ media: MediaItem, quality: String? = nil) {
        library.save(mediaId: Int64(media.id), quality: quality ?? library.defaultQuality(), title: media.title ?? "Untitled", creator: media.displayName ?? media.username ?? "", durationSeconds: 0)
    }

    /// The quality new saves use (kept by the core with the offline index).
    var defaultQuality: String {
        get { library.defaultQuality() }
        set { library.setDefaultQuality(quality: newValue); objectWillChange.send() }
    }

    func remove(_ mediaId: Int64) {
        library.remove(mediaId: mediaId)
    }

    var limitBytes: UInt64 {
        get { library.limitBytes() }
        set { library.setLimitBytes(bytes: newValue); reload() }
    }

    /// Drops copies the owner no longer allows (on launch / foreground).
    /// Reports this iPhone's offline videos to the account and deletes the
    /// ones another device asked to remove (Settings > Devices).
    func syncWithAccount() async {
        if await library.syncWithAccount() > 0 { reload() }
    }

    func revalidate() async {
        _ = await library.revalidate()
        await catchUp()
        reload()
    }

    /// Core callbacks arrive on its own threads.
    private final class Relay: OfflineListener, @unchecked Sendable {
        weak var store: OfflineStore?
        func changed(item: OfflineItem) {
            let target = store
            Task { @MainActor in target?.apply(item) }
        }
        func removed(mediaId: Int64) {
            let target = store
            Task { @MainActor in target?.drop(mediaId) }
        }
    }

    fileprivate func drop(_ mediaId: Int64) {
        items.removeAll { $0.mediaId == mediaId }
        usageBytes = library.usageBytes()
    }

    fileprivate func apply(_ item: OfflineItem) {
        if let i = items.firstIndex(where: { $0.mediaId == item.mediaId }) {
            items[i] = item
        } else {
            items.insert(item, at: 0)
        }
        usageBytes = library.usageBytes()
    }
}

extension OfflineItem: Identifiable {
    public var id: Int64 { mediaId }

    var statusText: String {
        switch state {
        case .queued: return "Waiting"
        case .preparing: return "Server is preparing \(quality)"
        case .downloading: return "Saving · \(Int(progress * 100))%"
        case .ready: return ByteCountFormatter.string(fromByteCount: Int64(bytes), countStyle: .file)
        case .failed: return error ?? "Couldn't save"
        }
    }
}
