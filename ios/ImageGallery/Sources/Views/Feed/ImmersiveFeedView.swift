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
        HStack(spacing: 20) {
            ForEach(Mode.allCases) { m in
                Button {
                    Haptics.light()
                    withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { modeRaw = m.rawValue }
                } label: {
                    VStack(spacing: 5) {
                        Text(m.rawValue.uppercased())
                            .font(Nyx.mono(12, weight: mode == m ? .bold : .medium))
                            .tracking(1.4)
                            .foregroundStyle(mode == m ? Nyx.ink : Nyx.ink.opacity(0.55))
                        Capsule()
                            .fill(mode == m ? AnyShapeStyle(Nyx.neon()) : AnyShapeStyle(Color.clear))
                            .frame(width: 22, height: 2)
                            .nyxGlow(.accentColor, radius: 6, active: mode == m)
                    }
                    .padding(.vertical, 4)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 8)
        .background(Capsule().fill(Nyx.skyTop.opacity(mode == .grid ? 0.7 : 0.35)).background(.ultraThinMaterial, in: Capsule()))
        .overlay(Capsule().strokeBorder(Color.white.opacity(0.12)))
        .shadow(color: .black.opacity(0.4), radius: 10)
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
        .background(NyxBackdrop().ignoresSafeArea())
        .overlay {
            if model.items.isEmpty {
                VStack(spacing: 16) {
                    if model.isLoading {
                        ProgressView().tint(Nyx.ink)
                    } else {
                        NyxEmptyState(
                            title: model.error == nil ? (model.kind == .following ? "Your circle is quiet" : "Nothing to watch yet") : "Couldn't load",
                            systemImage: model.kind == .following ? "person.2" : "play.rectangle",
                            hint: model.error ?? (model.kind == .following ? "Follow creators to fill this feed." : nil)
                        )
                        Button("Try again") { Task { await model.load(reset: true) } }
                            .buttonStyle(CinemaPillStyle(prominent: true))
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
                VStack(spacing: 10) {
                    Text("18+").font(Nyx.display(48)).foregroundStyle(Nyx.ink).nyxGlow(Nyx.ember, radius: 16)
                    Text("VERIFY YOUR AGE IN SETTINGS TO VIEW").font(Nyx.mono(10, weight: .semibold)).tracking(1.2).foregroundStyle(Nyx.mist)
                }
            }
            LinearGradient(stops: [
                .init(color: .black.opacity(0.45), location: 0),
                .init(color: .clear, location: 0.18),
                .init(color: .clear, location: 0.55),
                .init(color: Nyx.skyTop.opacity(0.9), location: 1),
            ], startPoint: .top, endPoint: .bottom)
                .allowsHitTesting(false)
            overlay
            if heartBurst {
                Image(systemName: "heart.fill")
                    .font(.system(size: 110))
                    .foregroundStyle(Nyx.neon())
                    .nyxGlow(.accentColor, radius: 24)
                    .transition(.scale.combined(with: .opacity))
            }
        }
        // Never wider/taller than the page the feed gives it.
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .clipped()
        .contentShape(Rectangle())
        .onTapGesture(count: 2) {
            if !item.likedByMe { onLike() }
            withAnimation(.spring(response: 0.3, dampingFraction: 0.6)) { heartBurst = true }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.7) { withAnimation { heartBurst = false } }
        }
        .onTapGesture { if item.isVideo { muted.toggle() } }
    }

    // The poster lives in an overlay on a size-neutral Color.clear: a
    // scaledToFill image placed straight in the page's ZStack reports its
    // overflowing size, which made the whole page (video, title, rail)
    // wider than the screen.
    private var poster: some View {
        Color.clear
            .overlay {
                CachedAsyncImage(url: item.posterURL) { phase in
                    if case .success(let image) = phase {
                        ZStack {
                            Color.clear
                                .overlay { image.resizable().scaledToFill().blur(radius: 40).opacity(0.45) }
                                .overlay(Nyx.skyTop.opacity(0.35))
                                .clipped()
                            image.resizable().scaledToFit()
                        }
                        .blur(radius: item.locked ? 40 : 0)
                    } else {
                        Color.black
                    }
                }
            }
            .clipped()
    }

    private var overlay: some View {
        HStack(alignment: .bottom, spacing: 16) {
            VStack(alignment: .leading, spacing: 10) {
                HStack(spacing: 8) {
                    CinemaAvatar(url: item.userAvatarUrl, name: item.creator, size: 30, ring: true)
                    Text("@\(item.creator)")
                        .font(Nyx.mono(13, weight: .bold))
                        .foregroundStyle(Nyx.ink)
                    if let category = item.categoryName, !category.isEmpty {
                        Text("· \(category.uppercased())")
                            .font(Nyx.mono(10))
                            .foregroundStyle(Nyx.mist)
                            .lineLimit(1)
                    }
                }
                Text(item.displayTitle)
                    .font(Nyx.display(24))
                    .foregroundStyle(.white)
                    .lineLimit(3)
                    .shadow(color: .black.opacity(0.5), radius: 6)
                if !item.tags.isEmpty {
                    HStack(spacing: 6) {
                        ForEach(Array(item.tags.prefix(3)), id: \.self) { tag in
                            NyxTag(text: "#\(tag)")
                        }
                    }
                    .lineLimit(1)
                }
                if item.isVideo {
                    Label(muted ? "TAP FOR SOUND" : "SOUND ON", systemImage: muted ? "speaker.slash.fill" : "speaker.wave.2.fill")
                        .font(Nyx.mono(10, weight: .bold))
                        .tracking(1)
                        .foregroundStyle(muted ? Nyx.mist : Color.accentColor)
                }
            }
            Spacer(minLength: 0)
            VStack(spacing: 18) {
                rail(item.likedByMe ? "heart.fill" : "heart", count: item.likeCount, active: item.likedByMe, action: onLike)
                rail("bubble.right.fill", count: item.commentCount, active: false, action: onComments)
                rail(item.bookmarkedByMe ? "bookmark.fill" : "bookmark", count: nil, active: item.bookmarkedByMe, action: onBookmark)
                if let share = URL(string: "\(LiveConfigService.shared.currentOrigin)/media/\(item.id)") {
                    ShareLink(item: share) {
                        NyxOrb(systemImage: "arrowshape.turn.up.right.fill", size: 46)
                    }
                    .accessibilityLabel("Share")
                }
            }
        }
        .padding(.horizontal, 18)
        .padding(.bottom, 116)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottomLeading)
    }

    private func rail(_ symbol: String, count: Int64?, active: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            VStack(spacing: 5) {
                NyxOrb(systemImage: symbol, size: 46, active: active)
                    .nyxGlow(.accentColor, radius: 12, active: active)
                if let count {
                    Text(compact(count)).font(Nyx.mono(10, weight: .bold)).foregroundStyle(Nyx.ink)
                }
            }
        }
        .buttonStyle(NyxPressStyle(scale: 0.88))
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
                Group {
                    if loading { ProgressView().frame(maxWidth: .infinity) }
                    if let error { Text(error).font(.footnote).foregroundStyle(Nyx.ember) }
                    if !loading && comments.isEmpty {
                        NyxEmptyState(title: "No comments yet", systemImage: "bubble.left", hint: "Start the conversation.")
                    }
                    ForEach(comments) { c in
                        HStack(alignment: .top, spacing: 10) {
                            CinemaAvatar(url: nil, name: c.displayName ?? c.username ?? "?", size: 30)
                            VStack(alignment: .leading, spacing: 4) {
                                Text((c.displayName ?? c.username ?? "").uppercased())
                                    .font(Nyx.mono(10, weight: .bold))
                                    .foregroundStyle(Nyx.mist)
                                Text(c.body).font(.subheadline).foregroundStyle(Nyx.ink)
                            }
                        }
                        .padding(.vertical, 4)
                    }
                }
                .listRowBackground(Color.clear)
                .listRowSeparatorTint(Nyx.hairline)
            }
            .listStyle(.plain)
            .nyxScreen(stars: false)
            .navigationTitle("\(comments.count) comments")
            .navigationBarTitleDisplayMode(.inline)
            .safeAreaInset(edge: .bottom) {
                HStack(spacing: 10) {
                    TextField("Add a comment…", text: $draft, axis: .vertical)
                        .padding(.horizontal, 14)
                        .padding(.vertical, 10)
                        .background(Capsule().fill(Color.white.opacity(0.06)))
                        .overlay(Capsule().strokeBorder(Nyx.hairline))
                    Button { Task { await post() } } label: {
                        Image(systemName: "arrow.up")
                            .font(.system(size: 15, weight: .bold))
                            .foregroundStyle(.white)
                            .frame(width: 38, height: 38)
                            .background(Circle().fill(Nyx.neon()))
                    }
                    .disabled(draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    .accessibilityLabel("Post")
                }
                .padding(12)
                .background(Nyx.skyTop.opacity(0.95))
            }
        }
        .preferredColorScheme(.dark)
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
