import SwiftUI

/// A creator's public profile: identity, stats, social actions, their
/// posts, collections and friends.
struct ProfileScreen: View {
    let username: String
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var navigator: TVNavigator
    @StateObject private var viewModel: ProfileViewModel
    @State private var confirmingBlock = false
    /// Where focus goes once the profile has loaded (it would otherwise stay up in the tab bar,
    /// where Back leaves the app): Follow, or the first post when there is no Follow.
    @FocusState private var followFocused: Bool
    @FocusState private var firstPostFocused: Bool
    /// Only the first load places focus: `.task` runs again on every return to this screen
    /// (Back from a post or a conversation), where focus should stay on what was left.
    @State private var placedFocus = false

    init(username: String) {
        self.username = username
        _viewModel = StateObject(wrappedValue: ProfileViewModel(username: username))
    }

    var body: some View {
        Group {
            if let user = viewModel.user {
                content(user)
            } else if viewModel.isLoading || viewModel.errorMessage == nil {
                TVLoadingView()
            } else {
                TVMessageView(systemImage: "person.crop.circle.badge.exclamationmark", title: "Couldn't load @\(username)", message: viewModel.errorMessage) {
                    Task { await viewModel.load() }
                }
            }
        }
        .tvScreenBackground()
        .task {
            await viewModel.load()
            guard let user = viewModel.user, !placedFocus else { return }
            placedFocus = true
            // Let the page draw, then bring focus down from the tab bar onto the profile.
            try? await Task.sleep(for: .milliseconds(150))
            if session.currentUser != nil, session.currentUser?.id != user.id {
                followFocused = true
            } else if !viewModel.media.isEmpty {
                firstPostFocused = true
            }
        }
        .confirmationDialog("Block @\(username)?", isPresented: $confirmingBlock) {
            Button("Mute") { Task { await viewModel.setBlock(kind: "mute", active: true) } }
            Button("Block", role: .destructive) { Task { await viewModel.setBlock(kind: "block", active: true) } }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text("Muting hides their posts from your feeds. Blocking also stops them contacting you.")
        }
    }

