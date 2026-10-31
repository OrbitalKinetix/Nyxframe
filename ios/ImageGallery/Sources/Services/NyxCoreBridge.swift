import Foundation

/// The Rust app core (rust/core, module NyxframeCore): feed, post detail,
/// likes/bookmarks, comments and playback progress. Shared by the iOS and
/// Apple TV apps. It reads the same Keychain session the rest of the app
/// writes, so signing in once covers both.
enum NyxCoreBridge {
    private static let core = NyxCore(baseUrl: LiveConfigService.shared.currentOrigin, store: KeychainTokenStore())

    /// The core, pointed at the current backend origin and session.
    static var shared: NyxCore {
        core.setBaseUrl(url: LiveConfigService.shared.currentOrigin)
        core.reloadToken()
        return core
    }
}

/// Session token storage for the core: the app's existing Keychain item.
final class KeychainTokenStore: PlatformStore {
    private static let key = "session_token"

    func loadToken() -> String? {
        KeychainHelper.get(forKey: Self.key)
    }

    func saveToken(token: String?) {
        if let token, !token.isEmpty {
            KeychainHelper.set(token, forKey: Self.key)
        } else {
            KeychainHelper.remove(forKey: Self.key)
        }
    }
}

extension FeedItem: Identifiable {
    var displayTitle: String { (title?.isEmpty == false ? title : nil) ?? "Untitled" }
    var creator: String { displayName ?? username ?? "" }
    var posterURL: URL? { posterUrl.flatMap(URL.init(string:)) }
    var streamURL: URL? { hlsUrl.flatMap(URL.init(string:)) }
}

extension CommentItem: Identifiable {}

extension Error {
    /// Banner text for a core error (UniFFI's own description is a debug dump).
    var coreMessage: String {
        if let e = self as? CoreError { return coreErrorMessage(error: e) }
        return localizedDescription
    }
}
