import Combine
import Foundation

/// The iPhone's background music, as the screens see it. Everything is the
/// Rust core's `MusicEngine` through `NyxMusic` (crossfade, stations, radio,
/// ducking under videos, sleep timer, settings that follow the account);
/// this keeps the small API Settings uses.
@MainActor
final class BackgroundMusicService: ObservableObject {
    static let shared = BackgroundMusicService()

    let music = NyxMusic.shared
    private var bag: AnyCancellable?

    private init() {
        bag = music.objectWillChange.sink { [weak self] _ in self?.objectWillChange.send() }
    }

    var isMuted: Bool { music.prefs.muted }
    var hasTracks: Bool { music.hasTracks }

    /// Idempotent: safe on every foreground.
    func startIfNeeded() { music.start() }

    func toggleMuted() { music.toggle() }
    func accountChanged() { music.accountChanged() }
}
