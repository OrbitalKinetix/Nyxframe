import SwiftUI
import UIKit

/// "Nocturne Editorial" -- the app's visual language since the 2026-11
/// redesign. A gallery magazine printed on the night sky: deep indigo
/// backdrop with a sparse starfield, violet and magenta neon glows, huge
/// serif headlines, monospaced kickers ("01 — TRENDING") and mixed-size
/// mosaic grids. The viewer's own `accent_color` still drives `.tint`;
/// without one the accent is neon violet.
///
/// iOS-only on purpose: lives under Views/ (not Utils/, which the tvOS
/// target also compiles), since the TV app has its own focus-driven look.
enum Nyx {
    // MARK: Palette

    /// Top of the night gradient.
    static let skyTop = rgb(0x07061A)
    /// Bottom of the night gradient.
    static let skyBottom = rgb(0x0C0A22)
    /// Violet glow behind headers.
    static let glow = rgb(0x3A1E86)
    /// Magenta glow, offset from `glow` so the sky never reads flat.
    static let glowAlt = rgb(0x5C1860)
    /// Raised surface (sheets, rows).
    static let surface = rgb(0x110E28)
    /// Hairline used on every panel edge and rule.
    static let hairline = Color.white.opacity(0.09)
    /// Muted lavender text that still holds contrast on the sky.
    static let mist = rgb(0xA8A2CC)
    /// Star colour.
    static let star = rgb(0xEDE9FF)
    /// Panel fill (cards, settings rows).
    static let panel = rgb(0x161236)
    /// Second neon -- magenta. Kept under its old name so every kicker and
    /// gradient that used the ember accent picks up the new palette.
    static let ember = rgb(0xFF4FD8)
    /// Neon magenta (alias of `ember`, for new code).
    static let magenta = ember
    /// Neon violet: the default accent when the viewer hasn't chosen one.
    static let violet = rgb(0x8B5CFF)
    /// Neon cyan, for live / success states.
    static let cyan = rgb(0x4FE3FF)
    /// Dimmest text: timestamps, counts.
    static let dim = rgb(0x6E6894)
    /// Paper-white for headlines.
    static let ink = rgb(0xF6F3FF)

    static let defaultAccentHex = "#8b5cff"

    /// Accent → magenta, the neon gradient used on primary actions.
    static func neon(_ accent: Color = .accentColor) -> LinearGradient {
        LinearGradient(colors: [accent, ember], startPoint: .topLeading, endPoint: .bottomTrailing)
    }

    // MARK: Shape

    enum Radius {
        static let chip: CGFloat = 999
        static let card: CGFloat = 14
        static let panel: CGFloat = 20
        static let hero: CGFloat = 28
    }

    // MARK: Type

    /// Editorial display: heavy serif headlines.
    static func display(_ size: CGFloat = 34) -> Font {
        .system(size: size, weight: .bold, design: .serif)
    }

    /// Small monospaced kicker above headers ("01 — TRENDING").
    static let eyebrow: Font = .system(size: 11, weight: .semibold, design: .monospaced)

    /// Monospaced metadata (counts, dates, indexes).
    static func mono(_ size: CGFloat = 12, weight: Font.Weight = .medium) -> Font {
        .system(size: size, weight: weight, design: .monospaced)
    }

    /// "01", "02" … for numbered sections.
    static func index(_ n: Int) -> String {
        n < 10 ? "0\(n)" : "\(n)"
    }

    /// "SUN 08 NOV" -- the masthead dateline.
    static func dateline(_ date: Date = Date()) -> String {
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = "EEE dd MMM"
        return f.string(from: date).uppercased()
    }

    private static func rgb(_ value: UInt32) -> Color {
        Color(
            red: Double((value >> 16) & 0xFF) / 255,
            green: Double((value >> 8) & 0xFF) / 255,
            blue: Double(value & 0xFF) / 255
        )
    }
}

// MARK: - Environment

/// Account-level appearance values the components read. Plain environment
/// values (set once in `RootView`) rather than `SessionStore` as an
/// environment object, because environment values reliably reach sheets
/// and full-screen covers too.
private struct NyxBackdropHexKey: EnvironmentKey {
    static let defaultValue: String? = nil
}

