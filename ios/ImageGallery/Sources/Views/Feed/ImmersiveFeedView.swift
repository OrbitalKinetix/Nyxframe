import AVFoundation
import SwiftUI
import UIKit

/// The Explore tab's top switcher: two full-screen swipe feeds and the
/// existing grid.
struct ExploreRoot: View {
    enum Mode: String, CaseIterable, Identifiable {
        case forYou = "For You"
        case following = "Following"
        case grid = "Explore"
        var id: String { rawValue }
    }

    @AppStorage("nyx.explore.mode") private var modeRaw = Mode.forYou.rawValue

    private var mode: Mode { Mode(rawValue: modeRaw) ?? .forYou }

    var body: some View {
        if #available(iOS 17.0, *) {
            ZStack(alignment: .top) {
                switch mode {
                case .forYou: ImmersiveFeedView(kind: .forYou).id(Mode.forYou)
                case .following: ImmersiveFeedView(kind: .following).id(Mode.following)
                case .grid: FeedView().safeAreaPadding(.top, 44)
                }
                switcher
            }
            .toolbar(mode == .grid ? .automatic : .hidden, for: .navigationBar)
        } else {
            FeedView()
        }
    }

    private var switcher: some View {
        HStack(spacing: 18) {
            ForEach(Mode.allCases) { m in
                Button {
                    withAnimation(.easeOut(duration: 0.2)) { modeRaw = m.rawValue }
                } label: {
                    Text(m.rawValue)
                        .font(.system(.subheadline).weight(mode == m ? .bold : .semibold))
                        .foregroundStyle(mode == m ? .white : .white.opacity(0.6))
                        .padding(.vertical, 6)
                        .overlay(alignment: .bottom) {
                            if mode == m { Capsule().fill(.white).frame(width: 18, height: 3).offset(y: 4) }
                        }
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 18)
        .padding(.vertical, 6)
        .background(mode == .grid ? AnyShapeStyle(.ultraThinMaterial) : AnyShapeStyle(.clear), in: Capsule())
        .shadow(color: .black.opacity(0.4), radius: 8)
        .padding(.top, 6)
    }
}

// MARK: - Model

@MainActor
final class ImmersiveFeedModel: ObservableObject {
    @Published private(set) var items: [FeedItem] = []
    @Published private(set) var isLoading = false
    @Published var error: String?
    private var reachedEnd = false
    let kind: FeedKind

    init(kind: FeedKind) { self.kind = kind }

    func loadIfNeeded() async {
        if items.isEmpty { await load(reset: true) }
    }

    func load(reset: Bool) async {
        guard !isLoading, reset || !reachedEnd else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            let page = try await NyxCoreBridge.shared.feed(kind: kind, offset: reset ? 0 : UInt32(items.count), limit: 12)
            let known = Set(items.map(\.id))
            items = reset ? page : items + page.filter { !known.contains($0.id) }
            reachedEnd = page.count < 12
            error = nil
        } catch {
            if !error.isCancellation { self.error = error.coreMessage }
        }
    }

    func appeared(_ item: FeedItem) {
        if let i = items.firstIndex(where: { $0.id == item.id }), i >= items.count - 4 {
            Task { await load(reset: false) }
        }
    }

    func toggleLike(_ item: FeedItem) {
        guard let i = items.firstIndex(where: { $0.id == item.id }) else { return }
        let on = !items[i].likedByMe
        items[i].likedByMe = on
        items[i].likeCount += on ? 1 : -1
        Task {
            do { replace(try await NyxCoreBridge.shared.setLiked(id: item.id, liked: on)) } catch { revertLike(item.id, on: on) }
        }
    }

    func toggleBookmark(_ item: FeedItem) {
        guard let i = items.firstIndex(where: { $0.id == item.id }) else { return }
        let on = !items[i].bookmarkedByMe
        items[i].bookmarkedByMe = on
        Task {
            do { replace(try await NyxCoreBridge.shared.setBookmarked(id: item.id, bookmarked: on)) } catch {
                if let j = items.firstIndex(where: { $0.id == item.id }) { items[j].bookmarkedByMe = !on }
            }
        }
    }

    private func replace(_ fresh: FeedItem) {
        if let i = items.firstIndex(where: { $0.id == fresh.id }) { items[i] = fresh }
    }

    private func revertLike(_ id: Int64, on: Bool) {
        if let i = items.firstIndex(where: { $0.id == id }) {
            items[i].likedByMe = !on
            items[i].likeCount += on ? -1 : 1
        }
    }
}

// MARK: - Feed

@available(iOS 17.0, *)
struct ImmersiveFeedView: View {
    @StateObject private var model: ImmersiveFeedModel
    @State private var current: Int64?
    @State private var commentsFor: FeedItem?
    @AppStorage("nyx.feed.muted") private var muted = true
    @Environment(\.nyxTabIsActive) private var tabIsActive
    @Environment(\.scenePhase) private var scenePhase

