import SwiftUI

// The cinema building blocks shared with the website: 16:9 poster cards,
// horizontal rows with a "See all" link, a full-bleed hero, stat tiles and
// pill buttons. Screens compose these instead of styling their own.

/// One post as a poster: thumbnail (16:9, or 2:3 when `tall`), title and
/// "creator · views". Tapping opens the post.
struct CinemaPoster: View {
    let item: MediaItem
    var width: CGFloat = 220
    var tall = false

    var body: some View {
        NavigationLink {
            MediaDetailView(mediaId: item.id)
        } label: {
            VStack(alignment: .leading, spacing: 6) {
                CinemaPosterImage(item: item)
                    .frame(width: width, height: tall ? width * 1.5 : width * 9 / 16)
                    .clipShape(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous))
                Text(item.title?.nilIfEmpty ?? "Untitled")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                Text(CinemaFormat.byline(item))
                    .font(.caption)
                    .foregroundStyle(Nyx.dim)
                    .lineLimit(1)
            }
            .frame(width: width, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(NyxPressStyle(scale: 0.97))
    }
}

/// A poster that fills its grid column.
struct CinemaGridCard: View {
    let item: MediaItem

    var body: some View {
        NavigationLink {
            MediaDetailView(mediaId: item.id)
        } label: {
            VStack(alignment: .leading, spacing: 6) {
                Color.clear
                    .aspectRatio(16 / 9, contentMode: .fit)
                    .overlay(CinemaPosterImage(item: item))
                    .clipShape(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous))
                Text(item.title?.nilIfEmpty ?? "Untitled")
                    .font(.subheadline.weight(.semibold))
                    .foregroundStyle(.primary)
                    .lineLimit(1)
                Text(CinemaFormat.byline(item))
                    .font(.caption)
                    .foregroundStyle(Nyx.dim)
                    .lineLimit(1)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(NyxPressStyle(scale: 0.97))
    }
}

/// The poster image with its badges: play mark for videos, 18+ veil,
/// resume bar.
struct CinemaPosterImage: View {
    let item: MediaItem

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            NyxThumbnail(item: item, context: "cinema")
                .blur(radius: item.locked == true ? 18 : 0)
            if item.locked == true {
                Text("18+")
                    .font(.caption.weight(.bold))
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
            if item.isVideo {
                Image(systemName: "play.fill")
                    .font(.system(size: 9, weight: .bold))
                    .foregroundStyle(.white)
                    .padding(6)
                    .background(Color.accentColor, in: Circle())
                    .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
                    .padding(8)
            }
            if let p = item.watchProgress {
                GeometryReader { geo in
                    Rectangle().fill(Color.accentColor).frame(width: max(4, geo.size.width * p), height: 3)
                        .frame(maxHeight: .infinity, alignment: .bottom)
                }
            }
        }
        .background(Nyx.panel)
        .clipped()
    }
}

/// A titled horizontal row of posters, like the website's home rows.
struct CinemaRow<More: View>: View {
    let title: String
    let items: [MediaItem]
    var tall = false
    var width: CGFloat = 220
    @ViewBuilder var more: () -> More

    var body: some View {
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                HStack(alignment: .firstTextBaseline) {
                    Text(title).font(.title3.weight(.bold))
                    Spacer()
                    more()
                        .font(.footnote.weight(.semibold))
                        .foregroundStyle(Nyx.mist)
                }
                .padding(.horizontal, 16)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .top, spacing: 12) {
                        ForEach(items) { item in
                            CinemaPoster(item: item, width: tall ? 140 : width, tall: tall)
                        }
                    }
                    .padding(.horizontal, 16)
                }
            }
        }
    }
}

extension CinemaRow where More == EmptyView {
    init(title: String, items: [MediaItem], tall: Bool = false, width: CGFloat = 220) {
        self.init(title: title, items: items, tall: tall, width: width) { EmptyView() }
    }
}

/// "See all →" link for a row header.
struct CinemaSeeAll<Destination: View>: View {
    @ViewBuilder var destination: () -> Destination

    var body: some View {
        NavigationLink(destination: destination) {
            HStack(spacing: 3) {
                Text("See all")
                Image(systemName: "chevron.right").font(.caption2.weight(.bold))
            }
        }
    }
}

/// Full-bleed featured post with a fade into the page, kicker, title,
/// meta line and a Watch button.
struct CinemaHero: View {
    let item: MediaItem
    var kicker = "Featured this week"
    var height: CGFloat = 460