private struct NyxReduceMotionKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    /// `gallery_bg_color`, when the viewer set one.
    var nyxBackdropHex: String? {
        get { self[NyxBackdropHexKey.self] }
        set { self[NyxBackdropHexKey.self] = newValue }
    }

    /// `reduce_motion` from the account settings.
    var nyxReduceMotion: Bool {
        get { self[NyxReduceMotionKey.self] }
        set { self[NyxReduceMotionKey.self] = newValue }
    }
}

// MARK: - Backdrop

/// The night sky every screen sits on: indigo gradient, a violet glow top
/// left, a magenta glow bottom right and a static starfield. Honors
/// `gallery_bg_color` when the viewer set one.
struct NyxBackdrop: View {
    var showsStars = true

    @Environment(\.nyxBackdropHex) private var backdropHex

    var body: some View {
        if let hex = backdropHex, !hex.isEmpty {
            Color(hex: hex)
        } else {
            ZStack {
                LinearGradient(colors: [Nyx.skyTop, Nyx.skyBottom], startPoint: .top, endPoint: .bottom)
                RadialGradient(colors: [Nyx.glow.opacity(0.55), .clear], center: UnitPoint(x: 0.05, y: -0.05), startRadius: 10, endRadius: 420)
                RadialGradient(colors: [Nyx.glowAlt.opacity(0.35), .clear], center: UnitPoint(x: 1.05, y: 0.95), startRadius: 10, endRadius: 380)
                if showsStars {
                    StaticStarfield()
                }
            }
        }
    }
}

/// Stars drawn once (no animation), so the sky costs nothing while
/// content scrolls over it.
struct StaticStarfield: View {
    var density = 60

