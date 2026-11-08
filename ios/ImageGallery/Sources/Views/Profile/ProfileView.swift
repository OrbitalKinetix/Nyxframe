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
            VStack(alignment: .leading, spacing: 34) {
                if let user = viewModel.user {
                    ChannelHeader(user: user, viewModel: viewModel)
                    let keys = sectionKeys
                    ForEach(keys, id: \.self) { key in
                        let n = (keys.firstIndex(of: key) ?? 0) + 1
                        switch key {
                        case "videos":
                            CinemaRow(title: "Videos", items: videos, width: 250, index: n, kicker: "Screenings")
                        case "gallery":
                            VStack(alignment: .leading, spacing: 14) {
                                NyxIndexHeader(index: n, kicker: "\(images.count) plates", title: "Gallery")
                                NyxMediaGrid(items: images)
                            }
                        case "collections":
                            VStack(alignment: .leading, spacing: 14) {
                                NyxIndexHeader(index: n, kicker: "Curated", title: "Collections")
                                ScrollView(.horizontal, showsIndicators: false) {
                                    LazyHStack(spacing: 14) {
                                        ForEach(viewModel.collections) { c in
                                            NavigationLink { CollectionDetailView(collectionId: c.id) } label: { CollectionTile(collection: c, width: 180) }
                                                .buttonStyle(NyxPressStyle())
                                        }
                                    }
                                    .padding(.horizontal, 20)
                                    .padding(.top, 4)
                                }
                            }
                        default:
                            VStack(alignment: .leading, spacing: 14) {
                                NyxIndexHeader(index: n, kicker: "\(viewModel.friends.count) people", title: "Friends")
                                ScrollView(.horizontal, showsIndicators: false) {
                                    HStack(spacing: 16) {
                                        ForEach(viewModel.friends) { f in
                                            NavigationLink { ProfileView(username: f.username) } label: {
                                                VStack(spacing: 8) {
                                                    CinemaAvatar(url: f.avatarUrl, name: f.displayName ?? f.username, size: 60, ring: true)
                                                    Text(f.displayName ?? f.username)
                                                        .font(.system(size: 12, weight: .medium, design: .serif))
                                                        .foregroundStyle(Nyx.ink)
                                                        .lineLimit(1)
                                                        .frame(width: 74)
                                                }
                                            }
                                            .buttonStyle(.plain)
                                        }
                                    }
                                    .padding(.horizontal, 20)
                                }
                            }
                        }
                    }
                    if viewModel.media.isEmpty {
                        NyxEmptyState(title: "Nothing on the wall yet", systemImage: "photo.on.rectangle.angled", hint: "No public posts yet.")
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

    private var sectionKeys: [String] {
        var keys: [String] = []
        if !videos.isEmpty { keys.append("videos") }
        if !images.isEmpty { keys.append("gallery") }
        if !viewModel.collections.isEmpty { keys.append("collections") }
        if !viewModel.friends.isEmpty { keys.append("friends") }
        return keys
    }
}

private struct ChannelHeader: View {
    let user: GalleryUser
    @ObservedObject var viewModel: ProfileViewModel

    private var accent: Color { Color(hex: user.profileColor ?? user.userSettings?.accentColor) }

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                Text("CHANNEL").font(Nyx.eyebrow).tracking(2.2).foregroundStyle(accent)
                Rectangle().fill(Nyx.hairline).frame(height: 1)
                if user.discordVerifiedAt != nil {
                    Label("VERIFIED", systemImage: "checkmark.seal.fill")
                        .font(Nyx.mono(9, weight: .bold))
                        .foregroundStyle(Color(red: 0.45, green: 0.5, blue: 1))
                }
            }
            HStack(alignment: .bottom, spacing: 16) {
                CinemaAvatar(url: user.avatarUrl, name: user.displayName ?? user.username, size: 96, ring: true)
                VStack(alignment: .leading, spacing: 6) {
                    (Text(user.displayName ?? user.username).foregroundColor(Nyx.ink) + Text(".").foregroundColor(accent))
                        .font(Nyx.display(34))
                        .lineLimit(2)
                        .minimumScaleFactor(0.6)
                    Text("@\(user.username)").font(Nyx.mono(12, weight: .semibold)).foregroundStyle(Nyx.mist)
                }
                Spacer(minLength: 0)
            }
            if let h = user.profileHeadline, !h.isEmpty {
                Text(h)
                    .font(.system(size: 17, weight: .regular, design: .serif))
                    .italic()
                    .foregroundStyle(Nyx.ink)
            }
            if let bio = user.bio, !bio.isEmpty {
                Text(bio).font(.callout).foregroundStyle(Nyx.ink.opacity(0.8))
            }
            HStack(spacing: 0) {
                count(user.mediaCount, "posts", kind: nil)
                count(user.followerCount, "followers", kind: .followers)
                count(user.followingCount, "following", kind: .following)
                if let n = user.friendCount { count(n, "friends", kind: nil) }
            }
            .padding(.vertical, 12)
            .overlay(alignment: .top) { Rectangle().fill(Nyx.hairline).frame(height: 1) }
            .overlay(alignment: .bottom) { Rectangle().fill(Nyx.hairline).frame(height: 1) }
            if user.friendStatus == "self" {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        NavigationLink { EditProfileView() } label: { Label("Edit profile", systemImage: "pencil") }
                            .buttonStyle(CinemaPillStyle(prominent: true))
                        NavigationLink { StudioView() } label: { Label("Studio", systemImage: "film") }
                            .buttonStyle(CinemaPillStyle())
                        NavigationLink { FriendRequestsView() } label: { Label("Requests", systemImage: "person.badge.clock") }
                            .buttonStyle(CinemaPillStyle())
                    }
                }
            } else {
                ProfileActionsView(viewModel: viewModel)
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 12)
        .padding(.bottom, 4)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(alignment: .top) {
            ZStack {
                RadialGradient(colors: [accent.opacity(0.38), .clear], center: UnitPoint(x: 0.1, y: 0), startRadius: 10, endRadius: 380)
                RadialGradient(colors: [Nyx.ember.opacity(0.14), .clear], center: UnitPoint(x: 1, y: 0.3), startRadius: 10, endRadius: 260)
            }
            .frame(height: 420)
            .ignoresSafeArea(edges: .top)
            .allowsHitTesting(false)
        }
    }

    @ViewBuilder
    private func count(_ value: Int?, _ label: String, kind: UserListView.Kind?) -> some View {
        if let value {
            let text = VStack(alignment: .leading, spacing: 2) {
                Text(CinemaFormat.compact(value)).font(Nyx.display(22)).foregroundStyle(Nyx.ink)
                Text(label.uppercased()).font(Nyx.eyebrow).tracking(1.2).foregroundStyle(Nyx.mist)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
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
