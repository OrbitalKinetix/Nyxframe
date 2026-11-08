import SwiftUI

// The website's site-level extras on the phone: the announcement banner
// (Home), suggested people (You), the Apps page and the status page.

/// The site-wide announcement or maintenance notice, as on the website.
/// Dismissing hides that exact message; a new message shows again.
struct SiteAnnouncementBanner: View {
    @AppStorage("dismissedAnnouncement") private var dismissed = ""
    @State private var notice: (text: String, level: String)?

    var body: some View {
        Group {
            if let notice, notice.text != dismissed {
                HStack(alignment: .top, spacing: 12) {
                    Image(systemName: icon(notice.level))
                        .font(.system(size: 17, weight: .semibold))
                        .foregroundStyle(tint(notice.level))
                        .padding(.top, 1)
                    Text(notice.text)
                        .font(.subheadline)
                        .foregroundStyle(.primary)
                        .fixedSize(horizontal: false, vertical: true)
                    Spacer(minLength: 0)
                    Button {
                        withAnimation(.easeOut(duration: 0.2)) { dismissed = notice.text }
                    } label: {
                        Image(systemName: "xmark").font(.caption.weight(.bold)).foregroundStyle(Nyx.mist)
                    }
                    .accessibilityLabel("Dismiss")
                }
                .padding(14)
                .background(tint(notice.level).opacity(0.12), in: RoundedRectangle(cornerRadius: Nyx.Radius.panel, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: Nyx.Radius.panel, style: .continuous).strokeBorder(tint(notice.level).opacity(0.35)))
                .transition(.opacity.combined(with: .move(edge: .top)))
            }
        }
        .task {
            guard let a = try? await GalleryAPIClient.shared.siteAnnouncement() else { return }
            if a.maintenanceMode == true, let m = a.maintenanceMessage?.nilIfEmpty {
                notice = (m, "warning")
            } else if a.announcementActive == true, let m = a.announcementMessage?.nilIfEmpty {
                notice = (m, a.announcementLevel ?? "info")
            } else {
                notice = nil
            }
        }
    }

    private func icon(_ level: String) -> String {
        switch level {
        case "warning": return "exclamationmark.triangle.fill"
        case "error", "critical": return "exclamationmark.octagon.fill"
        case "success": return "checkmark.seal.fill"
        default: return "megaphone.fill"
        }
    }

    private func tint(_ level: String) -> Color {
        switch level {
        case "warning": return .orange
        case "error", "critical": return .red
        case "success": return .green
        default: return Color.accentColor
        }
    }
}

/// "People to follow": a row of creators from `/api/users/suggested`,
/// each with a Follow button. Hidden when there's no one to suggest.
struct SuggestedPeopleRow: View {
    @State private var people: [GalleryUser] = []
    @State private var following: Set<Int> = []
    @State private var busy: Set<Int> = []

    var body: some View {
        Group {
            if !people.isEmpty {
                VStack(alignment: .leading, spacing: 12) {
                    Text("PEOPLE TO FOLLOW").font(Nyx.eyebrow).tracking(1.6).foregroundStyle(Nyx.ember)
                    ScrollView(.horizontal, showsIndicators: false) {
                        HStack(spacing: 12) {
                            ForEach(people) { person in card(person) }
                        }
                    }
                }
            }
        }
        .task {
            guard people.isEmpty else { return }
            let list = (try? await GalleryAPIClient.shared.suggestedUsers(limit: 12)) ?? []
            people = list.filter { $0.followedByMe != true }
            following = Set(list.filter { $0.followedByMe == true }.map(\.id))
        }
    }

    private func card(_ person: GalleryUser) -> some View {
        let isFollowing = following.contains(person.id)
        return VStack(spacing: 8) {
            NavigationLink { ProfileView(username: person.username) } label: {
                VStack(spacing: 6) {
                    CinemaAvatar(url: person.avatarUrl, name: person.displayName ?? person.username, size: 58)
                    Text(person.displayName?.nilIfEmpty ?? person.username)
                        .font(.footnote.weight(.semibold))
                        .lineLimit(1)
                        .foregroundStyle(.primary)
                    Text("\(CinemaFormat.compact(person.mediaCount ?? 0)) posts")
                        .font(.caption2)
                        .foregroundStyle(Nyx.mist)
                }
            }
            .buttonStyle(.plain)
            Button(isFollowing ? "Following" : "Follow") {
                Task { await toggle(person, follow: !isFollowing) }
            }
            .buttonStyle(CinemaPillStyle(prominent: !isFollowing, active: isFollowing))
            .disabled(busy.contains(person.id))
        }
        .frame(width: 112)
        .padding(.vertical, 12)
        .nyxGlass(radius: Nyx.Radius.panel)
    }

