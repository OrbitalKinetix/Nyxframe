import AVFoundation
import SwiftUI
import TVServices

@main
struct NyxframeTVApp: App {
    @StateObject private var session = SessionStore()
    @StateObject private var unreadCounts = UnreadCountsService()
    @StateObject private var music = TVBackgroundMusic.shared
    @StateObject private var tabs = TVTabRouter()

    init() {
        // Music starts before anything else -- before the backend origin
        // resolves, before sign-in -- so the very first thing a viewer
        // hears on launch is the soundtrack, with no interaction needed.
        Task { @MainActor in
            TVBackgroundMusic.shared.start()
        }
    }

    var body: some Scene {
        WindowGroup {
            TVRootView()
                .environmentObject(session)
                .environmentObject(unreadCounts)
                .environmentObject(music)
                .environmentObject(tabs)
                .preferredColorScheme(.dark)
        }
    }
}

enum TVTab: Hashable {
    case home, watch, channels, discover, trending, search, nightGallery, library, inbox, account
}

#if DEBUG
extension TVTab {
    /// The UI checks' names for the tabs.
    init?(uiName: String) {
        let all: [String: TVTab] = ["home": .home, "watch": .watch, "channels": .channels, "discover": .discover, "trending": .trending,
                                    "search": .search, "nightGallery": .nightGallery, "library": .library, "inbox": .inbox, "account": .account]
        guard let t = all[uiName] else { return nil }
        self = t
    }
}
#endif

extension TVTab {
    /// Browse, Trending, Channels and Night Gallery share the Explore tab.
    var isExplore: Bool { [.discover, .trending, .channels, .nightGallery].contains(self) }
    /// The top bar's tag for this place (Explore's places share one).
    var barTab: TVTab { isExplore ? .discover : self }
}

@MainActor
final class TVTabRouter: ObservableObject {
    /// Where the app is: a tab, or one of Explore's places.
    @Published var selection: TVTab = .home {
        didSet { if selection.isExplore { explore = selection } }
    }
    /// The place Explore shows (kept when you leave the tab).
    @Published private(set) var explore: TVTab = .discover

    /// The top bar's binding: Explore's places all light the Explore tab,
    /// and picking Explore goes back to the place last open there.
    var bar: Binding<TVTab> {
        Binding(get: { self.selection.barTab }, set: { new in
            if new != self.selection.barTab { self.selection = new == .discover ? self.explore : new }
        })
    }
}

/// Something a link opened (Top Shelf, a party invite, "Open in app"),
/// shown over whatever tab is up.
enum TVLinkTarget: Identifiable {
    case play(mediaId: Int, startAt: Double)
    case media(Int)
    case user(String)
    case collection(Int)
    case search(String)
    case party(String)

    var id: String {
        switch self {
        case .play(let id, let t): return "play-\(id)-\(t)"
        case .media(let id): return "media-\(id)"
        case .user(let name): return "user-\(name)"
        case .collection(let id): return "collection-\(id)"
        case .search(let q): return "search-\(q)"
        case .party(let code): return "party-\(code)"
        }
    }

    /// The core's reading of the link (`parseDeepLink`): a start time means
    /// "play it" (the Top Shelf's Play button), else open the post.
    init?(_ link: DeepLink) {
        switch link {
        case .media(let id, let start, _):
            if let start { self = .play(mediaId: Int(id), startAt: start) } else { self = .media(Int(id)) }
        case .party(let code): self = .party(code)
        case .user(let username): self = .user(username)
        case .search(let query): self = .search(query)
        case .collection(let id): self = .collection(Int(id))
        }
    }
}