    init(kind: FeedKind) {
        _model = StateObject(wrappedValue: ImmersiveFeedModel(kind: kind))
    }

    var body: some View {
        ScrollView(.vertical) {
            LazyVStack(spacing: 0) {
                ForEach(model.items) { item in
                    FeedPage(
                        item: item,
                        isActive: item.id == current && tabIsActive && scenePhase == .active,
                        muted: $muted,
                        onLike: { model.toggleLike(item) },
                        onBookmark: { model.toggleBookmark(item) },
                        onComments: { commentsFor = item }
                    )
                    .containerRelativeFrame([.horizontal, .vertical])
                    .id(item.id)
                    .onAppear { model.appeared(item) }
                }
            }
            .scrollTargetLayout()
        }
        .scrollTargetBehavior(.paging)
        .scrollPosition(id: $current)
        .scrollIndicators(.hidden)
        .ignoresSafeArea()
        .background(Color.black)
        .overlay {
            if model.items.isEmpty {
                VStack(spacing: 12) {
                    if model.isLoading {
                        ProgressView().tint(.white)
                    } else {
                        Text(model.error ?? (model.kind == .following ? "Follow creators to fill this feed." : "Nothing to watch yet."))
                            .foregroundStyle(.white.opacity(0.8))
                            .multilineTextAlignment(.center)
                        Button("Try again") { Task { await model.load(reset: true) } }
                            .buttonStyle(.borderedProminent)
                    }
                }
                .padding(32)
            }
        }
        .task { await model.loadIfNeeded() }
        .onChange(of: model.items.first?.id) { _, first in
            if current == nil { current = first }
        }
        .refreshable { await model.load(reset: true) }
        .sheet(item: $commentsFor) { item in
            CommentsSheet(item: item)
                .presentationDetents([.medium, .large])
        }
        .preferredColorScheme(.dark)
    }
}

// MARK: - Page

@available(iOS 17.0, *)
private struct FeedPage: View {
    let item: FeedItem
    let isActive: Bool
    @Binding var muted: Bool
    let onLike: () -> Void
    let onBookmark: () -> Void
    let onComments: () -> Void
    @State private var heartBurst = false

    var body: some View {
        ZStack {
            Color.black
            poster
            if item.isVideo, isActive, !item.locked, let url = item.streamURL {
                LoopingVideo(url: url, muted: muted, itemId: item.id)
            }
            if item.locked {
                VStack(spacing: 8) {
                    Image(systemName: "eye.slash.fill").font(.largeTitle)
                    Text("18+ — verify your age in Settings to view").font(.footnote.weight(.semibold))
                }
                .foregroundStyle(.white)
            }
            LinearGradient(colors: [.clear, .black.opacity(0.75)], startPoint: .center, endPoint: .bottom)
                .allowsHitTesting(false)
            overlay
            if heartBurst {
                Image(systemName: "heart.fill")
                    .font(.system(size: 110))
                    .foregroundStyle(Color.accentColor)
                    .shadow(radius: 12)
                    .transition(.scale.combined(with: .opacity))
            }
        }
        .contentShape(Rectangle())
        .onTapGesture(count: 2) {
            if !item.likedByMe { onLike() }
            withAnimation(.spring(response: 0.3, dampingFraction: 0.6)) { heartBurst = true }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.7) { withAnimation { heartBurst = false } }
        }
        .onTapGesture { if item.isVideo { muted.toggle() } }
    }

    @ViewBuilder private var poster: some View {
        CachedAsyncImage(url: item.posterURL) { phase in
            if case .success(let image) = phase {
                ZStack {
                    image.resizable().scaledToFill().blur(radius: 30).opacity(0.5)
                    image.resizable().scaledToFit()
                }
                .blur(radius: item.locked ? 40 : 0)
            } else {
                Color.black
            }
        }
        .clipped()
    }

    private var overlay: some View {
        HStack(alignment: .bottom, spacing: 16) {
            VStack(alignment: .leading, spacing: 8) {
                Text("@\(item.creator)").font(.headline).foregroundStyle(.white)
                Text(item.displayTitle).font(.subheadline).foregroundStyle(.white.opacity(0.92)).lineLimit(3)
                if !item.tags.isEmpty {
                    Text(item.tags.prefix(4).map { "#\($0)" }.joined(separator: " "))
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(.white.opacity(0.75))
                        .lineLimit(1)
                }
                if item.isVideo {
                    Label(muted ? "Tap for sound" : "Sound on", systemImage: muted ? "speaker.slash.fill" : "speaker.wave.2.fill")
                        .font(.caption2.weight(.bold))
                        .foregroundStyle(.white.opacity(0.8))
                }
            }
            Spacer(minLength: 0)
            VStack(spacing: 22) {
                rail(item.likedByMe ? "heart.fill" : "heart", count: item.likeCount, tint: item.likedByMe ? Color.accentColor : .white, action: onLike)
                rail("bubble.right.fill", count: item.commentCount, tint: .white, action: onComments)
                rail(item.bookmarkedByMe ? "bookmark.fill" : "bookmark", count: nil, tint: item.bookmarkedByMe ? .yellow : .white, action: onBookmark)
                if let share = URL(string: "\(LiveConfigService.shared.currentOrigin)/media/\(item.id)") {
                    ShareLink(item: share) {
                        Image(systemName: "arrowshape.turn.up.right.fill").font(.title2).foregroundStyle(.white).shadow(radius: 4)
                    }
                }
            }
        }
        .padding(.horizontal, 16)
        .padding(.bottom, 110)
        .frame(maxHeight: .infinity, alignment: .bottom)
    }

    private func rail(_ symbol: String, count: Int64?, tint: Color, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(spacing: 4) {
                Image(systemName: symbol).font(.title2).foregroundStyle(tint).shadow(radius: 4)
                if let count { Text(compact(count)).font(.caption2.weight(.bold)).foregroundStyle(.white) }
            }
        }
        .buttonStyle(.plain)
    }

    private func compact(_ n: Int64) -> String {
        n >= 1000 ? String(format: "%.1fK", Double(n) / 1000) : "\(n)"
    }
}

