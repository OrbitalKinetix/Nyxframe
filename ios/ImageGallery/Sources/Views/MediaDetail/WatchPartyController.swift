import AVFoundation
import Combine
import Foundation

/// A watch party on this device. The Rust core holds the room's event
/// stream, the clock sync and every sync decision (`PartySession.correct`);
/// this applies them to the AVPlayer and turns the viewer's own play /
/// pause / seek into room updates when they're allowed to.
final class WatchPartyController: ObservableObject, PartyListener {
    struct Floating: Identifiable {
        let id = UUID()
        let emoji: String
        let x: CGFloat
    }

    @Published var memberList: [PartyMember] = []
    @Published var messages: [PartyMessage] = []
    @Published var statusText = "Connecting…"
    @Published var isHost = false
    @Published var anyoneControls = false
    @Published var hasEnded = false
    @Published var floating: [Floating] = []
    @Published private(set) var memberId: Int64 = 0

    let code: String
    let inviteURL: String
    private let hostKey: String
    private var session: PartySession?
    private weak var player: AVPlayer?
    private var timer: Timer?
    private var statusObserver: NSKeyValueObservation?
    private var timeObserver: Any?
    private var lastTick: (time: Double, at: Date)?
    // Our own corrections cause player events too; those aren't the viewer's doing.
    private var expectPlay = Date.distantPast
    private var expectPause = Date.distantPast
    private var expectSeek = Date.distantPast

    init(code: String, hostKey: String, inviteURL: String) {
        self.code = code
        self.hostKey = hostKey
        self.inviteURL = inviteURL
    }

    deinit { leave() }

    /// Joins with `name` and starts keeping `player` in step.
    func start(player: AVPlayer, name: String) {
        guard session == nil else { return }
        self.player = player
        session = NyxCoreBridge.shared.partyJoin(code: code, name: name, hostKey: hostKey, listener: self)
        timer = Timer.scheduledTimer(withTimeInterval: 0.6, repeats: true) { [weak self] _ in self?.correct(force: false) }
        statusObserver = player.observe(\.timeControlStatus, options: [.new]) { [weak self] p, _ in
            DispatchQueue.main.async { self?.playerChanged(playing: p.timeControlStatus != .paused) }
        }
        timeObserver = player.addPeriodicTimeObserver(forInterval: CMTime(seconds: 0.5, preferredTimescale: 600), queue: .main) { [weak self] t in
            self?.watchForSeek(t.seconds)
        }
    }

    func leave() {
        timer?.invalidate()
        timer = nil
        statusObserver = nil
        if let o = timeObserver { player?.removeTimeObserver(o) }
        timeObserver = nil
        session?.leave()
    }

    // MARK: Applying the room

    private func correct(force: Bool) {
        guard let s = session, let p = player, !hasEnded else { return }
        if s.isHost() && !force { return } // the host is the clock
        let duration = p.currentItem?.duration.seconds ?? 0
        let playing = p.timeControlStatus != .paused
        switch s.correct(localPosition: p.currentTime().seconds, localPlaying: playing, duration: duration.isFinite ? duration : 0) {
        case .seek(let to):
            expectSeek = Date().addingTimeInterval(2.5)
            p.seek(to: CMTime(seconds: to, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: CMTime(seconds: 0.2, preferredTimescale: 600))
        case .pause(let at):
            expectPause = Date().addingTimeInterval(2.5)
            p.pause()
            if abs(p.currentTime().seconds - at) > 0.4 {
                expectSeek = Date().addingTimeInterval(2.5)
                p.seek(to: CMTime(seconds: at, preferredTimescale: 600))
            }
        case .play:
            expectPlay = Date().addingTimeInterval(2.5)
            p.play()
        case .nudge(let rate), .hold(let rate):
            if p.rate != 0, abs(Double(p.rate) - rate) > 0.001 { p.rate = Float(rate) }
        }
    }

    // MARK: The viewer's own actions

    private func playerChanged(playing: Bool) {
        let now = Date()
        if playing && now < expectPlay { expectPlay = .distantPast; return }
        if !playing && now < expectPause { expectPause = .distantPast; return }
        userActed()
    }

    private func watchForSeek(_ t: Double) {
        defer { lastTick = (t, Date()) }
        guard let last = lastTick, let p = player else { return }
        let expected = last.time + Date().timeIntervalSince(last.at) * Double(p.rate)
        guard abs(t - expected) > 1.5 else { return }
        if Date() < expectSeek { expectSeek = .distantPast; return }
        userActed()
    }

    private func userActed() {
        guard let s = session, let p = player, !hasEnded, memberId != 0 else { return }
        if s.canControl() {
            let (playing, position, rate) = (p.timeControlStatus != .paused, p.currentTime().seconds, Double(p.rate == 0 ? p.defaultRate : p.rate))
            Task { try? await s.pushState(playing: playing, position: position, rate: rate) }
        } else {
            statusText = "The host controls playback."
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) { [weak self] in self?.correct(force: true) }
        }
    }

    // MARK: Chat and controls

    func send(_ text: String) {
        let t = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !t.isEmpty, let s = session else { return }
        Task { try? await s.sendMessage(text: t) }
    }

    func react(_ emoji: String) {
        guard let s = session else { return }
        Task { try? await s.react(emoji: emoji) }
    }

    func setAnyoneControls(_ on: Bool) {
        guard let s = session else { return }
        Task { try? await s.setAnyoneControls(on: on) }
    }

    func endParty() {
        guard let s = session else { return }
        Task { try? await s.endParty() }
    }

    // MARK: PartyListener (background threads)

    func joined(memberId: Int64, host: Bool, mediaId: Int64, anyoneControls: Bool) {
        DispatchQueue.main.async {
            self.memberId = memberId
            self.isHost = host
            self.anyoneControls = anyoneControls
            self.statusText = host ? "You're the host — everyone follows your player." : "Watching with the room."
        }
    }

    func stateChanged() {
        DispatchQueue.main.async { self.correct(force: true) }
    }

    func members(members: [PartyMember]) {
        DispatchQueue.main.async { self.memberList = members }
    }

    func message(message: PartyMessage) {
        DispatchQueue.main.async {
            self.messages.append(message)
            if self.messages.count > 80 { self.messages.removeFirst(self.messages.count - 80) }
        }
    }

    func reaction(emoji: String, name: String) {
        DispatchQueue.main.async {
            let f = Floating(emoji: emoji, x: CGFloat.random(in: 0.1...0.9))
            self.floating.append(f)
            DispatchQueue.main.asyncAfter(deadline: .now() + 2.6) { self.floating.removeAll { $0.id == f.id } }
        }
    }

    func settings(anyoneControls: Bool) {
        DispatchQueue.main.async {
            self.anyoneControls = anyoneControls
            if !self.isHost { self.statusText = anyoneControls ? "Anyone can control playback now." : "The host controls playback." }
        }
    }

    func status(text: String) {
        DispatchQueue.main.async { self.statusText = text }
    }

    func ended() {
        DispatchQueue.main.async {
            self.hasEnded = true
            self.statusText = "This watch party has ended."
            self.leave()
        }
    }
}
