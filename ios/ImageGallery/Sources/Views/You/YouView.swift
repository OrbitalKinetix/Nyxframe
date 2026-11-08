import SwiftUI

/// You: the website's account menu as a page. Who you are, a Studio
/// snapshot (views, likes, posts), then the places only you go -- channel,
/// Studio, collections, friends, people, year in review, settings and,
/// for the site owner, admin.
struct YouView: View {
    @EnvironmentObject private var session: SessionStore
    @StateObject private var studio = StudioViewModel()
    @StateObject private var friendRequests = FriendRequestsViewModel()

    private var user: GalleryUser? { session.currentUser }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 24) {
                if let user {
                    identity(user)
                    snapshot
                    SuggestedPeopleRow()
                    menu(user)
                }
            }
            .padding(.horizontal, 16)
            .padding(.top, 8)
            .padding(.bottom, 30)
        }
        .nyxScreen()
        .navigationTitle("")
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                NavigationLink { SettingsView() } label: { Image(systemName: "gearshape") }
                    .accessibilityLabel("Settings")
            }
        }
        .refreshable {
            await session.refreshCurrentUser()
            await studio.load()
            await friendRequests.load()
        }
        .task {
            if studio.items.isEmpty { await studio.load() }
            await friendRequests.load()
        }
    }

    private func identity(_ user: GalleryUser) -> some View {
        HStack(spacing: 14) {
            CinemaAvatar(url: user.avatarUrl, name: user.displayName ?? user.username, size: 64)
            VStack(alignment: .leading, spacing: 3) {
                Text(user.displayName?.nilIfEmpty ?? user.username).font(Nyx.display(24)).lineLimit(1).minimumScaleFactor(0.7)
                Text("@\(user.username)").font(.subheadline).foregroundStyle(Nyx.mist)
            }
            Spacer()
            ShareLink(item: ProfileLinks.shareURL(username: user.username)) { Image(systemName: "square.and.arrow.up") }
                .buttonStyle(CinemaPillStyle())
                .accessibilityLabel("Share channel")
        }
    }

    private var snapshot: some View {
        let active = studio.items.filter { $0.deletedAt == nil }
        let views = active.reduce(0) { $0 + ($1.views ?? 0) }
        let likes = active.reduce(0) { $0 + ($1.likeCount ?? 0) }
        return NavigationLink { StudioView() } label: {
            VStack(alignment: .leading, spacing: 12) {
                HStack {
                    Text("STUDIO").font(Nyx.eyebrow).tracking(1.6).foregroundStyle(Nyx.ember)
                    Spacer()
                    Text("Open").font(.footnote.weight(.semibold)).foregroundStyle(Nyx.mist)
                    Image(systemName: "chevron.right").font(.caption.weight(.bold)).foregroundStyle(Nyx.mist)
                }
                HStack(spacing: 10) {
                    CinemaStat(label: "Views", value: CinemaFormat.compact(views))
                    CinemaStat(label: "Likes", value: CinemaFormat.compact(likes))
                    CinemaStat(label: "Posts", value: "\(active.count)")
                }
            }
            .foregroundStyle(.primary)
        }
        .buttonStyle(NyxPressStyle(scale: 0.98))
    }

    private func menu(_ user: GalleryUser) -> some View {
        VStack(spacing: 0) {
            row("Your channel", "person.crop.square") { ProfileView(username: user.username) }
            row("Studio", "film") { StudioView() }
            row("Collections", "square.stack") { CollectionsListView() }
            row("Friends", "person.2", badge: friendRequests.incoming.count) { FriendRequestsView() }
            row("Liked", "heart") { FollowingLikedView(mode: .liked) }
            row("Year in review", "sparkles") { YearRecapView() }
            row("Apps", "square.grid.2x2") { SiteAppsView() }
            row("Status", "waveform.path.ecg") { SiteStatusView() }
            row("Settings", "gearshape") { SettingsView() }
            if user.siteOwner == true {
                row("Admin", "shield.lefthalf.filled") { AdminUsersView() }
            }
            Button(role: .destructive) {
                Task { await session.logout() }
            } label: {
                HStack(spacing: 14) {
                    Image(systemName: "rectangle.portrait.and.arrow.right").frame(width: 22)
                    Text("Sign out")
                    Spacer()
                }
                .padding(.vertical, 14)
                .padding(.horizontal, 14)
                .foregroundStyle(Color.red.opacity(0.9))
            }
        }
        .nyxGlass(radius: Nyx.Radius.panel)
    }

    private func row<D: View>(_ title: String, _ icon: String, badge: Int = 0, @ViewBuilder destination: @escaping () -> D) -> some View {
        VStack(spacing: 0) {
            NavigationLink(destination: destination) {
                HStack(spacing: 14) {
                    Image(systemName: icon).font(.system(size: 16)).foregroundStyle(Nyx.mist).frame(width: 22)
                    Text(title).foregroundStyle(.primary)
                    Spacer()
                    if badge > 0 {
                        Text("\(badge)")
                            .font(.caption.weight(.bold))
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Color.accentColor, in: Capsule())
                            .foregroundStyle(.white)
                    }
                    Image(systemName: "chevron.right").font(.caption.weight(.bold)).foregroundStyle(Nyx.dim)
                }
                .padding(.vertical, 14)
                .padding(.horizontal, 14)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            Rectangle().fill(Nyx.hairline).frame(height: 1).padding(.leading, 50)
        }
    }
}

