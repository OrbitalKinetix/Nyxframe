import AVFoundation
import Foundation
#if os(iOS)
import MediaPlayer
import UIKit
#endif

/// Background music on iPhone and Apple TV. The decisions are the Rust
/// core's `MusicEngine` (queue, stations, radio, crossfade timing, ducking,
/// sleep timer, watchdog, settings sync); this class only plays: two
/// AVPlayers it fades between as the engine says, a position report twice
/// a second, and the events the engine needs (track ended / failed, videos,
/// interruptions, app state). On iPhone it also offers lock-screen controls
/// while no video is playing.
@MainActor
final class NyxMusic: ObservableObject {
    static let shared = NyxMusic()

    @Published private(set) var now: MusicNowPlaying?
    @Published private(set) var prefs = MusicPrefs(volume: 1, station: "auto", muted: false, crossfade: true, radio: false)
    @Published private(set) var stations: [MusicStationInfo] = []

    let engine: MusicEngine
    private let players = [AVPlayer(), AVPlayer()]
    private var front = 0
    private var fades: [Task<Void, Never>?] = [nil, nil]
    private var timer: Timer?
    private var observers: [NSObjectProtocol] = []
    private var started = false
    private var appActive = true
    private let relay = Relay()
    #if os(iOS)
    private var remoteTargets: [Any] = []
    #endif

