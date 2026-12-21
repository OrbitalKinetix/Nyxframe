import Combine
import Foundation

/// The Apple TV's always-on soundtrack, as the screens see it. The work is
/// the Rust core's `MusicEngine` through `NyxMusic`: it starts at launch with
/// no interaction, crossfades, follows the station (Night after dark),
/// refreshes the catalog, restarts a stalled stream, retries an unreachable
/// server with backoff, fades out completely for videos and back in when
/// they end, and keeps the viewer's settings on their account. This keeps
/// the API the TV screens use.
@MainActor
final class TVBackgroundMusic: ObservableObject {
    static let shared = TVBackgroundMusic()

    enum State: Equatable {
        case idle
        case loading
        case playing
        case silencedForVideo
        case off
        case unavailable(String)
    }

    let music = NyxMusic.shared
    private var bag: AnyCancellable?

    private init() {
        bag = music.objectWillChange.sink { [weak self] _ in self?.objectWillChange.send() }
    }

    var state: State {
        if music.prefs.muted { return .off }
        guard let now = music.now else { return .loading }
        if now.trackCount == 0, let problem = now.problem { return .unavailable(problem) }
        if now.silencedForVideo { return .silencedForVideo }
        if now.track == nil { return now.trackCount == 0 ? .loading : .idle }
        return now.playing ? .playing : .idle
    }

    var currentTitle: String? { music.now?.track?.title }
    var trackCount: Int { Int(music.now?.trackCount ?? 0) }

    var isEnabled: Bool {
        get { !music.prefs.muted }
        set { music.setMuted(!newValue) }
    }

    /// 0...1 (the listener's level; the engine applies it on top of the base).
    var volume: Double {
        get { music.prefs.volume }
        set { music.setVolume(min(1, max(0, newValue))) }
    }

    func start() { music.start() }
    func ensurePlaying() { music.start() }
    func toggle() { music.toggle() }
    func skip() { music.skip() }
    func accountChanged() { music.accountChanged() }
}
