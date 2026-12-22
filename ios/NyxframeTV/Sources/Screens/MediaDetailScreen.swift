import SwiftUI

/// One post. `siblings` is the list it was opened from, so Previous/Next
/// walk through the same feed without backing out.
struct MediaDetailScreen: View {
    let siblings: [Int]
    @State private var currentId: Int

    init(mediaId: Int, siblings: [Int]) {
        self.siblings = siblings
        _currentId = State(initialValue: mediaId)
    }

    var body: some View {
        MediaDetailContent(
            mediaId: currentId,
            siblings: siblings,
            previousId: neighbor(-1),
            nextId: neighbor(1),
            onNavigate: { currentId = $0 }
        )
        .id(currentId)
    }

    private func neighbor(_ offset: Int) -> Int? {
        guard let index = siblings.firstIndex(of: currentId) else { return nil }
        let target = index + offset
        return siblings.indices.contains(target) ? siblings[target] : nil
    }
}

private struct MediaDetailContent: View {
    let mediaId: Int
    let siblings: [Int]
    let previousId: Int?
    let nextId: Int?
    let onNavigate: (Int) -> Void

    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var navigator: TVNavigator
    @StateObject private var viewModel: MediaDetailViewModel
    @State private var playingVideo = false
    @State private var viewingImage = false
    @State private var commentDraft = ""
    @State private var partyTicket: TVPartyTicket?
    @State private var partyError: String?
    @State private var phoneNote: String?
    @State private var showAllYouTube = false
    /// Where focus goes once the post is in: while it loads nothing on the page can take
    /// focus, so tvOS puts it in the tab bar, and Back from there left the app.
    private enum Spot: Hashable { case stage, like }
    @FocusState private var spot: Spot?
    /// Only the first load places focus: `.task` runs again on every return to this screen
    /// (Back from the creator's profile), where focus should stay on what was left.
    @State private var placedFocus = false

    private static let reactions = ["👍", "❤️", "😂", "😮", "😢", "🔥"]

    init(mediaId: Int, siblings: [Int], previousId: Int?, nextId: Int?, onNavigate: @escaping (Int) -> Void) {
        self.mediaId = mediaId
        self.siblings = siblings
        self.previousId = previousId
        self.nextId = nextId
        self.onNavigate = onNavigate
        _viewModel = StateObject(wrappedValue: MediaDetailViewModel(mediaId: mediaId))
    }

    var body: some View {
        Group {
            if let media = viewModel.media {
                content(media)
            } else if viewModel.isLoading || viewModel.errorMessage == nil {
                TVLoadingView()
            } else {
                TVMessageView(systemImage: "exclamationmark.triangle", title: "Couldn't open this post", message: viewModel.errorMessage) {
                    Task { await viewModel.load() }
                }
            }
        }
        .tvScreenBackground()
        .task {
            await viewModel.load()
            if let media = viewModel.media {
                // Let the page draw, then bring focus down from the tab bar onto the post.
                if !placedFocus {
                    placedFocus = true
                    try? await Task.sleep(for: .milliseconds(150))
                    spot = media.locked == true ? .like : .stage
                }
                // Resume point, qualities and chapters ready before Play.
                await TVPlaybackPlans.shared.prefetch(media)
            }
        }
        .fullScreenCover(isPresented: $playingVideo) {
            if let media = viewModel.media { TVVideoPlayerScreen(media: media, siblings: siblings) }
        }
        .fullScreenCover(item: $partyTicket) { ticket in
            if let media = viewModel.media { TVVideoPlayerScreen(media: media, party: ticket) }
        }
        .fullScreenCover(isPresented: $viewingImage) {
            if let media = viewModel.media { TVImageViewer(media: media) }
        }
    }

    // MARK: Layout -- "Liner notes"
    //
    // The post's own picture, dimmed far back behind everything; on top a
    // stage (the picture to press Play on) and the title block side by side,
    // sized from the screen's real width (the sidebar takes some), then a
    // band of big numbers, the notes (description, tags, source), reactions,
    // comments and more like this. Every row fits the screen: nothing runs
    // off the right edge.

