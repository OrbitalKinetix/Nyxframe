import SwiftUI

// MARK: - Prism (Apple TV redesign, 2026-12-20)
//
// Nyxframe's own take on a slanted, neon-edged TV look: parallelogram hero
// panels where only the focused one is in full colour, cards with one cut
// corner, creators in arc rings that fill as they gain focus, and an
// "aurora" edge (cyan into magenta) on whatever has focus. Every piece is a
// plain shape + one stroke + one shadow, so it stays cheap on Apple TV HD.
// What the panels and rings show is decided in the Rust core
// (`rust/core/src/tv_prism.rs`); these views only lay it out.

enum TVPrism {
    /// How far a slanted panel's top edge leans right.
    static let lean: CGFloat = 64
    /// The cut corner on cards.
    static let notch: CGFloat = 28
    /// Cyan into magenta: the focus edge.
    static let aurora = LinearGradient(colors: [TVTheme.cyan, TVTheme.violet, TVTheme.ember], startPoint: .topLeading, endPoint: .bottomTrailing)
    static let lift = Animation.spring(response: 0.32, dampingFraction: 0.82)
}

/// A parallelogram leaning right by `lean`.
struct TVSlant: Shape {
    var lean: CGFloat = TVPrism.lean

    func path(in r: CGRect) -> Path {
        let l = min(lean, r.width / 2)
        var p = Path()
        p.move(to: CGPoint(x: r.minX + l, y: r.minY))
        p.addLine(to: CGPoint(x: r.maxX, y: r.minY))
        p.addLine(to: CGPoint(x: r.maxX - l, y: r.maxY))
        p.addLine(to: CGPoint(x: r.minX, y: r.maxY))
        p.closeSubpath()
        return p
    }
}

/// A rectangle with its top-right corner cut off.
struct TVNotch: Shape {
    var cut: CGFloat = TVPrism.notch

    func path(in r: CGRect) -> Path {
        let c = min(cut, r.width / 3, r.height / 3)
        var p = Path()
        p.move(to: CGPoint(x: r.minX, y: r.minY))
        p.addLine(to: CGPoint(x: r.maxX - c, y: r.minY))
        p.addLine(to: CGPoint(x: r.maxX, y: r.minY + c))
        p.addLine(to: CGPoint(x: r.maxX, y: r.maxY))
        p.addLine(to: CGPoint(x: r.minX, y: r.maxY))
        p.closeSubpath()
        return p
    }
}

// MARK: Button styles

/// Cards: cut corner, a faint edge at rest; on focus a lift, the aurora
/// edge and a soft cyan glow. Replaces tvOS's `.card` across the app.
struct TVPrismCardStyle: ButtonStyle {
    var cut: CGFloat = TVPrism.notch

    func makeBody(configuration: Configuration) -> some View {
        TVPrismCardBody(configuration: configuration, cut: cut)
    }
}

private struct TVPrismCardBody: View {
    let configuration: ButtonStyleConfiguration
    let cut: CGFloat
    @Environment(\.isFocused) private var focused

    var body: some View {
        configuration.label
            .background(TVTheme.panel.opacity(0.92))
            .clipShape(TVNotch(cut: cut))
            .overlay {
                if focused {
                    TVNotch(cut: cut).stroke(TVPrism.aurora, lineWidth: 4)
                } else {
                    TVNotch(cut: cut).stroke(Color.white.opacity(0.12), lineWidth: 1)
                }
            }
            .brightness(focused ? 0.04 : -0.04)
            .scaleEffect(configuration.isPressed ? 0.98 : (focused ? 1.07 : 1))
            .shadow(color: TVTheme.cyan.opacity(focused ? 0.32 : 0), radius: focused ? 28 : 0, y: focused ? 14 : 0)
            .animation(TVPrism.lift, value: focused)
            .animation(.easeOut(duration: 0.12), value: configuration.isPressed)
    }
}

/// Text actions (Play, Follow, the pills): a slanted chip. Focused it fills
/// with the aurora and the text turns dark; at rest it's a glass outline.
struct TVPrismChipStyle: ButtonStyle {
    var selected = false
    var prominent = false

    func makeBody(configuration: Configuration) -> some View {
        TVPrismChipBody(configuration: configuration, selected: selected, prominent: prominent)
    }
}

