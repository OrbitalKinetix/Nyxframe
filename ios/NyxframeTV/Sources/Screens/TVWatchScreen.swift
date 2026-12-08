import AVFoundation
import AVKit
import SwiftUI

/// Watch, redesigned as the Projector (2026-12-08): the focused video
/// previews full-screen (muted) behind a reel, and a row of moods picks
/// what the reel holds -- fresh uploads, quick bites, a coffee break, one
/// episode, feature night, crowd favourites (the moods and their queries
/// are the Rust core's `projector_moods` / `projector_reel`). Select opens it in the real
/// player (quality, captions, resume, heatmap, Up Next, Picture in Picture).
///
/// Previews only start once focus settles (`previewSettleMillis`), so
/// skimming along the row streams nothing, and they play the light 480p
/// rendition the website's hover previews use (`previewStreamUrl`), never
/// the full-quality ladder.
struct TVWatchScreen: View {
    @State private var items: [FeedItem] = []
    @State private var current: FeedItem?
    @State private var focused: FeedItem?
    @State private var error: String?
    @State private var fullScreen: FeedItem?
    @State private var moods: [ProjectorMood] = projectorMoods()
    @AppStorage("nyxframe_tv_projector_mood") private var moodKey = "fresh"
    @State private var loading = false
    @State private var player: AVPlayer = {
        let p = AVPlayer()
        p.isMuted = true
        // A preview never needs more than a few seconds buffered.
        p.automaticallyWaitsToMinimizeStalling = true
        return p
    }()

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            Color.black.ignoresSafeArea()
            if let current {
                CachedAsyncImage(url: current.posterURL) { phase in
                    switch phase {
                    case .success(let image): image.resizable().scaledToFill()
                    default: Color.black
                    }
                }
                .ignoresSafeArea()
                VideoPlayer(player: player)
                    .disabled(true)
                    .ignoresSafeArea()
                NyxPlayerMark(scale: 1.8)
            }
            LinearGradient(colors: [.clear, .black.opacity(0.9)], startPoint: .center, endPoint: .bottom)
                .ignoresSafeArea()
                .allowsHitTesting(false)
            VStack(alignment: .leading, spacing: 18) {
                if let shown = focused ?? current {
                    Text(shown.creator.uppercased())
                        .font(.caption.weight(.heavy))
                        .tracking(3)
                        .foregroundStyle(TVTheme.ember)
                    Text(shown.displayTitle)
                        .font(.system(size: 52, weight: .bold))
                        .lineLimit(2)
                    if let d = shown.description, !d.isEmpty {
                        Text(d).font(.callout).foregroundStyle(.secondary).lineLimit(2).frame(maxWidth: 1100, alignment: .leading)
                    }
                } else if let error {
                    Text(error).foregroundStyle(.secondary)
                } else {
                    ProgressView()
                }
                moodRow.padding(.top, 8)
                HStack(alignment: .firstTextBaseline) {
                    TVSectionHeader(index: 1, title: moods.first { $0.key == moodKey }?.title ?? "Up next")
                    Text(reelCounter).font(TVTheme.kicker).foregroundStyle(TVTheme.mist)
                    if loading { ProgressView().padding(.leading, 12) }
                }
                ScrollView(.horizontal) {
                    LazyHStack(spacing: 28) {
                        ForEach(items) { item in
                            Button {
                                fullScreen = item
                            } label: {
                                CachedAsyncImage(url: item.posterURL) { phase in
                                    switch phase {
                                    case .success(let image): image.resizable().scaledToFill()
                                    default: TVTheme.panel
                                    }
                                }
                                .frame(width: 360, height: 203)
                                .clipped()
                                .overlay(alignment: .bottomLeading) {
                                    Text(item.displayTitle).font(.caption.weight(.semibold)).lineLimit(1).padding(10)
                                }
                            }
                            .buttonStyle(.card)
                            .onFocusChange { isFocused in if isFocused { focused = item } }
                        }
                    }
                    .padding(.vertical, 30)
                }
                .scrollClipDisabled()
            }
            .padding(.horizontal, 80)
            .padding(.bottom, 40)
        }
        .task { await load() }
        .onChange(of: moodKey) { _, _ in
            items = []
            Task { await load() }
        }
        // Focus settled on one card for a moment: preview it.
        .task(id: focused?.id) {
            guard let item = focused else { return }
            try? await Task.sleep(nanoseconds: previewSettleMillis() * 1_000_000)
            guard !Task.isCancelled else { return }
            play(item)
        }
        .onDisappear { player.pause() }
        .onAppear { if current != nil { player.play() } }
        .fullScreenCover(item: $fullScreen) { item in
            TVMediaPlayerLoader(mediaId: Int(item.id), siblings: items.map { Int($0.id) })
        }
        .onChange(of: fullScreen?.id) { _, id in
            // The real player takes the stage: stop the preview's stream.
            if id != nil { player.pause() } else if current != nil { player.play() }
        }
    }

    /// The moods, as a row of chips above the reel.
    private var moodRow: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 18) {
                ForEach(moods, id: \.key) { m in
                    Button { moodKey = m.key } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Label(m.title, systemImage: m.symbol).font(.callout.weight(m.key == moodKey ? .bold : .regular))
                            Text(m.subtitle).font(.caption2).foregroundStyle(.secondary)
                        }
                        .padding(.horizontal, 6)
                    }
                    .tint(m.key == moodKey ? TVTheme.accent : nil)
                    .buttonStyle(.bordered)
                }
            }
            .padding(.vertical, 10)
        }
        .scrollClipDisabled()
        .focusSection()
    }

    /// "03 / 30": where the focused video sits on the reel.
    private var reelCounter: String {
        guard let f = focused ?? current, let i = items.firstIndex(where: { $0.id == f.id }) else { return "" }
        return String(format: "%02d / %02d", i + 1, items.count)
    }

    private func load() async {
        guard items.isEmpty else { return }
        loading = true
        defer { loading = false }
        do {
            items = try await NyxCoreBridge.shared.projectorReel(moodKey: moodKey, offset: 0, limit: 30)
            error = items.isEmpty ? "Nothing in this mood yet. Try another." : nil
            if let first = items.first { play(first) }
        } catch {
            self.error = error.coreMessage
        }
    }

    private func play(_ item: FeedItem) {
        guard item.id != current?.id else { return }
        current = item
        guard let url = previewStreamUrl(item: item).flatMap(URL.init(string:)) else {
            player.replaceCurrentItem(with: nil)
            return
        }
        let playerItem = AVPlayerItem(url: url)
        playerItem.preferredForwardBufferDuration = 6
        player.replaceCurrentItem(with: playerItem)
        player.play()
    }
}

private extension View {
    /// tvOS 17 focus callback.
    func onFocusChange(_ action: @escaping (Bool) -> Void) -> some View {
        modifier(FocusWatcher(action: action))
    }
}

private struct FocusWatcher: ViewModifier {
    let action: (Bool) -> Void
    @FocusState private var focused: Bool

    func body(content: Content) -> some View {
        content
            .focused($focused)
            .onChange(of: focused) { _, f in action(f) }
    }
}
