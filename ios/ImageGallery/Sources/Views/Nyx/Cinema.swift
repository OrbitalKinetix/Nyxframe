import SwiftUI

// Nocturne Editorial building blocks: poster cards, numbered rails, the
// cover story, the top-10 chart rail, mosaic tiles, stats and pills.
// Screens compose these instead of styling their own.

/// One post as a poster: image (16:9, or 2:3 when `tall`), serif title and
/// a mono "creator · views" line. Tapping opens the post.
struct CinemaPoster: View {
    let item: MediaItem
    var width: CGFloat = 220
    var tall = false

    var body: some View {
        NavigationLink {
            MediaDetailView(mediaId: item.id)
        } label: {
            VStack(alignment: .leading, spacing: 7) {
                CinemaPosterImage(item: item)
                    .frame(width: width, height: tall ? width * 1.5 : width * 9 / 16)
                    .clipShape(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous).strokeBorder(Nyx.hairline))
                Text(item.title?.nilIfEmpty ?? "Untitled")
                    .font(.system(size: 15, weight: .semibold, design: .serif))
                    .foregroundStyle(Nyx.ink)
                    .lineLimit(1)
                Text(CinemaFormat.byline(item).uppercased())
                    .font(Nyx.mono(10))
                    .tracking(0.6)
                    .foregroundStyle(Nyx.dim)
                    .lineLimit(1)
            }
            .frame(width: width, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(NyxPressStyle(scale: 0.97))
        .contextMenu { if item.isVideo { CardWatchMenu(mediaId: item.id, creatorId: item.userId) } }
    }
}

/// A poster that fills its grid column.
struct CinemaGridCard: View {
    let item: MediaItem

    var body: some View {
        NavigationLink {
            MediaDetailView(mediaId: item.id)
        } label: {
            VStack(alignment: .leading, spacing: 7) {
                Color.clear
                    .aspectRatio(16 / 9, contentMode: .fit)
                    .overlay(CinemaPosterImage(item: item))
                    .clipShape(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous))
                    .overlay(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous).strokeBorder(Nyx.hairline))
                Text(item.title?.nilIfEmpty ?? "Untitled")
                    .font(.system(size: 15, weight: .semibold, design: .serif))
                    .foregroundStyle(Nyx.ink)
                    .lineLimit(1)
                Text(CinemaFormat.byline(item).uppercased())
                    .font(Nyx.mono(10))
                    .tracking(0.6)
                    .foregroundStyle(Nyx.dim)
                    .lineLimit(1)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(NyxPressStyle(scale: 0.97))
        .contextMenu { if item.isVideo { CardWatchMenu(mediaId: item.id, creatorId: item.userId) } }
    }
}

/// The poster image with its badges: neon play mark for videos, 18+ veil,
/// resume bar.
struct CinemaPosterImage: View {
    let item: MediaItem
    var large = false

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            NyxThumbnail(item: item, context: "cinema", large: large)
                .blur(radius: item.locked == true ? 18 : 0)
            if item.locked == true {
                Text("18+")
                    .font(Nyx.mono(13, weight: .bold))
                    .foregroundStyle(.white)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            if item.isVideo {
                CinemaPlayBadge()
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                    .padding(8)
            }
            if let p = item.watchProgress {
                GeometryReader { geo in
                    ZStack(alignment: .leading) {
                        Rectangle().fill(Color.white.opacity(0.18))
                        Rectangle().fill(Nyx.neon()).frame(width: max(4, geo.size.width * p))
                    }
                    .frame(height: 3)
                    .frame(maxHeight: .infinity, alignment: .bottom)
                }
            }
        }
        .background(Nyx.panel)
        .clipped()
    }
}

/// Small neon play mark for video tiles.
struct CinemaPlayBadge: View {
    var body: some View {
        Image(systemName: "play.fill")
            .font(.system(size: 8, weight: .black))
            .foregroundStyle(.white)
            .frame(width: 22, height: 22)
            .background(Circle().fill(Nyx.skyTop.opacity(0.6)))
            .overlay(Circle().strokeBorder(Color.accentColor, lineWidth: 1.2))
            .shadow(color: Color.accentColor.opacity(0.8), radius: 6)
    }
}