    private func content(_ media: MediaItem) -> some View {
        GeometryReader { geo in
            let width = geo.size.width - 160
            let stageW = min(width * 0.56, 1060)
            ScrollView {
                VStack(alignment: .leading, spacing: 44) {
                    HStack(alignment: .top, spacing: 56) {
                        stage(media)
                            .frame(width: stageW, height: stageW * 9 / 16)
                        header(media)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                    .focusSection()
                    numbers(media)
                    notes(media)
                    reactionsRow(media)
                    comments(media)
                    youTubeComments()
                    TVMediaShelf(title: "More like this", items: viewModel.similar) { item, all in
                        navigator.openMedia(item, in: all)
                    }
                }
                .padding(.horizontal, 80)
                .padding(.vertical, 40)
            }
            .background(alignment: .top) { backdrop(media, size: geo.size) }
        }
    }

    /// The picture far back, fading into the night.
    private func backdrop(_ media: MediaItem, size: CGSize) -> some View {
        ZStack {
            if media.locked != true {
                TVMediaThumbnail(item: media)
                    .frame(width: size.width, height: size.height * 0.9)
                    .clipped()
                    .opacity(0.22)
            }
            LinearGradient(colors: [TVTheme.base.opacity(0.35), TVTheme.base], startPoint: .top, endPoint: .bottom)
        }
        .frame(height: size.height * 0.9)
        .ignoresSafeArea()
        .accessibilityHidden(true)
    }

    @ViewBuilder
    private func stage(_ media: MediaItem) -> some View {
        if media.locked == true {
            TVNotch(cut: 40)
                .fill(Color.white.opacity(0.06))
                .overlay(
                    VStack(spacing: 16) {
                        Image(systemName: "lock.fill").font(.system(size: 64))
                        Text("18+ post").font(.title3.bold())
                        Text(session.currentUser == nil
                             ? "Sign in with an age-verified account to view it."
                             : "Verify your age on the Nyxframe website to view it.")
                            .foregroundStyle(.secondary)
                            .multilineTextAlignment(.center)
                    }
                    .padding(40)
                )
        } else {
            Button {
                if media.isVideo { playingVideo = true } else { viewingImage = true }
            } label: {
                ZStack(alignment: .bottomLeading) {
                    CachedAsyncImage(url: (media.isVideo ? media.thumbUrl : (media.previewUrl?.nilIfEmpty ?? media.url)).flatMap(URL.init(string:))) { phase in
                        switch phase {
                        case .success(let image): image.resizable().scaledToFill()
                        default: Color.white.opacity(0.05)
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .clipped()
                    LinearGradient(colors: [.clear, .black.opacity(0.7)], startPoint: .center, endPoint: .bottom)
                    HStack(spacing: 14) {
                        Image(systemName: media.isVideo ? "play.fill" : "arrow.up.left.and.arrow.down.right")
                            .font(.system(size: 30, weight: .bold))
                            .foregroundStyle(.black)
                            .frame(width: 74, height: 74)
                            .background(TVTheme.cyan, in: Circle())
                        if let p = media.watchProgress, p > 0.02, p < 0.97 {
                            VStack(alignment: .leading, spacing: 8) {
                                Text("RESUME").font(TVTheme.kicker).tracking(3)
                                ProgressView(value: p).tint(TVTheme.cyan).frame(width: 260)
                            }
                        } else {
                            Text(media.isVideo ? "PLAY" : "VIEW").font(TVTheme.kicker).tracking(3)
                        }
                    }
                    .foregroundStyle(.white)
                    .padding(28)
                }
            }
            .buttonStyle(TVPrismCardStyle())
            .accessibilityLabel(media.isVideo ? "Play video" : "View full screen")
            .focused($spot, equals: .stage)
        }
    }

    /// Kicker, title, channel and the three things people do most.
    private func header(_ media: MediaItem) -> some View {
        VStack(alignment: .leading, spacing: 22) {
            HStack(spacing: 12) {
                if let c = media.categoryName { Text(c.uppercased()).foregroundStyle(TVTheme.cyan) }
                if let when = media.createdAt { Text("·  \(DateFormatting.relative(when).uppercased())").foregroundStyle(TVTheme.mist) }
            }
            .font(TVTheme.kicker)
            .tracking(3)
            .lineLimit(1)
            Text(media.title?.nilIfEmpty ?? "Untitled")
                .font(.system(size: 54, weight: .black))
                .italic()
                .lineLimit(4)
                .minimumScaleFactor(0.65)
                .fixedSize(horizontal: false, vertical: true)
            if let username = media.username {
                TVUserChip(username: username, displayName: media.displayName, avatarUrl: media.userAvatarUrl,
                           subtitle: "@\(username)")
            }
            // Never more than three across: they keep their full labels.
            HStack(spacing: 20) {
                if session.currentUser != nil {
                    Button {
                        Task { await viewModel.toggleLike() }
                    } label: {
                        Label(media.likedByMe == true ? "Liked" : "Like", systemImage: media.likedByMe == true ? "heart.fill" : "heart")
                    }
                    .disabled(viewModel.isTogglingLike)
                    .focused($spot, equals: .like)
                    Button {
                        Task { await viewModel.toggleBookmark() }
                    } label: {
                        Label(media.bookmarkedByMe == true ? "Saved" : "Save", systemImage: media.bookmarkedByMe == true ? "bookmark.fill" : "bookmark")
                    }
                    .disabled(viewModel.isTogglingBookmark)
                }
                if media.isVideo, media.locked != true {
                    Button {
                        Task {
                            do {
                                let name = session.currentUser?.displayName ?? session.currentUser?.username ?? "Apple TV"
                                partyTicket = try await TVPartyHost.start(media: media, name: name)
                            } catch {
                                partyError = error.coreMessage
                            }
                        }
                    } label: {
                        Label("Watch Party", systemImage: "person.3.fill")
                    }
                }
            }
            .tvChip()
            .fixedSize()
            if let partyError {
                Text(partyError).font(.caption).foregroundStyle(.orange)
            }
            // Queue it for this account's iPhone, which saves it for offline next time it opens.
            if session.currentUser != nil, media.isVideo, media.locked != true, media.downloadsEnabled != false {
                Button {
                    Task {
                        do {
                            try await NyxCoreBridge.shared.queueForPhone(mediaId: Int64(media.id))
                            phoneNote = "Your iPhone saves it next time Nyxframe opens."
                        } catch {
                            phoneNote = error.coreMessage
                        }
                    }
                } label: {
                    Label("Save on my iPhone", systemImage: "iphone.and.arrow.forward")
                }
                .tvChip()
                .fixedSize()
                if let phoneNote {
                    Text(phoneNote).font(.caption).foregroundStyle(.secondary)
                }
            }
            if previousId != nil || nextId != nil {
                HStack(spacing: 20) {
                    if let previousId {
                        Button { onNavigate(previousId) } label: { Label("Previous", systemImage: "chevron.left") }
                    }
                    if let nextId {
                        Button { onNavigate(nextId) } label: { Label("Next", systemImage: "chevron.right") }
                    }
                }
                .tvChip()
                .fixedSize()
            }
        }
    }

    /// Big numbers, liner-notes style.
    private func numbers(_ media: MediaItem) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 70) {
            figure((media.likeCount ?? 0).compactString, "LIKES")
            figure((media.views ?? 0).compactString, "VIEWS")
            figure(viewModel.comments.count.compactString, "COMMENTS")
            if let p = media.watchProgress, p > 0.02 {
                figure("\(Int(p * 100))%", "WATCHED")
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 26)
        .padding(.horizontal, 40)
        .background(TVTheme.panel.opacity(0.75), in: TVNotch(cut: 40))
        .overlay(TVNotch(cut: 40).stroke(Color.white.opacity(0.1), lineWidth: 1))
    }

    private func figure(_ value: String, _ label: String) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(value).font(.system(size: 54, weight: .heavy, design: .rounded)).monospacedDigit()
            Text(label).font(TVTheme.kicker).tracking(3).foregroundStyle(TVTheme.mist)
        }
    }

