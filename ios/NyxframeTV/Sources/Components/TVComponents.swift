import SwiftUI

// MARK: - Navigation

/// Every push destination in the TV app. One enum so each tab's
/// NavigationStack can resolve the same set of screens.
enum TVRoute: Hashable {
    case media(id: Int, siblings: [Int])
    case user(String)
    case collection(Int)
    case directMessages(userId: Int, name: String)
    case groupThread(id: Int, name: String)
    case slideshow(items: [MediaItem])
    /// Night Gallery: the server's deck ("" = everything, or "tag=…").
    case nightGallery(query: String)
    /// The Channels guide as a page of its own (Home's Channels button): Back comes home.
    case channels
}

/// Owns one tab's navigation stack, so any screen in that tab can push a
/// destination from code (a card's action, "Surprise Me", a notification).
@MainActor
final class TVNavigator: ObservableObject {
    @Published var path = NavigationPath()

    func push(_ route: TVRoute) { path.append(route) }

    func openMedia(_ item: MediaItem, in list: [MediaItem]) {
        push(.media(id: item.id, siblings: list.map(\.id)))
    }

    func popToRoot() { path = NavigationPath() }
}

/// A tab's NavigationStack wired to its own navigator and every route.
struct TVTabStack<Content: View>: View {
    @StateObject private var navigator = TVNavigator()
    @ViewBuilder let content: () -> Content

    var body: some View {
        NavigationStack(path: $navigator.path) {
            content().tvRouteDestinations()
        }
        .environmentObject(navigator)
    }
}

extension View {
    /// Registers every `TVRoute` destination on the enclosing
    /// NavigationStack.
    func tvRouteDestinations() -> some View {
        navigationDestination(for: TVRoute.self) { route in
            switch route {
            case .media(let id, let siblings):
                MediaDetailScreen(mediaId: id, siblings: siblings)
            case .user(let username):
                ProfileScreen(username: username)
            case .collection(let id):
                CollectionDetailScreen(collectionId: id)
            case .directMessages(let userId, let name):
                DirectMessageScreen(userId: userId, name: name)
            case .groupThread(let id, let name):
                GroupThreadScreen(threadId: id, name: name)
            case .slideshow(let items):
                SlideshowScreen(items: items)
            case .nightGallery(let query):
                NightGalleryScreen(query: query)
            case .channels:
                ChannelsScreen(takesFocus: true)
                    .padding(.top, 20)
                    .tvScreenBackground()
            }
        }
    }
}

// MARK: - Palette

/// Nocturne at ten feet: the iPhone app's night palette (indigo sky,
/// violet and magenta glows, a static starfield) with editorial type --
/// numbered section heads, a monospaced kicker, big bold titles.
enum TVTheme {
    static let accent = Color(hex: Appearance.defaultAccentHex)
    /// Neon magenta (the iPhone's `Nyx.ember`).
    static let ember = Color(hex: "#ff4fd8")
    static let violet = Color(hex: "#8b5cff")
    static let cyan = Color(hex: "#4fe3ff")
    static let skyTop = Color(hex: "#07061a")
    static let skyBottom = Color(hex: "#0c0a22")
    static let glow = Color(hex: "#3a1e86")
    static let glowAlt = Color(hex: "#5c1860")
    static let star = Color(hex: "#ede9ff")
    static let mist = Color(hex: "#a8a2cc")
    static let base = skyTop
    static let panel = Color(hex: "#161236")
    static let background = LinearGradient(colors: [skyTop, skyBottom], startPoint: .top, endPoint: .bottom)
    static let gridSpacing: CGFloat = 44
    static let gridColumns = 4
    static let kicker: Font = .system(size: 22, weight: .semibold, design: .monospaced)

    /// "01", "02" … for section heads.
    static func index(_ n: Int) -> String { n < 10 ? "0\(n)" : "\(n)" }
}

