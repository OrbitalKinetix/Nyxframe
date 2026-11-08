import SwiftUI

/// "From YouTube": the original video's comments, imported by the server,
/// under the post's own comments. Top 20 first, the rest on request;
/// replies fold out under each.
struct ExternalCommentsSection: View {
    @ObservedObject var viewModel: MediaDetailViewModel
    @State private var showAll = false

    var body: some View {
        if !viewModel.externalComments.isEmpty {
            VStack(alignment: .leading, spacing: 14) {
                VStack(alignment: .leading, spacing: 4) {
                    Text("SYNDICATED · YOUTUBE").font(Nyx.eyebrow).tracking(2).foregroundStyle(Nyx.mist)
                    HStack(alignment: .lastTextBaseline) {
                        Text("From YouTube").font(Nyx.display(24)).foregroundStyle(Nyx.ink)
                        Text(Nyx.index(viewModel.externalCount)).font(Nyx.mono(12, weight: .bold)).foregroundStyle(Color.accentColor)
                        Spacer()
                        if let s = viewModel.externalVideoURL, let url = URL(string: s) {
                            Link(destination: url) {
                                HStack(spacing: 4) {
                                    Text("ORIGINAL")
                                    Image(systemName: "arrow.up.right").font(.system(size: 10, weight: .bold))
                                }
                                .font(Nyx.mono(11, weight: .semibold))
                                .foregroundStyle(Nyx.mist)
                            }
                        }
                    }
                }
                LazyVStack(alignment: .leading, spacing: 16) {
                    ForEach(showAll ? viewModel.externalComments : Array(viewModel.externalComments.prefix(20))) { c in
                        ExternalCommentRow(comment: c)
                    }
                }
                if !showAll && viewModel.externalComments.count > 20 {
                    Button("Show \(viewModel.externalComments.count - 20) more") { showAll = true }
                        .buttonStyle(CinemaPillStyle())
                }
            }
            .padding(.horizontal, 16)
        }
    }
}

private struct ExternalCommentRow: View {
    let comment: ExternalComment
    var isReply = false
    @State private var open = false

    var body: some View {
        HStack(alignment: .top, spacing: 10) {
            CinemaAvatar(url: comment.avatarUrl, name: comment.author ?? "?", size: isReply ? 26 : 34)
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(comment.author ?? "YouTube user").font(.subheadline.weight(.semibold))
                    if comment.uploader == true {
                        Text("Creator").font(.caption2.weight(.bold)).padding(.horizontal, 6).padding(.vertical, 1).background(Nyx.ember.opacity(0.18), in: Capsule()).foregroundStyle(Nyx.ember)
                    }
                    if comment.pinned == true {
                        Image(systemName: "pin.fill").font(.caption2).foregroundStyle(Nyx.mist)
                    }
                    Text(DateFormatting.relative(comment.createdAt)).font(.caption).foregroundStyle(Nyx.dim)
                }
                Text(comment.body).font(.callout).fixedSize(horizontal: false, vertical: true)
                if let likes = comment.likes, likes > 0 {
                    Label(CinemaFormat.compact(likes), systemImage: "heart").font(.caption).foregroundStyle(Nyx.dim)
                }
                if let replies = comment.replies, !replies.isEmpty {
                    Button(open ? "Hide replies" : "\(replies.count) \(replies.count == 1 ? "reply" : "replies")") { withAnimation { open.toggle() } }
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(Nyx.ember)
                    if open {
                        VStack(alignment: .leading, spacing: 12) {
                            ForEach(replies) { r in ExternalCommentRow(comment: r, isReply: true) }
                        }
                        .padding(.top, 4)
                    }
                }
            }
        }
    }
}