/// A numbered rail of posters, like a magazine section.
struct CinemaRow<More: View>: View {
    let title: String
    let items: [MediaItem]
    var tall = false
    var width: CGFloat = 220
    var index: Int? = nil
    var kicker: String? = nil
    @ViewBuilder var more: () -> More

    var body: some View {
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: 14) {
                NyxIndexHeader(index: index, kicker: kicker, title: title, accessory: more)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .top, spacing: 14) {
                        ForEach(items) { item in
                            CinemaPoster(item: item, width: tall ? 140 : width, tall: tall)
                        }
                    }
                    .padding(.horizontal, 20)
                }
            }
        }
    }
}

extension CinemaRow where More == EmptyView {
    init(title: String, items: [MediaItem], tall: Bool = false, width: CGFloat = 220, index: Int? = nil, kicker: String? = nil) {
        self.init(title: title, items: items, tall: tall, width: width, index: index, kicker: kicker) { EmptyView() }
    }
}

/// "SEE ALL →" link for a section header.
struct CinemaSeeAll<Destination: View>: View {
    @ViewBuilder var destination: () -> Destination

    var body: some View {
        NavigationLink(destination: destination) {
            HStack(spacing: 4) {
                Text("SEE ALL")
                Image(systemName: "arrow.right").font(.system(size: 10, weight: .bold))
            }
            .font(Nyx.mono(11, weight: .semibold))
            .tracking(1)
        }
    }
}

/// The cover story: a tall rounded card with the art, a neon edge, kicker,
/// serif headline, byline and a Watch button.
struct CinemaHero: View {
    let item: MediaItem
    var kicker = "Cover story"
    var height: CGFloat = 480

    var body: some View {
        NavigationLink {
            MediaDetailView(mediaId: item.id)
        } label: {
            ZStack(alignment: .bottomLeading) {
                Color.clear
                    .frame(height: height)
                    .overlay(CinemaPosterImage(item: item, large: true))
                    .clipped()
                LinearGradient(stops: [
                    .init(color: .clear, location: 0.35),
                    .init(color: Nyx.skyTop.opacity(0.7), location: 0.7),
                    .init(color: Nyx.skyTop.opacity(0.95), location: 1),
                ], startPoint: .top, endPoint: .bottom)
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 8) {
                        Circle().fill(Nyx.ember).frame(width: 6, height: 6).nyxGlow(Nyx.ember, radius: 6)
                        Text(kicker.uppercased())
                            .font(Nyx.eyebrow)
                            .tracking(2.2)
                            .foregroundStyle(Nyx.ember)
                    }
                    Text(item.title?.nilIfEmpty ?? "Untitled")
                        .font(Nyx.display(36))
                        .foregroundStyle(Nyx.ink)
                        .multilineTextAlignment(.leading)
                        .lineLimit(3)
                        .minimumScaleFactor(0.7)
                    HStack(spacing: 10) {
                        Text(item.displayName ?? item.username ?? "")
                        Text("·")
                        Text("\(CinemaFormat.compact(item.views ?? 0)) VIEWS")
                        if let c = item.categoryName {
                            Text("·")
                            Text(c.uppercased())
                        }
                    }
                    .font(Nyx.mono(11))
                    .foregroundStyle(Nyx.mist)
                    .lineLimit(1)
                    HStack(spacing: 8) {
                        Image(systemName: item.isVideo ? "play.fill" : "eye.fill")
                        Text(item.isVideo ? "Watch now" : "View")
                    }
                    .font(.subheadline.weight(.bold))
                    .padding(.horizontal, 20)
                    .padding(.vertical, 11)
                    .background(Capsule().fill(Nyx.neon()))
                    .foregroundStyle(.white)
                    .nyxGlow(.accentColor, radius: 14)
                    .padding(.top, 6)
                }
                .padding(22)
            }
            .frame(height: height)
            .clipShape(RoundedRectangle(cornerRadius: Nyx.Radius.hero, style: .continuous))
            .overlay(
                RoundedRectangle(cornerRadius: Nyx.Radius.hero, style: .continuous)
                    .strokeBorder(LinearGradient(colors: [Color.accentColor.opacity(0.8), Nyx.ember.opacity(0.4), .clear], startPoint: .topLeading, endPoint: .bottomTrailing), lineWidth: 1.2)
            )
            .shadow(color: Color.accentColor.opacity(0.28), radius: 30, x: 0, y: 16)
            .padding(.horizontal, 16)
        }
        .buttonStyle(NyxPressStyle(scale: 0.98))
    }
}