/// The night sky behind every screen. Drawn once into a flattened layer
/// (gradients + a seeded starfield), so it costs nothing while the content
/// over it scrolls or lifts on focus.
struct TVNightSky: View {
    var body: some View {
        ZStack {
            TVTheme.background
            RadialGradient(colors: [TVTheme.glow.opacity(0.55), .clear], center: UnitPoint(x: 0.05, y: -0.05), startRadius: 20, endRadius: 1100)
            RadialGradient(colors: [TVTheme.glowAlt.opacity(0.35), .clear], center: UnitPoint(x: 1.05, y: 0.95), startRadius: 20, endRadius: 1000)
            Canvas { canvas, size in
                var state: UInt64 = 0x6E79_7866
                func next() -> Double {
                    state &+= 0x9E37_79B9_7F4A_7C15
                    var z = state
                    z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
                    z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
                    return Double((z ^ (z >> 31)) >> 11) / Double(1 << 53)
                }
                for _ in 0..<140 {
                    let x = next() * size.width, y = next() * size.height
                    let d = 1.0 + next() * 2.4
                    canvas.fill(Path(ellipseIn: CGRect(x: x, y: y, width: d, height: d)), with: .color(TVTheme.star.opacity(0.2 + next() * 0.55)))
                }
            }
        }
        .drawingGroup()
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

struct TVScreenBackground: ViewModifier {
    func body(content: Content) -> some View {
        content.background(TVNightSky().ignoresSafeArea())
    }
}

extension View {
    func tvScreenBackground() -> some View { modifier(TVScreenBackground()) }
}

/// A Prism section head: a slanted cyan tag with the index, the title in
/// spaced capitals, and a hairline that fades out to the right.
struct TVSectionHeader: View {
    var index: Int?
    let title: String

    var body: some View {
        HStack(alignment: .center, spacing: 20) {
            TVSlant(lean: 10)
                .fill(TVPrism.aurora)
                .frame(width: index == nil ? 34 : 64, height: 30)
                .overlay {
                    if let index {
                        Text(TVTheme.index(index)).font(.system(size: 18, weight: .black, design: .monospaced)).foregroundStyle(.black.opacity(0.85))
                    }
                }
            Text(title.uppercased()).font(.system(size: 30, weight: .heavy)).tracking(5).lineLimit(1)
            LinearGradient(colors: [TVTheme.cyan.opacity(0.45), .clear], startPoint: .leading, endPoint: .trailing)
                .frame(height: 2).frame(maxWidth: .infinity)
        }
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(.isHeader)
    }
}

/// A QR code from the Rust core's matrix (`qrCode`), drawn crisp at any
/// size on a white tile (phones read dark-on-light).
struct TVQRCodeView: View {
    let text: String
    var size: CGFloat = 320

    var body: some View {
        let code = qrCode(text: text)
        Canvas { canvas, area in
            guard let code, code.size > 0 else { return }
            let n = Int(code.size)
            let margin = area.width * 0.08
            let cell = (area.width - margin * 2) / CGFloat(n)
            var path = Path()
            for row in 0..<n {
                for col in 0..<n where code.modules[row * n + col] {
                    path.addRect(CGRect(x: margin + CGFloat(col) * cell, y: margin + CGFloat(row) * cell, width: cell + 0.5, height: cell + 0.5))
                }
            }
            canvas.fill(path, with: .color(.black))
        }
        .frame(width: size, height: size)
        .background(Color.white, in: RoundedRectangle(cornerRadius: 24))
        .accessibilityLabel("QR code")
    }
}

// MARK: - Media card

/// A focusable poster for one post. Uses tvOS's `.card` button style, which
/// gives the native lift-and-parallax focus effect.
struct TVMediaCard: View {
    let item: MediaItem
    /// Fixed width for shelves; nil fills the grid column it sits in.
    var width: CGFloat? = nil
    /// Called when the card gains focus (Home's spotlight follows it).
    var onFocus: (() -> Void)? = nil
    /// Watched so far (0...1), drawn as a bar under the picture.
    var progress: Double? = nil
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            // Prism card: a 16:9 picture (cropped, so no image can push the
            // card out of its column) with the title on a dark fade at the
            // bottom and the cut corner top right.
            Color.clear
                .aspectRatio(16 / 9, contentMode: .fit)
                .overlay { TVMediaThumbnail(item: item) }
                .overlay(alignment: .bottomLeading) { TVCardCaption(title: item.title?.nilIfEmpty ?? "Untitled", subtitle: item.displayName ?? item.username ?? "Nyxframe", progress: progress) }
                .clipped()
                .frame(width: width)
                .background { if let onFocus { TVFocusProbe(onFocus: onFocus) } }
        }
        .buttonStyle(TVPrismCardStyle())
    }
}

/// The title block on a Prism card: a fade, the title, who made it, and the
/// watched bar along the bottom in the aurora colours.
struct TVCardCaption: View {
    let title: String
    let subtitle: String
    var progress: Double? = nil

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title).font(.callout.weight(.bold)).lineLimit(1)
            Text(subtitle.uppercased()).font(.caption2.weight(.semibold)).tracking(1.5).foregroundStyle(TVTheme.cyan.opacity(0.9)).lineLimit(1)
        }
        .padding(.horizontal, 18)
        .padding(.top, 34)
        .padding(.bottom, progress.map { $0 > 0 } == true ? 20 : 14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(LinearGradient(colors: [.clear, TVTheme.skyTop.opacity(0.92)], startPoint: .top, endPoint: .bottom))
        .overlay(alignment: .bottomLeading) {
            if let progress, progress > 0 {
                GeometryReader { g in
                    Rectangle().fill(TVPrism.aurora).frame(width: g.size.width * min(1, progress), height: 6)
                        .frame(maxHeight: .infinity, alignment: .bottom)
                }
            }
        }
    }
}

