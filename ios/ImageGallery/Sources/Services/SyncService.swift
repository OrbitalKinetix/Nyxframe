import Foundation
#if canImport(WidgetKit) && os(iOS)
import WidgetKit
#endif

/// Live account syncing (the Rust core's `startSync`). It only forwards:
/// changes go out as `.nyxSyncChanged` (userInfo "kind", "mediaId") for any
/// screen that shows that kind of thing, a video handed over from another
/// device goes to `onHandoff`, and a device signed out elsewhere ends the
/// session here.
final class SyncService: SyncListener, @unchecked Sendable {
    static let shared = SyncService()

    /// Set by the app shell: open a handed-over video.
    var onHandoff: ((Handoff) -> Void)?
    /// Set by the app shell: this device was signed out on the server.
    var onSignedOut: (() -> Void)?

    func start() { NyxCoreBridge.shared.startSync(listener: self) }
    func stop() { NyxCoreBridge.shared.stopSync() }

    func changed(kind: String, mediaId: Int64) {
        DispatchQueue.main.async {
            NotificationCenter.default.post(name: .nyxSyncChanged, object: nil, userInfo: ["kind": kind, "mediaId": mediaId])
            #if canImport(WidgetKit) && os(iOS)
            if ["progress", "queue", "all"].contains(kind) { WidgetCenter.shared.reloadAllTimelines() }
            #endif
            #if os(iOS)
            // Another device asked this iPhone to delete an offline video.
            if kind == "downloads" || kind == "all" { Task { @MainActor in await OfflineStore.shared.syncWithAccount() } }
            if kind == "offline_queue" { Task { @MainActor in await OfflineStore.shared.catchUp() } }
            #endif
        }
    }

    func handoff(handoff: Handoff) {
        DispatchQueue.main.async { self.onHandoff?(handoff) }
    }

    func signedOut() {
        DispatchQueue.main.async { self.onSignedOut?() }
    }
}

extension Notification.Name {
    static let nyxSyncChanged = Notification.Name("nyxSyncChanged")
}
