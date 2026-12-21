import SwiftUI

/// Trending -- The Chart, Prism cut (2026-12-21): a slanted spotlight on
/// number one (or whatever entry focus is on) with its rank in big aurora
/// numerals, the top ten as a row of slanted tiles carrying their rank and
/// how they moved since your last look (NEW, up, down), the climbers
/// under them, and the top creators in rings that fill with their pull. Windows, movement and the
/// snapshot rule are the Rust core's (`chart_windows`, `chart_moves`,
/// `chart_snapshot`); the device only keeps the snapshot text.
struct TrendingScreen: View {
    @EnvironmentObject private var navigator: TVNavigator
    @AppStorage("nyxframe_tv_chart_window") private var days = "7"
    @State private var items: [MediaItem] = []
    @State private var moves: [Int64: ChartMove] = [:]
    @State private var creators: [FeaturedCreator] = []
    @State private var focused: MediaItem?
    @State private var isLoading = false
    @State private var errorMessage: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 46) {
                header
                if isLoading && items.isEmpty {
                    TVLoadingView(label: "Counting the votes…")
                } else if let errorMessage, items.isEmpty {
                    TVMessageView(systemImage: "wifi.exclamationmark", title: "Couldn't load the chart", message: errorMessage) { Task { await load() } }
                } else if items.isEmpty {
                    TVMessageView(systemImage: "chart.line.uptrend.xyaxis", title: "Nothing trending yet", message: "Try a longer window.")
                } else {
                    spotlight
                    topTen
                    if items.count > 10 {
                        VStack(alignment: .leading, spacing: 20) {
                            TVSectionHeader(title: "Climbing")
                            TVMediaGrid(items: Array(items.dropFirst(10))) { item, all in navigator.openMedia(item, in: all) }
                        }
                    }
                }
                TVCreatorRow(title: "Top creators", creators: creators) { navigator.push(.user($0.username)) }
            }
            .padding(.horizontal, 80)
            .padding(.vertical, 40)
        }
        .tvScreenBackground()
        .task(id: days) { await load() }
    }

    // MARK: Header

    private var header: some View {
        HStack(alignment: .bottom) {
            VStack(alignment: .leading, spacing: 8) {
                Text("THE CHART").font(TVTheme.kicker).tracking(5).foregroundStyle(TVTheme.cyan)
                Text("Trending").font(.system(size: 64, weight: .black)).italic()
                TVNowPlayingBadge()
            }
            Spacer()
            HStack(spacing: 16) {
                ForEach(chartWindows(), id: \.key) { w in
                    TVPill(title: w.label, isSelected: days == w.key) { days = w.key }
                }
            }
        }
        .focusSection()
    }

    // MARK: Spotlight

    private var top: [MediaItem] { Array(items.prefix(10)) }

    private func rank(of item: MediaItem) -> Int { (items.firstIndex { $0.id == item.id } ?? 0) + 1 }

    /// The entry in focus (number one until you move), large.
    @ViewBuilder
    private var spotlight: some View {
        if let item = focused ?? items.first {
            let r = rank(of: item)
            let move = moves[Int64(item.id)]
            HStack(alignment: .center, spacing: 56) {
                ZStack(alignment: .bottomLeading) {
                    Color.clear
                        .overlay {
                            CachedAsyncImage(url: item.thumbUrl.flatMap(URL.init(string:))) { phase in
                                if case .success(let image) = phase, item.locked != true, item.requiresAdultBlur != true { image.resizable().scaledToFill() } else { TVTheme.panel }
                            }
                        }
                        .clipped()
                        .clipShape(TVSlant(lean: 90))
                        .overlay(TVSlant(lean: 90).stroke(TVPrism.aurora, lineWidth: 3))
                        .shadow(color: TVTheme.cyan.opacity(0.25), radius: 40)
                    Text("\(r)")
                        .font(.system(size: 240, weight: .black, design: .rounded))
                        .italic()
                        .foregroundStyle(TVPrism.aurora)
                        .shadow(color: .black.opacity(0.7), radius: 18)
                        .offset(x: -30, y: 70)
                }
                .frame(width: 960, height: 460)
                .id(item.id)
                .transition(.opacity)
                VStack(alignment: .leading, spacing: 16) {
                    HStack(spacing: 14) {
                        Text("NO. \(r)").foregroundStyle(TVTheme.cyan)
                        if let move, !move.label.isEmpty, move.direction != .same {
                            Text(move.label).foregroundStyle(color(move.direction))
                        }
                        if let c = item.categoryName { Text("· \(c.uppercased())").foregroundStyle(TVTheme.mist) }
                    }
                    .font(TVTheme.kicker).tracking(3).lineLimit(1)
                    Text(item.title?.nilIfEmpty ?? "Untitled").font(.system(size: 46, weight: .black)).italic().lineLimit(3)
                    HStack(spacing: 16) {
                        TVRingAvatar(url: item.userAvatarUrl, name: item.displayName ?? item.username ?? "N", size: 64, fill: 0.7, lit: true)
                        Text(item.displayName ?? item.username ?? "").font(.headline).foregroundStyle(TVTheme.cyan).lineLimit(1)
                    }
                    HStack(spacing: 36) {
                        stat("eye", (item.views ?? 0).compactString, "views")
                        stat("heart.fill", (item.likeCount ?? 0).compactString, "likes")
                        stat("text.bubble", (item.commentCount ?? 0).compactString, "comments")
                    }
                    Button { navigator.openMedia(item, in: top) } label: { Label(item.isVideo ? "Watch" : "Open", systemImage: item.isVideo ? "play.fill" : "photo") }
                        .tvChip(prominent: true)
                        .padding(.top, 6)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            .animation(.easeInOut(duration: 0.25), value: item.id)
            .focusSection()
        }
    }

    private func stat(_ symbol: String, _ value: String, _ label: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Label(value, systemImage: symbol).font(.headline)
            Text(label.uppercased()).font(.caption2.weight(.semibold)).tracking(2).foregroundStyle(TVTheme.mist)
        }
    }

    private func color(_ d: ChartDirection) -> Color {
        switch d {
        case .new: return TVTheme.cyan
        case .up: return .green
        case .down: return TVTheme.ember
        case .same: return TVTheme.mist
        }
    }

    // MARK: Top ten

    /// Slanted tiles in chart order, each with its number big over the
    /// bottom corner and its movement on top. Focus moves the spotlight.
    private var topTen: some View {
        VStack(alignment: .leading, spacing: 10) {
            TVSectionHeader(title: "Top 10")
            ScrollView(.horizontal, showsIndicators: false) {
                LazyHStack(spacing: 34) {
                    ForEach(Array(top.enumerated()), id: \.element.id) { i, item in
                        tile(rank: i + 1, item: item)
                    }
                }
                .padding(.vertical, 40)
                .padding(.leading, 40)
            }
            .scrollClipDisabled()
        }
        .focusSection()
    }

    private func tile(rank: Int, item: MediaItem) -> some View {
        let move = moves[Int64(item.id)]
        return Button { navigator.openMedia(item, in: top) } label: {
            Color.clear
                .frame(width: 400, height: 225)
                .overlay { TVMediaThumbnail(item: item) }
                .overlay(alignment: .topLeading) {
                    if let move, !move.label.isEmpty, move.direction != .same {
                        Text(move.label)
                            .font(.caption.weight(.heavy).monospacedDigit())
                            .foregroundStyle(.black)
                            .padding(.horizontal, 14).padding(.vertical, 4)
                            .background(color(move.direction), in: TVSlant(lean: 8))
                            .padding(14)
                    }
                }
                .overlay(alignment: .bottomLeading) {
                    TVCardCaption(title: item.title?.nilIfEmpty ?? "Untitled", subtitle: item.displayName ?? item.username ?? "Nyxframe")
                        // Clear of the rank numeral over this corner ("10" is twice as wide).
                        .padding(.leading, rank >= 10 ? 125 : 70)
                }
                .clipped()
                .background { TVFocusProbe { focused = item } }
        }
        .buttonStyle(TVPrismCardStyle())
        .overlay(alignment: .bottomLeading) {
            Text("\(rank)")
                .font(.system(size: 120, weight: .black, design: .rounded))
                .italic()
                .foregroundStyle(rank <= 3 ? AnyShapeStyle(TVPrism.aurora) : AnyShapeStyle(TVTheme.mist.opacity(0.85)))
                .shadow(color: .black.opacity(0.8), radius: 10)
                .offset(x: -36, y: 30)
                .allowsHitTesting(false)
        }
    }

    // MARK: Loading

    private func load() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        async let board = try? NyxCoreBridge.shared.tvLeaders(days: days)
        do {
            items = TVDecode.media(try await NyxCoreBridge.shared.tvChart(days: days, limit: 40))
            let ids = items.prefix(10).map { Int64($0.id) }
            let key = "nyxframe_tv_chart_snapshot_\(days)"
            let snap = chartSnapshot(stored: UserDefaults.standard.string(forKey: key) ?? "", current: ids, now: Date().timeIntervalSince1970)
            UserDefaults.standard.set(snap.store, forKey: key)
            moves = Dictionary(uniqueKeysWithValues: chartMoves(previous: snap.baseline, current: ids).map { ($0.id, $0) })
            focused = nil
        } catch {
            if !error.isCancellation { errorMessage = error.coreMessage }
        }
        if let data = await board {
            creators = chartCreators(leadersJson: data, baseUrl: LiveConfigService.shared.currentOrigin, limit: 12)
        }
    }
}
