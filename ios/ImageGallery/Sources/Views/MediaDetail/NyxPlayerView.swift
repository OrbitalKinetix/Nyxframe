import AVFoundation
import AVKit
import Combine
import SwiftUI

/// Nyxframe's own player controls, matching the website's: a big play
/// button, a scrubber with sprite-sheet previews, ±10s and double-tap
/// skipping, a quality/speed/captions menu, picture in picture and full
/// screen. The system player renders and streams; the Rust engine (via
/// the core) supplies the scrub thumbnails, resume point and time labels.
struct NyxPlayerView: View {
    @ObservedObject var controller: VideoPlayerController
    let mediaId: Int
    var accessQuery: String = ""
    var qualityOptions: [(String, String)] = []
    var quality: String = "original"
    var onQualityChange: (String) -> Void = { _ in }
    var onExpand: (() -> Void)? = nil
    /// Full-screen presentation: bigger controls, no expand button.
    var fullscreen = false

    var body: some View {
        Group {
            if let errorMessage = controller.errorMessage {
                VStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill").font(.title2)
                    Text("Couldn't play this video").font(.subheadline.weight(.semibold))
                    Text(errorMessage).font(.caption).foregroundStyle(.white.opacity(0.7)).multilineTextAlignment(.center).padding(.horizontal, 12)
                    Button { controller.retry() } label: { Label("Try again", systemImage: "arrow.clockwise") }
                        .buttonStyle(CinemaPillStyle(prominent: true))
                }
                .foregroundStyle(.white)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Color.black)
            } else if let player = controller.player {
                PlayerStage(player: player, controller: controller, mediaId: mediaId, accessQuery: accessQuery, qualityOptions: qualityOptions, quality: quality, onQualityChange: onQualityChange, onExpand: onExpand, fullscreen: fullscreen)
            } else {
                Color.black.overlay(ProgressView().tint(.white))
            }
        }
        .onAppear { controller.startIfNeeded() }
    }
}

private struct PlayerStage: View {
    let player: AVPlayer
    @ObservedObject var controller: VideoPlayerController
    let mediaId: Int
    let accessQuery: String
    let qualityOptions: [(String, String)]
    let quality: String
    let onQualityChange: (String) -> Void
    let onExpand: (() -> Void)?
    let fullscreen: Bool

    @StateObject private var clock = PlayerClock()
    @State private var showControls = true
    @State private var hideTask: Task<Void, Never>?
    @State private var scrubbing: Double?
    @State private var thumbnails: ScrubThumbnails?
    @State private var flash: String?
    @State private var flashID = 0
    @State private var captionsOn = false
    @State private var hasCaptions = false
    @State private var speed: Float = PlaybackPreferences.speed
    @State private var pipController: AVPictureInPictureController?

    var body: some View {
        ZStack {
            Color.black
            PlayerLayerView(player: player) { layer in
                if pipController == nil, AVPictureInPictureController.isPictureInPictureSupported() {
                    pipController = AVPictureInPictureController(playerLayer: layer)
                }
            }
            // Taps: show/hide controls. Double taps on the sides skip.
            HStack(spacing: 0) {
                tapZone(skip: -10)
                tapZone(skip: 0)
                tapZone(skip: 10)
            }
            if clock.isBuffering && !clock.isPaused {
                ProgressView().controlSize(.large).tint(.white)
            }
            if let flash {
                Text(flash)
                    .font(.headline)
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .background(.black.opacity(0.65), in: Capsule())
                    .foregroundStyle(.white)
                    .transition(.opacity)
                    .id(flashID)
                    .frame(maxHeight: .infinity, alignment: .top)
                    .padding(.top, 28)
            }
            if showControls || clock.isPaused || scrubbing != nil {
                controls.transition(.opacity)
            }
        }
        .animation(.easeInOut(duration: 0.2), value: showControls)
        .animation(.easeInOut(duration: 0.2), value: clock.isPaused)
        .onAppear {
            clock.attach(player)
            player.defaultRate = speed
            if !clock.isPaused { player.rate = speed }
            poke()
        }
        .onDisappear { clock.detach() }
        .task(id: mediaId) {
            thumbnails = try? await NyxCoreBridge.shared.scrubThumbnails(mediaId: Int64(mediaId), accessQuery: accessQuery)
            let plan = await NyxCoreBridge.shared.playbackPlan(mediaId: Int64(mediaId), accessQuery: accessQuery)
            hasCaptions = plan.hasCaptions || clock.legibleOptions(player) != nil
            controller.applyServerResume(plan.startAt)
        }
    }

