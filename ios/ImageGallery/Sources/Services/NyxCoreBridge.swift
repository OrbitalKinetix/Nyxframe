import Foundation

/// The Rust app core (rust/core, module NyxframeCore). It makes every
/// network call the iOS and Apple TV apps do and holds the session token
/// (kept in the Keychain through `KeychainTokenStore`).
enum NyxCoreBridge {
    private static let core: NyxCore = {
        let c = NyxCore(baseUrl: LiveConfigService.shared.currentOrigin, store: KeychainTokenStore())
        // The viewer profile this device is on (sent as X-Nyx-Profile).
        let p = WatchingPreferences.profileId
        if p > 0 { c.setProfile(profileId: p) }
        return c
    }()

    /// The core, pointed at the current backend origin (it can rotate).
    static var shared: NyxCore {
        let origin = LiveConfigService.shared.currentOrigin
        if core.baseUrl() != origin { core.setBaseUrl(url: origin) }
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

    /// Other small secrets the core keeps (saved accounts).
    func loadValue(key: String) -> String? { KeychainHelper.get(forKey: "core.\(key)") }

    func saveValue(key: String, value: String?) {
        if let value, !value.isEmpty {
            KeychainHelper.set(value, forKey: "core.\(key)")
        } else {
            KeychainHelper.remove(forKey: "core.\(key)")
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
