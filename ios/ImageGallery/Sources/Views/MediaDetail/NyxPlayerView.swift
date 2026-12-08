import AVFoundation
import AVKit
import Combine
import CoreMedia
import SwiftUI

/// Nyxframe's own player controls, matching the website's: a big play
/// button, a scrubber with sprite-sheet previews and chapter breaks, ±10s
/// and growing double-tap skips, press-and-hold 2x, frame steps while
/// paused, A-B repeat, a quality (Auto + the server's renditions) / speed /
/// caption-size menu, picture in picture and full screen. The system player renders and streams; the Rust engine (via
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
    /// Heatmap, comment moments (from the Rust core's `nocturneExtras`).
    var nocturne: NocturneExtras? = nil
    /// "Make a clip…" (position, duration) and "Watch party" (position).
    var onClip: ((Double, Double) -> Void)? = nil
    var onParty: ((Double) -> Void)? = nil

    var body: some View {
        Group {
            if let errorMessage = controller.errorMessage {
                VStack(spacing: 10) {
                    Image(systemName: "exclamationmark.triangle.fill").font(.title2).foregroundStyle(Nyx.ember).nyxGlow(Nyx.ember, radius: 10)
                    Text("Couldn't play this video").font(Nyx.display(19))
                    Text(errorMessage).font(.caption).foregroundStyle(.white.opacity(0.7)).multilineTextAlignment(.center).padding(.horizontal, 12)
                    Button { controller.retry() } label: { Label("Try again", systemImage: "arrow.clockwise") }
                        .buttonStyle(CinemaPillStyle(prominent: true))
                }
                .foregroundStyle(.white)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .background(Color.black)
            } else if let player = controller.player {
                PlayerStage(player: player, controller: controller, mediaId: mediaId, accessQuery: accessQuery, qualityOptions: qualityOptions, quality: quality, onQualityChange: onQualityChange, onExpand: onExpand, fullscreen: fullscreen, nocturne: nocturne, onClip: onClip, onParty: onParty)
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
    var nocturne: NocturneExtras? = nil
    var onClip: ((Double, Double) -> Void)? = nil
    var onParty: ((Double) -> Void)? = nil

    @StateObject private var clock = PlayerClock()
    @State private var heat: HeatReporter?
    @State private var showControls = true
    @State private var hideTask: Task<Void, Never>?
    @State private var scrubbing: Double?
    @State private var thumbnails: ScrubThumbnails?
    @State private var flash: String?
    @State private var flashID = 0
    @State private var captionsOn = false
    @State private var hasCaptions = false
    @State private var speed: Float = PlaybackPreferences.speed
    @State private var captionSize = PlaybackPreferences.captionSize
    @State private var pipController: AVPictureInPictureController?
    /// Renditions the server offers for this video (from its master
    /// playlist), as (key, label). Empty until the plan arrives.
    @State private var serverQualities: [(String, String)] = []
    @State private var chapters: [VideoChapter] = []
    @State private var endCards: [EndCard] = []
    @State private var endCardsClosed = false
    /// Press-and-hold fast forward is on (the speed to go back to).
    @State private var holdingFrom: Float?
    /// Quick repeated double taps skip further each time.
    @State private var skipRepeats: UInt32 = 0
    @State private var skipTotal: Double = 0
    @State private var lastSkip: (at: Date, dir: Double) = (.distantPast, 0)
    /// A-B repeat: loop start and end.
    @State private var loopA: Double?
    @State private var loopB: Double?
    /// Watching (rust/core watching.rs): skips, smart speed, even volume, notes.
    @State private var watch: WatchSession?
    @State private var skipLabel: String?
    @State private var undoTo: Double?
    @State private var smartOn = WatchingPreferences.smartSpeed
    @State private var evenOn = WatchingPreferences.evenVolume
    @State private var audioOnly = false
    @State private var showTranscript = false
    @State private var notes: [WatchNote] = []
    @Environment(\.openURL) private var openURL

    /// The chapters that fit this video's length.
    private var fittedChapters: [VideoChapter] {
        clock.duration > 0 ? chaptersFit(chapters: chapters, duration: clock.duration) : chapters
    }

    private var currentChapter: VideoChapter? {
        let list = fittedChapters
        guard let i = chapterIndexAt(chapters: list, time: scrubbing ?? clock.time), Int(i) < list.count else { return nil }
        return list[Int(i)]
    }

    /// Auto plus every rendition the server lists; the passed-in list
    /// until the plan has loaded.
    private var menuQualities: [(String, String)] {
        serverQualities.isEmpty ? qualityOptions : [("auto", "Auto")] + serverQualities
    }

    var body: some View {
        ZStack {
            Color.black
            PlayerLayerView(player: player) { layer in
                if pipController == nil, AVPictureInPictureController.isPictureInPictureSupported() {
                    pipController = AVPictureInPictureController(playerLayer: layer)
                }
            }
            NyxPlayerMark(scale: fullscreen ? 1.2 : 1)
            // Taps: show/hide controls. Double taps on the sides skip.
            // Press and hold anywhere: 2x until you let go.
            HStack(spacing: 0) {
                tapZone(skip: -1)
                tapZone(skip: 0)
                tapZone(skip: 1)
            }
            if !endCards.isEmpty, !endCardsClosed {
                let up = endCardsVisible(cards: endCards, t: clock.time, duration: clock.duration, ended: clock.duration > 0 && clock.time >= clock.duration - 0.5)
                if !up.isEmpty {
                    EndCardsLayer(cards: endCards, visible: up, videoSize: player.currentItem?.presentationSize ?? .zero) { endCardsClosed = true }
                        .transition(.opacity)
                }
            }
            if clock.isBuffering && !clock.isPaused {
                ProgressView().controlSize(.large).tint(.white)
            }
            if let skipLabel, holdingFrom == nil {
                Button { pressSkip() } label: { Text(skipLabel).font(.subheadline.weight(.bold)) }
                    .buttonStyle(CinemaPillStyle(prominent: true))
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomTrailing)
                    .padding(.trailing, 16).padding(.bottom, fullscreen ? 96 : 64)
                    .transition(.opacity)
            }
            if let undo = undoTo {
                Button { seek(to: undo, label: "Back"); undoTo = nil } label: { Label("Undo skip", systemImage: "arrow.uturn.backward") }
                    .buttonStyle(CinemaPillStyle(prominent: false))
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading)
                    .padding(.leading, 16).padding(.bottom, fullscreen ? 96 : 64)
                    .transition(.opacity)
            }
            if let flash {
                Text(flash)
                    .font(Nyx.mono(13, weight: .bold))
                    .padding(.horizontal, 16)
                    .padding(.vertical, 8)
                    .background(.black.opacity(0.65), in: Capsule())
                    .foregroundStyle(.white)
                    .transition(.opacity)
                    .id(flashID)
                    .frame(maxHeight: .infinity, alignment: .top)
                    .padding(.top, 28)
            }
            if holdingFrom != nil {
                Label("\(Float(playerHoldSpeed()).formatted())×", systemImage: "forward.fill")
                    .font(.subheadline.weight(.bold))
                    .padding(.horizontal, 14)
                    .padding(.vertical, 7)
                    .background(.black.opacity(0.65), in: Capsule())
                    .foregroundStyle(.white)
                    .frame(maxHeight: .infinity, alignment: .top)
                    .padding(.top, 14)
                    .transition(.opacity)
            }
            if (showControls || clock.isPaused || scrubbing != nil) && holdingFrom == nil {
                controls.transition(.opacity)
            }
        }
        .animation(.easeInOut(duration: 0.2), value: showControls)
        .animation(.easeInOut(duration: 0.2), value: clock.isPaused)
        .animation(.easeInOut(duration: 0.15), value: holdingFrom != nil)
        .onAppear {
            clock.attach(player)
            if heat == nil { heat = HeatReporter(mediaId: mediaId) }
            heat?.start()
            player.defaultRate = speed
            if !clock.isPaused { player.rate = speed }
            applyCaptionSize()
            poke()
        }
        .onDisappear {
            clock.detach()
            heat?.stop()
        }
        .onReceive(player.publisher(for: \.currentItem)) { _ in applyCaptionSize() }
        .sheet(isPresented: $showTranscript) {
            TranscriptSheet(mediaId: mediaId, accessQuery: accessQuery, time: clock.time) { t in seek(to: t, label: playerFormatTime(seconds: t)) }
        }
        .onChange(of: clock.time) { t in
            heat?.tick(position: t, duration: clock.duration, playing: !clock.isPaused)
            if !clock.isPaused, scrubbing == nil { watchTick(t) }
            // A-B repeat: back to the start once the playhead passes B.
            if let a = loopA, let b = loopB, scrubbing == nil, let jump = playerAbJump(position: t, a: a, b: b) {
                player.seek(to: CMTime(seconds: jump, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: CMTime(seconds: 0.1, preferredTimescale: 600))
            }
        }
        .onChange(of: currentChapter?.title) { title in
            NowPlayingCenter.shared.setChapter(owner: controller, title: title)
        }
        .task(id: mediaId) {
            thumbnails = try? await NyxCoreBridge.shared.scrubThumbnails(mediaId: Int64(mediaId), accessQuery: accessQuery)
            let plan = await NyxCoreBridge.shared.playbackPlan(mediaId: Int64(mediaId), accessQuery: accessQuery)
            hasCaptions = plan.hasCaptions || clock.legibleOptions(player) != nil
            serverQualities = plan.qualities.map { ($0.key, $0.name) }
            chapters = plan.chapters
            endCards = plan.endCards
            controller.applyServerResume(plan.startAt)
            // Data saver: 360p at most on cellular / Low Data Mode.
            if WatchingPreferences.dataSaver {
                player.currentItem?.preferredMaximumResolutionForExpensiveNetworks = CGSize(width: 640, height: 360)
            }
            let w = await NyxCoreBridge.shared.watchSession(mediaId: Int64(mediaId), accessQuery: accessQuery, sponsorAuto: WatchingPreferences.skipSponsors, smartSpeed: smartOn, binge: WatchingPreferences.binge)
            watch = w
            notes = w.notes()
            player.volume = w.volume(even: evenOn)
        }
    }

    private func tapZone(skip direction: Double) -> some View {
        Color.clear
            .contentShape(Rectangle())
            .onTapGesture(count: 2) {
                if direction != 0 { doubleTapSkip(direction) } else { onExpand?() }
            }
            .onTapGesture {
                if showControls && !clock.isPaused { showControls = false } else { poke() }
            }
            .onLongPressGesture(minimumDuration: 0.4, maximumDistance: 24, perform: startHold, onPressingChanged: { pressing in
                if !pressing { endHold() }
            })
    }

    // MARK: Controls

    private var controls: some View {
        ZStack {
            LinearGradient(colors: [.black.opacity(0.45), .clear, .clear, .black.opacity(0.75)], startPoint: .top, endPoint: .bottom)
                .allowsHitTesting(false)
            // Center transport. Paused: frame-by-frame steps beside it.
            HStack(spacing: fullscreen ? 44 : 28) {
                if clock.isPaused {
                    circleButton("backward.frame.fill", size: 18) { stepFrame(-1) }
                        .accessibilityLabel("Previous frame")
                }
                circleButton("gobackward.10", size: 22) { seek(by: -10) }
                Button(action: togglePlay) {
                    Image(systemName: clock.isPaused ? "play.fill" : "pause.fill")
                        .font(.system(size: fullscreen ? 34 : 28, weight: .bold))
                        .foregroundStyle(.white)
                        .frame(width: fullscreen ? 82 : 68, height: fullscreen ? 82 : 68)
                        .background(Circle().fill(Nyx.neon()))
                        .overlay(Circle().strokeBorder(Color.white.opacity(0.3), lineWidth: 1))
                        .nyxGlow(.accentColor, radius: 18)
                }
                .buttonStyle(NyxPressStyle(scale: 0.92))
                .accessibilityLabel(clock.isPaused ? "Play" : "Pause")
                circleButton("goforward.10", size: 22) { seek(by: 10) }
                if clock.isPaused {
                    circleButton("forward.frame.fill", size: 18) { stepFrame(1) }
                        .accessibilityLabel("Next frame")
                }
            }
            VStack(spacing: 0) {
                HStack(spacing: 8) {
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
                    if loopA != nil {
                        Button { clearLoop() } label: {
                            Label(loopB == nil ? "Loop from \(playerFormatTime(seconds: loopA ?? 0))…" : "Looping \(playerFormatTime(seconds: loopA ?? 0))–\(playerFormatTime(seconds: loopB ?? 0))", systemImage: "repeat")
                                .font(.caption.weight(.semibold))
                                .padding(.horizontal, 10)
                                .padding(.vertical, 6)
                                .background(Capsule().fill(Nyx.neon()))
                        }
                        .accessibilityHint("Stops repeating")
                    }
                    Spacer()
                    menu
                }
                .padding(12)
                Spacer()
                scrubber
                HStack(spacing: 14) {
                    Text("\(playerFormatTime(seconds: scrubbing ?? clock.time)) / \(clock.duration > 0 ? playerFormatTime(seconds: clock.duration) : "--:--")")
                        .font(Nyx.mono(11, weight: .semibold))
                        .layoutPriority(1)
                    if let chapter = currentChapter {
                        chapterMenu(current: chapter)
                    }
                    Spacer(minLength: 0)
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

    /// "· Chapter name ›": the chapter list, plus previous/next.
    private func chapterMenu(current: VideoChapter) -> some View {
        Menu {
            Section {
                Button { jumpChapter(-1) } label: { Label("Previous chapter", systemImage: "backward.end.fill") }
                Button { jumpChapter(1) } label: { Label("Next chapter", systemImage: "forward.end.fill") }
                    .disabled(chapterNextStart(chapters: fittedChapters, time: clock.time) == nil)
            }
            Section("Chapters") {
                ForEach(Array(fittedChapters.enumerated()), id: \.offset) { _, chapter in
                    Button { seek(to: chapter.start, label: chapter.title) } label: {
                        let text = "\(playerFormatTime(seconds: chapter.start))  \(chapter.title)"
                        if chapter == current { Label(text, systemImage: "checkmark") } else { Text(text) }
                    }
                }
            }
        } label: {
            HStack(spacing: 3) {
                Text("·")
                Text(current.title).lineLimit(1)
                Image(systemName: "chevron.right").font(.caption2.weight(.bold))
            }
            .font(.caption.weight(.semibold))
            .foregroundStyle(.white.opacity(0.9))
        }
        .accessibilityLabel("Chapter: \(current.title)")
    }

    private var menu: some View {
        Menu {
            if !menuQualities.isEmpty {
                Section("Quality") {
                    ForEach(menuQualities, id: \.0) { option in
                        Button { onQualityChange(option.0) } label: {
                            if option.0 == quality { Label(option.1, systemImage: "checkmark") } else { Text(option.1) }
                        }
                    }
                }
            }
            Section("Speed") {
                ForEach(playerSpeeds().map { Float($0) }, id: \.self) { s in
                    Button { setSpeed(s) } label: {
                        let label = s == 1 ? "Normal" : "\(s.formatted())×"
                        if s == speed { Label(label, systemImage: "checkmark") } else { Text(label) }
                    }
                }
            }
            if hasCaptions {
                Section("Caption size") {
                    ForEach([("s", "Small"), ("m", "Normal"), ("l", "Large"), ("xl", "Huge")], id: \.0) { option in
                        Button { setCaptionSize(option.0) } label: {
                            if option.0 == captionSize { Label(option.1, systemImage: "checkmark") } else { Text(option.1) }
                        }
                    }
                }
            }
            if onClip != nil || onParty != nil {
                Section("Share") {
                    if let onClip { Button { onClip(clock.time, clock.duration) } label: { Label("Make a clip…", systemImage: "scissors") } }
                    if let onParty { Button { onParty(clock.time) } label: { Label("Watch party", systemImage: "person.3.fill") } }
                }
            }
            Section("Watching") {
                Toggle(isOn: Binding(get: { smartOn }, set: { setSmart($0) })) { Label("Smart speed", systemImage: "hare") }
                Toggle(isOn: Binding(get: { evenOn }, set: { setEven($0) })) { Label("Even volume", systemImage: "speaker.wave.2") }
                if watch?.audioOnlyUrl() != nil {
                    Toggle(isOn: Binding(get: { audioOnly }, set: { setAudioOnly($0) })) { Label("Audio only", systemImage: "headphones") }
                }
                if watch?.hasTranscript() == true {
                    Button { showTranscript = true } label: { Label("Transcript & find", systemImage: "text.magnifyingglass") }
                }
                Button { addNote() } label: { Label("Add a note here", systemImage: "note.text.badge.plus") }
            }
            Section {
                Button { loopStep() } label: {
                    if loopA == nil {
                        Label("Repeat from here (A)", systemImage: "repeat")
                    } else if loopB == nil {
                        Label("Repeat until here (B)", systemImage: "repeat.1")
                    } else {
                        Label("Stop repeating", systemImage: "xmark")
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
            let barHeight: CGFloat = scrubbing == nil ? 4 : 7
            ZStack(alignment: .leading) {
                // The replay heatmap glows above the bar.
                if let values = nocturne?.heat, !values.isEmpty {
                    HeatGlow(values: values).frame(height: 24).offset(y: -18)
                }
                Capsule().fill(.white.opacity(0.25)).frame(height: barHeight)
                Capsule().fill(.white.opacity(0.4)).frame(width: width * min(1, buffered), height: barHeight)
                Capsule().fill(Nyx.neon()).frame(width: width * min(1, progress), height: barHeight)
                    .shadow(color: Color.accentColor.opacity(0.7), radius: 6)
                // The A-B loop.
                if clock.duration > 0, let a = loopA {
                    let b = loopB ?? clock.time
                    Rectangle().fill(Nyx.cyan.opacity(0.55))
                        .frame(width: max(2, width * max(0, b - a) / clock.duration), height: barHeight)
                        .offset(x: width * a / clock.duration)
                }
                // Chapter breaks: small gaps in the bar.
                if clock.duration > 0 {
                    ForEach(Array(fittedChapters.dropFirst().enumerated()), id: \.offset) { _, chapter in
                        Rectangle().fill(Color.black.opacity(0.85))
                            .frame(width: 2, height: barHeight)
                            .offset(x: width * chapter.start / clock.duration - 1)
                    }
                }
                // Skippable parts and the viewer's notes.
                if clock.duration > 0, let segs = watch?.segments() {
                    ForEach(Array(segs.enumerated()), id: \.offset) { _, g in
                        Rectangle().fill(g.autoSkip ? Color.green.opacity(0.8) : Color.white.opacity(0.45))
                            .frame(width: max(2, width * (g.end - g.start) / clock.duration), height: 3)
                            .offset(x: width * g.start / clock.duration)
                    }
                }
                if clock.duration > 0 {
                    ForEach(notes, id: \.id) { n in
                        Capsule().fill(Color.yellow).frame(width: 4, height: 12)
                            .offset(x: width * n.at / clock.duration - 2, y: -8)
                    }
                }
                // Times people mention in the comments.
                if let moments = nocturne?.moments, !moments.isEmpty, scrubbing == nil {
                    MomentDots(moments: moments, duration: clock.duration) { m in
                        seek(to: m.start, label: m.text.isEmpty ? playerFormatTime(seconds: m.start) : "💬 \(m.text)")
                    }
                    .frame(height: 14)
                    .offset(y: -11)
                }
                Circle().fill(Color.white)
                    .overlay(Circle().strokeBorder(Color.accentColor, lineWidth: 2.5))
                    .shadow(color: Color.accentColor.opacity(0.9), radius: 8)
                    .frame(width: scrubbing == nil ? 14 : 19, height: scrubbing == nil ? 14 : 19)
                    .offset(x: width * min(1, progress) - (scrubbing == nil ? 6.5 : 9))
                if let t = scrubbing {
                    preview(at: t)
                        .position(x: min(max(84, width * progress), width - 84), y: -70)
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
                    .overlay(RoundedRectangle(cornerRadius: 6, style: .continuous).strokeBorder(Nyx.neon(), lineWidth: 2))
                    .shadow(color: Color.accentColor.opacity(0.6), radius: 10)
            }
            if let chapter = currentChapter {
                Text(chapter.title)
                    .font(.caption2.weight(.semibold))
                    .lineLimit(1)
                    .frame(maxWidth: 160)
                    .shadow(color: .black, radius: 3)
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
                .background(Circle().fill(Nyx.skyTop.opacity(0.45)))
                .overlay(Circle().strokeBorder(Color.white.opacity(0.16)))
        }
        .buttonStyle(NyxPressStyle(scale: 0.9))
    }

    private func iconButton(_ icon: String, action: @escaping () -> Void) -> some View {
        Button(action: { action(); poke() }) {
            Image(systemName: icon).font(.system(size: 17, weight: .semibold)).frame(width: 34, height: 34)
        }
    }

    // MARK: Actions

    // MARK: watching (decisions in the Rust core)

    private func watchTick(_ t: Double) {
        guard let w = watch else { return }
        let a = w.tick(t: t, nextIsEpisode: w.series()?.nextId != nil)
        if let to = a.seekTo {
            player.seek(to: CMTime(seconds: to, preferredTimescale: 600))
            undoTo = a.undoTo
            if let toast = a.toast { show(flash: toast) }
            Task { try? await Task.sleep(nanoseconds: 6_000_000_000); undoTo = nil }
        }
        if a.playNext, let next = w.series()?.nextId, let url = URL(string: "nyxframe://media/\(next)") {
            show(flash: "Next episode…")
            openURL(url)
        }
        if skipLabel != a.skipLabel { skipLabel = a.skipLabel }
        if holdingFrom == nil {
            let want = speed * Float(a.rateFactor)
            if abs(player.rate - want) > 0.01 { player.rate = want }
        }
    }

    private func pressSkip() {
        guard let w = watch else { return }
        let r = w.skipNow(t: clock.time, hasNext: w.series()?.nextId != nil)
        if r.playNext, let next = w.series()?.nextId, let url = URL(string: "nyxframe://media/\(next)") {
            openURL(url)
        } else if let to = r.seekTo {
            player.seek(to: CMTime(seconds: to, preferredTimescale: 600))
        }
        skipLabel = nil
    }

    private func setSmart(_ on: Bool) {
        smartOn = on
        WatchingPreferences.smartSpeed = on
        Task { watch = await NyxCoreBridge.shared.watchSession(mediaId: Int64(mediaId), accessQuery: accessQuery, sponsorAuto: WatchingPreferences.skipSponsors, smartSpeed: on, binge: WatchingPreferences.binge) }
        if !on, holdingFrom == nil, !clock.isPaused { player.rate = speed }
        if on, let saved = watch?.savedSeconds(), saved >= 1 { show(flash: "Smart speed saved \(Int(saved))s") }
    }

    private func setEven(_ on: Bool) {
        evenOn = on
        WatchingPreferences.evenVolume = on
        player.volume = watch?.volume(even: on) ?? 1
    }

    private func setAudioOnly(_ on: Bool) {
        audioOnly = on
        if on, let s = watch?.audioOnlyUrl(), let url = URL(string: s) {
            controller.setURL(url, quality: "audio")
            show(flash: "Audio only")
        } else {
            onQualityChange(quality)
        }
    }

    private func addNote() {
        let at = clock.time
        Task {
            if let n = try? await NyxCoreBridge.shared.addNote(mediaId: Int64(mediaId), at: at, label: "") {
                notes.append(n)
                show(flash: "Note at \(playerFormatTime(seconds: at))")
            }
        }
    }

    private func togglePlay() {
        if clock.isPaused {
            if clock.duration > 0, clock.time >= clock.duration - 0.5 { player.seek(to: .zero) }
            player.playImmediately(atRate: speed)
        } else {
            player.pause()
        }
        poke()
    }

    private func seek(by seconds: Double, label: String? = nil) {
        let target = max(0, min(clock.duration > 0 ? clock.duration - 0.5 : .greatestFiniteMagnitude, clock.time + seconds))
        player.seek(to: CMTime(seconds: target, preferredTimescale: 600))
        show(flash: label ?? (seconds > 0 ? "+\(Int(seconds))s" : "\(Int(seconds))s"))
        Haptics.light()
        poke()
    }

    private func seek(to seconds: Double, label: String) {
        player.seek(to: CMTime(seconds: seconds, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: CMTime(seconds: 0.25, preferredTimescale: 600))
        show(flash: label)
        poke()
    }

    /// Double tap on a side: 10 s, then further with each quick repeat
    /// (the engine's skip lengths, same as the website's J / L keys).
    private func doubleTapSkip(_ direction: Double) {
        let now = Date()
        if now.timeIntervalSince(lastSkip.at) < 1.2 && lastSkip.dir == direction {
            skipRepeats += 1
        } else {
            skipRepeats = 0
            skipTotal = 0
        }
        lastSkip = (now, direction)
        let amount = playerSkipAmount(repeats: skipRepeats)
        skipTotal += amount
        seek(by: amount * direction, label: direction > 0 ? "+\(Int(skipTotal))s" : "-\(Int(skipTotal))s")
    }

    private func jumpChapter(_ direction: Int) {
        let list = fittedChapters
        let target = direction > 0 ? chapterNextStart(chapters: list, time: clock.time) : chapterPreviousStart(chapters: list, time: clock.time)
        guard let target else { return }
        let title = list.last(where: { $0.start <= target + 0.01 })?.title ?? ""
        seek(to: target, label: title)
    }

    private func startHold() {
        guard !clock.isPaused, holdingFrom == nil else { return }
        holdingFrom = player.rate
        player.rate = Float(playerHoldSpeed())
        Haptics.light()
    }

    private func endHold() {
        guard let rate = holdingFrom else { return }
        holdingFrom = nil
        if !clock.isPaused { player.rate = rate > 0 ? rate : speed }
    }

    /// The playing video's frame rate, 0 when unknown. AVPlayer reports it
    /// per track (HLS included); Rust snaps it to the usual rates.
    private var videoFrameRate: Double {
        let track = player.currentItem?.tracks.first { $0.assetTrack?.mediaType == .video }
        let rate = Double(track?.currentVideoFrameRate ?? 0)
        return rate > 0 ? playerEstimateFps(frames: rate * 10, seconds: 10) : 0
    }

    /// One frame back or forward while paused.
    private func stepFrame(_ direction: Int) {
        if let item = player.currentItem, direction > 0 ? item.canStepForward : item.canStepBackward {
            item.step(byCount: direction)
        } else {
            let frame = playerFrameSeconds(fps: videoFrameRate)
            let target = max(0, clock.time + Double(direction) * frame)
            player.seek(to: CMTime(seconds: target, preferredTimescale: 600), toleranceBefore: .zero, toleranceAfter: .zero)
        }
        show(flash: direction > 0 ? "Next frame" : "Previous frame")
        poke()
    }

    /// A, then B, then off.
    private func loopStep() {
        if loopA == nil {
            loopA = clock.time
            show(flash: "Loop start set")
        } else if loopB == nil {
            let a = loopA ?? 0
            if clock.time - a >= 0.5 {
                loopB = clock.time
                show(flash: "Repeating \(playerFormatTime(seconds: a))–\(playerFormatTime(seconds: clock.time))")
            } else {
                show(flash: "Play a little further first")
            }
        } else {
            clearLoop()
        }
    }

    private func clearLoop() {
        loopA = nil
        loopB = nil
        show(flash: "Repeat off")
    }

    private func setSpeed(_ s: Float) {
        speed = s
        PlaybackPreferences.speed = s
        player.defaultRate = s
        if !clock.isPaused { player.rate = s }
        show(flash: s == 1 ? "Normal speed" : "\(s.formatted())×")
    }

    private func setCaptionSize(_ size: String) {
        captionSize = size
        PlaybackPreferences.captionSize = size
        applyCaptionSize()
        if !captionsOn { toggleCaptions() }
    }

    /// Caption text size, as a percentage of the normal size.
    private func applyCaptionSize() {
        guard let item = player.currentItem else { return }
        let percent: Int = ["s": 75, "l": 140, "xl": 185][captionSize] ?? 100
        if percent == 100 {
            item.textStyleRules = nil
        } else if let rule = AVTextStyleRule(textMarkupAttributes: [kCMTextMarkupAttribute_RelativeFontSize as String: percent]) {
            item.textStyleRules = [rule]
        }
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

/// End cards from the post's YouTube source, placed over the picture as
/// YouTube lays them out. Videos also on Nyxframe open here; the rest open
/// in YouTube / the browser. Which cards are up comes from the Rust core.
private struct EndCardsLayer: View {
    let cards: [EndCard]
    let visible: [UInt32]
    let videoSize: CGSize
    let onClose: () -> Void
    @Environment(\.openURL) private var openURL

    /// The picture's box inside the player (aspect fit).
    private static func fit(_ video: CGSize, in box: CGSize) -> CGRect {
        guard video.width > 0, video.height > 0, box.width > 0, box.height > 0 else { return CGRect(origin: .zero, size: box) }
        let scale = min(box.width / video.width, box.height / video.height)
        let size = CGSize(width: video.width * scale, height: video.height * scale)
        return CGRect(x: (box.width - size.width) / 2, y: (box.height - size.height) / 2, width: size.width, height: size.height)
    }

    var body: some View {
        GeometryReader { geo in
            let box = Self.fit(videoSize, in: geo.size)
            ZStack(alignment: .topLeading) {
                ForEach(visible, id: \.self) { i in
                    let card = cards[Int(i)]
                    let w = box.width * CGFloat(card.width)
                    let h = w / CGFloat(max(card.aspect, 0.1))
                    Button { open(card) } label: { tile(card).frame(width: w, height: h) }
                        .buttonStyle(.plain)
                        .position(x: box.minX + box.width * CGFloat(card.left) + w / 2, y: box.minY + box.height * CGFloat(card.top) + h / 2)
                }
                Button(action: onClose) {
                    Image(systemName: "xmark").font(.caption.weight(.bold)).foregroundStyle(.white)
                        .frame(width: 26, height: 26).background(.black.opacity(0.55), in: Circle())
                }
                .accessibilityLabel("Hide end cards")
                .position(x: box.maxX - 20, y: box.minY + 20)
            }
        }
    }

    @ViewBuilder
    private func tile(_ card: EndCard) -> some View {
        let round = card.kind == "channel" || card.kind == "subscribe"
        ZStack(alignment: .bottomLeading) {
            Color.black.opacity(0.6)
            if let url = URL(string: card.imageUrl), !card.imageUrl.isEmpty {
                CachedAsyncImage(url: url) { phase in
                    if case .success(let image) = phase { image.resizable().scaledToFill() } else { Color.clear }
                }
            }
            if !round {
                VStack(alignment: .leading, spacing: 1) {
                    Text(card.title).font(.system(size: 10, weight: .semibold)).lineLimit(2)
                    Text(card.postId != nil ? "ON NYXFRAME" : card.kind.uppercased()).font(.system(size: 8, weight: .bold)).opacity(0.8)
                }
                .foregroundStyle(.white)
                .padding(5)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(LinearGradient(colors: [.clear, .black.opacity(0.85)], startPoint: .top, endPoint: .bottom))
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: round ? 999 : 8, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: round ? 999 : 8, style: .continuous).strokeBorder(.white.opacity(0.18)))
        .shadow(color: .black.opacity(0.5), radius: 8, y: 4)
        .accessibilityLabel(endCardLabel(card: card))
    }

    private func open(_ card: EndCard) {
        if let post = card.postId, let url = URL(string: "nyxframe://media/\(post)") {
            openURL(url)
        } else if let url = URL(string: card.url) {
            openURL(url)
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
