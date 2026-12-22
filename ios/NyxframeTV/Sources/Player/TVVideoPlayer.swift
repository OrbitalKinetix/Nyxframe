import AVKit
import Combine
import SwiftUI

/// Builds the HLS URLs the backend serves for a video post. The Apple TV
/// always plays a per-quality MASTER playlist (`/hls/<quality>/master.m3u8`):
/// the server puts RESOLUTION and FRAME-RATE in it (so the TV switches to the
/// video's own frame rate before the first frame), an I-frame playlist
/// (thumbnails while scrubbing with the remote), the captions once they
/// exist, and the HEVC version of that size when one has been made. The
/// readiness preflight polls the rendition playlist underneath, which is
/// what actually reports progress.
enum TVVideoURLs {
    /// Sizes to choose from before the server's list for a video loads (and
    /// for the default in Settings): the Nyx Origin ladder, from the core.
    static let qualities: [(String, String)] = qualityChoices(withAuto: false).map { ($0.key, $0.label) }

    /// The saved default, older saves (1080p, 480p...) included: the core's call.
    static func isSelected(_ option: String, saved: String) -> Bool {
        qualityChoiceSelected(option: option, saved: saved)
    }

    static func playback(_ media: MediaItem, quality: String) -> URL? {
        build(media, quality: quality, file: "master.m3u8")
    }

    /// The rendition playlist under the master: what the controller's
    /// readiness preflight polls.
    static func preflight(_ media: MediaItem, quality: String) -> URL? {
        build(media, quality: quality, file: "playlist.m3u8")
    }

    private static func build(_ media: MediaItem, quality: String, file: String) -> URL? {
        guard let urlString = media.url, var components = URLComponents(string: urlString) else { return nil }
        let accessToken = (components.queryItems ?? []).first { $0.name == "access" }?.value
        guard components.path.hasSuffix("/file") else { return URL(string: urlString) }
        let base = String(components.path.dropLast("/file".count))
        let rendition = (quality.isEmpty || quality == "original" || quality == "high") ? "original" : quality
        components.path = base + "/hls/\(rendition)/\(file)"
        components.queryItems = accessToken.map { [URLQueryItem(name: "access", value: $0)] }
        return components.url
    }
}

/// A watch party the player joins: an invite (`hostKey` empty) or the
/// party this TV just started (it hosts).
struct TVPartyTicket: Hashable, Identifiable {
    var id: String { code }
    let code: String
    let hostKey: String
    let inviteURL: String
    /// The name the room sees for this TV.
    var name: String = "Apple TV"
}

/// Full-screen playback for one video post, and whatever plays after it
/// ("Up next" swaps in the next post here without leaving the player).
struct TVVideoPlayerScreen: View {
    @State private var media: MediaItem
    let siblings: [Int]
    var startAt: Double?
    var party: TVPartyTicket?
    /// A session coming back from Picture in Picture.
    var restored: TVPictureInPicture.Session?

    init(media: MediaItem, siblings: [Int] = [], startAt: Double? = nil, party: TVPartyTicket? = nil, restored: TVPictureInPicture.Session? = nil) {
        _media = State(initialValue: media)
        self.siblings = siblings
        self.startAt = startAt
        self.party = party
        self.restored = restored
    }

    var body: some View {
        TVPlayerSession(media: media, siblings: siblings, startAt: startAt, party: party, restored: restored) { next in
            media = next
        }
        // A new post is a new session: fresh controller, heat, chapters.
        .id(media.id)
    }
}

/// Loads a post by id, then plays it (the Watch row, Top Shelf links,
/// party invites).
struct TVMediaPlayerLoader: View {
    let mediaId: Int
    var siblings: [Int] = []
    var startAt: Double?
    var party: TVPartyTicket?
    @State private var media: MediaItem?
    @State private var failed: String?

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            if let media {
                if media.isVideo {
                    TVVideoPlayerScreen(media: media, siblings: siblings, startAt: startAt, party: party)
                } else {
                    TVImageViewer(media: media)
                }
            } else if let failed {
                TVMessageView(systemImage: "film", title: "Couldn't open this video", message: failed)
            } else {
                ProgressView()
            }
        }
        .task(id: mediaId) {
            do {
                media = try await GalleryAPIClient.shared.mediaDetail(id: mediaId).media
            } catch {
                failed = error.localizedDescription
            }
        }
    }
}

