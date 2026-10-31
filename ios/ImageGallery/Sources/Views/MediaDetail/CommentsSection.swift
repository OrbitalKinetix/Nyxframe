import SwiftUI

struct CommentsSection: View {
    @ObservedObject var viewModel: MediaDetailViewModel
    @EnvironmentObject private var session: SessionStore
    @State private var commentBody = ""
    @State private var mentionSuggestions: [GalleryUser] = []
    @State private var mentionSearchTask: Task<Void, Never>?
    /// Which comment's "add a reaction" picker is open, if any -- at most
    /// one at a time, same as web's single `openCommentReactionPicker`.
    @State private var openReactionPickerCommentId: Int?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("CONVERSATION")
                        .font(Nyx.eyebrow)
                        .tracking(1.4)
                        .foregroundStyle(Color.accentColor)
                    Text("Comments")
                        .font(.system(.title3).weight(.bold))
                }
                Spacer()
                Text("\(viewModel.comments.count)")
                    .font(.system(.subheadline).weight(.heavy))
                    .padding(.horizontal, 10)
                    .padding(.vertical, 4)
                    .background(Color.accentColor.opacity(0.14), in: Capsule())
                    .foregroundStyle(Color.accentColor)
            }

            if session.currentUser != nil, viewModel.media?.commentsEnabled != false {
                if let replyTarget = viewModel.replyTarget {
                    HStack {
                        Text("Replying to \(replyTarget.displayName ?? replyTarget.username ?? "user")")
                            .font(.footnote)
                            .foregroundStyle(.secondary)
                        Spacer()
                        Button("Cancel") { viewModel.replyTarget = nil }
                            .font(.footnote)
                    }
                }
                commentInputRow
                if !mentionSuggestions.isEmpty {
                    mentionSuggestionsRow
                }
            }

            // LazyVStack, not a bare ForEach directly in the outer VStack:
            // a long thread can be dozens of comments deep, each with an
            // AvatarView -- eagerly building every row (and eagerly firing
            // every avatar's image load) regardless of scroll position is
            // exactly the kind of thing that made detail-view scrolling
            // feel laggy, reported live 2026-08-31. LazyVStack still defers
            // correctly when nested inside the outer ScrollView/VStack this
            // section lives in.
            LazyVStack(alignment: .leading, spacing: 12) {
                ForEach(viewModel.topLevelComments) { comment in
                    VStack(alignment: .leading, spacing: 6) {
                        commentRow(comment)
                        ForEach(viewModel.replies(to: comment)) { reply in
                            HStack(alignment: .top, spacing: 8) {
                                Rectangle().fill(Color.accentColor.opacity(0.3)).frame(width: 2)
                                commentRow(reply)
                            }
                            .padding(.leading, 20)
                        }
                    }
                }
            }

            if viewModel.comments.isEmpty {
                Text("No comments yet — start the conversation.")
                    .font(.footnote)
                    .foregroundStyle(Nyx.mist)
            }
        }
    }

    private var commentInputRow: some View {
        HStack(spacing: 8) {
            AvatarView(
                urlString: session.currentUser?.avatarUrl,
                fallbackInitial: String((session.currentUser?.displayName ?? session.currentUser?.username ?? "U").prefix(1)),
                shape: AvatarShape(session.currentUser?.userSettings?.profileAvatarShape),
                size: 32
            )
            TextField("Add a comment (@mention a username)", text: $commentBody)
                .padding(.horizontal, 12)
                .padding(.vertical, 8)
                .softCard()
                .onChange(of: commentBody) { newValue in
                    scheduleMentionSearch(for: newValue)
                }
            Button {
                let body = commentBody
                commentBody = ""
                Task { await viewModel.postComment(body: body) }
            } label: {
                Image(systemName: "arrow.up")
                    .font(.footnote.weight(.bold))
                    .foregroundStyle(.white)
                    .padding(8)
                    .background(commentBody.trimmingCharacters(in: .whitespaces).isEmpty ? AnyShapeStyle(Color.secondary.opacity(0.3)) : AnyShapeStyle(Color.accentColor), in: Circle())
            }
            .buttonStyle(.plain)
            .disabled(commentBody.trimmingCharacters(in: .whitespaces).isEmpty)
        }
    }

    // Suggestion strip shown while the trailing "word" being typed is an
    // active "@partialname" token — tapping a row completes it to
    // "@username " so the mention resolves server-side (routes.lua's
    // add_comment matches mentions by exact username, case-insensitively).
    private var mentionSuggestionsRow: some View {
        ScrollView(.horizontal, showsIndicators: false) {
            HStack(spacing: 8) {
                ForEach(mentionSuggestions) { user in
                    Button {
                        applyMention(user)
                    } label: {
                        HStack(spacing: 6) {
                            AvatarView(urlString: user.avatarUrl, fallbackInitial: String((user.displayName ?? user.username).prefix(1)), size: 22)
                            Text("@\(user.username)").font(.footnote.weight(.medium))
                        }
                        .padding(.horizontal, 10)
                        .padding(.vertical, 6)
                        .softCard(radius: Metrics.Radius.sm)
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    /// Finds the "@partial" token the cursor is currently completing — the
    /// trailing run of non-whitespace characters after the last "@" that is
    /// itself preceded by start-of-string or whitespace (so emails/handles
    /// mid-word like "user@example.com" don't trigger suggestions).
    private func activeMentionQuery(in text: String) -> String? {
        guard let atRange = text.range(of: "@", options: .backwards) else { return nil }
        let before = text[text.startIndex..<atRange.lowerBound]
        if let last = before.last, !last.isWhitespace { return nil }
        let after = text[atRange.upperBound...]
        guard !after.isEmpty, after.count <= 40, !after.contains(where: { $0.isWhitespace }) else { return nil }
        return String(after)
    }

    private func scheduleMentionSearch(for text: String) {
        mentionSearchTask?.cancel()
        guard let query = activeMentionQuery(in: text) else {
            mentionSuggestions = []
            return
        }
        mentionSearchTask = Task {
            try? await Task.sleep(nanoseconds: 250_000_000)
            guard !Task.isCancelled else { return }
            do {
                let results = try await GalleryAPIClient.shared.searchUsers(query: query)
                guard !Task.isCancelled else { return }
                mentionSuggestions = Array(results.prefix(6))
            } catch {
                mentionSuggestions = []
            }
        }
    }

    private func applyMention(_ user: GalleryUser) {
        guard let atRange = commentBody.range(of: "@", options: .backwards) else { return }
        commentBody.replaceSubrange(atRange.lowerBound..<commentBody.endIndex, with: "@\(user.username) ")
        mentionSuggestions = []
    }

    // `comment.userAvatarPath` is a raw storage path (the backend's
    // `list_comments` returns `u.avatar_path` straight through `_jsonable`,
    // not via `_with_urls`/`_avatar_url` the way `MediaItem.userAvatarUrl`
    // is) — it only tells us *whether* this commenter has a public avatar,
    // not where it lives. Reconstruct the real URL from the known route
    // instead of binding the path directly (which would just always
    // silently fall back to the initial-letter placeholder).
    private func avatarURL(for comment: Comment) -> String? {
        guard let path = comment.userAvatarPath, !path.isEmpty, let userId = comment.userId else { return nil }
        return "\(LiveConfigService.shared.currentOrigin)/api/users/\(userId)/avatar"
    }

    @ViewBuilder
    private func commentRow(_ comment: Comment) -> some View {
        HStack(alignment: .top, spacing: 8) {
            AvatarView(urlString: avatarURL(for: comment), fallbackInitial: String((comment.displayName ?? comment.username ?? "U").prefix(1)), size: 32)
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(comment.displayName ?? comment.username ?? "User").font(.subheadline).bold()
                    if comment.createdAt != nil {
                        Text(DateFormatting.relative(comment.createdAt)).font(.caption2).foregroundStyle(.secondary)
                    }
                }
                Text(comment.body)
                commentReactionRow(comment)
                HStack(spacing: 12) {
                    if session.currentUser != nil, comment.parentCommentId == nil {
                        Button("Reply") { viewModel.replyTarget = comment }
                            .font(.footnote)
                    }
                    if let userId = session.currentUser?.id, userId == comment.userId || userId == viewModel.media?.userId {
                        Button("Delete", role: .destructive) {
                            Task { await viewModel.deleteComment(comment) }
                        }
                        .font(.footnote)
                    }
                }
            }
        }
        .padding(.vertical, 4)
    }

    /// Compact counterpart to the post-level `ReactionTray`: emoji with a
    /// nonzero count (or the viewer's own pick) always show as pills, and
    /// a small "+" reveals the full emoji row to react for the first time
    /// -- mirrors web's `renderCommentReactionRow`. Signed-out viewers see
    /// the same pills with no tap target, same as web's `!ctx.user` branch.
    @ViewBuilder
    private func commentReactionRow(_ comment: Comment) -> some View {
        let counts = comment.reactions?.counts ?? [:]
        let myReaction = comment.reactions?.myReaction
        let present = ReactionTray.emojis.filter { (counts[$0] ?? 0) > 0 || $0 == myReaction }

        if session.currentUser == nil {
            if !present.isEmpty {
                HStack(spacing: 6) {
                    ForEach(present, id: \.self) { emoji in
                        reactionPill(emoji: emoji, count: counts[emoji] ?? 0, active: false, action: nil)
                    }
                }
            }
        } else {
            let pickerOpen = openReactionPickerCommentId == comment.id
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 6) {
                    ForEach(present, id: \.self) { emoji in
                        reactionPill(emoji: emoji, count: counts[emoji] ?? 0, active: myReaction == emoji) {
                            openReactionPickerCommentId = nil
                            Task { await viewModel.reactToComment(comment, emoji: emoji) }
                        }
                    }
                    Button {
                        openReactionPickerCommentId = pickerOpen ? nil : comment.id
                    } label: {
                        Image(systemName: "plus")
                            .font(.caption2.weight(.bold))
                            .padding(5)
                            .background(Color.secondary.opacity(0.12), in: Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Add reaction")
                }
                if pickerOpen {
                    HStack(spacing: 6) {
                        ForEach(ReactionTray.emojis, id: \.self) { emoji in
                            reactionPill(emoji: emoji, count: 0, active: false, showsCount: false) {
                                openReactionPickerCommentId = nil
                                Task { await viewModel.reactToComment(comment, emoji: emoji) }
                            }
                        }
                    }
                }
            }
        }
    }

    private func reactionPill(emoji: String, count: Int, active: Bool, showsCount: Bool = true, action: (() -> Void)?) -> some View {
        let label = HStack(spacing: 3) {
            Text(emoji).font(.caption)
            if showsCount, count > 0 {
                Text("\(count)").font(.caption2.weight(.bold)).foregroundStyle(active ? Color.accentColor : Nyx.mist)
            }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(Capsule().fill(active ? Color.accentColor.opacity(0.18) : Color.primary.opacity(0.06)))

        return Group {
            if let action {
                Button(action: action) { label }.buttonStyle(.plain)
            } else {
                label
            }
        }
    }
}
