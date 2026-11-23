import AVFoundation
import AVKit
import SwiftUI

/// Apple TV's version of the immersive feed: the current video plays
/// full-screen behind an "Up next" row. Moving focus along the row switches
/// what plays; select opens it full-screen with the system controls.
struct TVWatchScreen: View {
    @State private var items: [FeedItem] = []
    @State private var current: FeedItem?
    @State private var error: String?
    @State private var fullScreen: FeedItem?
    @State private var player = AVPlayer()

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            Color.black.ignoresSafeArea()
            if let current {
                AsyncImage(url: current.posterURL) { image in
                    image.resizable().scaledToFill()
                } placeholder: { Color.black }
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
                if let current {
                    Text(current.creator.uppercased())
                        .font(.caption.weight(.heavy))
                        .foregroundStyle(.pink)
                    Text(current.displayTitle)
                        .font(.system(size: 52, weight: .bold, design: .rounded))
                        .lineLimit(2)
                    if let d = current.description, !d.isEmpty {
                        Text(d).font(.callout).foregroundStyle(.secondary).lineLimit(2).frame(maxWidth: 1100, alignment: .leading)
                    }
                } else if let error {
                    Text(error).foregroundStyle(.secondary)
                } else {
                    ProgressView()
                }
                Text("Up next").font(.headline).padding(.top, 8)
                ScrollView(.horizontal) {
                    LazyHStack(spacing: 28) {
                        ForEach(items) { item in
                            Button {
                                fullScreen = item
                            } label: {
                                AsyncImage(url: item.posterURL) { image in
                                    image.resizable().scaledToFill()
                                } placeholder: { Color.gray.opacity(0.2) }
                                .frame(width: 360, height: 203)
                                .clipped()
                                .overlay(alignment: .bottomLeading) {
                                    Text(item.displayTitle).font(.caption.weight(.semibold)).lineLimit(1).padding(10)
                                }
                            }
                            .buttonStyle(.card)
                            .onFocusChange { focused in if focused { play(item) } }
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
        .onDisappear { player.pause() }
        .fullScreenCover(item: $fullScreen) { item in
            TVFullScreenPlayer(item: item)
        }
    }

    private func load() async {
        do {
            items = try await NyxCoreBridge.shared.feed(kind: .videos, offset: 0, limit: 30).filter { !$0.locked }
            if let first = items.first { play(first) }
        } catch {
            self.error = error.coreMessage
        }
    }

    private func play(_ item: FeedItem) {
        guard item.id != current?.id else { return }
        current = item
        guard let url = item.streamURL else { player.pause(); return }
        player.replaceCurrentItem(with: AVPlayerItem(url: url))
        player.isMuted = true
        player.play()
    }
}

private struct TVFullScreenPlayer: View {
    let item: FeedItem
    @State private var player: AVPlayer?

    var body: some View {
        Group {
            if let player { VideoPlayer(player: player).overlay { NyxPlayerMark(scale: 1.8) } } else { Color.black }
        }
        .ignoresSafeArea()
        .onAppear {
            guard let url = item.streamURL else { return }
            let p = AVPlayer(url: url)
            player = p
            p.play()
        }
        .onDisappear {
            if let p = player, let d = p.currentItem?.duration.seconds, d.isFinite, d > 0 {
                let pos = p.currentTime().seconds
                Task { try? await NyxCoreBridge.shared.saveProgress(id: item.id, positionSeconds: pos, durationSeconds: d) }
            }
            player?.pause()
        }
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