    private func toggle(_ person: GalleryUser, follow: Bool) async {
        busy.insert(person.id)
        defer { busy.remove(person.id) }
        // Optimistic, rolled back if the server says no.
        if follow { following.insert(person.id) } else { following.remove(person.id) }
        do {
            try await GalleryAPIClient.shared.setFollowing(userId: person.id, following: follow)
            Haptics.light()
        } catch {
            if follow { following.remove(person.id) } else { following.insert(person.id) }
        }
    }
}

/// The website's Apps page: other apps made alongside Nyxframe, with the
/// newest build of each. Downloads open in Safari (AltStore / signing
/// tools take the IPA from there).
struct SiteAppsView: View {
    @State private var apps: [SiteApp] = []
    @State private var errorMessage: String?
    @State private var loaded = false

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                Text("Always the latest build. iPhone and Apple TV apps install with AltStore or a signing tool; the Android app installs directly.")
                    .font(.subheadline)
                    .foregroundStyle(Nyx.mist)
                if let errorMessage, apps.isEmpty {
                    InlineErrorView(message: errorMessage) { await load() }
                }
                ForEach(apps) { app in card(app) }
                if !loaded { ProgressView().frame(maxWidth: .infinity).padding(.top, 30) }
            }
            .padding(16)
        }
        .nyxScreen()
        .navigationTitle("Apps")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task { if apps.isEmpty { await load() } }
    }

    private func load() async {
        do {
            apps = try await GalleryAPIClient.shared.siteApps()
            errorMessage = nil
        } catch {
            if !error.isCancellation { errorMessage = error.localizedDescription }
        }
        loaded = true
    }

    /// "iPhone · 42.1 MB".
    static func buttonTitle(_ b: SiteApp.Build) -> String {
        guard let size = b.size, size > 0 else { return b.platformLabel }
        return b.platformLabel + " · " + ByteCountFormatter.string(fromByteCount: Int64(size), countStyle: .file)
    }

    private func card(_ app: SiteApp) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 14) {
                Group {
                    if let s = app.iconUrl, let u = URL(string: s) {
                        CachedAsyncImage(url: u) { phase in
                            if case .success(let image) = phase { image.resizable().scaledToFill() } else { Nyx.panel }
                        }
                    } else {
                        Nyx.panel
                    }
                }
                .frame(width: 56, height: 56)
                .clipShape(RoundedRectangle(cornerRadius: 13, style: .continuous))
                VStack(alignment: .leading, spacing: 3) {
                    Text(app.name).font(.headline)
                    if let b = app.builds.first, let v = b.versionLabel {
                        Text(v).font(.caption).foregroundStyle(Nyx.mist)
                    }
                }
                Spacer()
            }
            if let blurb = app.blurb?.nilIfEmpty {
                Text(blurb).font(.subheadline).foregroundStyle(Nyx.mist).fixedSize(horizontal: false, vertical: true)
            }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(app.builds, id: \.platform) { b in
                        if let s = b.downloadUrl, let u = URL(string: s) {
                            Link(destination: u) {
                                Label(Self.buttonTitle(b), systemImage: "arrow.down.circle")
                            }
                            .buttonStyle(CinemaPillStyle(prominent: b.platform == "ios"))
                        }
                    }
                    if let w = app.website, let u = URL(string: w) {
                        Link(destination: u) { Label("Open", systemImage: "safari") }
                            .buttonStyle(CinemaPillStyle())
                    }
                    if app.builds.isEmpty && app.website == nil {
                        Text("No build available yet.").font(.footnote).foregroundStyle(Nyx.dim)
                    }
                }
            }
        }
        .padding(16)
        .nyxGlass(radius: Nyx.Radius.panel)
    }
}