/// The magazine chart: tall posters with giant outlined rank numerals.
struct CinemaChartRow<More: View>: View {
    let title: String
    let items: [MediaItem]
    var index: Int? = nil
    var kicker: String? = nil
    @ViewBuilder var more: () -> More

    var body: some View {
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: 14) {
                NyxIndexHeader(index: index, kicker: kicker, title: title, accessory: more)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .bottom, spacing: 4) {
                        ForEach(Array(items.prefix(10).enumerated()), id: \.element.id) { rank, item in
                            NavigationLink { MediaDetailView(mediaId: item.id) } label: {
                                HStack(alignment: .bottom, spacing: -18) {
                                    Text("\(rank + 1)")
                                        .font(.system(size: 112, weight: .black, design: .serif))
                                        .foregroundStyle(LinearGradient(colors: [Color.accentColor.opacity(0.9), Nyx.ember.opacity(0.25)], startPoint: .top, endPoint: .bottom))
                                        .shadow(color: Color.accentColor.opacity(0.5), radius: 10)
                                        .offset(y: 18)
                                        .fixedSize()
                                    CinemaPosterImage(item: item)
                                        .frame(width: 118, height: 170)
                                        .clipShape(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous))
                                        .overlay(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous).strokeBorder(Nyx.hairline))
                                }
                                .padding(.trailing, 10)
                            }
                            .buttonStyle(NyxPressStyle(scale: 0.97))
                            .accessibilityLabel("Number \(rank + 1): \(item.title?.nilIfEmpty ?? "Untitled")")
                        }
                    }
                    .padding(.horizontal, 20)
                }
            }
        }
    }
}

extension CinemaChartRow where More == EmptyView {
    init(title: String, items: [MediaItem], index: Int? = nil, kicker: String? = nil) {
        self.init(title: title, items: items, index: index, kicker: kicker) { EmptyView() }
    }
}

/// A stat: mono label over a big serif number.
struct CinemaStat: View {
    let label: String
    let value: String

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(label.uppercased())
                .font(Nyx.eyebrow)
                .tracking(1.4)
                .foregroundStyle(Nyx.mist)
                .lineLimit(1)
            Text(value)
                .font(Nyx.display(28))
                .foregroundStyle(Nyx.ink)
                .lineLimit(1)
                .minimumScaleFactor(0.5)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
        .nyxGlass(radius: Nyx.Radius.panel)
    }
}

/// Outline pill (or neon-filled when `prominent`) for action rows.
struct CinemaPillStyle: ButtonStyle {
    var prominent = false
    var active = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.semibold))
            .padding(.horizontal, 15)
            .padding(.vertical, 9)
            .background(Capsule().fill(prominent ? AnyShapeStyle(Nyx.neon()) : AnyShapeStyle(active ? Color.accentColor.opacity(0.18) : Color.white.opacity(0.04))))
            .overlay(Capsule().strokeBorder(active || prominent ? Color.accentColor.opacity(0.85) : Color.white.opacity(0.14), lineWidth: 1))
            .foregroundStyle(prominent ? Color.white : (active ? Color.accentColor : Nyx.ink))
            .nyxGlow(.accentColor, radius: 10, active: prominent || active)
            .scaleEffect(configuration.isPressed ? 0.96 : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.7), value: configuration.isPressed)
    }
}