private struct TVPrismChipBody: View {
    let configuration: ButtonStyleConfiguration
    let selected: Bool
    let prominent: Bool
    @Environment(\.isFocused) private var focused
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        configuration.label
            .font(.callout.weight(selected || focused ? .heavy : .semibold))
            .labelStyle(.titleAndIcon)
            .lineLimit(1)
            .padding(.horizontal, 44)
            .padding(.vertical, 18)
            .foregroundStyle(focused ? Color.black : (selected ? TVTheme.cyan : Color.white))
            .background {
                ZStack {
                    if focused {
                        TVSlant(lean: 18).fill(TVPrism.aurora)
                    } else if prominent || selected {
                        TVSlant(lean: 18).fill(TVTheme.cyan.opacity(0.16))
                        TVSlant(lean: 18).stroke(TVTheme.cyan.opacity(0.7), lineWidth: 2)
                    } else {
                        TVSlant(lean: 18).fill(Color.white.opacity(0.07))
                        TVSlant(lean: 18).stroke(Color.white.opacity(0.18), lineWidth: 1)
                    }
                }
            }
            .opacity(enabled ? 1 : 0.4)
            .scaleEffect(configuration.isPressed ? 0.96 : (focused ? 1.08 : 1))
            .shadow(color: TVTheme.ember.opacity(focused ? 0.4 : 0), radius: focused ? 22 : 0)
            .animation(TVPrism.lift, value: focused)
    }
}

extension View {
    /// The Prism chip for a row of text buttons.
    func tvChip(selected: Bool = false, prominent: Bool = false) -> some View {
        buttonStyle(TVPrismChipStyle(selected: selected, prominent: prominent))
    }
}

// MARK: Wordmark

/// The Nyxframe mark: a slanted "N" tile and the spaced name.
struct TVWordmark: View {
    var size: CGFloat = 40
    /// The tile alone (beside the top bar, where the name doesn't fit).
    var tileOnly = false