/// The website's status page: is everything up, how the media drive is
/// doing, and the incident history.
struct SiteStatusView: View {
    @State private var status: SiteStatus?
    @State private var errorMessage: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                if let s = status {
                    hero(s)
                    LazyVGrid(columns: [GridItem(.flexible(), spacing: 10), GridItem(.flexible(), spacing: 10)], spacing: 10) {
                        tile("Website & API", "Up", .green)
                        tile("Database", s.databaseReachable == true ? "Reachable" : "Unreachable", s.databaseReachable == true ? .green : .red)
                        tile("Open incidents", "\(s.activeIncidentCount ?? 0)", (s.activeIncidentCount ?? 0) > 0 ? .orange : .primary)
                        storageTile(s.storage)
                    }
                    if let state = s.storage?.state, state != "ok" {
                        Text("The media drive is busy writing (usually an upload). Thumbnails come from the server's memory meanwhile; new videos may take longer to start.")
                            .font(.footnote)
                            .foregroundStyle(Nyx.mist)
                    }
                    CinemaHeading(title: "Incident history")
                    let incidents = s.incidents ?? []
                    if incidents.isEmpty {
                        Text("No incidents reported.").foregroundStyle(Nyx.mist)
                    }
                    ForEach(incidents) { incident in row(incident) }
                } else if let errorMessage {
                    InlineErrorView(message: errorMessage) { await load() }
                } else {
                    ProgressView().frame(maxWidth: .infinity).padding(.top, 40)
                }
            }
            .padding(16)
        }
        .nyxScreen()
        .navigationTitle("Status")
        .navigationBarTitleDisplayMode(.inline)
        .refreshable { await load() }
        .task { await load() }
    }

    private func load() async {
        do {
            status = try await GalleryAPIClient.shared.siteStatus()
            errorMessage = nil
        } catch {
            if !error.isCancellation { errorMessage = error.localizedDescription }
        }
    }

    private func hero(_ s: SiteStatus) -> some View {
        let ok = s.ok == true
        return HStack(spacing: 14) {
            Circle()
                .fill(ok ? Color.green : Color.orange)
                .frame(width: 16, height: 16)
                .shadow(color: (ok ? Color.green : Color.orange).opacity(0.5), radius: 8)
            VStack(alignment: .leading, spacing: 2) {
                Text(ok ? "All systems normal" : "Some things need attention").font(.title3.weight(.bold))
                if let up = s.uptimeSeconds {
                    Text("Server up \(Self.duration(up))").font(.footnote).foregroundStyle(Nyx.mist)
                }
            }
            Spacer()
        }
        .padding(16)
        .nyxGlass(radius: Nyx.Radius.panel)
    }

    private func tile(_ label: String, _ value: String, _ color: Color) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label).font(.caption).foregroundStyle(Nyx.mist)
            Text(value).font(.headline).foregroundStyle(color)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
        .nyxGlass(radius: Nyx.Radius.card)
    }

    private func storageTile(_ storage: SiteStatus.Storage?) -> some View {
        switch storage?.state {
        case "ok": return tile("Media storage", "Fast", .green)
        case "busy": return tile("Media storage", "Busy", .orange)
        case .some: return tile("Media storage", "Slow right now", .red)
        case .none: return tile("Media storage", "—", .primary)
        }
    }

    private func row(_ i: SiteStatus.Incident) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text((i.severity ?? "info").uppercased()).font(.caption2.weight(.bold)).foregroundStyle(i.resolved == true ? Nyx.mist : .orange)
                Text(i.title ?? "Incident").font(.subheadline.weight(.semibold))
            }
            if let d = i.description?.nilIfEmpty { Text(d).font(.footnote).foregroundStyle(Nyx.mist) }
            Text(i.resolved == true ? "Resolved" : "Ongoing").font(.caption).foregroundStyle(Nyx.dim)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
        .nyxGlass(radius: Nyx.Radius.card)
    }

    static func duration(_ seconds: Int) -> String {
        let f = DateComponentsFormatter()
        f.allowedUnits = seconds >= 86_400 ? [.day, .hour] : [.hour, .minute]
        f.unitsStyle = .abbreviated
        return f.string(from: TimeInterval(seconds)) ?? "\(seconds)s"
    }
}