    var body: some View {
        Canvas { canvas, size in
            var generator = SeededGenerator(seed: 0x6E79_7866)
            for _ in 0..<density {
                let x = CGFloat.random(in: 0...1, using: &generator)
                let y = CGFloat.random(in: 0...1, using: &generator)
                let s = CGFloat.random(in: 0.6...1.8, using: &generator)
                let a = Double.random(in: 0.25...0.8, using: &generator)
                canvas.fill(Path(ellipseIn: CGRect(x: x * size.width, y: y * size.height, width: s, height: s)), with: .color(Nyx.star.opacity(a)))
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// A slowly twinkling starfield for hero moments (sign-in, lock screen).
/// Stops under Reduce Motion (system or account setting).
struct StarfieldView: View {
    var density = 70

    @Environment(\.accessibilityReduceMotion) private var systemReduceMotion
    @Environment(\.nyxReduceMotion) private var accountReduceMotion

    private var reduceMotion: Bool { systemReduceMotion || accountReduceMotion }

    private struct Star {
        let x: CGFloat
        let y: CGFloat
        let size: CGFloat
        let phase: Double
    }

    private var stars: [Star] {
        var generator = SeededGenerator(seed: 0x6E79_7866)
        return (0..<density).map { _ in
            Star(
                x: CGFloat.random(in: 0...1, using: &generator),
                y: CGFloat.random(in: 0...1, using: &generator),
                size: CGFloat.random(in: 0.6...2.1, using: &generator),
                phase: Double.random(in: 0...(2 * .pi), using: &generator)
            )
        }
    }

    var body: some View {
        let field = stars
        TimelineView(.animation(minimumInterval: 1.0 / 12, paused: reduceMotion)) { context in
            let time = reduceMotion ? 0 : context.date.timeIntervalSinceReferenceDate
            Canvas { canvas, size in
                for star in field {
                    let twinkle = 0.55 + 0.45 * sin(time * 0.8 + star.phase)
                    let rect = CGRect(x: star.x * size.width, y: star.y * size.height, width: star.size, height: star.size)
                    canvas.fill(Path(ellipseIn: rect), with: .color(Nyx.star.opacity(twinkle * 0.85)))
                }
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// Deterministic RNG for the starfield (SplitMix64).
struct SeededGenerator: RandomNumberGenerator {
    private var state: UInt64

    init(seed: UInt64) { state = seed }

    mutating func next() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return z ^ (z >> 31)
    }
}

// MARK: - Moon phase

/// Tonight's moon phase, shown in the Home dateline.
enum MoonPhase {
    static func current(_ date: Date = Date()) -> (symbol: String, name: String) {
        let synodicMonth = 29.530588853
        let knownNewMoon = Date(timeIntervalSince1970: 947_182_440) // 2000-01-06 18:14 UTC
        let days = date.timeIntervalSince(knownNewMoon) / 86_400
        let age = days.truncatingRemainder(dividingBy: synodicMonth)
        let normalized = (age < 0 ? age + synodicMonth : age) / synodicMonth
        let index = Int((normalized * 8).rounded()) % 8
        let phases: [(String, String)] = [
            ("moonphase.new.moon", "New moon"),
            ("moonphase.waxing.crescent", "Waxing crescent"),
            ("moonphase.first.quarter", "First quarter"),
            ("moonphase.waxing.gibbous", "Waxing gibbous"),
            ("moonphase.full.moon", "Full moon"),
            ("moonphase.waning.gibbous", "Waning gibbous"),
            ("moonphase.last.quarter", "Last quarter"),
            ("moonphase.waning.crescent", "Waning crescent"),
        ]
        return phases[index]
    }
}

// MARK: - Surfaces

private struct NyxGlass: ViewModifier {
    var radius: CGFloat
    var elevated: Bool

    func body(content: Content) -> some View {
        content
            .background(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .fill(LinearGradient(colors: [Nyx.panel.opacity(0.92), Nyx.surface.opacity(0.92)], startPoint: .topLeading, endPoint: .bottomTrailing))
            )
            .overlay(
                RoundedRectangle(cornerRadius: radius, style: .continuous)
                    .strokeBorder(
                        LinearGradient(colors: [Color.white.opacity(0.14), Color.white.opacity(0.04)], startPoint: .top, endPoint: .bottom),
                        lineWidth: 1
                    )
            )
            .shadow(color: Nyx.glow.opacity(elevated ? 0.45 : 0), radius: 26, x: 0, y: 12)
    }
}

private struct NyxScreen: ViewModifier {
    var showsStars: Bool

    func body(content: Content) -> some View {
        content
            .scrollContentBackground(.hidden)
            .background(NyxBackdrop(showsStars: showsStars).ignoresSafeArea())
            .toolbarBackground(Nyx.skyTop.opacity(0.92), for: .navigationBar)
    }
}

private struct NyxNeonGlow: ViewModifier {
    var color: Color
    var radius: CGFloat
    var active: Bool

    // One view tree for both states -- only the shadow opacity changes.
    // An if/else here gave the content a new identity whenever `active`
    // flipped: a focused NyxField (active: focused) was torn down the moment
    // it gained focus, so the keyboard dropped and nothing could be typed,
    // and a pressed primary button (active: !isPressed) lost its tap mid-press.
    func body(content: Content) -> some View {
        content
            .shadow(color: color.opacity(active ? 0.65 : 0), radius: active ? radius * 0.4 : 0)
            .shadow(color: color.opacity(active ? 0.35 : 0), radius: active ? radius : 0)
    }
}

/// Panel row background for List/Form screens.
private struct NyxRow: ViewModifier {
    func body(content: Content) -> some View {
        content.listRowBackground(Nyx.panel.opacity(0.75))
    }
}

extension View {
    /// A Nocturne panel: indigo fill + gradient hairline edge.
    func nyxGlass(radius: CGFloat = Nyx.Radius.card, elevated: Bool = false) -> some View {
        modifier(NyxGlass(radius: radius, elevated: elevated))
    }

    /// Puts a screen on the night sky. Also hides List/Form's own opaque
    /// grouped background so the sky shows through.
    func nyxScreen(stars: Bool = true) -> some View {
        modifier(NyxScreen(showsStars: stars))
    }

    /// A neon glow (two stacked shadows) in `color`.
    func nyxGlow(_ color: Color = .accentColor, radius: CGFloat = 14, active: Bool = true) -> some View {
        modifier(NyxNeonGlow(color: color, radius: radius, active: active))
    }

    /// Indigo row background for List/Form rows; apply to a Section (or a
    /// Group of sections) to cover every row in it.
    func nyxRow() -> some View {
        modifier(NyxRow())
    }
}

// MARK: - Editorial components

/// The top of every main screen: a monospaced dateline, a huge serif
/// title ending in a neon full stop, and an optional standfirst.
struct NyxMasthead<Trailing: View>: View {
    var kicker: String?
    let title: String
    var subtitle: String?
    var size: CGFloat = 44
    @ViewBuilder var trailing: () -> Trailing

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .center, spacing: 10) {
                if let kicker {
                    Text(kicker.uppercased())
                        .font(Nyx.eyebrow)
                        .tracking(2)
                        .foregroundStyle(Nyx.mist)
                        .lineLimit(1)
                }
                Rectangle().fill(Nyx.hairline).frame(height: 1)
                trailing()
            }
            (Text(title).foregroundColor(Nyx.ink) + Text(".").foregroundColor(.accentColor))
                .font(Nyx.display(size))
                .lineLimit(2)
                .minimumScaleFactor(0.6)
                .accessibilityLabel(title)
            if let subtitle {
                Text(subtitle)
                    .font(.system(size: 15, weight: .regular, design: .serif))
                    .italic()
                    .foregroundStyle(Nyx.mist)
            }
        }
        .padding(.horizontal, 20)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

extension NyxMasthead where Trailing == EmptyView {
    init(kicker: String? = nil, title: String, subtitle: String? = nil, size: CGFloat = 44) {
        self.init(kicker: kicker, title: title, subtitle: subtitle, size: size) { EmptyView() }
    }
}

/// A numbered magazine section header: "02 ———— TRENDING" over a serif
/// title, with an optional trailing accessory ("See all").
struct NyxIndexHeader<Accessory: View>: View {
    var index: Int?
    var kicker: String?
    let title: String
    @ViewBuilder var accessory: () -> Accessory

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                if let index {
                    Text(Nyx.index(index))
                        .font(Nyx.mono(11, weight: .bold))
                        .foregroundStyle(Color.accentColor)
                }
                Rectangle().fill(Nyx.hairline).frame(width: 28, height: 1)
                if let kicker {
                    Text(kicker.uppercased())
                        .font(Nyx.eyebrow)
                        .tracking(1.8)
                        .foregroundStyle(Nyx.mist)
                        .lineLimit(1)
                }
            }
            HStack(alignment: .lastTextBaseline) {
                Text(title)
                    .font(Nyx.display(24))
                    .foregroundStyle(Nyx.ink)
                    .lineLimit(1)
                    .minimumScaleFactor(0.75)
                Spacer(minLength: 8)
                accessory()
                    .font(Nyx.mono(11, weight: .semibold))
                    .foregroundStyle(Nyx.mist)
            }
        }
        .padding(.horizontal, 20)
    }
}

extension NyxIndexHeader where Accessory == EmptyView {
    init(index: Int? = nil, kicker: String? = nil, title: String) {
        self.init(index: index, kicker: kicker, title: title) { EmptyView() }
    }
}

/// Older call sites: eyebrow + title. Renders as an index header.
struct NyxSectionHeader<Accessory: View>: View {
    let eyebrow: String?
    let title: String
    @ViewBuilder var accessory: () -> Accessory

    var body: some View {
        NyxIndexHeader(index: nil, kicker: eyebrow, title: title, accessory: accessory)
    }
}

extension NyxSectionHeader where Accessory == EmptyView {
    init(eyebrow: String? = nil, title: String) {
        self.init(eyebrow: eyebrow, title: title) { EmptyView() }
    }
}

/// A thin rule with an optional centered mono label ("— END —").
struct NyxRule: View {
    var label: String?

    var body: some View {
        HStack(spacing: 10) {
            Rectangle().fill(Nyx.hairline).frame(height: 1)
            if let label {
                Text(label.uppercased()).font(Nyx.eyebrow).tracking(2).foregroundStyle(Nyx.dim).fixedSize()
                Rectangle().fill(Nyx.hairline).frame(height: 1)
            }
        }
    }
}

/// A monospaced "#tag" pill.
struct NyxTag: View {
    let text: String
    var active = false

    var body: some View {
        Text(text)
            .font(Nyx.mono(11, weight: .semibold))
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Capsule().fill(active ? Color.accentColor.opacity(0.2) : Color.white.opacity(0.05)))
            .overlay(Capsule().strokeBorder(active ? Color.accentColor.opacity(0.7) : Nyx.hairline))
            .foregroundStyle(active ? Color.accentColor : Nyx.mist)
    }
}

/// Selectable pill used across filter shelves. Selected = neon fill.
struct NyxChip: View {
    let title: String
    var systemImage: String? = nil
    var isSelected: Bool
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: 5) {
                if let systemImage {
                    Image(systemName: systemImage).imageScale(.small)
                }
                Text(title).lineLimit(1)
            }
            .font(.footnote.weight(.semibold))
            .padding(.horizontal, 14)
            .padding(.vertical, 8)
            .background {
                if isSelected {
                    Capsule().fill(Nyx.neon())
                } else {
                    Capsule().fill(Color.white.opacity(0.04))
                        .overlay(Capsule().strokeBorder(Color.white.opacity(0.14), lineWidth: 1))
                }
            }
            .foregroundStyle(isSelected ? Color.white : Nyx.ink)
            .nyxGlow(.accentColor, radius: 10, active: isSelected)
        }
        .buttonStyle(NyxPressStyle())
        .animation(.spring(response: 0.3, dampingFraction: 0.75), value: isSelected)
    }
}