struct TVRootView: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var unreadCounts: UnreadCountsService
    @EnvironmentObject private var music: TVBackgroundMusic
    @EnvironmentObject private var tabs: TVTabRouter
    @ObservedObject private var pip = TVPictureInPicture.shared
    @Environment(\.scenePhase) private var scenePhase
    @State private var link: TVLinkTarget?

    var body: some View {
        Group {
            if session.isBootstrapping {
                TVSplashView()
            } else {
                topBar
            }
        }
        // The remote's play/pause button toggles the soundtrack while
        // browsing. (Inside the video player, AVKit keeps the button for
        // the video itself.)
        .onPlayPauseCommand { music.toggle() }
        .tint(Color(hex: session.currentUser?.userSettings?.accentColor ?? Appearance.defaultAccentHex))
        .task {
            #if DEBUG
            // Simulator UI checks (.github/workflows/tvos-ui-check.yml): a
            // session and the tab to open come in the launch environment.
            // Debug builds only; release builds never read these.
            let env = ProcessInfo.processInfo.environment
            if let token = env["NYX_UI_TOKEN"], !token.isEmpty { GalleryAPIClient.shared.authToken = token }
            if let tab = env["NYX_UI_TAB"].flatMap(TVTab.init(uiName:)) { tabs.selection = tab }
            #endif
            music.start()
            await session.bootstrap()
            updatePolling()
            TVTopShelf.refresh()
        }
        .onChange(of: session.currentUser?.id) { _, _ in
            updatePolling()
            TVTopShelf.refresh()
            music.accountChanged()
        }
        .onChange(of: scenePhase) { _, phase in
            switch phase {
            case .active:
                music.ensurePlaying()
                updatePolling()
                Task {
                    await session.refreshCurrentUser()
                    await unreadCounts.refresh()
                }
            case .background:
                // Nobody's looking: no polling, and the Top Shelf gets
                // today's picks for the Home screen.
                unreadCounts.stopPolling()
                TVTopShelf.refresh()
            default:
                break
            }
        }
        .onOpenURL { url in
            if let parsed = parseDeepLink(url: url.absoluteString), let target = TVLinkTarget(parsed) { link = target }
        }
        .fullScreenCover(item: $link) { target in
            TVLinkScreen(target: target, name: session.currentUser?.displayName ?? session.currentUser?.username ?? "Apple TV")
                .environmentObject(session)
                .environmentObject(tabs)
        }
        // Picture in Picture brought back full screen.
        .fullScreenCover(item: $pip.presented) { restored in
            TVVideoPlayerScreen(media: restored.media, restored: restored)
        }
    }

    /// Prism (2026-12-20): one centred top bar on every tvOS version, seven
    /// places, with Explore holding Browse, Trending, Channels and Night
    /// Gallery behind its own slanted switch.
    private var topBar: some View {
        TabView(selection: tabs.bar) {
            // Seven tabs with icons and words ran past the bar's edges ("ome" on Me, Me cut on
            // Home): words only, and Search as the magnifier, as Apple's own TV apps do.
            TVTabStack { TVHomeScreen() }
                .tabItem { Text("Home") }
                .tag(TVTab.home)
            TVTabStack { TVWatchScreen() }
                .tabItem { Text("Watch") }
                .tag(TVTab.watch)
            TVTabStack { TVExploreScreen() }
                .tabItem { Text("Explore") }
                .tag(TVTab.discover)
            TVTabStack { SearchScreen() }
                .tabItem { Image(systemName: "magnifyingglass").accessibilityLabel("Search") }
                .tag(TVTab.search)
            TVTabStack { LibraryScreen() }
                .tabItem { Text("Library") }
                .tag(TVTab.library)
            TVTabStack { InboxScreen() }
                // tvOS has no tab badges: the unread count rides in the title.
                .tabItem { Text(unreadTotal > 0 ? "Inbox \(compactCount(n: Int64(unreadTotal)))" : "Inbox") }
                .tag(TVTab.inbox)
            TVTabStack { AccountScreen() }
                .tabItem { Text(session.currentUser == nil ? "Sign In" : "Me") }
                .tag(TVTab.account)
        }
    }

    private var unreadTotal: Int { unreadCounts.notifications + unreadCounts.messages }

    private func updatePolling() {
        if session.currentUser != nil {
            unreadCounts.startPolling()
            // Live sync: a video handed over from the phone or a browser
            // plays here at the same second; a remote sign-out ends the session.
            SyncService.shared.onHandoff = { h in link = .play(mediaId: Int(h.mediaId), startAt: h.t) }
            SyncService.shared.onSignedOut = { Task { await session.logout() } }
            SyncService.shared.start()
            Task {
                if let h = try? await NyxCoreBridge.shared.handoffTake() { link = .play(mediaId: Int(h.mediaId), startAt: h.t) }
            }
        } else {
            SyncService.shared.stop()
            unreadCounts.stopPolling()
            unreadCounts.reset()
        }
    }
}