    var body: some View {
        HStack(spacing: size * 0.4) {
            TVSlant(lean: size * 0.28)
                .fill(TVPrism.aurora)
                .frame(width: size * 1.25, height: size)
                .overlay(Text("N").font(.system(size: size * 0.66, weight: .black)).foregroundStyle(.black.opacity(0.85)))
            if !tileOnly {
                Text("NYXFRAME").font(.system(size: size * 0.6, weight: .heavy)).tracking(size * 0.18)
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Nyxframe")
    }
}

// MARK: Rings

/// A round avatar inside a partial arc ring. `fill` (0...1) is how much of
/// the ring is lit; focus sweeps it to full.
struct TVRingAvatar: View {
    let url: String?
    let name: String
    var size: CGFloat = 150
    var fill: Double = 0.6
    var lit = false

    var body: some View {
        ZStack {
            Circle().stroke(Color.white.opacity(0.1), lineWidth: 4)
            Circle()
                .trim(from: 0, to: lit ? 1 : max(0.12, min(1, fill)))
                .stroke(TVPrism.aurora, style: StrokeStyle(lineWidth: lit ? 6 : 4, lineCap: .round))
                .rotationEffect(.degrees(-90))
            TVAvatar(urlString: url, name: name, size: size - 26)
        }
        .frame(width: size, height: size)
        .animation(.easeInOut(duration: 0.45), value: lit)
    }
}

// MARK: Marquee (Home)

/// Home's top: slanted panels side by side. The chosen panel is wide and in
/// full colour; the rest are narrow, dimmed and nearly grey. Focus picks the
/// panel; `selected` is kept by the owner so the info under the row stays
/// with the last focused panel when focus moves down.
struct TVMarquee: View {
    let panels: [MarqueePanel]
    @Binding var selected: Int
    var height: CGFloat = 470
    /// While focus is elsewhere, the marquee turns to the next panel this often.
    var turnSeconds: Double = 8
    let onOpen: (MarqueePanel) -> Void
    /// The panel holding focus, if any (gain and loss of two panels can
    /// arrive in either order, so it's by index, not a flag).
    @State private var focusedPanel: Int?
    private var focusInside: Bool { focusedPanel != nil }
    /// Coming into the marquee (Down from the tab bar) lands on the open panel, not on the
    /// nearest narrow one (which then widened under focus and lost it).
    @FocusState private var panelFocus: Int?

    var body: some View {
        VStack(alignment: .leading, spacing: 22) {
            row
            indicator
        }
        .task(id: focusInside) {
            // Turns on its own only while nobody is on it.
            while !Task.isCancelled, !focusInside, panels.count > 1 {
                try? await Task.sleep(nanoseconds: UInt64(turnSeconds * 1_000_000_000))
                guard !Task.isCancelled, !focusInside else { return }
                withAnimation(TVPrism.lift) { selected = (selected + 1) % panels.count }
            }
        }
    }

    /// Slanted dashes, the picked one lit and longer.
    private var indicator: some View {
        HStack(spacing: 10) {
            ForEach(panels.indices, id: \.self) { i in
                TVSlant(lean: 5)
                    .fill(i == selected ? AnyShapeStyle(TVPrism.aurora) : AnyShapeStyle(Color.white.opacity(0.2)))
                    .frame(width: i == selected ? 64 : 28, height: 8)
            }
        }
        .animation(TVPrism.lift, value: selected)
        .accessibilityHidden(true)
    }

    private var row: some View {
        GeometryReader { geo in
            let gap: CGFloat = 16
            let n = CGFloat(max(panels.count, 1))
            // Neighbouring slants overlap by `lean` so their edges run parallel.
            let spacing = gap - TVPrism.lean
            let total = geo.size.width - spacing * (n - 1)
            let wide = panels.count > 1 ? min(total * 0.5, 900) : total
            let narrow = panels.count > 1 ? (total - wide) / (n - 1) : 0
            HStack(spacing: spacing) {
                ForEach(Array(panels.enumerated()), id: \.element.id) { i, panel in
                    Button { onOpen(panel) } label: {
                        TVMarqueePanelView(panel: panel, open: i == selected)
                            .frame(width: i == selected ? wide : narrow, height: height)
                            // Inside the label: `isFocused` only reads this button's focus
                            // from within it (outside, the watch never fired, so a focused
                            // thin panel stayed thin and the marquee kept turning under it).
                            .background { TVFocusWatch { now in
                                if now {
                                    focusedPanel = i
                                    withAnimation(TVPrism.lift) { selected = i }
                                } else if focusedPanel == i {
                                    focusedPanel = nil
                                }
                            } }
                    }
                    .buttonStyle(TVMarqueeStyle(open: i == selected))
                    // A name for VoiceOver (the panels were unnamed buttons); the id lets the
                    // interaction sweep know slanted neighbours overlap on purpose.
                    .accessibilityLabel("\(panel.title), \(panel.creator)")
                    .accessibilityIdentifier("nyx.marquee")
                    .focused($panelFocus, equals: i)
                    .frame(width: i == selected ? wide : narrow, height: height)
                }
            }
            .animation(TVPrism.lift, value: selected)
            .defaultFocus($panelFocus, selected, priority: .userInitiated)
        }
        .frame(height: height)
        .focusSection()
    }
}

private struct TVMarqueePanelView: View {
    let panel: MarqueePanel
    let open: Bool

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            // A fixed frame the picture fills and is cropped to: a picture
            // left to size itself spilled past its slant over its neighbours.
            Color.clear
                .overlay {
                    CachedAsyncImage(url: URL(string: panel.thumbUrl)) { phase in
                        if case .success(let image) = phase { image.resizable().scaledToFill() } else { TVTheme.panel }
                    }
                }
                .clipped()
                .saturation(open ? 1 : 0.12)
                .overlay(TVTheme.violet.opacity(open ? 0 : 0.22).blendMode(.multiply))
                .overlay(Color.black.opacity(open ? 0 : 0.35))
            if open {
                LinearGradient(colors: [.clear, .black.opacity(0.65)], startPoint: .center, endPoint: .bottom)
                if panel.isVideo {
                    Image(systemName: "play.fill")
                        .font(.title2.bold())
                        .foregroundStyle(.black)
                        .frame(width: 72, height: 72)
                        .background(TVTheme.cyan, in: Circle())
                        .padding(.leading, TVPrism.lean + 28)
                        .padding(.bottom, 28)
                }
            }
        }
    }
}