/// One video's playback: the shared `VideoPlayerController` (retries a
/// still-transcoding stream, resumes, reports telemetry, fades the
/// soundtrack), plus the TV's extras -- the transport-bar menus (quality,
/// A-B repeat, party reactions), chapter skipping, "Up next", Picture in
/// Picture and watch parties.
private struct TVPlayerSession: View {
    let media: MediaItem
    let siblings: [Int]
    let startAt: Double?
    let party: TVPartyTicket?
    let restored: TVPictureInPicture.Session?
    let onNext: (MediaItem) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var controller: VideoPlayerController?
    @State private var quality = PlaybackPreferences.quality
    @State private var chapters: [VideoChapter] = []
    @State private var endCards: [EndCard] = []
    @State private var serverQualities: [(String, String)] = []
    @State private var heat: HeatReporter?
    @StateObject private var clock = TVPlaybackClock()
    @State private var upNext: UpNext?
    @State private var countdown: Int?
    /// "Still watching?" instead of a countdown (after several autoplays in a row).
    @State private var askingStillWatching = false
    /// Comment shower (schedule: the Rust core's `CommentShower`).
    @State private var shower: CommentShower?
    @State private var flights: [TVShowerFlight] = []
    @State private var partyController: WatchPartyController?
    /// Skips, smart speed, even volume (decisions: rust/core watching.rs).
    @State private var watch: WatchSession?
    @State private var skipLabel: String?
    @State private var boosting = false

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            if let controller {
                TVPlayerHost(
                    controller: controller,
                    media: media,
                    menus: menus,
                    contextual: contextualActions,
                    restoredViewController: restored?.viewController,
                    onClose: { dismiss() }
                )
                .ignoresSafeArea()
                // The see-through Nyxframe mark, top centre (as on the site and
                // iPhone), inside the TV's safe area.
                NyxPlayerMark(scale: 1.8)
                if !flights.isEmpty { TVCommentShowerLayer(flights: flights) }
                TVPlayerErrorOverlay(controller: controller)
                if let partyController {
                    TVPartyOverlay(party: partyController)
                }
                if let upNext, countdown != nil || askingStillWatching {
                    TVUpNextCard(next: upNext, seconds: askingStillWatching ? nil : countdown, play: { playNext(automatically: false) }, cancel: {
                        self.countdown = nil
                        self.askingStillWatching = false
                    })
                }
            } else if TVVideoURLs.playback(media, quality: quality) == nil {
                TVMessageView(systemImage: "film", title: "This video can't be played", message: "Its stream address is missing.")
            } else {
                // Before onAppear builds the controller and after onDisappear
                // drops it (the close animation): just black.
                ProgressView()
            }
        }
        .onAppear { setUp() }
        .onDisappear(perform: tearDown)
        // Back that reaches SwiftUI (Up next card, error overlay, a player that passes it on).
        .onExitCommand { dismiss() }
        .onChange(of: controller?.player) { _, player in
            guard let player else { return }
            clock.attach(player)
            if let partyController, let party { partyController.start(player: player, name: party.name) }
        }
        .onReceive(clock.$tick) { tick in onTick(tick) }
        // Picture in Picture started from this screen: close it (the video
        // keeps playing in the corner).
        .onReceive(TVPictureInPicture.shared.$closeRequest.dropFirst()) { _ in
            if let controller, TVPictureInPicture.shared.owns(controller) { dismiss() }
        }
        .onReceive(NotificationCenter.default.publisher(for: .nyxframeVideoReachedEnd)) { note in
            guard (note.userInfo?["mediaId"] as? Int) == media.id, let upNext, partyController == nil else { return }
            if upNext.askStillWatching { askingStillWatching = true } else { countdown = Int(upNextCountdownSeconds()) }
        }
        .task(id: countdown) {
            // The "Up next" countdown: one second per step, then play.
            guard let value = countdown else { return }
            try? await Task.sleep(nanoseconds: 1_000_000_000)
            guard !Task.isCancelled, countdown == value else { return }
            if value <= 1 { playNext(automatically: true) } else { countdown = value - 1 }
        }
        .task {
            let access = MediaItem.accessQuery(media)
            let plan = await TVPlaybackPlans.shared.plan(for: media.id, accessQuery: access)
            chapters = plan.chapters
            endCards = plan.endCards
            serverQualities = plan.qualities.map { ($0.key, $0.name) }
            if !serverQualities.isEmpty { controller?.availableQualities = serverQualities.map(\.0) }
            // Cross-device resume (website, iPhone): unless a link asked for
            // a time, or this is a party (the room sets the time).
            if (startAt ?? 0) <= 0, party == nil, restored == nil, plan.startAt > 0 {
                controller?.applyServerResume(plan.startAt)
            }
        }
        .task(id: media.id) {
            // The comments (the post's own, then YouTube's) for the shower.
            shower = nil
            flights = []
            guard WatchingPreferences.commentShower, party == nil,
                  let d = try? await GalleryAPIClient.shared.mediaDetail(id: media.id) else { return }
            var list = (d.comments ?? []).map { ShowerComment(text: $0.body, author: $0.displayName ?? $0.username ?? "") }
            list += (d.externalComments?.comments ?? []).map { ShowerComment(text: $0.body, author: $0.author ?? "") }
            let s = CommentShower(comments: list)
            if !s.isEmpty() { shower = s }
        }
        .task(id: media.id) {
            guard party == nil else { return }
            let w = await NyxCoreBridge.shared.watchSession(mediaId: Int64(media.id), accessQuery: MediaItem.accessQuery(media), sponsorAuto: WatchingPreferences.skipSponsors, smartSpeed: WatchingPreferences.smartSpeed, binge: WatchingPreferences.binge)
            watch = w
            controller?.player?.volume = w.volume(even: WatchingPreferences.evenVolume)
            upNext = await NyxCoreBridge.shared.upNext(mediaId: Int64(media.id), siblingIds: siblings.map(Int64.init))
        }
    }

    private func setUp() {
        guard controller == nil else { return }
        if let restored {
            // Back from Picture in Picture: the same player, still playing.
            controller = restored.controller
            heat = restored.heat
            TVPictureInPicture.shared.finishRestore()
            return
        }
        guard let url = TVVideoURLs.playback(media, quality: quality) else { return }
        let newController = VideoPlayerController(
            url: url,
            mediaId: media.id,
            quality: quality,
            title: media.title?.nilIfEmpty ?? "Nyxframe video",
            author: media.displayName ?? media.username,
            artworkURL: media.thumbUrl.flatMap(URL.init(string:)),
            preflightURL: TVVideoURLs.preflight(media, quality: quality)
        )
        if media.directPlay == true { newController.fallbackURL = media.url.flatMap(URL.init(string:)) }
        newController.availableQualities = TVVideoURLs.qualities.map(\.0)
        newController.onAutoQuality = { smaller in autoQuality(smaller) }
        // A link's start time ("play from here"); 0 means "play", which
        // still resumes where the viewer left off.
        if let startAt, startAt > 0 { newController.seek(to: startAt) }
        controller = newController
        newController.startIfNeeded()
        let reporter = HeatReporter(mediaId: media.id)
        reporter.start()
        heat = reporter
        if let party {
            partyController = WatchPartyController(code: party.code, hostKey: party.hostKey, inviteURL: party.inviteURL)
        }
    }

    private func tearDown() {
        // Picture in Picture keeps this session alive after the screen goes.
        if let controller, TVPictureInPicture.shared.owns(controller) {
            TVPictureInPicture.shared.adoptHeat(heat)
            clock.detach()
            return
        }
        clock.detach()
        heat?.stop()
        partyController?.leave()
        controller?.pause()
        // Dropping the controller tears it down, which tells the
        // soundtrack the video was closed.
        controller?.shutdown()
        controller = nil
    }

    // MARK: Ticks (one a second, from the player's own clock)

    private func onTick(_ tick: TVPlaybackClock.Tick) {
        if let shower, partyController == nil {
            let now = Date()
            flights.removeAll { now.timeIntervalSince($0.start) > showerFlightSeconds() + 0.5 }
            for f in shower.tick(position: tick.position, playing: tick.playing) {
                flights.append(TVShowerFlight(text: f.text, author: f.author, lane: Int(f.lane), start: now))
            }
        }
        heat?.tick(position: tick.position, duration: tick.duration, playing: tick.playing)
        if let a = clock.repeatA, let b = clock.repeatB, let jump = playerAbJump(position: tick.position, a: a, b: b) {
            controller?.player?.seek(to: CMTime(seconds: jump, preferredTimescale: 600))
        }
        guard tick.playing, let w = watch, let player = controller?.player else { return }
        let a = w.tick(t: tick.position, nextIsEpisode: w.series()?.nextId != nil)
        if let to = a.seekTo { controller?.seek(to: to) }
        if a.playNext, let next = w.series()?.nextId { openPost(Int(next)) }
        if skipLabel != a.skipLabel { skipLabel = a.skipLabel }
        // Smart speed: faster through silences, back to the chosen speed after.
        if a.rateFactor != 1, !boosting {
            boosting = true
            player.rate = player.defaultRate * Float(a.rateFactor)
        } else if a.rateFactor == 1, boosting {
            boosting = false
            player.rate = player.defaultRate
        }
    }

    private func pressSkip() {
        guard let w = watch else { return }
        let r = w.skipNow(t: clock.tick.position, hasNext: w.series()?.nextId != nil)
        if r.playNext, let next = w.series()?.nextId { openPost(Int(next)) } else if let to = r.seekTo { controller?.seek(to: to) }
        skipLabel = nil
    }

    // MARK: Up next

    private func playNext(automatically: Bool) {
        guard let upNext else { return }
        countdown = nil
        askingStillWatching = false
        upNextStarted(automatically: automatically)
        Task {
            guard let next = try? await GalleryAPIClient.shared.mediaDetail(id: Int(upNext.id)).media else { return }
            onNext(next)
        }
    }

    // MARK: Transport bar

    /// Custom transport-bar menus: Quality, Repeat (A-B) and, in a party,
    /// reactions. Rebuilt only when what they show changes (the host
    /// compares).
    private var menus: TVPlayerMenus {
        TVPlayerMenus(
            quality: quality,
            qualities: serverQualities.isEmpty ? TVVideoURLs.qualities : serverQualities,
            fromServer: !serverQualities.isEmpty,
            repeatA: clock.repeatA,
            repeatB: clock.repeatB,
            inParty: partyController != nil,
            chapters: chapters,
            onQuality: changeQuality,
            onRepeat: { action in
                switch action {
                case .setA: clock.repeatA = clock.tick.position; clock.repeatB = nil
                case .setB: if let a = clock.repeatA, clock.tick.position > a + 1 { clock.repeatB = clock.tick.position }
                case .clear: clock.repeatA = nil; clock.repeatB = nil
                }
            },
            onReact: { emoji in partyController?.react(emoji) },
            onLeaveParty: { partyController?.leave(); partyController = nil }
        )
    }

    /// The buttons tvOS floats over the picture: "Skip" for the first
    /// seconds of a chapter that has a next one, "Up next" near the end.
    private var contextualActions: [TVContextualAction] {
        let t = clock.tick
        var actions: [TVContextualAction] = []
        if let skipLabel, partyController == nil {
            actions.append(TVContextualAction(id: "wx-\(skipLabel)", title: skipLabel, systemImage: "forward.fill") { pressSkip() })
        } else if t.duration > 0, let upNext, partyController == nil, t.position >= t.duration - upNextOfferSeconds(duration: t.duration) {
            actions.append(TVContextualAction(id: "next-\(upNext.id)", title: "Up Next: \(upNext.title)", systemImage: "forward.end.fill") { playNext(automatically: false) })
        } else if !chapters.isEmpty, let index = chapterIndexAt(chapters: chapters, time: t.position).map(Int.init),
                  t.position - chapters[index].start < 12, let next = chapterNextStart(chapters: chapters, time: t.position) {
            let title = chapters.indices.contains(index + 1) ? chapters[index + 1].title : "next chapter"
            actions.append(TVContextualAction(id: "skip-\(index)", title: "Skip to \(title)", systemImage: "forward.fill") {
                controller?.seek(to: next)
            })
        }
        // End cards from the YouTube source (core decides which are up):
        // ones on Nyxframe play here, others open in the YouTube app.
        if partyController == nil, !endCards.isEmpty, actions.count < 2 {
            let up = endCardsVisible(cards: endCards, t: t.position, duration: t.duration, ended: t.duration > 0 && t.position >= t.duration - 0.5)
            for i in up.prefix(2 - actions.count) {
                let card = endCards[Int(i)]
                if let post = card.postId {
                    actions.append(TVContextualAction(id: "card-\(i)", title: endCardLabel(card: card), systemImage: "play.rectangle.fill") { openPost(Int(post)) })
                } else if card.kind == "video" || card.kind == "playlist", let app = URL(string: "youtube://" + card.url.replacingOccurrences(of: "https://", with: "")) {
                    actions.append(TVContextualAction(id: "card-\(i)", title: endCardLabel(card: card), systemImage: "arrow.up.forward.app") { UIApplication.shared.open(app) })
                }
            }
        }
        return actions
    }

    private func openPost(_ id: Int) {
        countdown = nil
        Task {
            guard let next = try? await GalleryAPIClient.shared.mediaDetail(id: id).media else { return }
            onNext(next)
        }
    }

    /// The stall watchdog's step down: this video only (the saved quality
    /// stays), shown in the Quality menu like a manual pick.
    private func autoQuality(_ smaller: String) {
        guard smaller != quality, let url = TVVideoURLs.playback(media, quality: smaller) else { return }
        quality = smaller
        controller?.setURL(url, quality: smaller, preflightURL: TVVideoURLs.preflight(media, quality: smaller))
    }

    private func changeQuality(_ newQuality: String) {
        guard newQuality != quality else { return }
        quality = newQuality
        PlaybackPreferences.quality = newQuality
        guard let url = TVVideoURLs.playback(media, quality: newQuality) else { return }
        controller?.setURL(url, quality: newQuality, preflightURL: TVVideoURLs.preflight(media, quality: newQuality))
    }
}