/// Gentle press-down scale for tappable cards and chips.
struct NyxPressStyle: ButtonStyle {
    var scale: CGFloat = 0.96

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .scaleEffect(configuration.isPressed ? scale : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.7), value: configuration.isPressed)
    }
}

/// Full-width primary action: neon gradient capsule with a glow.
struct NyxPrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var isEnabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.headline)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 15)
            .background(Capsule().fill(isEnabled ? AnyShapeStyle(Nyx.neon()) : AnyShapeStyle(Color.white.opacity(0.1))))
            .overlay(Capsule().strokeBorder(Color.white.opacity(isEnabled ? 0.25 : 0.08), lineWidth: 1))
            .foregroundStyle(isEnabled ? Color.white : Nyx.dim)
            .brightness(configuration.isPressed ? -0.08 : 0)
            .contentShape(Capsule())
            .nyxGlow(.accentColor, radius: 16, active: isEnabled && !configuration.isPressed)
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.7), value: configuration.isPressed)
    }
}

/// Secondary full-width action: outlined capsule.
struct NyxSecondaryButtonStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.headline)
            .frame(maxWidth: .infinity)
            .padding(.vertical, 14)
            .background(Capsule().fill(Color.white.opacity(configuration.isPressed ? 0.1 : 0.04)))
            .overlay(Capsule().strokeBorder(Color.white.opacity(0.18), lineWidth: 1))
            .foregroundStyle(Nyx.ink)
            .scaleEffect(configuration.isPressed ? 0.98 : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.7), value: configuration.isPressed)
    }
}