    private func tapZone(skip: Double) -> some View {
        Color.clear
            .contentShape(Rectangle())
            .onTapGesture(count: 2) {
                if skip != 0 { seek(by: skip) } else { onExpand?() }
            }
            .onTapGesture {
                if showControls && !clock.isPaused { showControls = false } else { poke() }
            }
    }

    // MARK: Controls

    private var controls: some View {
        ZStack {
            LinearGradient(colors: [.black.opacity(0.45), .clear, .clear, .black.opacity(0.75)], startPoint: .top, endPoint: .bottom)
                .allowsHitTesting(false)
            // Center transport.
            HStack(spacing: fullscreen ? 56 : 40) {
                circleButton("gobackward.10", size: 22) { seek(by: -10) }
                Button(action: togglePlay) {
                    Image(systemName: clock.isPaused ? "play.fill" : "pause.fill")
                        .font(.system(size: fullscreen ? 34 : 28, weight: .bold))
                        .foregroundStyle(.white)
                        .frame(width: fullscreen ? 82 : 68, height: fullscreen ? 82 : 68)
                        .background(Color.accentColor, in: Circle())
                        .shadow(color: .black.opacity(0.4), radius: 14, y: 6)
                }
                .buttonStyle(NyxPressStyle(scale: 0.92))
                .accessibilityLabel(clock.isPaused ? "Play" : "Pause")
                circleButton("goforward.10", size: 22) { seek(by: 10) }
            }
            VStack(spacing: 0) {
                HStack {
                    if let from = controller.resumedFrom {
                        HStack(spacing: 8) {
                            Text("Resumed at \(playerFormatTime(seconds: from))").font(.caption.weight(.semibold))
                            Button("Start over") { controller.startOver() }.font(.caption.weight(.bold)).foregroundStyle(Color.accentColor)
                        }
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                        .background(.black.opacity(0.6), in: Capsule())
                        .task(id: from) {
                            try? await Task.sleep(nanoseconds: 7_000_000_000)
                            controller.dismissResumeNotice()
                        }
                    }
                    Spacer()
                    menu
                }
                .padding(12)
                Spacer()
                scrubber
                HStack(spacing: 14) {
                    Text("\(playerFormatTime(seconds: scrubbing ?? clock.time)) / \(clock.duration > 0 ? playerFormatTime(seconds: clock.duration) : "--:--")")
                        .font(.caption.monospacedDigit().weight(.medium))
                    Spacer()
                    if hasCaptions {
                        iconButton(captionsOn ? "captions.bubble.fill" : "captions.bubble") { toggleCaptions() }
                    }
                    if pipController != nil {
                        iconButton("pip.enter") { pipController?.startPictureInPicture() }
                    }
                    if let onExpand, !fullscreen {
                        iconButton("arrow.up.left.and.arrow.down.right") { onExpand() }
                    }
                }
                .padding(.horizontal, 14)
                .padding(.bottom, fullscreen ? 18 : 10)
            }
        }
        .foregroundStyle(.white)
    }

    private var menu: some View {
        Menu {
            if !qualityOptions.isEmpty {
                Section("Quality") {
                    ForEach(qualityOptions, id: \.0) { option in
                        Button { onQualityChange(option.0) } label: {
                            if option.0 == quality { Label(option.1, systemImage: "checkmark") } else { Text(option.1) }
                        }
                    }
                }
            }
            Section("Speed") {
                ForEach([Float(0.5), 0.75, 1, 1.25, 1.5, 2], id: \.self) { s in
                    Button { setSpeed(s) } label: {
                        let label = s == 1 ? "Normal" : "\(s.formatted())×"
                        if s == speed { Label(label, systemImage: "checkmark") } else { Text(label) }
                    }
                }
            }
        } label: {
            Image(systemName: "gearshape.fill")
                .font(.system(size: 16, weight: .semibold))
                .frame(width: 36, height: 36)
                .background(.black.opacity(0.45), in: Circle())
        }
        .accessibilityLabel("Playback settings")
    }