// MARK: - Playback clock

/// The player's position once a second, from an AVPlayer periodic time
/// observer (no polling loop), plus the A-B repeat points.
@MainActor
final class TVPlaybackClock: ObservableObject {
    struct Tick: Equatable {
        var position: Double = 0
        var duration: Double = 0
        var playing = false
    }

    @Published private(set) var tick = Tick()
    @Published var repeatA: Double?
    @Published var repeatB: Double?

    private weak var player: AVPlayer?
    private var token: Any?

    func attach(_ player: AVPlayer) {
        guard player !== self.player else { return }
        detach()
        self.player = player
        token = player.addPeriodicTimeObserver(forInterval: CMTime(seconds: 1, preferredTimescale: 600), queue: .main) { [weak self, weak player] time in
            guard let self, let player else { return }
            let d = player.currentItem?.duration.seconds ?? 0
            let next = Tick(position: time.seconds.isFinite ? time.seconds : 0, duration: d.isFinite ? d : 0, playing: player.timeControlStatus == .playing)
            MainActor.assumeIsolated {
                if next != self.tick { self.tick = next }
            }
        }
    }

    func detach() {
        if let token, let player { player.removeTimeObserver(token) }
        token = nil
        player = nil
    }
}

// MARK: - Plans

/// Playback plans (resume point, qualities, chapters) fetched ahead: the
/// detail screen asks when it opens, so pressing Play finds it ready
/// instead of waiting on three requests.
actor TVPlaybackPlans {
    static let shared = TVPlaybackPlans()
    private var plans: [Int: (Date, Task<PlaybackPlan, Never>)] = [:]

    func plan(for mediaId: Int, accessQuery: String) async -> PlaybackPlan {
        if let entry = plans[mediaId], Date().timeIntervalSince(entry.0) < 60 {
            return await entry.1.value
        }
        let task = Task { await NyxCoreBridge.shared.playbackPlan(mediaId: Int64(mediaId), accessQuery: accessQuery) }
        plans[mediaId] = (Date(), task)
        if plans.count > 40 {
            for key in plans.keys where key != mediaId { plans[key] = nil; break }
        }
        return await task.value
    }

    func prefetch(_ media: MediaItem) {
        guard media.isVideo, media.locked != true else { return }
        let access = MediaItem.accessQuery(media)
        Task { _ = await self.plan(for: media.id, accessQuery: access) }
    }
}

