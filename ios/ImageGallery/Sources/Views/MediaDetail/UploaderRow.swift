import SwiftUI

/// Avatar+name navigable card for the post's creator.
/// `media.userAvatarUrl` is already a full URL (populated by the backend's
/// `_with_urls` on the media detail response), unlike a comment's
/// `userAvatarPath` — no client-side reconstruction needed here.
struct UploaderRow: View {
    let media: MediaItem

    var body: some View {
        if let username = media.username {
            NavigationLink(destination: ProfileView(username: username)) {
                HStack(spacing: 12) {
                    CinemaAvatar(url: media.userAvatarUrl, name: media.displayName ?? username, size: 44, ring: true)
                    VStack(alignment: .leading, spacing: 3) {
                        Text("BY").font(Nyx.mono(9, weight: .bold)).foregroundStyle(Nyx.dim)
                        Text(media.displayName ?? username)
                            .font(.system(size: 17, weight: .semibold, design: .serif))
                            .foregroundStyle(Nyx.ink)
                        Text("@\(username)").font(Nyx.mono(11)).foregroundStyle(Nyx.mist)
                    }
                    Spacer()
                    HStack(spacing: 4) {
                        Text("CHANNEL")
                        Image(systemName: "arrow.right").font(.system(size: 10, weight: .bold))
                    }
                    .font(Nyx.mono(10, weight: .bold))
                    .padding(.horizontal, 12)
                    .padding(.vertical, 7)
                    .background(Capsule().fill(Color.accentColor.opacity(0.14)))
                    .overlay(Capsule().strokeBorder(Color.accentColor.opacity(0.6)))
                    .foregroundStyle(Color.accentColor)
                }
                .padding(.vertical, 12)
                .overlay(alignment: .top) { Rectangle().fill(Nyx.hairline).frame(height: 1) }
                .overlay(alignment: .bottom) { Rectangle().fill(Nyx.hairline).frame(height: 1) }
                .contentShape(Rectangle())
            }
            .buttonStyle(NyxPressStyle(scale: 0.98))
            .accessibilityLabel("Uploaded by \(media.displayName ?? username)")
        }
    }
}
