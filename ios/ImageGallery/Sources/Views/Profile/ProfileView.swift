import SwiftUI

/// A channel, laid out like the website's: a glowing header (avatar, name,
/// handle, bio, counts and actions), then Videos as a row, the Gallery as
/// a poster grid, Collections and Friends.
struct ProfileView: View {
    @StateObject private var viewModel: ProfileViewModel
    @EnvironmentObject private var session: SessionStore

    init(username: String) {
        _viewModel = StateObject(wrappedValue: ProfileViewModel(username: username))
    }

    private var videos: [MediaItem] { viewModel.media.filter(\.isVideo) }
    private var images: [MediaItem] { viewModel.media.filter { !$0.isVideo } }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 28) {
                if let user = viewModel.user {
                    ChannelHeader(user: user, viewModel: viewModel)
                    CinemaRow(title: "Videos", items: videos)
                    if !images.isEmpty {
                        VStack(alignment: .leading, spacing: 10) {
                            CinemaHeading(title: "Gallery", count: images.count)
                            LazyVGrid(columns: [GridItem(.adaptive(minimum: 160), spacing: 12)], alignment: .leading, spacing: 16) {
                                ForEach(images) { CinemaPoster(item: $0, width: 170) }
                            }
                        }
                        .padding(.horizontal, 16)
                    }
                    if !viewModel.collections.isEmpty {
                        VStack(alignment: .leading, spacing: 10) {
                            CinemaHeading(title: "Collections").padding(.horizontal, 16)
                            ScrollView(.horizontal, showsIndicators: false) {
                                LazyHStack(spacing: 12) {
                                    ForEach(viewModel.collections) { c in
                                        NavigationLink { CollectionDetailView(collectionId: c.id) } label: { CollectionTile(collection: c, width: 180) }
                                            .buttonStyle(NyxPressStyle())
                                    }
                                }
                                .padding(.horizontal, 16)
                            }
                        }
                    }
                    if !viewModel.friends.isEmpty {
                        VStack(alignment: .leading, spacing: 10) {
                            CinemaHeading(title: "Friends", count: viewModel.friends.count).padding(.horizontal, 16)
                            ScrollView(.horizontal, showsIndicators: false) {
                                HStack(spacing: 16) {
                                    ForEach(viewModel.friends) { f in
                                        NavigationLink { ProfileView(username: f.username) } label: {
                                            VStack(spacing: 6) {
                                                CinemaAvatar(url: f.avatarUrl, name: f.displayName ?? f.username, size: 58)
                                                Text(f.displayName ?? f.username).font(.caption).lineLimit(1).frame(width: 70)
                                            }
                                        }
                                        .buttonStyle(.plain)
                                    }
                                }
                                .padding(.horizontal, 16)
                            }
                        }
                    }
                    if viewModel.media.isEmpty {
                        Text("No public posts yet.")
                            .foregroundStyle(Nyx.mist)
                            .frame(maxWidth: .infinity)
                            .padding(.top, 30)
                    }
                } else if viewModel.isLoading {
                    ProgressView().frame(maxWidth: .infinity).padding(.top, 120)
                } else if let errorMessage = viewModel.errorMessage {
                    InlineErrorView(message: errorMessage) { await viewModel.load() }.padding(.top, 60)
                }
            }
            .padding(.bottom, 30)
        }
        .nyxScreen()
        .navigationTitle("")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            if viewModel.user?.friendStatus == "self" {
                ToolbarItem(placement: .topBarTrailing) {
                    NavigationLink(destination: SettingsView()) { Image(systemName: "gearshape") }
                        .accessibilityLabel("Settings")
                }
            } else if let user = viewModel.user {
                ToolbarItem(placement: .topBarTrailing) {
                    ShareLink(item: ProfileLinks.shareURL(username: user.username)) { Image(systemName: "square.and.arrow.up") }
                        .accessibilityLabel("Share channel")
                }
            }
        }
        .task { await viewModel.load() }
        .refreshable { await viewModel.load() }
    }
}

private struct ChannelHeader: View {
    let user: GalleryUser
    @ObservedObject var viewModel: ProfileViewModel

    private var accent: Color { Color(hex: user.profileColor ?? user.userSettings?.accentColor) }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            CinemaAvatar(url: user.avatarUrl, name: user.displayName ?? user.username, size: 92)
                .overlay(Circle().strokeBorder(accent.opacity(0.7), lineWidth: 2))
            VStack(alignment: .leading, spacing: 4) {
                Text(user.displayName ?? user.username).font(Nyx.display(30)).lineLimit(2)
                HStack(spacing: 6) {
                    Text("@\(user.username)")
                    if let h = user.profileHeadline, !h.isEmpty { Text("· \(h)") }
                }
                .font(.subheadline)
                .foregroundStyle(Nyx.mist)
                if user.discordVerifiedAt != nil {
                    Label("Discord verified", systemImage: "checkmark.seal.fill")
                        .font(.caption.weight(.semibold))
                        .foregroundStyle(Color(red: 0.345, green: 0.396, blue: 0.949))
                }
            }
            if let bio = user.bio, !bio.isEmpty {
                Text(bio).font(.callout).foregroundStyle(Color.primary.opacity(0.85))
            }
            HStack(spacing: 20) {
                count(user.mediaCount, "posts", kind: nil)
                count(user.followerCount, "followers", kind: .followers)
                count(user.followingCount, "following", kind: .following)
                if let n = user.friendCount { count(n, "friends", kind: nil) }
            }
            if user.friendStatus == "self" {
                HStack(spacing: 8) {
                    NavigationLink { EditProfileView() } label: { Label("Edit profile", systemImage: "pencil") }
                        .buttonStyle(CinemaPillStyle())
                    NavigationLink { StudioView() } label: { Label("Studio", systemImage: "film") }
                        .buttonStyle(CinemaPillStyle())
                    NavigationLink { FriendRequestsView() } label: { Label("Requests", systemImage: "person.badge.clock") }
                        .buttonStyle(CinemaPillStyle())
                }
            } else {
                ProfileActionsView(viewModel: viewModel)
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 20)
        .padding(.bottom, 4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(alignment: .top) {
            RadialGradient(colors: [accent.opacity(0.32), .clear], center: UnitPoint(x: 0.15, y: 0), startRadius: 10, endRadius: 360)
                .frame(height: 360)
                .ignoresSafeArea(edges: .top)
                .allowsHitTesting(false)
        }
    }

    @ViewBuilder
    private func count(_ value: Int?, _ label: String, kind: UserListView.Kind?) -> some View {
        if let value {
            let text = HStack(spacing: 4) {
                Text("\(value)").font(.headline)
                Text(label).font(.subheadline).foregroundStyle(Nyx.mist)
            }
            if let kind {
                NavigationLink { UserListView(userId: user.id, kind: kind) } label: { text }.buttonStyle(.plain)
            } else {
                text
            }
        }
    }
}

enum ProfileLinks {
    /// The channel on the website.
    static func shareURL(username: String) -> URL {
        let encoded = username.addingPercentEncoding(withAllowedCharacters: .urlPathAllowed) ?? username
        let origin = LiveConfigService.shared.currentOrigin
        return URL(string: "\(origin)/users/\(encoded)") ?? URL(string: "https://gallery.xenusanimations.studio/users/\(encoded)")!
    }
}