/// Tells its owner when the button it sits in gains focus.
struct TVFocusProbe: View {
    @Environment(\.isFocused) private var focused
    let onFocus: () -> Void

    var body: some View {
        Color.clear.onChange(of: focused) { _, now in if now { onFocus() } }
    }
}

/// A neon edge on the focused card (on top of tvOS's own lift): one stroke
/// and one shadow, only while focused.
struct TVFocusGlow: ViewModifier {
    @Environment(\.isFocused) private var focused

    func body(content: Content) -> some View {
        content
            .overlay(TVNotch().stroke(TVPrism.aurora, lineWidth: 4).opacity(focused ? 1 : 0))
            .shadow(color: TVTheme.cyan.opacity(focused ? 0.3 : 0), radius: focused ? 24 : 0)
    }
}

/// Starts loading the posters a few cards past the one that just came on
/// screen, so a fast swipe along a shelf finds them decoded already.
enum TVImagePrefetch {
    static func ahead(of item: MediaItem, in list: [MediaItem], count: Int = 4) {
        guard let i = list.firstIndex(where: { $0.id == item.id }) else { return }
        let urls = list.dropFirst(i + 1).prefix(count).compactMap { $0.thumbUrl.flatMap(URL.init(string:)) }
        for url in urls where DecodedImageMemoryCache.shared.image(for: url) == nil {
            Task(priority: .utility) { _ = try? await ImageCache.shared.loadImage(for: url) }
        }
    }
}

struct TVMediaThumbnail: View {
    let item: MediaItem

    var body: some View {
        ZStack(alignment: .topTrailing) {
            if item.locked == true {
                ZStack {
                    Color.black.opacity(0.6)
                    VStack(spacing: 8) {
                        Image(systemName: "lock.fill").font(.title2)
                        Text("18+").font(.caption.bold())
                    }
                    .foregroundStyle(.secondary)
                }
            } else {
                CachedAsyncImage(url: item.thumbUrl.flatMap(URL.init(string:))) { phase in
                    switch phase {
                    case .success(let image):
                        image.resizable().scaledToFill()
                    case .failure:
                        ZStack {
                            Color.white.opacity(0.06)
                            Image(systemName: item.isVideo ? "film" : "photo").font(.title).foregroundStyle(.secondary)
                        }
                    default:
                        Color.white.opacity(0.06)
                    }
                }
                .blur(radius: item.requiresAdultBlur == true ? 30 : 0)
            }
            if item.isVideo {
                Image(systemName: "play.fill")
                    .font(.caption.bold())
                    .padding(10)
                    // Solid tint instead of a material: a live blur per card
                    // is costly on Apple TV HD, especially during the focus
                    // lift animation.
                    .background(Color.black.opacity(0.55), in: Circle())
                    .padding(12)
            }
        }
    }
}

// MARK: - Grid & shelves

/// A vertically scrolling grid of media cards that asks for the next page
/// as focus approaches the end.
struct TVMediaGrid: View {
    let items: [MediaItem]
    var onReachEnd: ((MediaItem) -> Void)?
    /// Bound to the first card, for a screen that moves focus onto it after loading.
    var firstFocus: FocusState<Bool>.Binding?
    let onSelect: (MediaItem, [MediaItem]) -> Void

    /// Always four across. Spacing leaves room for the focused card's lift
    /// so it grows over the gap, never under its neighbour.
    private let columns = Array(repeating: GridItem(.flexible(), spacing: TVTheme.gridSpacing, alignment: .top), count: TVTheme.gridColumns)

    var body: some View {
        LazyVGrid(columns: columns, alignment: .leading, spacing: TVTheme.gridSpacing) {
            ForEach(items) { item in
                TVMediaCard(item: item) { onSelect(item, items) }
                    .onAppear { onReachEnd?(item) }
                    .modifier(TVFirstFocus(binding: item.id == items.first?.id ? firstFocus : nil))
            }
        }
        .focusSection()
    }
}

/// `.focused(binding)` when there is a binding, nothing otherwise.
struct TVFirstFocus: ViewModifier {
    let binding: FocusState<Bool>.Binding?

    func body(content: Content) -> some View {
        if let binding { content.focused(binding) } else { content }
    }
}

/// A titled horizontal row of cards -- the classic TV "shelf".
struct TVMediaShelf: View {
    let title: String
    let items: [MediaItem]
    /// The editorial number in the head ("01"), if any.
    var index: Int?
    var onFocus: ((MediaItem) -> Void)? = nil
    let onSelect: (MediaItem, [MediaItem]) -> Void