    private var scrubber: some View {
        GeometryReader { geo in
            let width = geo.size.width
            let progress = clock.duration > 0 ? (scrubbing ?? clock.time) / clock.duration : 0
            let buffered = clock.duration > 0 ? clock.buffered / clock.duration : 0
            ZStack(alignment: .leading) {
                Capsule().fill(.white.opacity(0.25)).frame(height: scrubbing == nil ? 4 : 7)
                Capsule().fill(.white.opacity(0.4)).frame(width: width * min(1, buffered), height: scrubbing == nil ? 4 : 7)
                Capsule().fill(Color.accentColor).frame(width: width * min(1, progress), height: scrubbing == nil ? 4 : 7)
                Circle().fill(Color.accentColor)
                    .frame(width: scrubbing == nil ? 13 : 18, height: scrubbing == nil ? 13 : 18)
                    .offset(x: width * min(1, progress) - (scrubbing == nil ? 6.5 : 9))
                if let t = scrubbing {
                    preview(at: t)
                        .position(x: min(max(84, width * progress), width - 84), y: -62)
                }
            }
            .frame(height: 28)
            .contentShape(Rectangle())
            .gesture(
                DragGesture(minimumDistance: 0)
                    .onChanged { g in
                        hideTask?.cancel()
                        scrubbing = max(0, min(1, g.location.x / width)) * clock.duration
                    }
                    .onEnded { g in
                        let t = max(0, min(1, g.location.x / width)) * clock.duration
                        player.seek(to: CMTime(seconds: t, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: CMTime(seconds: 0.5, preferredTimescale: 600))
                        scrubbing = nil
                        poke()
                    }
            )
        }
        .frame(height: 28)
        .padding(.horizontal, 14)
        .accessibilityElement()
        .accessibilityLabel("Position")
        .accessibilityValue(playerFormatTime(seconds: clock.time))
        .accessibilityAdjustableAction { dir in seek(by: dir == .increment ? 10 : -10) }
    }

    @ViewBuilder
    private func preview(at t: Double) -> some View {
        VStack(spacing: 4) {
            if let rect = thumbnails?.at(seconds: t) {
                SpriteThumb(rect: rect)
                    .frame(width: CGFloat(rect.width), height: CGFloat(rect.height))
                    .clipShape(RoundedRectangle(cornerRadius: 6, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(.white.opacity(0.9), lineWidth: 2))
            }
            Text(playerFormatTime(seconds: t))
                .font(.caption.monospacedDigit().weight(.bold))
                .padding(.horizontal, 7)
                .padding(.vertical, 2)
                .background(.black.opacity(0.75), in: Capsule())
        }
        .allowsHitTesting(false)
    }

    private func circleButton(_ icon: String, size: CGFloat, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: size, weight: .semibold))
                .frame(width: 48, height: 48)
                .background(.black.opacity(0.35), in: Circle())
        }
        .buttonStyle(NyxPressStyle(scale: 0.9))
    }

    private func iconButton(_ icon: String, action: @escaping () -> Void) -> some View {
        Button(action: { action(); poke() }) {
            Image(systemName: icon).font(.system(size: 17, weight: .semibold)).frame(width: 34, height: 34)
        }
    }

    // MARK: Actions

    private func togglePlay() {
        if clock.isPaused {
            if clock.duration > 0, clock.time >= clock.duration - 0.5 { player.seek(to: .zero) }
            player.playImmediately(atRate: speed)
        } else {
            player.pause()
        }
        poke()
    }

    private func seek(by seconds: Double) {
        let target = max(0, min(clock.duration > 0 ? clock.duration - 0.5 : .greatestFiniteMagnitude, clock.time + seconds))
        player.seek(to: CMTime(seconds: target, preferredTimescale: 600))
        show(flash: seconds > 0 ? "+\(Int(seconds))s" : "\(Int(seconds))s")
        Haptics.light()
        poke()
    }

    private func setSpeed(_ s: Float) {
        speed = s
        PlaybackPreferences.speed = s
        player.defaultRate = s
        if !clock.isPaused { player.rate = s }
        show(flash: s == 1 ? "Normal speed" : "\(s.formatted())×")
    }

    private func toggleCaptions() {
        guard let item = player.currentItem, let (group, option) = clock.legibleOptions(player) else { return }
        captionsOn.toggle()
        item.select(captionsOn ? option : nil, in: group)
        show(flash: captionsOn ? "Captions on" : "Captions off")
    }

    private func show(flash text: String) {
        flashID += 1
        let id = flashID
        withAnimation { flash = text }
        Task {
            try? await Task.sleep(nanoseconds: 800_000_000)
            if flashID == id { withAnimation { flash = nil } }
        }
    }

    /// Show the controls, then hide them after a few seconds of playback.
    private func poke() {
        showControls = true
        hideTask?.cancel()
        hideTask = Task {
            try? await Task.sleep(nanoseconds: 3_000_000_000)
            guard !Task.isCancelled, !clock.isPaused, scrubbing == nil else { return }
            showControls = false
        }
    }
}