/// What a link opened, full screen; Menu goes back.
private struct TVLinkScreen: View {
    let target: TVLinkTarget
    let name: String
    @State private var partyMedia: Int?
    @State private var problem: String?

    var body: some View {
        switch target {
        case .play(let id, let startAt):
            TVMediaPlayerLoader(mediaId: id, startAt: startAt)
        case .media(let id):
            TVTabStack { MediaDetailScreen(mediaId: id, siblings: []) }
        case .user(let username):
            TVTabStack { ProfileScreen(username: username) }
        case .collection(let id):
            TVTabStack { CollectionDetailScreen(collectionId: id) }
        case .search(let query):
            TVTabStack { SearchScreen(initialQuery: query) }
        case .party(let code):
            ZStack {
                if let partyMedia {
                    TVMediaPlayerLoader(mediaId: partyMedia, party: TVPartyTicket(code: code, hostKey: "", inviteURL: "", name: name))
                } else if let problem {
                    TVMessageView(systemImage: "person.3", title: "Couldn't join the party", message: problem)
                } else {
                    ProgressView()
                }
            }
            .task {
                do { partyMedia = Int(try await NyxCoreBridge.shared.partyMedia(code: code)) } catch { problem = error.coreMessage }
            }
        }
    }
}

/// Keeps the Top Shelf's snapshot fresh: the Rust core writes it into the
/// App Group (`refreshTopShelf`) and tvOS is told to ask the Top Shelf
/// extension again.
@MainActor
enum TVTopShelf {
    private static var running = false
    private static var last = Date.distantPast

    static func refresh() {
        guard !running, Date().timeIntervalSince(last) > 60 else { return }
        running = true
        last = Date()
        let directory = AppGroup.container.appendingPathComponent("TopShelf", isDirectory: true).path
        Task {
            defer { running = false }
            if (try? await NyxCoreBridge.shared.refreshTopShelf(directory: directory)) != nil {
                TVTopShelfContentProvider.topShelfContentDidChange()
            }
        }
    }
}

struct TVSplashView: View {
    @EnvironmentObject private var music: TVBackgroundMusic

    var body: some View {
        VStack(spacing: 36) {
            TVWordmark(size: 110)
            ProgressView()
            if let title = music.currentTitle {
                Label(title, systemImage: "music.note").foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .tvScreenBackground()
    }
}

/// A small "now playing" line for screens that show the soundtrack.
struct TVNowPlayingBadge: View {
    @EnvironmentObject private var music: TVBackgroundMusic

    var body: some View {
        switch music.state {
        case .playing:
            if let title = music.currentTitle {
                Label(title, systemImage: "music.note").font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
        case .silencedForVideo:
            Label("Music paused for video", systemImage: "speaker.slash").font(.caption).foregroundStyle(.secondary)
        case .off:
            Label("Music off", systemImage: "speaker.slash").font(.caption).foregroundStyle(.secondary)
        case .unavailable(let message):
            Label(message, systemImage: "exclamationmark.triangle").font(.caption).foregroundStyle(.secondary).lineLimit(1)
        case .idle, .loading:
            EmptyView()
        }
    }
}