    var body: some View {
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: 20) {
                TVSectionHeader(index: index, title: title)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(spacing: TVTheme.gridSpacing) {
                        ForEach(items) { item in
                            TVMediaCard(item: item, width: 340, onFocus: onFocus.map { f -> () -> Void in { f(item) } }) { onSelect(item, items) }
                                .onAppear { TVImagePrefetch.ahead(of: item, in: items) }
                        }
                    }
                    .padding(.vertical, 30)
                }
                .scrollClipDisabled()
            }
            .focusSection()
        }
    }
}

// MARK: - People

struct TVAvatar: View {
    let urlString: String?
    let name: String
    var size: CGFloat = 72

    var body: some View {
        CachedAsyncImage(url: urlString.flatMap(URL.init(string:))) { phase in
            switch phase {
            case .success(let image):
                image.resizable().scaledToFill()
            default:
                ZStack {
                    TVTheme.accent.opacity(0.35)
                    Text(String(name.prefix(1)).uppercased())
                        .font(.system(size: size * 0.42, weight: .bold))
                }
            }
        }
        .frame(width: size, height: size)
        .clipShape(Circle())
    }
}

struct TVUserChip: View {
    let username: String
    let displayName: String?
    let avatarUrl: String?
    var subtitle: String?

    var body: some View {
        NavigationLink(value: TVRoute.user(username)) {
            HStack(spacing: 20) {
                TVRingAvatar(url: avatarUrl, name: displayName ?? username, size: 86, fill: 0.7)
                VStack(alignment: .leading, spacing: 4) {
                    Text(displayName ?? username).font(.headline).foregroundStyle(TVTheme.cyan)
                    Text(subtitle ?? "@\(username)").font(.caption).foregroundStyle(TVTheme.mist)
                }
                Spacer(minLength: 0)
            }
            .padding(.vertical, 12)
            .padding(.horizontal, 18)
        }
        .buttonStyle(TVPrismCardStyle(cut: 20))
    }
}

// MARK: - States

struct TVLoadingView: View {
    var label = "Loading…"
    var body: some View {
        VStack(spacing: 24) {
            ProgressView()
            Text(label).foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, minHeight: 400)
    }
}

struct TVMessageView: View {
    let systemImage: String
    let title: String
    var message: String?
    var retry: (() -> Void)?

    var body: some View {
        VStack(spacing: 24) {
            Image(systemName: systemImage).font(.system(size: 64)).foregroundStyle(.secondary)
            Text(title).font(.title3.bold())
            if let message { Text(message).foregroundStyle(.secondary).multilineTextAlignment(.center) }
            if let retry {
                Button("Try Again", action: retry).tvChip(prominent: true)
            }
        }
        .frame(maxWidth: 900, minHeight: 400)
        .frame(maxWidth: .infinity)
    }
}

/// Shown on screens that need an account, with a jump to the Account tab.
struct TVSignInPrompt: View {
    let reason: String
    @EnvironmentObject private var tabs: TVTabRouter

    var body: some View {
        VStack(spacing: 28) {
            Image(systemName: "person.crop.circle.badge.plus").font(.system(size: 72)).foregroundStyle(TVTheme.cyan)
            Text("Sign in to Nyxframe").font(.title2.bold())
            Text(reason).foregroundStyle(.secondary).multilineTextAlignment(.center)
            Button("Go to Sign In") { tabs.selection = .account }.tvChip(prominent: true)
        }
        .frame(maxWidth: 900, minHeight: 500)
        .frame(maxWidth: .infinity)
    }
}

// MARK: - Pills

struct TVPill: View {
    let title: String
    let isSelected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) { Text(title) }
            .tvChip(selected: isSelected)
    }
}

extension Int {
    /// 1234 -> "1.2K", like the web app's numberish().
    var compactString: String {
        switch self {
        case 1_000_000...: return String(format: "%.1fM", Double(self) / 1_000_000)
        case 1_000...: return String(format: "%.1fK", Double(self) / 1_000)
        default: return String(self)
        }
    }
}

extension Int64 {
    var compactString: String { Int(clamping: self).compactString }
}

/// A card for a core `FeedItem` (search by meaning, Watch), same look as
/// `TVMediaCard`.
struct TVFeedCard: View {
    let item: FeedItem
    var width: CGFloat = 340
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Color.clear
                .aspectRatio(16 / 9, contentMode: .fit)
                .overlay {
                    CachedAsyncImage(url: item.posterURL ?? item.thumbUrl.flatMap(URL.init(string:))) { phase in
                        switch phase {
                        case .success(let image): image.resizable().scaledToFill()
                        default: Color.white.opacity(0.06)
                        }
                    }
                }
                .overlay(alignment: .bottomLeading) { TVCardCaption(title: item.displayTitle, subtitle: item.creator) }
                .clipped()
                .frame(width: width)
        }
        .buttonStyle(TVPrismCardStyle())
    }
}