    private func content(_ user: GalleryUser) -> some View {
        let isSelf = session.currentUser?.id == user.id
        let accent = Color(hex: user.profileColor ?? Appearance.defaultAccentHex)
        return ScrollView {
            VStack(alignment: .leading, spacing: 48) {
                // Prism banner: their latest picture on a slant, grey but for
                // a violet wash, so the ringed avatar in front reads first.
                if let cover = viewModel.media.first(where: { $0.locked != true && $0.requiresAdultBlur != true })?.thumbUrl.flatMap(URL.init(string:)) {
                    Color.clear
                    .frame(maxWidth: .infinity)
                    .frame(height: 260)
                    .overlay {
                        CachedAsyncImage(url: cover) { phase in
                            if case .success(let image) = phase { image.resizable().scaledToFill() } else { TVTheme.panel }
                        }
                        .saturation(0.35)
                    }
                    .overlay(LinearGradient(colors: [TVTheme.violet.opacity(0.35), TVTheme.skyTop.opacity(0.85)], startPoint: .topTrailing, endPoint: .bottomLeading))
                    .clipShape(TVSlant(lean: 90))
                    .overlay(TVSlant(lean: 90).stroke(accent.opacity(0.6), lineWidth: 2))
                    .padding(.bottom, -170)
                    .accessibilityHidden(true)
                }
                HStack(alignment: .center, spacing: 48) {
                    TVRingAvatar(url: user.avatarUrl, name: user.displayName ?? user.username, size: 250, fill: 0.78, lit: true)
                    VStack(alignment: .leading, spacing: 14) {
                        HStack(spacing: 16) {
                            Text(user.displayName?.nilIfEmpty ?? user.username).font(.system(size: 60, weight: .black)).italic().foregroundStyle(TVTheme.cyan)
                            if user.discordVerifiedAt != nil {
                                Image(systemName: "checkmark.seal.fill").foregroundStyle(accent).font(.title2)
                            }
                        }
                        Text("@\(user.username)" + (user.profileHeadline?.nilIfEmpty.map { " · \($0)" } ?? ""))
                            .foregroundStyle(TVTheme.mist)
                        HStack(spacing: 12) {
                            Circle().fill(user.isOnline == true ? Color.green : Color.gray).frame(width: 14, height: 14)
                            Text(user.isOnline == true ? "Online" : "Inactive").font(.caption).foregroundStyle(.secondary)
                            if let joined = DateFormatting.joined(user.createdAt) {
                                Text("· Joined \(joined)").font(.caption).foregroundStyle(.secondary)
                            }
                        }
                        if let bio = user.bio?.nilIfEmpty {
                            Text(bio).font(.callout).lineLimit(4)
                        }
                        HStack(spacing: 36) {
                            stat("Posts", user.mediaCount ?? viewModel.media.count)
                            stat("Followers", user.followerCount ?? 0)
                            stat("Following", user.followingCount ?? 0)
                            stat("Friends", user.friendCount ?? viewModel.friends.count)
                        }
                    }
                    Spacer(minLength: 0)
                }

                if !isSelf, session.currentUser != nil {
                    HStack(spacing: 24) {
                        Button {
                            Task { await viewModel.setFollowing(!(user.followedByMe ?? false)) }
                        } label: {
                            Label(user.followedByMe == true ? "Following" : "Follow", systemImage: user.followedByMe == true ? "checkmark" : "plus")
                        }
                        .tvChip(selected: user.followedByMe == true, prominent: true)
                        .focused($followFocused)
                        Button {
                            Task { await viewModel.sendFriendRequest() }
                        } label: {
                            Label(friendLabel(user.friendStatus), systemImage: "person.2")
                        }
                        .tvChip()
                        .disabled(["friends", "pending_out", "self"].contains(user.friendStatus ?? ""))
                        Button {
                            navigator.push(.directMessages(userId: user.id, name: user.displayName ?? user.username))
                        } label: {
                            Label("Message", systemImage: "message")
                        }
                        .tvChip()
                        Button(role: .destructive) {
                            confirmingBlock = true
                        } label: {
                            Label("Mute or Block", systemImage: "hand.raised")
                        }
                        .tvChip()
                    }
                    .focusSection()
                }

                if viewModel.media.isEmpty {
                    Text("No public posts yet.").foregroundStyle(.secondary)
                } else {
                    VStack(alignment: .leading, spacing: 20) {
                        HStack {
                            TVSectionHeader(title: "Posts")
                            let stills = viewModel.media.filter { !$0.isVideo && $0.locked != true }
                            if !stills.isEmpty {
                                Button {
                                    navigator.push(.slideshow(items: stills))
                                } label: {
                                    Label("Slideshow", systemImage: "play.rectangle.on.rectangle")
                                }
                                .tvChip()
                            }
                        }
                        .focusSection()
                        TVMediaGrid(items: viewModel.media, firstFocus: $firstPostFocused) { item, all in navigator.openMedia(item, in: all) }
                    }
                }

                if !viewModel.collections.isEmpty {
                    VStack(alignment: .leading, spacing: 20) {
                        TVSectionHeader(title: "Collections")
                        ScrollView(.horizontal, showsIndicators: false) {
                            LazyHStack(spacing: 32) {
                                ForEach(viewModel.collections) { collection in
                                    TVCollectionCard(collection: collection) { navigator.push(.collection(collection.id)) }
                                }
                            }
                            .padding(.vertical, 24)
                        }
                        .scrollClipDisabled()
                    }
                    .focusSection()
                }

                if !viewModel.friends.isEmpty {
                    VStack(alignment: .leading, spacing: 16) {
                        TVSectionHeader(title: "Friends")
                        LazyVGrid(columns: [GridItem(.adaptive(minimum: 420), spacing: 24)], alignment: .leading, spacing: 16) {
                            ForEach(viewModel.friends) { friend in
                                TVUserChip(username: friend.username, displayName: friend.displayName, avatarUrl: friend.avatarUrl)
                            }
                        }
                    }
                    .focusSection()
                }
            }
            .padding(.horizontal, 80)
            .padding(.vertical, 40)
        }
    }

    private func stat(_ label: String, _ value: Int) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(value.compactString).font(.title3.bold())
            Text(label).font(.caption).foregroundStyle(.secondary)
        }
    }

    private func friendLabel(_ status: String?) -> String {
        switch status {
        case "friends": return "Friends"
        case "pending_out": return "Request sent"
        case "pending_in": return "Accept request"
        default: return "Add friend"
        }
    }
}

struct TVCollectionCard: View {
    let collection: CollectionSummary
    /// Fixed width for horizontal rows; nil fills a grid column.
    var width: CGFloat? = 340
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            VStack(alignment: .leading, spacing: 0) {
                Color.clear
                    .aspectRatio(16 / 9, contentMode: .fit)
                    .overlay {
                        CachedAsyncImage(url: collection.coverUrl.flatMap(URL.init(string:))) { phase in
                            switch phase {
                            case .success(let image): image.resizable().scaledToFill()
                            default:
                                ZStack {
                                    TVTheme.accent.opacity(0.2)
                                    Image(systemName: collection.isSmart == true ? "wand.and.stars" : "folder").font(.largeTitle)
                                }
                            }
                        }
                    }
                    .clipped()
                VStack(alignment: .leading, spacing: 4) {
                    Text(collection.name).font(.callout.bold()).lineLimit(1)
                    Text(collection.isSmart == true ? "Smart collection" : (collection.isPublic == false ? "Private" : "Collection"))
                        .font(.caption2).foregroundStyle(.secondary)
                }
                .padding(14)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .frame(width: width)
        }
        .buttonStyle(TVPrismCardStyle())
    }
}