    private init() {
        let dir = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask)[0].appendingPathComponent("Music", isDirectory: true)
        #if os(tvOS)
        let platform = "tv"
        #else
        let platform = "ios"
        #endif
        engine = MusicEngine(core: NyxCoreBridge.shared, platform: platform, directory: dir.path)
        for p in players {
            p.automaticallyWaitsToMinimizeStalling = true
            p.volume = 0
        }
        relay.owner = self
        engine.setHost(host: relay)
        prefs = engine.prefs()
    }

    var hasTracks: Bool { (now?.trackCount ?? 0) > 0 }

    /// Idempotent: loads the catalog and starts (unless muted).
    func start() {
        guard !started else { return }
        started = true
        configureSession()
        installObservers()
        timer = Timer.scheduledTimer(withTimeInterval: 0.5, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.tick() }
        }
        Task {
            _ = try? await engine.start()
            stations = engine.stations()
            prefs = engine.prefs()
        }
    }

    // MARK: Controls (each goes through the engine)

    func toggle() { engine.toggle(); refreshPrefs() }
    func setMuted(_ muted: Bool) { engine.setMuted(muted: muted); refreshPrefs() }
    func skip() { engine.skip() }
    /// Sign in / sign out: owner-only controls follow at once (the core checks in).
    func accountChanged() { engine.accountChanged() }
    func previous() { engine.previous() }
    func play(trackId: Int64) { engine.playTrack(trackId: trackId) }
    func setVolume(_ v: Double) { engine.setVolume(volume: v); refreshPrefs() }
    func setStation(_ slug: String) { engine.setStation(station: slug); refreshPrefs() }
    func setCrossfade(_ on: Bool) { engine.setCrossfade(on: on); refreshPrefs() }
    func setRadio(_ on: Bool) { engine.setRadio(on: on); refreshPrefs() }
    func hideCurrent() { engine.hideCurrent() }
    func setSleep(minutes: UInt32) { engine.setSleepMinutes(minutes: minutes) }

    private func refreshPrefs() {
        prefs = engine.prefs()
    }

    // MARK: Playing

    private func tick() {
        let p = players[front]
        let pos = p.currentTime().seconds
        let dur = p.currentItem?.duration.seconds ?? 0
        let hour = UInt32(Calendar.current.component(.hour, from: Date()))
        engine.tick(position: pos.isFinite ? pos : 0, duration: dur.isFinite ? dur : 0, playing: p.rate > 0, localHour: hour, appActive: appActive)
    }

    fileprivate func run(_ command: MusicCommand) {
        switch command {
        case let .play(track, startAt, volume, fadeSeconds):
            guard let url = URL(string: track.url) else { engine.trackFailed(); return }
            let next = 1 - front
            let incoming = players[next]
            let outgoing = players[front]
            let item = AVPlayerItem(url: url)
            incoming.replaceCurrentItem(with: item)
            if startAt > 0 { incoming.seek(to: CMTime(seconds: startAt, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero) }
            front = next
            if fadeSeconds <= 0.05 {
                outgoing.pause()
                outgoing.volume = 0
                incoming.volume = Float(volume)
                incoming.play()
            } else {
                incoming.volume = 0
                incoming.play()
                fade(index: next, to: Float(volume), over: fadeSeconds, thenPause: false)
                fade(index: 1 - next, to: 0, over: fadeSeconds, thenPause: true)
            }
            updateNowPlayingInfo(track)
        case let .volume(volume, seconds):
            fade(index: front, to: Float(volume), over: seconds, thenPause: false)
        case let .pause(fadeSeconds):
            fade(index: front, to: 0, over: fadeSeconds, thenPause: true)
            fade(index: 1 - front, to: 0, over: fadeSeconds, thenPause: true)
        case let .resume(volume, fadeSeconds):
            let p = players[front]
            if p.currentItem == nil { engine.trackFailed(); return }
            p.play()
            fade(index: front, to: Float(volume), over: fadeSeconds, thenPause: false)
        }
    }

    /// Smoothstep fade of one player's volume (30 steps a second).
    private func fade(index: Int, to target: Float, over seconds: Double, thenPause: Bool) {
        fades[index]?.cancel()
        let p = players[index]
        let start = p.volume
        guard seconds > 0.02 else {
            p.volume = target
            if thenPause { p.pause() }
            return
        }
        fades[index] = Task { @MainActor in
            let steps = max(1, Int(seconds * 30))
            for step in 1...steps {
                try? await Task.sleep(nanoseconds: UInt64(seconds / Double(steps) * 1_000_000_000))
                if Task.isCancelled { return }
                let x = Float(step) / Float(steps)
                let eased = x * x * (3 - 2 * x)
                p.volume = start + (target - start) * eased
            }
            if thenPause { p.pause() }
        }
    }

    fileprivate func changed(_ snapshot: MusicNowPlaying) {
        if now != snapshot { now = snapshot }
        let st = engine.stations()
        if st != stations { stations = st }
        #if os(iOS)
        updateRemote(active: snapshot.track != nil && !NowPlayingCenter.shared.isActive)
        #endif
    }

    // MARK: System

    private func configureSession() {
        #if os(iOS)
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .default, options: [.mixWithOthers])
        #else
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .default)
        #endif
        try? AVAudioSession.sharedInstance().setActive(true)
    }

    private func installObservers() {
        let c = NotificationCenter.default
        observers.append(c.addObserver(forName: .AVPlayerItemDidPlayToEndTime, object: nil, queue: .main) { [weak self] note in
            let item = note.object as? AVPlayerItem
            Task { @MainActor in
                guard let self, let item, item === self.players[self.front].currentItem else { return }
                self.engine.trackEnded()
            }
        })
        observers.append(c.addObserver(forName: .AVPlayerItemFailedToPlayToEndTime, object: nil, queue: .main) { [weak self] note in
            let item = note.object as? AVPlayerItem
            Task { @MainActor in
                guard let self, let item, item === self.players[self.front].currentItem else { return }
                self.engine.trackFailed()
            }
        })
        observers.append(c.addObserver(forName: .nyxframeVideoPlaybackChanged, object: nil, queue: .main) { [weak self] note in
            let playing = (note.userInfo?["playing"] as? Bool) ?? false
            let closed = (note.userInfo?["closed"] as? Bool) ?? false
            Task { @MainActor in self?.engine.videoChanged(playing: playing, closed: closed) }
        })
        observers.append(c.addObserver(forName: .nyxframeVideoReachedEnd, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.engine.videoChanged(playing: false, closed: true) }
        })
        observers.append(c.addObserver(forName: AVAudioSession.interruptionNotification, object: nil, queue: .main) { [weak self] note in
            let raw = note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt
            Task { @MainActor in
                if raw == AVAudioSession.InterruptionType.ended.rawValue { self?.engine.interruptionEnded() }
            }
        })
        observers.append(c.addObserver(forName: AVAudioSession.mediaServicesWereResetNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in
                self?.configureSession()
                self?.engine.interruptionEnded()
            }
        })
        #if os(iOS)
        observers.append(c.addObserver(forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.appActive = false }
        })
        observers.append(c.addObserver(forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main) { [weak self] _ in
            Task { @MainActor in self?.appActive = true }
        })
        #endif
    }

    #if os(iOS)
    /// Lock screen / Control Center for the music while no video owns them.
    private func updateRemote(active: Bool) {
        let center = MPRemoteCommandCenter.shared()
        if active && remoteTargets.isEmpty {
            remoteTargets = [
                center.playCommand.addTarget { [weak self] _ in Task { @MainActor in self?.setMuted(false) }; return .success },
                center.pauseCommand.addTarget { [weak self] _ in Task { @MainActor in self?.setMuted(true) }; return .success },
                center.nextTrackCommand.addTarget { [weak self] _ in Task { @MainActor in self?.skip() }; return .success },
                center.previousTrackCommand.addTarget { [weak self] _ in Task { @MainActor in self?.previous() }; return .success },
            ]
            // One broadcast: only the site owner can skip (for everyone); no going back.
            center.nextTrackCommand.isEnabled = now?.canSkip == true
            center.previousTrackCommand.isEnabled = false
            if let t = now?.track { updateNowPlayingInfo(t) }
        } else if !active && !remoteTargets.isEmpty {
            let cmds = [center.playCommand, center.pauseCommand, center.nextTrackCommand, center.previousTrackCommand]
            for (cmd, target) in zip(cmds, remoteTargets) { cmd.removeTarget(target) }
            remoteTargets = []
        }
    }
    #endif

    private func updateNowPlayingInfo(_ track: MusicTrackInfo) {
        #if os(iOS)
        guard !NowPlayingCenter.shared.isActive else { return }
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: track.title.isEmpty ? "Background music" : track.title,
            MPMediaItemPropertyArtist: track.artist.isEmpty ? "Nyxframe" : track.artist,
            MPMediaItemPropertyAlbumTitle: "Nyxframe background music",
            MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue,
        ]
        if track.duration > 0 { info[MPMediaItemPropertyPlaybackDuration] = track.duration }
        MPNowPlayingInfoCenter.default().nowPlayingInfo = info
        if let s = track.artUrl, let url = URL(string: s) {
            Task.detached {
                guard let (data, _) = try? await URLSession.shared.data(from: url), let image = UIImage(data: data) else { return }
                await MainActor.run {
                    guard !NowPlayingCenter.shared.isActive, var cur = MPNowPlayingInfoCenter.default().nowPlayingInfo else { return }
                    cur[MPMediaItemPropertyArtwork] = MPMediaItemArtwork(boundsSize: image.size) { _ in image }
                    MPNowPlayingInfoCenter.default().nowPlayingInfo = cur
                }
            }
        }
        #endif
    }

    /// Engine callbacks arrive on the core's threads.
    private final class Relay: MusicHost, @unchecked Sendable {
        weak var owner: NyxMusic?
        func command(command: MusicCommand) {
            let o = owner
            Task { @MainActor in o?.run(command) }
        }
        func changed(now: MusicNowPlaying) {
            let o = owner
            Task { @MainActor in o?.changed(now) }
        }
    }
}