// MARK: - Video

/// A muted-by-default looping HLS player for the visible page. It only
/// exists while its page is on screen, so at most one stream decodes.
private struct LoopingVideo: UIViewRepresentable {
    let url: URL
    let muted: Bool
    let itemId: Int64

    func makeUIView(context: Context) -> PlayerView {
        let view = PlayerView()
        let player = AVQueuePlayer()
        let looper = AVPlayerLooper(player: player, templateItem: AVPlayerItem(url: url))
        player.isMuted = muted
        player.preventsDisplaySleepDuringVideoPlayback = true
        view.playerLayer.player = player
        view.playerLayer.videoGravity = .resizeAspect
        context.coordinator.attach(player: player, looper: looper, id: itemId)
        player.play()
        return view
    }

    func updateUIView(_ view: PlayerView, context: Context) {
        view.playerLayer.player?.isMuted = muted
    }

    static func dismantleUIView(_ view: PlayerView, coordinator: Coordinator) {
        coordinator.stop()
        view.playerLayer.player = nil
    }

    func makeCoordinator() -> Coordinator { Coordinator() }

    final class Coordinator {
        private var player: AVQueuePlayer?
        private var looper: AVPlayerLooper?
        private var timer: Timer?
        private var id: Int64 = 0

        func attach(player: AVQueuePlayer, looper: AVPlayerLooper, id: Int64) {
            self.player = player
            self.looper = looper
            self.id = id
            timer = Timer.scheduledTimer(withTimeInterval: 10, repeats: true) { [weak self] _ in self?.saveProgress() }
        }

        func stop() {
            saveProgress()
            timer?.invalidate()
            player?.pause()
            player = nil
            looper = nil
        }

        private func saveProgress() {
            guard let p = player, let item = p.currentItem else { return }
            let position = p.currentTime().seconds
            let duration = item.duration.seconds
            guard position.isFinite, duration.isFinite, duration > 0 else { return }
            let id = self.id
            Task { try? await NyxCoreBridge.shared.saveProgress(id: id, positionSeconds: position, durationSeconds: duration) }
        }
    }

    final class PlayerView: UIView {
        override class var layerClass: AnyClass { AVPlayerLayer.self }
        var playerLayer: AVPlayerLayer { layer as! AVPlayerLayer }
    }
}

// MARK: - Comments

private struct CommentsSheet: View {
    let item: FeedItem
    @State private var comments: [CommentItem] = []
    @State private var draft = ""
    @State private var error: String?
    @State private var loading = true

    var body: some View {
        NavigationStack {
            List {
                if loading { ProgressView() }
                if let error { Text(error).foregroundStyle(.red) }
                if !loading && comments.isEmpty { Text("No comments yet.").foregroundStyle(.secondary) }
                ForEach(comments) { c in
                    VStack(alignment: .leading, spacing: 4) {
                        Text(c.displayName ?? c.username ?? "").font(.subheadline.weight(.semibold))
                        Text(c.body)
                    }
                }
            }
            .navigationTitle("\(comments.count) comments")
            .navigationBarTitleDisplayMode(.inline)
            .safeAreaInset(edge: .bottom) {
                HStack {
                    TextField("Add a comment…", text: $draft, axis: .vertical)
                        .textFieldStyle(.roundedBorder)
                    Button("Post") { Task { await post() } }
                        .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
                .padding()
                .background(.bar)
            }
        }
        .task { await load() }
    }

    private func load() async {
        loading = true
        defer { loading = false }
        do { comments = try await NyxCoreBridge.shared.detail(id: item.id).comments } catch { self.error = error.coreMessage }
    }

    private func post() async {
        let body = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        do {
            comments.append(try await NyxCoreBridge.shared.addComment(id: item.id, body: body))
            draft = ""
        } catch { self.error = error.coreMessage }
    }
}