private struct TVMarqueeStyle: ButtonStyle {
    let open: Bool

    func makeBody(configuration: Configuration) -> some View {
        TVMarqueeBody(configuration: configuration, open: open)
    }
}

private struct TVMarqueeBody: View {
    let configuration: ButtonStyleConfiguration
    let open: Bool
    @Environment(\.isFocused) private var focused

    var body: some View {
        configuration.label
            .clipShape(TVSlant())
            .overlay {
                if focused {
                    TVSlant().stroke(TVPrism.aurora, lineWidth: 5)
                } else {
                    TVSlant().stroke(Color.white.opacity(open ? 0.3 : 0.1), lineWidth: 1.5)
                }
            }
            .scaleEffect(configuration.isPressed ? 0.98 : (focused ? 1.03 : 1))
            .shadow(color: TVTheme.cyan.opacity(focused ? 0.38 : 0), radius: focused ? 34 : 0)
            .animation(TVPrism.lift, value: focused)
    }
}

/// Tells its owner when the button it sits in gains or loses focus.
struct TVFocusWatch: View {
    @Environment(\.isFocused) private var focused
    let onChange: (Bool) -> Void

    var body: some View {
        Color.clear.onChange(of: focused) { _, now in onChange(now) }
    }
}

// MARK: Featured creators

/// A row of ringed avatars; the focused one opens into a wide card over
/// their best picture, with the name in cyan and their numbers.
struct TVCreatorRow: View {
    let title: String
    let creators: [FeaturedCreator]
    let onOpen: (FeaturedCreator) -> Void

    var body: some View {
        if !creators.isEmpty {
            VStack(alignment: .leading, spacing: 18) {
                TVSectionHeader(title: title)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(spacing: 34) {
                        ForEach(creators, id: \.username) { c in
                            Button { onOpen(c) } label: { TVCreatorTile(creator: c) }
                                .buttonStyle(TVBareStyle())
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

/// A button that draws nothing of its own: the label reacts to focus.
struct TVBareStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.scaleEffect(configuration.isPressed ? 0.97 : 1)
    }
}

private struct TVCreatorTile: View {
    let creator: FeaturedCreator
    @Environment(\.isFocused) private var focused

    var body: some View {
        ZStack(alignment: .leading) {
            if focused {
                ZStack {
                    CachedAsyncImage(url: creator.coverUrl.flatMap(URL.init(string:))) { phase in
                        if case .success(let image) = phase { image.resizable().scaledToFill() } else { TVTheme.panel }
                    }
                    LinearGradient(colors: [TVTheme.skyTop.opacity(0.92), TVTheme.skyTop.opacity(0.35)], startPoint: .leading, endPoint: .trailing)
                }
                .frame(width: 560, height: 210)
                .clipShape(TVNotch(cut: 34))
                .overlay(TVNotch(cut: 34).stroke(TVPrism.aurora, lineWidth: 4))
                .shadow(color: TVTheme.cyan.opacity(0.3), radius: 26)
                .transition(.opacity)
            }
            HStack(spacing: 22) {
                TVRingAvatar(url: creator.avatarUrl, name: creator.name, size: focused ? 150 : 170, fill: creator.ring, lit: focused)
                if focused {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(creator.name).font(.system(size: 34, weight: .heavy)).foregroundStyle(TVTheme.cyan).lineLimit(1)
                        Text("@\(creator.username)").font(.caption).foregroundStyle(TVTheme.mist).lineLimit(1)
                        Text(creator.line.uppercased()).font(TVTheme.kicker).foregroundStyle(.white.opacity(0.85)).lineLimit(1)
                    }
                    .frame(width: 330, alignment: .leading)
                    .transition(.opacity.combined(with: .move(edge: .leading)))
                }
            }
            .padding(.leading, focused ? 26 : 0)
        }
        .frame(width: focused ? 560 : 170, height: 210, alignment: .leading)
        .overlay(alignment: .bottom) {
            if !focused {
                Text(creator.name).font(.caption.weight(.semibold)).foregroundStyle(TVTheme.mist).lineLimit(1)
                    .frame(width: 190).offset(y: 34)
            }
        }
        .animation(TVPrism.lift, value: focused)
    }
}