    var body: some View {
        ZStack(alignment: .bottomLeading) {
            GeometryReader { geo in
                CinemaHeroImage(item: item)
                    .frame(width: geo.size.width, height: height)
                    .clipped()
            }
            .frame(height: height)
            LinearGradient(stops: [
                .init(color: .clear, location: 0.25),
                .init(color: Nyx.skyTop.opacity(0.75), location: 0.65),
                .init(color: Nyx.skyTop, location: 1),
            ], startPoint: .top, endPoint: .bottom)
            VStack(alignment: .leading, spacing: 10) {
                Text(kicker.uppercased())
                    .font(Nyx.eyebrow)
                    .tracking(1.8)
                    .foregroundStyle(Nyx.ember)
                Text(item.title?.nilIfEmpty ?? "Untitled")
                    .font(Nyx.display(34))
                    .lineLimit(2)
                    .minimumScaleFactor(0.8)
                HStack(spacing: 12) {
                    Text(item.displayName ?? item.username ?? "")
                    Text("\(CinemaFormat.compact(item.views ?? 0)) views")
                    if let c = item.categoryName { Text(c) }
                }
                .font(.footnote)
                .foregroundStyle(Nyx.mist)
                .lineLimit(1)
                NavigationLink {
                    MediaDetailView(mediaId: item.id)
                } label: {
                    Label(item.isVideo ? "Watch now" : "View", systemImage: "play.fill")
                        .font(.subheadline.weight(.semibold))
                        .padding(.horizontal, 20)
                        .padding(.vertical, 11)
                        .background(Color.accentColor, in: Capsule())
                        .foregroundStyle(.white)
                }
                .buttonStyle(NyxPressStyle())
                .padding(.top, 4)
            }
            .padding(.horizontal, 16)
            .padding(.bottom, 20)
        }
        .frame(height: height)
    }
}

private struct CinemaHeroImage: View {
    let item: MediaItem

    var body: some View {
        if item.locked != true, let s = item.thumbUrl, let url = URL(string: s.replacingOccurrences(of: "w=640", with: "w=1280")) {
            CachedAsyncImage(url: url) { phase in
                if case .success(let image) = phase {
                    image.resizable().scaledToFill()
                } else {
                    Nyx.panel
                }
            }
        } else {
            LinearGradient(colors: [Nyx.glow, Nyx.skyTop], startPoint: .top, endPoint: .bottom)
        }
    }
}

/// A stat: small label over a big number.
struct CinemaStat: View {
    let label: String
    let value: String

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label).font(.caption).foregroundStyle(Nyx.mist)
            Text(value).font(Nyx.display(26)).lineLimit(1).minimumScaleFactor(0.6)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
        .nyxGlass(radius: Nyx.Radius.panel)
    }
}

/// Outline pill (or filled when `prominent`) for action rows.
struct CinemaPillStyle: ButtonStyle {
    var prominent = false
    var active = false

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.subheadline.weight(.semibold))
            .padding(.horizontal, 14)
            .padding(.vertical, 9)
            .background(Capsule().fill(prominent ? Color.accentColor : (active ? Color.accentColor.opacity(0.18) : Nyx.panel)))
            .overlay(Capsule().strokeBorder(active || prominent ? Color.accentColor : Color.white.opacity(0.12), lineWidth: 1))
            .foregroundStyle(prominent ? Color.white : (active ? Color.accentColor : Color.primary))
            .scaleEffect(configuration.isPressed ? 0.96 : 1)
            .animation(.spring(response: 0.25, dampingFraction: 0.7), value: configuration.isPressed)
    }
}

/// Section heading used inside pages ("Content", "Comments").
struct CinemaHeading: View {
    let title: String
    var count: Int? = nil

    var body: some View {
        HStack(spacing: 8) {
            Text(title).font(.title3.weight(.bold))
            if let count {
                Text("\(count)")
                    .font(.caption.weight(.semibold))
                    .padding(.horizontal, 8)
                    .padding(.vertical, 3)
                    .background(Nyx.panel, in: Capsule())
                    .overlay(Capsule().strokeBorder(Nyx.hairline))
                    .foregroundStyle(Nyx.mist)
            }
            Spacer()
        }
    }
}

/// Avatar circle: photo when there is one, else the first letter.
struct CinemaAvatar: View {
    let url: String?
    let name: String
    var size: CGFloat = 36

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
        .overlay(Circle().strokeBorder(Nyx.hairline))
    }

    private var initial: some View {
        ZStack {
            Nyx.panel
            Text(String(name.first(where: { $0.isLetter || $0.isNumber }) ?? "?").uppercased())
                .font(.system(size: size * 0.4, weight: .bold))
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
