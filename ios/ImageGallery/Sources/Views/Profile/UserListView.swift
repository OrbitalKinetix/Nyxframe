import SwiftUI

/// Reusable list for a profile's followers or following, reached by tapping
/// the corresponding stat on `ProfileView`.
struct UserListView: View {
    enum Kind {
        case followers
        case following

        var title: String {
            switch self {
            case .followers: return "Followers"
            case .following: return "Following"
            }
        }
    }

    let userId: Int
    let kind: Kind

    @State private var users: [GalleryUser] = []
    @State private var isLoading = true
    @State private var errorMessage: String?

    var body: some View {
        List {
            Group {
                if let errorMessage {
                    InlineErrorView(message: errorMessage) { await load() }
                        .listRowInsets(EdgeInsets())
                        .listRowBackground(Color.clear)
                }
                ForEach(users) { user in
                    NavigationLink(destination: ProfileView(username: user.username)) {
                        HStack(spacing: 12) {
                            CinemaAvatar(url: user.avatarUrl, name: user.displayName ?? user.username, size: 42, ring: true)
                            VStack(alignment: .leading, spacing: 3) {
                                Text(user.displayName ?? user.username)
                                    .font(.system(size: 16, weight: .semibold, design: .serif))
                                    .foregroundStyle(Nyx.ink)
                                Text("@\(user.username)").font(Nyx.mono(11)).foregroundStyle(Nyx.mist)
                            }
                        }
                        .padding(.vertical, 4)
                    }
                }
                if users.isEmpty && !isLoading && errorMessage == nil {
                    Text(kind == .followers ? "No followers yet" : "Not following anyone yet").foregroundStyle(Nyx.mist)
                }
            }
            .nyxRow()
        }
        .navigationTitle(kind.title)
        .nyxScreen()
        .overlay {
            if isLoading && users.isEmpty { ProgressView() }
        }
        .refreshable { await load() }
        .task { await load() }
    }

    private func load() async {
        isLoading = true
        defer { isLoading = false }
        do {
            switch kind {
            case .followers:
                users = try await GalleryAPIClient.shared.followers(userId: userId)
            case .following:
                users = try await GalleryAPIClient.shared.following(userId: userId)
            }
            errorMessage = nil
        } catch {
            errorMessage = "Couldn't load \(kind.title.lowercased()): \(error.localizedDescription)"
        }
    }
}