    /// Description (or the YouTube source's), folders, tags and the source.
    @ViewBuilder
    private func notes(_ media: MediaItem) -> some View {
        let own = media.description?.nilIfEmpty
        let yt = own == nil ? viewModel.externalDescription?.description?.nilIfEmpty : nil
        let folders = ([media.categoryName].compactMap { $0 } + (media.subcategoryNames ?? []) + (media.extraCategoryNames ?? []))
        let tags = Array((media.tags ?? []).prefix(10))
        if own != nil || yt != nil || !folders.isEmpty || !tags.isEmpty || media.sourceUrl?.nilIfEmpty != nil {
            VStack(alignment: .leading, spacing: 20) {
                TVSectionHeader(title: "Notes")
                if let text = own ?? yt {
                    if yt != nil {
                        Label("From the YouTube video", systemImage: "play.rectangle").font(.caption.weight(.semibold)).foregroundStyle(TVTheme.mist)
                    }
                    Text(text).font(.callout).foregroundStyle(TVTheme.star.opacity(0.9)).lineLimit(8)
                        .frame(maxWidth: 1500, alignment: .leading)
                }
                if !folders.isEmpty {
                    Label(folders.joined(separator: "  /  "), systemImage: "folder").font(.caption).foregroundStyle(TVTheme.mist).lineLimit(1)
                }
                if !tags.isEmpty {
                    HStack(spacing: 12) {
                        ForEach(tags, id: \.self) { tag in
                            Text("#\(tag)")
                                .font(.caption.weight(.semibold))
                                .foregroundStyle(TVTheme.ember)
                                .padding(.horizontal, 16)
                                .padding(.vertical, 8)
                                .background(TVTheme.ember.opacity(0.12), in: Capsule())
                                .lineLimit(1)
                        }
                    }
                    .fixedSize(horizontal: false, vertical: true)
                }
                if let source = media.sourceUrl?.nilIfEmpty {
                    Label(source, systemImage: "link").font(.caption2).foregroundStyle(TVTheme.mist).lineLimit(1).truncationMode(.middle)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    @ViewBuilder
    private func reactionsRow(_ media: MediaItem) -> some View {
        if session.currentUser != nil {
            HStack(spacing: 18) {
                Text("REACT").font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.mist)
                ForEach(Self.reactions, id: \.self) { emoji in
                    let count = viewModel.reactions.counts?[emoji] ?? 0
                    Button {
                        Task { await viewModel.react(emoji: emoji) }
                    } label: {
                        Text(count > 0 ? "\(emoji) \(count)" : emoji).fixedSize()
                    }
                    .tint(viewModel.reactions.myReaction == emoji ? TVTheme.accent : nil)
                }
            }
            .focusSection()
        }
    }

    private func comments(_ media: MediaItem) -> some View {
        VStack(alignment: .leading, spacing: 20) {
            Text("Comments").font(.title3.bold())
            if media.commentsEnabled == false {
                Text("Comments are turned off for this post.").foregroundStyle(.secondary)
            } else {
                if session.currentUser != nil {
                    HStack(spacing: 20) {
                        if let target = viewModel.replyTarget {
                            Button {
                                viewModel.replyTarget = nil
                            } label: {
                                Label("Replying to \(target.displayName ?? target.username ?? "comment")", systemImage: "xmark")
                            }
                        }
                        TextField(viewModel.replyTarget == nil ? "Add a comment" : "Write a reply", text: $commentDraft)
                            .onSubmit(postComment)
                        Button("Post", action: postComment)
                            .disabled(commentDraft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                    }
                }
                if viewModel.comments.isEmpty {
                    Text("No comments yet.").foregroundStyle(.secondary)
                }
                ForEach(viewModel.topLevelComments) { comment in
                    TVCommentRow(comment: comment, canReply: session.currentUser != nil) { viewModel.replyTarget = comment }
                    ForEach(viewModel.replies(to: comment)) { reply in
                        TVCommentRow(comment: reply, canReply: false) {}
                            .padding(.leading, 80)
                    }
                }
            }
        }
        .focusSection()
    }

    /// Comments imported from the original YouTube video (the same list the
    /// website shows under "From YouTube"); read-only.
    @ViewBuilder
    private func youTubeComments() -> some View {
        let threads = viewModel.externalComments
        if !threads.isEmpty {
            VStack(alignment: .leading, spacing: 20) {
                HStack(spacing: 14) {
                    Image(systemName: "play.rectangle.fill").foregroundStyle(.red)
                    Text("From YouTube").font(.title3.bold())
                    Text(viewModel.externalCount.compactString).foregroundStyle(.secondary)
                }
                ForEach(Array((showAllYouTube ? threads : Array(threads.prefix(20))).enumerated()), id: \.offset) { _, c in
                    TVExternalCommentRow(comment: c)
                    ForEach(Array((c.replies ?? []).prefix(3).enumerated()), id: \.offset) { _, r in
                        TVExternalCommentRow(comment: r).padding(.leading, 80)
                    }
                }
                if !showAllYouTube && threads.count > 20 {
                    Button("Show \(threads.count - 20) more") { showAllYouTube = true }
                }
            }
            .focusSection()
        }
    }

    private func postComment() {
        let body = commentDraft
        commentDraft = ""
        Task { await viewModel.postComment(body: body) }
    }
}

private struct TVCommentRow: View {
    let comment: Comment
    let canReply: Bool
    let onReply: () -> Void

    var body: some View {
        Button {
            if canReply { onReply() }
        } label: {
            HStack(alignment: .top, spacing: 20) {
                TVAvatar(urlString: comment.userAvatarPath, name: comment.displayName ?? comment.username ?? "?", size: 56)
                VStack(alignment: .leading, spacing: 6) {
                    HStack {
                        Text(comment.displayName ?? comment.username ?? "User").font(.callout.bold())
                        Text(DateFormatting.relative(comment.createdAt)).font(.caption2).foregroundStyle(.secondary)
                    }
                    Text(comment.body).font(.callout)
                    if canReply {
                        Text("Select to reply").font(.caption2).foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, 6)
        }
        .buttonStyle(.plain)
    }
}

/// One YouTube comment: focusable so the remote can scroll through them.
private struct TVExternalCommentRow: View {
    let comment: ExternalComment

    var body: some View {
        Button {} label: {
            HStack(alignment: .top, spacing: 20) {
                TVAvatar(urlString: comment.avatarUrl, name: comment.author ?? "?", size: 56)
                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 12) {
                        Text(comment.author ?? "YouTube viewer").font(.callout.bold())
                        if comment.uploader == true { Text("CREATOR").font(.caption2.weight(.heavy)).foregroundStyle(TVTheme.ember) }
                        if comment.pinned == true { Image(systemName: "pin.fill").font(.caption2).foregroundStyle(.secondary) }
                        if let likes = comment.likes, likes > 0 {
                            Label(likes.compactString, systemImage: "hand.thumbsup").font(.caption2).foregroundStyle(.secondary)
                        }
                    }
                    Text(comment.body).font(.callout).lineLimit(8)
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, 6)
        }
        .buttonStyle(.plain)
    }
}

/// Full-screen still image, sized to the TV. GIFs show their first frame.
struct TVImageViewer: View {
    let media: MediaItem
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            CachedAsyncImage(url: (media.url?.nilIfEmpty ?? media.previewUrl).flatMap(URL.init(string:))) { phase in
                switch phase {
                case .success(let image): image.resizable().scaledToFit()
                case .failure: Image(systemName: "photo").font(.system(size: 80)).foregroundStyle(.secondary)
                default: ProgressView()
                }
            }
            .ignoresSafeArea()
        }
        .focusable()
        .onExitCommand { dismiss() }
    }
}