/// A small round icon button for floating toolbars over media.
struct NyxOrbButton: View {
    let systemImage: String
    var label: String
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            NyxOrb(systemImage: systemImage)
        }
        .buttonStyle(NyxPressStyle(scale: 0.9))
        .accessibilityLabel(label)
    }
}

/// The orb itself (for NavigationLink / ShareLink labels).
struct NyxOrb: View {
    let systemImage: String
    var size: CGFloat = 40
    var active = false

    var body: some View {
        Image(systemName: systemImage)
            .font(.system(size: size * 0.38, weight: .semibold))
            .foregroundStyle(active ? Color.accentColor : Nyx.ink)
            .frame(width: size, height: size)
            .background(Circle().fill(Nyx.skyTop.opacity(0.55)))
            .background(.ultraThinMaterial, in: Circle())
            .overlay(Circle().strokeBorder(active ? Color.accentColor.opacity(0.7) : Color.white.opacity(0.16), lineWidth: 1))
    }
}

/// Shared thumbnail renderer for rails, mosaics and hero cards, so locked /
/// failed / loading states look identical everywhere.
struct NyxThumbnail: View {
    let item: MediaItem
    var context: String = "rail"
    var large = false

    var body: some View {
        if item.locked == true {
            ZStack {
                LinearGradient(colors: [Nyx.glow, Nyx.glowAlt], startPoint: .topLeading, endPoint: .bottomTrailing)
                Image(systemName: "eye.slash.fill").font(.title3).foregroundStyle(.white.opacity(0.8))
            }
        } else if let urlString = item.thumbUrl, let url = URL(string: large ? urlString.replacingOccurrences(of: "w=640", with: "w=1280") : urlString) {
            CachedAsyncImage(url: url, diagnostics: ImageLoadDiagnosticsContext(mediaId: item.id, mediaKind: item.mediaKind ?? "", context: context)) { phase in
                switch phase {
                case .success(let image):
                    image.resizable().scaledToFill()
                case .failure:
                    placeholder(icon: "photo")
                default:
                    placeholder(icon: nil)
                }
            }
        } else {
            placeholder(icon: "photo")
        }
    }

