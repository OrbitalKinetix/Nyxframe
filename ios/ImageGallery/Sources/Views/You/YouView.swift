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
            VStack(alignment: .leading, spacing: 32) {
                if let user {
                    identity(user)
                    snapshot
                    SuggestedPeopleRow()
                    menu(user)
                }
            }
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

    /// The cover: a big ringed avatar on a glow, the name as a serif
    /// headline, handle in mono, share pill.
    private func identity(_ user: GalleryUser) -> some View {
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 10) {
                Text("MEMBER · \(Nyx.dateline())").font(Nyx.eyebrow).tracking(2).foregroundStyle(Nyx.mist)
                Rectangle().fill(Nyx.hairline).frame(height: 1)
            }
            HStack(alignment: .bottom, spacing: 16) {
                CinemaAvatar(url: user.avatarUrl, name: user.displayName ?? user.username, size: 92, ring: true)
                VStack(alignment: .leading, spacing: 6) {
                    (Text(user.displayName?.nilIfEmpty ?? user.username).foregroundColor(Nyx.ink) + Text(".").foregroundColor(.accentColor))
                        .font(Nyx.display(32))
                        .lineLimit(2)
                        .minimumScaleFactor(0.6)
                    Text("@\(user.username)").font(Nyx.mono(13, weight: .semibold)).foregroundStyle(Nyx.mist)
                }
                Spacer(minLength: 0)
            }
            HStack(spacing: 10) {
                NavigationLink { ProfileView(username: user.username) } label: {
                    Label("View channel", systemImage: "person.crop.square")
                }
                .buttonStyle(CinemaPillStyle(prominent: true))
                ShareLink(item: ProfileLinks.shareURL(username: user.username)) {
                    Label("Share", systemImage: "square.and.arrow.up")
                }
                .buttonStyle(CinemaPillStyle())
                .accessibilityLabel("Share channel")
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 8)
        .background(alignment: .topLeading) {
            Circle()
                .fill(RadialGradient(colors: [Color.accentColor.opacity(0.35), .clear], center: .center, startRadius: 4, endRadius: 140))
                .frame(width: 280, height: 280)
                .offset(x: -60, y: -40)
                .allowsHitTesting(false)
        }
    }

    /// Studio numbers as a newspaper stat strip: three big serif figures
    /// split by hairlines.
    private var snapshot: some View {
        let active = studio.items.filter { $0.deletedAt == nil }
        let views = active.reduce(0) { $0 + ($1.views ?? 0) }
        let likes = active.reduce(0) { $0 + ($1.likeCount ?? 0) }
        return VStack(alignment: .leading, spacing: 14) {
            NyxIndexHeader(kicker: "Studio", title: "Your numbers") { CinemaSeeAll { StudioView() } }
            NavigationLink { StudioView() } label: {
                HStack(spacing: 0) {
                    figure("Views", CinemaFormat.compact(views))
                    Rectangle().fill(Nyx.hairline).frame(width: 1, height: 52)
                    figure("Likes", CinemaFormat.compact(likes))
                    Rectangle().fill(Nyx.hairline).frame(width: 1, height: 52)
                    figure("Posts", "\(active.count)")
                }
                .padding(.vertical, 16)
                .nyxGlass(radius: Nyx.Radius.panel)
                .padding(.horizontal, 16)
            }
            .buttonStyle(NyxPressStyle(scale: 0.98))
        }
    }

    private func figure(_ label: String, _ value: String) -> some View {
        VStack(spacing: 4) {
            Text(value)
                .font(Nyx.display(30))
                .foregroundStyle(Nyx.ink)
                .lineLimit(1)
                .minimumScaleFactor(0.5)
            Text(label.uppercased()).font(Nyx.eyebrow).tracking(1.6).foregroundStyle(Nyx.mist)
        }
        .frame(maxWidth: .infinity)
    }

    /// The table of contents: numbered entries, a serif title each.
    private func menu(_ user: GalleryUser) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            NyxIndexHeader(kicker: "Contents", title: "Everything else")
            VStack(spacing: 0) {
                row(1, "Your channel", "person.crop.square") { ProfileView(username: user.username) }
                row(2, "Studio", "film") { StudioView() }
                row(3, "Collections", "square.stack") { CollectionsListView() }
                row(4, "Friends", "person.2", badge: friendRequests.incoming.count) { FriendRequestsView() }
                row(5, "Liked", "heart") { FollowingLikedView(mode: .liked) }
                row(6, "Year in review", "sparkles") { YearRecapView() }
                row(7, "Apps", "square.grid.2x2") { SiteAppsView() }
                row(8, "Status", "waveform.path.ecg") { SiteStatusView() }
                row(9, "Join a watch party", "person.3") { JoinPartyView() }
                row(10, "Settings", "gearshape") { SettingsView() }
                if user.siteOwner == true {
                    row(11, "Admin", "shield.lefthalf.filled") { AdminHomeView() }
                }
                Button(role: .destructive) {
                    Task { await session.logout() }
                } label: {
                    HStack(spacing: 14) {
                        Text("—").font(Nyx.mono(11, weight: .bold)).frame(width: 22, alignment: .leading)
                        Text("Sign out").font(.system(size: 17, weight: .semibold, design: .serif))
                        Spacer()
                        Image(systemName: "rectangle.portrait.and.arrow.right")
                    }
                    .padding(.vertical, 16)
                    .padding(.horizontal, 16)
                    .foregroundStyle(Nyx.ember)
                }
            }
            .nyxGlass(radius: Nyx.Radius.panel)
            .padding(.horizontal, 16)
        }
    }

    private func row<D: View>(_ n: Int, _ title: String, _ icon: String, badge: Int = 0, @ViewBuilder destination: @escaping () -> D) -> some View {
        VStack(spacing: 0) {
            NavigationLink(destination: destination) {
                HStack(spacing: 14) {
                    Text(Nyx.index(n)).font(Nyx.mono(11, weight: .bold)).foregroundStyle(Color.accentColor).frame(width: 22, alignment: .leading)
                    Text(title).font(.system(size: 17, weight: .semibold, design: .serif)).foregroundStyle(Nyx.ink)
                    Spacer()
                    if badge > 0 {
                        Text("\(badge)")
                            .font(Nyx.mono(10, weight: .bold))
                            .padding(.horizontal, 7)
                            .padding(.vertical, 2)
                            .background(Capsule().fill(Nyx.ember))
                            .foregroundStyle(.white)
                            .nyxGlow(Nyx.ember, radius: 6)
                    }
                    Image(systemName: icon).font(.system(size: 14)).foregroundStyle(Nyx.mist).frame(width: 22)
                }
                .padding(.vertical, 15)
                .padding(.horizontal, 16)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            Rectangle().fill(Nyx.hairline).frame(height: 1).padding(.leading, 52)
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
                Text("YOUR YEAR ON NYXFRAME").font(Nyx.eyebrow).tracking(2.4).foregroundStyle(Nyx.mist)
                Text(String(year))
                    .font(.system(size: 110, weight: .black, design: .serif))
                    .foregroundStyle(Nyx.neon())
                    .nyxGlow(.accentColor, radius: 26)
                    .minimumScaleFactor(0.6)
                    .lineLimit(1)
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
                                Text("YOUR BIGGEST POST").font(Nyx.eyebrow).tracking(1.8).foregroundStyle(Nyx.ember)
                                Text(top.title?.nilIfEmpty ?? "Untitled").font(Nyx.display(24)).foregroundStyle(Nyx.ink)
                                Text("\(CinemaFormat.compact(top.views ?? 0)) VIEWS · \(top.likeCount ?? 0) LIKES").font(Nyx.mono(11)).foregroundStyle(Nyx.mist)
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