/// Section heading used inside pages ("Comments 12").
struct CinemaHeading: View {
    let title: String
    var count: Int? = nil

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 10) {
            Text(title).font(Nyx.display(22)).foregroundStyle(Nyx.ink)
            if let count {
                Text(Nyx.index(count))
                    .font(Nyx.mono(12, weight: .bold))
                    .foregroundStyle(Color.accentColor)
            }
            Rectangle().fill(Nyx.hairline).frame(height: 1)
        }
    }
}

/// Avatar circle: photo when there is one, else the first letter on a
/// neon gradient. `ring` adds a glowing accent ring.
struct CinemaAvatar: View {
    let url: String?
    let name: String
    var size: CGFloat = 36
    var ring = false

    var body: some View {
        Group {
            if let url, let u = URL(string: url) {
                CachedAsyncImage(url: u) { phase in
                    if case .success(let image) = phase { image.resizable().scaledToFill() } else { initial }
                }
            } else {
                initial
            }
        }
        .frame(width: size, height: size)
        .clipShape(Circle())
        .overlay(Circle().strokeBorder(ring ? AnyShapeStyle(Nyx.neon()) : AnyShapeStyle(Nyx.hairline), lineWidth: ring ? max(2, size / 28) : 1))
        .padding(ring ? max(2, size / 28) : 0)
        .nyxGlow(.accentColor, radius: size / 4, active: ring)
    }

    private var initial: some View {
        ZStack {
            LinearGradient(colors: [Nyx.glow, Nyx.glowAlt], startPoint: .topLeading, endPoint: .bottomTrailing)
            Text(String(name.first(where: { $0.isLetter || $0.isNumber }) ?? "?").uppercased())
                .font(.system(size: size * 0.42, weight: .bold, design: .serif))
                .foregroundStyle(Nyx.ink)
        }
    }
}

enum CinemaFormat {
    static func compact(_ n: Int) -> String {
        switch n {
        case 1_000_000...: return String(format: "%.1fM", Double(n) / 1_000_000)
        case 10_000...: return "\(n / 1000)K"
        case 1_000...: return String(format: "%.1fK", Double(n) / 1000)
        default: return "\(n)"
        }
    }

    static func byline(_ item: MediaItem) -> String {
        let who = item.displayName ?? item.username ?? ""
        let views = "\(compact(item.views ?? 0)) views"
        return who.isEmpty ? views : "\(who) · \(views)"
    }
}

// MARK: - Mosaic

/// The gallery wall: posts laid out in repeating magazine blocks -- a
/// full-width feature, a pair, a tall-plus-two trio, a pair, the trio
/// mirrored. Each block is one lazy row, so long feeds stay cheap.
struct NyxMosaic: View {
    let items: [MediaItem]
    var spacing: CGFloat = 10
    var horizontalPadding: CGFloat = 16
    var startIndex = 1
    var onItemAppear: ((MediaItem) async -> Void)? = nil

    private enum Kind { case feature, pair, trio, trioMirrored }

    private struct Block: Identifiable {
        let id: Int
        let kind: Kind
        let items: [MediaItem]
        let firstIndex: Int
    }

    private static let cycle: [(Kind, Int)] = [(.feature, 1), (.pair, 2), (.trio, 3), (.pair, 2), (.trioMirrored, 3)]

    private var blocks: [Block] {
        var out: [Block] = []
        var i = 0
        var c = 0
        while i < items.count {
            var kind: Kind = Self.cycle[c % Self.cycle.count].0
            var size: Int = Self.cycle[c % Self.cycle.count].1
            let remaining = items.count - i
            if remaining < size {
                // Tail: fall back to a pair or a feature so no hole is left.
                if remaining == 2 {
                    kind = .pair
                    size = 2
                } else {
                    kind = .feature
                    size = 1
                }
            }
            out.append(Block(id: items[i].id, kind: kind, items: Array(items[i..<(i + size)]), firstIndex: i))
            i += size
            c += 1
        }
        return out
    }