// MARK: - Overlays

private struct TVPlayerErrorOverlay: View {
    @ObservedObject var controller: VideoPlayerController

    var body: some View {
        if let message = controller.errorMessage {
            VStack(spacing: 24) {
                Image(systemName: "exclamationmark.triangle").font(.system(size: 64))
                Text("Playback problem").font(.title2.bold())
                Text(message).foregroundStyle(.secondary).multilineTextAlignment(.center)
                Button("Try Again") { controller.retry() }
            }
            .padding(60)
            .background(.ultraThinMaterial, in: RoundedRectangle(cornerRadius: 32))
        }
    }
}

/// The end card: what plays next, counting down.
struct TVShowerFlight: Identifiable {
    let id = UUID()
    let text: String
    let author: String
    let lane: Int
    let start: Date
}

/// Comments drifting right to left across the picture, see-through, on
/// rows over the top two thirds (never under the transport bar).
private struct TVCommentShowerLayer: View {
    let flights: [TVShowerFlight]

    var body: some View {
        GeometryReader { geo in
            TimelineView(.animation) { timeline in
                ZStack(alignment: .topLeading) {
                    ForEach(flights) { f in
                        TVShowerFlightView(flight: f, progress: progress(of: f, at: timeline.date), area: geo.size)
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .ignoresSafeArea()
    }

    /// How far across the screen a comment is, 0 (just in at the right) to 1 (gone at the left).
    private func progress(of flight: TVShowerFlight, at now: Date) -> Double {
        let t: Double = now.timeIntervalSince(flight.start) / showerFlightSeconds()
        return min(1, max(0, t))
    }
}

/// One drifting comment. Its own view with typed values: inline in the ForEach the
/// alignment maths was too much for the type checker on slower Macs.
private struct TVShowerFlightView: View {
    let flight: TVShowerFlight
    let progress: Double
    let area: CGSize

    var body: some View {
        let width: CGFloat = area.width
        let travel: CGFloat = CGFloat(progress)
        let top: CGFloat = -(area.height * CGFloat(0.07 + 0.1 * Double(flight.lane)))
        return HStack(spacing: 14) {
            if !flight.author.isEmpty {
                Text(flight.author).font(.system(size: 24, weight: .heavy)).foregroundStyle(TVTheme.ember.opacity(0.8))
            }
            Text(flight.text).font(.system(size: 32, weight: .semibold)).foregroundStyle(.white.opacity(0.78))
        }
        .lineLimit(1)
        .shadow(color: .black.opacity(0.75), radius: 3, y: 1)
        .fixedSize()
        .alignmentGuide(.leading) { (d: ViewDimensions) -> CGFloat in
            let across: CGFloat = (width + d.width + 40) * travel
            return across - width
        }
        .alignmentGuide(.top) { (_: ViewDimensions) -> CGFloat in top }
    }
}

private struct TVUpNextCard: View {
    let next: UpNext
    /// nil: "Still watching?" (waits for the remote).
    let seconds: Int?
    let play: () -> Void
    let cancel: () -> Void

    var body: some View {
        VStack {
            Spacer()
            HStack(alignment: .bottom, spacing: 36) {
                CachedAsyncImage(url: next.posterUrl.flatMap(URL.init(string:))) { phase in
                    switch phase {
                    case .success(let image): image.resizable().scaledToFill()
                    default: TVTheme.panel
                    }
                }
                .frame(width: 480, height: 270)
                .clipShape(RoundedRectangle(cornerRadius: 18))
                VStack(alignment: .leading, spacing: 14) {
                    Text(seconds.map { "UP NEXT · \($0)" } ?? "STILL WATCHING?").font(.caption.weight(.heavy)).tracking(3).foregroundStyle(TVTheme.ember)
                    Text(next.title).font(.system(size: 44, weight: .bold)).lineLimit(2)
                    if !next.creator.isEmpty { Text(next.creator).foregroundStyle(.secondary) }
                    HStack(spacing: 24) {
                        Button(action: play) { Label(seconds == nil ? "Continue" : "Play Now", systemImage: "play.fill") }
                        Button(seconds == nil ? "Stop" : "Cancel", action: cancel)
                    }
                    .padding(.top, 8)
                }
                Spacer(minLength: 0)
            }
            .padding(48)
            .background(LinearGradient(colors: [.clear, .black.opacity(0.85)], startPoint: .top, endPoint: .bottom))
        }
        .ignoresSafeArea()
        .focusSection()
    }
}

// MARK: - The AVKit player

struct TVContextualAction {
    let id: String
    let title: String
    let systemImage: String
    let action: () -> Void
}

enum TVRepeatAction { case setA, setB, clear }

/// What the transport-bar menus show and do.
struct TVPlayerMenus {
    var quality: String
    var qualities: [(String, String)]
    var fromServer: Bool
    var repeatA: Double?
    var repeatB: Double?
    var inParty: Bool
    var chapters: [VideoChapter]
    var onQuality: (String) -> Void
    var onRepeat: (TVRepeatAction) -> Void
    var onReact: (String) -> Void
    var onLeaveParty: () -> Void

    /// Changes whenever a menu would look different.
    var signature: String {
        "\(quality)|\(qualities.map(\.0).joined(separator: ","))|\(fromServer)|\(repeatA ?? -1)|\(repeatB ?? -1)|\(inParty)"
    }
}

/// AVPlayerViewController, the native tvOS player: Siri Remote scrubbing
/// (with the server's I-frame previews), info/subtitle/audio panels,
/// frame-rate matching, Picture in Picture and custom transport-bar menus.
private struct TVPlayerHost: UIViewControllerRepresentable {
    @ObservedObject var controller: VideoPlayerController
    let media: MediaItem
    let menus: TVPlayerMenus
    let contextual: [TVContextualAction]
    var restoredViewController: AVPlayerViewController?
    /// Back (Menu) with the transport bar hidden: close the full-screen cover.
    let onClose: () -> Void

    func makeCoordinator() -> Coordinator { Coordinator() }

    func makeUIViewController(context: Context) -> AVPlayerViewController {
        let viewController = restoredViewController ?? AVPlayerViewController()
        viewController.player = controller.player
        // The TV switches to the video's frame rate (FRAME-RATE in the
        // per-quality master) instead of converting 24/25/50 fps to 60.
        viewController.appliesPreferredDisplayCriteriaAutomatically = true
        viewController.allowsPictureInPicturePlayback = true
        viewController.delegate = context.coordinator
        context.coordinator.controller = controller
        context.coordinator.media = media
        context.coordinator.onClose = onClose
        // The engine's speed list (the website's and the iPhone's).
        viewController.speeds = playerSpeeds().map { rate in
            AVPlaybackSpeed(rate: Float(rate), localizedName: rate == 1 ? "Normal" : "\(Float(rate).formatted())×")
        }
        apply(to: viewController, coordinator: context.coordinator)
        return viewController
    }

    func updateUIViewController(_ viewController: AVPlayerViewController, context: Context) {
        context.coordinator.controller = controller
        context.coordinator.media = media
        context.coordinator.onClose = onClose
        if viewController.player !== controller.player {
            viewController.player = controller.player
            controller.player?.play()
            context.coordinator.markersFor = nil
        }
        apply(to: viewController, coordinator: context.coordinator)
    }

    private func apply(to viewController: AVPlayerViewController, coordinator: Coordinator) {
        if coordinator.menuSignature != menus.signature {
            coordinator.menuSignature = menus.signature
            viewController.transportBarCustomMenuItems = buildMenus()
        }
        let ids = contextual.map(\.id).joined(separator: ",")
        if coordinator.contextualIds != ids {
            coordinator.contextualIds = ids
            viewController.contextualActions = contextual.map { item in
                UIAction(title: item.title, image: UIImage(systemName: item.systemImage)) { _ in item.action() }
            }
        }
        applyChapters(coordinator: coordinator)
    }

    /// Chapters as navigation markers: tvOS lists them in the transport
    /// bar and the remote can jump between them. Once per player item.
    private func applyChapters(coordinator: Coordinator) {
        guard !menus.chapters.isEmpty, let item = controller.player?.currentItem else { return }
        let duration = item.duration.seconds
        guard duration.isFinite, duration > 0, coordinator.markersFor !== item else { return }
        coordinator.markersFor = item
        let fitted = chaptersFit(chapters: menus.chapters, duration: duration)
        let markers: [AVTimedMetadataGroup] = fitted.enumerated().map { index, chapter in
            let end = index + 1 < fitted.count ? fitted[index + 1].start : duration
            let title = AVMutableMetadataItem()
            title.identifier = .commonIdentifierTitle
            title.value = chapter.title as NSString
            title.extendedLanguageTag = "und"
            let range = CMTimeRange(start: CMTime(seconds: chapter.start, preferredTimescale: 600), end: CMTime(seconds: max(end, chapter.start + 1), preferredTimescale: 600))
            return AVTimedMetadataGroup(items: [title], timeRange: range)
        }
        guard !markers.isEmpty else { return }
        item.navigationMarkerGroups = [AVNavigationMarkersGroup(title: nil, timedNavigationMarkers: markers)]
    }

    private func buildMenus() -> [UIMenuElement] {
        let m = menus
        let qualityActions = m.qualities.map { value, label in
            UIAction(title: label, state: (m.fromServer ? value == m.quality : TVVideoURLs.isSelected(value, saved: m.quality)) ? .on : .off) { _ in m.onQuality(value) }
        }
        var items: [UIMenuElement] = [UIMenu(title: "Quality", image: UIImage(systemName: "slider.horizontal.3"), options: [.singleSelection], children: qualityActions)]
        var repeatChildren: [UIMenuElement] = [
            UIAction(title: m.repeatA == nil ? "Set Start (A) Here" : "Move Start (A) Here", image: UIImage(systemName: "a.circle")) { _ in m.onRepeat(.setA) },
        ]
        if m.repeatA != nil {
            repeatChildren.append(UIAction(title: "Set End (B) Here", image: UIImage(systemName: "b.circle")) { _ in m.onRepeat(.setB) })
            repeatChildren.append(UIAction(title: "Stop Repeating", image: UIImage(systemName: "xmark.circle"), attributes: .destructive) { _ in m.onRepeat(.clear) })
        }
        let repeatTitle = (m.repeatA != nil && m.repeatB != nil) ? "Repeat A-B (on)" : "Repeat A-B"
        items.append(UIMenu(title: repeatTitle, image: UIImage(systemName: "repeat"), children: repeatChildren))
        if m.inParty {
            let reactions = partyReactions().map { emoji in UIAction(title: emoji) { _ in m.onReact(emoji) } }
            items.append(UIMenu(title: "Party", image: UIImage(systemName: "person.3.fill"), children: [
                UIMenu(title: "React", options: .displayInline, children: reactions),
                UIAction(title: "Leave Party", image: UIImage(systemName: "rectangle.portrait.and.arrow.right"), attributes: .destructive) { _ in m.onLeaveParty() },
            ]))
        }
        return items
    }

    final class Coordinator: NSObject, AVPlayerViewControllerDelegate {
        var menuSignature = ""
        var contextualIds = ""
        weak var markersFor: AVPlayerItem?
        var controller: VideoPlayerController?
        var media: MediaItem?
        var onClose: (() -> Void)?

        // Back (Menu) once the transport bar is hidden: AVKit asks to dismiss itself, which does
        // nothing for a player embedded in SwiftUI (Back used to leave the video playing). Close
        // the full-screen cover it sits in instead.
        func playerViewControllerShouldDismiss(_ playerViewController: AVPlayerViewController) -> Bool {
            MainActor.assumeIsolated { onClose?() }
            return false
        }

        // Picture in Picture: the session outlives this screen; closing the
        // full-screen cover is the "dismiss" AVKit asks for.
        func playerViewControllerShouldAutomaticallyDismissAtPictureInPictureStart(_ playerViewController: AVPlayerViewController) -> Bool {
            false
        }

        func playerViewControllerWillStartPictureInPicture(_ playerViewController: AVPlayerViewController) {
            guard let controller, let media else { return }
            MainActor.assumeIsolated {
                TVPictureInPicture.shared.began(.init(viewController: playerViewController, controller: controller, media: media, heat: nil))
            }
        }

        func playerViewControllerDidStopPictureInPicture(_ playerViewController: AVPlayerViewController) {
            MainActor.assumeIsolated { TVPictureInPicture.shared.stopped() }
        }

        func playerViewController(_ playerViewController: AVPlayerViewController, restoreUserInterfaceForPictureInPictureStopWithCompletionHandler completionHandler: @escaping (Bool) -> Void) {
            MainActor.assumeIsolated { TVPictureInPicture.shared.restore(completionHandler) }
        }
    }
}

// MARK: - Picture in Picture

/// Keeps a video playing in the corner after its full-screen player
/// closes, and brings it back full screen when the viewer asks.
@MainActor
final class TVPictureInPicture: ObservableObject {
    static let shared = TVPictureInPicture()

    struct Session: Identifiable {
        let viewController: AVPlayerViewController
        let controller: VideoPlayerController
        let media: MediaItem
        var heat: HeatReporter?
        var id: ObjectIdentifier { ObjectIdentifier(controller) }
    }

    /// Playing in the corner.
    @Published private(set) var active: Session?
    /// What the root view shows full screen again (the viewer asked for
    /// it back); cleared by the cover itself when it closes.
    @Published var presented: Session?
    /// Asks the screen that started Picture in Picture to close.
    @Published private(set) var closeRequest = 0
    private var restoring = false
    private var pendingCompletion: ((Bool) -> Void)?

    func owns(_ controller: VideoPlayerController) -> Bool {
        active?.controller === controller
    }

    func began(_ session: Session) {
        active = session
        closeRequest += 1
    }

    /// The closing screen's heatmap reporter carries on with the video.
    func adoptHeat(_ heat: HeatReporter?) {
        if active?.heat == nil { active?.heat = heat }
    }

    func restore(_ completion: @escaping (Bool) -> Void) {
        guard let active else { completion(false); return }
        restoring = true
        pendingCompletion = completion
        presented = active
    }

    /// The restored screen took the session over.
    func finishRestore() {
        active = nil
        restoring = false
        pendingCompletion?(true)
        pendingCompletion = nil
    }

    /// Picture in Picture closed: if it wasn't brought back, the video ends.
    func stopped() {
        guard !restoring, let session = active else { return }
        active = nil
        session.heat?.stop()
        session.controller.shutdown()
    }
}