    private func placeholder(icon: String?) -> some View {
        Rectangle()
            .fill(LinearGradient(colors: [Nyx.panel, Nyx.glow.opacity(0.35)], startPoint: .topLeading, endPoint: .bottomTrailing))
            .overlay {
                if let icon { Image(systemName: icon).foregroundStyle(Nyx.dim) }
            }
    }
}

/// Empty / end-of-list state: serif line + optional mono hint.
struct NyxEmptyState: View {
    let title: String
    var systemImage: String = "sparkles"
    var hint: String?

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: systemImage)
                .font(.system(size: 30, weight: .light))
                .foregroundStyle(Nyx.neon())
                .nyxGlow(.accentColor, radius: 12)
            Text(title)
                .font(Nyx.display(22))
                .foregroundStyle(Nyx.ink)
                .multilineTextAlignment(.center)
            if let hint {
                Text(hint)
                    .font(.subheadline)
                    .foregroundStyle(Nyx.mist)
                    .multilineTextAlignment(.center)
            }
        }
        .padding(32)
        .frame(maxWidth: .infinity)
    }
}

/// The wordmark: "Nyx" in heavy serif, "frame" in light italic, a neon
/// full stop.
struct NyxWordmark: View {
    var size: CGFloat = 22

    var body: some View {
        (Text("Nyx").font(.system(size: size, weight: .black, design: .serif)).foregroundColor(Nyx.ink)
            + Text("frame").font(.system(size: size, weight: .light, design: .serif)).italic().foregroundColor(Nyx.ink)
            + Text(".").font(.system(size: size, weight: .black, design: .serif)).foregroundColor(.accentColor))
            .accessibilityLabel("Nyxframe")
    }
}

/// Text field on an indigo capsule with a hairline edge -- replaces the
/// system rounded-border style.
struct NyxFieldStyle: TextFieldStyle {
    // swiftlint:disable:next identifier_name
    func _body(configuration: TextField<Self._Label>) -> some View {
        configuration
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Color.white.opacity(0.05)))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Nyx.hairline))
    }
}

/// Section header for Form/List screens: mono kicker with a rule.
struct NyxFormHeader: View {
    let title: String

    var body: some View {
        HStack(spacing: 8) {
            Text(title.uppercased())
                .font(Nyx.eyebrow)
                .tracking(1.8)
                .foregroundStyle(Nyx.mist)
            Rectangle().fill(Nyx.hairline).frame(height: 1)
        }
        .textCase(nil)
        .padding(.top, 6)
    }
}

/// Editorial segmented control: mono labels with a neon underline.
struct NyxSegmented<Value: Hashable>: View {
    @Binding var selection: Value
    let options: [(Value, String)]

    @Namespace private var underline

    var body: some View {
        HStack(spacing: 20) {
            ForEach(options, id: \.0) { option in
                let on = option.0 == selection
                Button {
                    Haptics.light()
                    withAnimation(.spring(response: 0.3, dampingFraction: 0.8)) { selection = option.0 }
                } label: {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(option.1.uppercased())
                            .font(Nyx.mono(12, weight: on ? .bold : .medium))
                            .tracking(1.2)
                            .foregroundStyle(on ? Nyx.ink : Nyx.dim)
                        ZStack {
                            Rectangle().fill(Color.clear).frame(height: 2)
                            if on {
                                Capsule().fill(Nyx.neon()).frame(height: 2)
                                    .nyxGlow(.accentColor, radius: 6)
                                    .matchedGeometryEffect(id: "underline", in: underline)
                            }
                        }
                    }
                    .fixedSize()
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(on ? .isSelected : [])
            }
            Spacer(minLength: 0)
        }
    }
}