    var body: some View {
        LazyVStack(spacing: spacing) {
            ForEach(blocks) { block in
                blockView(block)
            }
        }
        .padding(.horizontal, horizontalPadding)
    }

    @ViewBuilder
    private func blockView(_ block: Block) -> some View {
        switch block.kind {
        case .feature:
            tile(block.items[0], at: block.firstIndex, large: true)
                .aspectRatio(4 / 3, contentMode: .fit)
        case .pair:
            HStack(spacing: spacing) {
                tile(block.items[0], at: block.firstIndex, large: false)
                tile(block.items[1], at: block.firstIndex + 1, large: false)
            }
            .aspectRatio(6 / 4, contentMode: .fit)
        case .trio, .trioMirrored:
            Color.clear
                .aspectRatio(1, contentMode: .fit)
                .overlay {
                    GeometryReader { geo in
                        let bigWidth = (geo.size.width - spacing) * 0.6
                        let smallWidth = geo.size.width - spacing - bigWidth
                        let smallHeight = (geo.size.height - spacing) / 2
                        HStack(spacing: spacing) {
                            if block.kind == .trioMirrored { stack(block, width: smallWidth, height: smallHeight, offset: 1) }
                            tile(block.items[0], at: block.firstIndex, large: true)
                                .frame(width: bigWidth, height: geo.size.height)
                            if block.kind == .trio { stack(block, width: smallWidth, height: smallHeight, offset: 1) }
                        }
                    }
                }
        }
    }

    private func stack(_ block: Block, width: CGFloat, height: CGFloat, offset: Int) -> some View {
        VStack(spacing: spacing) {
            tile(block.items[offset], at: block.firstIndex + offset, large: false).frame(width: width, height: height)
            tile(block.items[offset + 1], at: block.firstIndex + offset + 1, large: false).frame(width: width, height: height)
        }
    }

    private func tile(_ item: MediaItem, at position: Int, large: Bool) -> some View {
        NyxMosaicTile(item: item, number: startIndex + position, large: large)
            .task { await onItemAppear?(item) }
    }
}

/// One mosaic tile: the art filling the cell, a scrim, mono number, serif
/// title (large tiles also get the byline).
struct NyxMosaicTile: View {
    let item: MediaItem
    var number: Int? = nil
    var large = false

    var body: some View {
        NavigationLink {
            MediaDetailView(mediaId: item.id)
        } label: {
            Color.clear
                .overlay(CinemaPosterImage(item: item, large: large))
                .overlay(alignment: .bottomLeading) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(item.title?.nilIfEmpty ?? "Untitled")
                            .font(.system(size: large ? 22 : 14, weight: .bold, design: .serif))
                            .foregroundStyle(.white)
                            .lineLimit(large ? 2 : 1)
                            .multilineTextAlignment(.leading)
                        if large {
                            Text(CinemaFormat.byline(item).uppercased())
                                .font(Nyx.mono(10))
                                .foregroundStyle(.white.opacity(0.75))
                                .lineLimit(1)
                        }
                    }
                    .padding(large ? 14 : 10)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(
                        LinearGradient(colors: [.clear, .black.opacity(0.75)], startPoint: .top, endPoint: .bottom)
                            .allowsHitTesting(false)
                    )
                }
                .overlay(alignment: .topLeading) {
                    if let number {
                        Text("№ \(Nyx.index(number))")
                            .font(Nyx.mono(10, weight: .bold))
                            .foregroundStyle(.white.opacity(0.85))
                            .padding(.horizontal, 7)
                            .padding(.vertical, 3)
                            .background(Capsule().fill(.black.opacity(0.45)))
                            .padding(8)
                    }
                }
                .clipShape(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous))
                .overlay(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous).strokeBorder(Nyx.hairline))
                .contentShape(Rectangle())
        }
        .buttonStyle(NyxPressStyle(scale: 0.98))
    }
}