/// Year in review, as on the website.
struct YearRecapView: View {
    @State private var recap: YearRecap?
    @State private var year = Calendar.current.component(.year, from: Date())
    @State private var errorMessage: String?

    var body: some View {
        ScrollView {
            VStack(spacing: 20) {
                Text("YOUR YEAR ON NYXFRAME").font(Nyx.eyebrow).tracking(1.8).foregroundStyle(Nyx.ember)
                Text(String(year))
                    .font(.system(size: 96, weight: .heavy))
                    .foregroundStyle(LinearGradient(colors: [Color.accentColor, Nyx.ember], startPoint: .leading, endPoint: .trailing))
                HStack(spacing: 8) {
                    ForEach((year - 2)...Calendar.current.component(.year, from: Date()), id: \.self) { y in
                        Button(String(y)) { year = y }
                            .buttonStyle(CinemaPillStyle(active: y == year))
                    }
                }
                if let r = recap {
                    LazyVGrid(columns: [GridItem(.flexible(), spacing: 10), GridItem(.flexible(), spacing: 10)], spacing: 10) {
                        CinemaStat(label: "Posts", value: CinemaFormat.compact(r.postCount ?? 0))
                        CinemaStat(label: "Views", value: CinemaFormat.compact(r.totalViews ?? 0))
                        CinemaStat(label: "Likes received", value: CinemaFormat.compact(r.totalLikesReceived ?? 0))
                        CinemaStat(label: "Comments", value: CinemaFormat.compact(r.totalCommentsReceived ?? 0))
                        CinemaStat(label: "Likes given", value: CinemaFormat.compact(r.likesGiven ?? 0))
                        if let t = r.topTag { CinemaStat(label: "Top tag", value: "#\(t)") }
                    }
                    if let top = r.topPost {
                        NavigationLink { MediaDetailView(mediaId: top.id) } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                Text("YOUR BIGGEST POST").font(Nyx.eyebrow).tracking(1.4).foregroundStyle(Nyx.ember)
                                Text(top.title?.nilIfEmpty ?? "Untitled").font(.title3.weight(.bold)).foregroundStyle(.primary)
                                Text("\(CinemaFormat.compact(top.views ?? 0)) views · \(top.likeCount ?? 0) likes").font(.footnote).foregroundStyle(Nyx.mist)
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .padding(16)
                            .nyxGlass(radius: Nyx.Radius.panel)
                        }
                        .buttonStyle(NyxPressStyle(scale: 0.98))
                    }
                } else if let errorMessage {
                    Text(errorMessage).foregroundStyle(Nyx.mist)
                } else {
                    ProgressView().padding(.top, 30)
                }
            }
            .padding(16)
        }
        .nyxScreen()
        .navigationTitle("Year in review")
        .navigationBarTitleDisplayMode(.inline)
        .task(id: year) {
            recap = nil
            do {
                recap = try await GalleryAPIClient.shared.yearRecap(year: year)
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }
}

struct YearRecap: Decodable {
    struct TopPost: Decodable {
        var id: Int
        var title: String?
        var views: Int?
        var likeCount: Int?
    }
    var year: Int?
    var postCount: Int?
    var totalViews: Int?
    var totalLikesReceived: Int?
    var totalCommentsReceived: Int?
    var likesGiven: Int?
    var topTag: String?
    var topPost: TopPost?
}

extension GalleryAPIClient {
    func yearRecap(year: Int) async throws -> YearRecap {
        try await requestJSON("/api/me/year-recap", query: ["year": String(year)])
    }
}