/// One cell of the sprite sheet.
private struct SpriteThumb: View {
    let rect: ThumbRect

    var body: some View {
        if let url = URL(string: rect.url) {
            CachedAsyncImage(url: url) { phase in
                if case .success(let image) = phase {
                    image
                        .resizable()
                        .fixedSize()
                        .offset(x: -CGFloat(rect.x), y: -CGFloat(rect.y))
                        .frame(width: CGFloat(rect.width), height: CGFloat(rect.height), alignment: .topLeading)
                } else {
                    Color.black
                }
            }
        }
    }
}

/// Time, duration, buffer and play state of an AVPlayer, published for
/// SwiftUI.
@MainActor
final class PlayerClock: ObservableObject {
    @Published var time: Double = 0
    @Published var duration: Double = 0
    @Published var buffered: Double = 0
    @Published var isPaused = true
    @Published var isBuffering = false

    private weak var player: AVPlayer?
    private var token: Any?
    private var bag = Set<AnyCancellable>()

    func attach(_ player: AVPlayer) {
        detach()
        self.player = player
        token = player.addPeriodicTimeObserver(forInterval: CMTime(seconds: 0.25, preferredTimescale: 600), queue: .main) { [weak self] t in
            Task { @MainActor in self?.tick(t.seconds) }
        }
        player.publisher(for: \.timeControlStatus).receive(on: RunLoop.main).sink { [weak self] status in
            self?.isPaused = status == .paused
            self?.isBuffering = status == .waitingToPlayAtSpecifiedRate
        }.store(in: &bag)
        tick(player.currentTime().seconds)
    }

    func detach() {
        if let token, let player { player.removeTimeObserver(token) }
        token = nil
        bag.removeAll()
    }

    private func tick(_ seconds: Double) {
        guard let item = player?.currentItem else { return }
        if seconds.isFinite { time = seconds }
        let d = item.duration.seconds
        if d.isFinite, d > 0 { duration = d }
        buffered = item.loadedTimeRanges.map { $0.timeRangeValue }.filter { $0.start.seconds <= time + 1 }.map { ($0.start + $0.duration).seconds }.max() ?? 0
    }

    /// The captions group and its first option, when the stream has one.
    func legibleOptions(_ player: AVPlayer) -> (AVMediaSelectionGroup, AVMediaSelectionOption)? {
        guard let asset = player.currentItem?.asset,
              let group = asset.mediaSelectionGroup(forMediaCharacteristic: .legible),
              let option = group.options.first(where: { !$0.hasMediaCharacteristic(.containsOnlyForcedSubtitles) }) else { return nil }
        return (group, option)
    }
}

/// An AVPlayerLayer as a SwiftUI view (no system controls).
struct PlayerLayerView: UIViewRepresentable {
    let player: AVPlayer
    var onLayer: (AVPlayerLayer) -> Void = { _ in }

    final class LayerView: UIView {
        override static var layerClass: AnyClass { AVPlayerLayer.self }
        var playerLayer: AVPlayerLayer { layer as! AVPlayerLayer }
    }

    func makeUIView(context: Context) -> LayerView {
        let v = LayerView()
        v.backgroundColor = .black
        v.playerLayer.videoGravity = .resizeAspect
        v.playerLayer.player = player
        DispatchQueue.main.async { onLayer(v.playerLayer) }
        return v
    }

    func updateUIView(_ v: LayerView, context: Context) {
        if v.playerLayer.player !== player { v.playerLayer.player = player }
    }
}
