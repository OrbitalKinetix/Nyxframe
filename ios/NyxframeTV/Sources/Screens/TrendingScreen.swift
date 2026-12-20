import SwiftUI

/// Trending, redesigned as The Chart (2026-12-08): the top ten as a
/// numbered chart with how each one moved since your last look (NEW, up,
/// down), a spotlight panel that follows focus, the rest of the climbers
/// below, and the top creators on a podium. Windows, movement and the
/// snapshot rule are the Rust core's (`chart_windows`, `chart_moves`,
/// `chart_snapshot`); the device only keeps the snapshot text.
struct TrendingScreen: View {
    @EnvironmentObject private var navigator: TVNavigator
    @AppStorage("nyxframe_tv_chart_window") private var days = "7"
    @State private var items: [MediaItem] = []
    @State private var moves: [Int64: ChartMove] = [:]
    @State private var leaders: [LeaderboardEntry] = []
    @State private var focused: MediaItem?
    @State private var isLoading = false
    @State private var errorMessage: String?

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 48) {
                header
                if isLoading && items.isEmpty {
                    TVLoadingView(label: "Counting the votes…")
                } else if let errorMessage, items.isEmpty {
                    TVMessageView(systemImage: "wifi.exclamationmark", title: "Couldn't load the chart", message: errorMessage) { Task { await load() } }
                } else if items.isEmpty {
                    TVMessageView(systemImage: "chart.line.uptrend.xyaxis", title: "Nothing trending yet", message: "Try a longer window.")
                } else {
                    chart
                    if items.count > 10 {
                        VStack(alignment: .leading, spacing: 20) {
                            TVSectionHeader(title: "Climbing")
                            TVMediaGrid(items: Array(items.dropFirst(10))) { item, all in navigator.openMedia(item, in: all) }
                        }
                    }
                }
                if leaders.count >= 3 { podium }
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
                Text("Trending").font(.system(size: 64, weight: .heavy))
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

    // MARK: Top ten

    private var chart: some View {
        let top = Array(items.prefix(10))
        return HStack(alignment: .top, spacing: 60) {
            VStack(spacing: 14) {
                ForEach(Array(top.enumerated()), id: \.element.id) { i, item in
                    chartRow(rank: i + 1, item: item, in: top)
                }
            }
            .frame(width: 980)
            .focusSection()
            spotlight(focused ?? top.first)
                .frame(maxWidth: .infinity)
        }
    }

    private func chartRow(rank: Int, item: MediaItem, in list: [MediaItem]) -> some View {
        let move = moves[Int64(item.id)]
        return Button { navigator.openMedia(item, in: list) } label: {
            HStack(spacing: 24) {
                Text("\(rank)")
                    .font(.system(size: rank <= 3 ? 64 : 48, weight: .black, design: .rounded))
                    .italic()
                    .foregroundStyle(rank <= 3 ? TVTheme.cyan : TVTheme.mist)
                    .frame(width: 96, alignment: .trailing)
                CachedAsyncImage(url: item.thumbUrl.flatMap(URL.init(string:))) { phase in
                    if case .success(let image) = phase, item.locked != true { image.resizable().scaledToFill() } else { TVTheme.panel }
                }
                .frame(width: 176, height: 99)
                .clipShape(TVSlant(lean: 18))
                VStack(alignment: .leading, spacing: 4) {
                    Text(item.title?.nilIfEmpty ?? "Untitled").font(.headline).lineLimit(1)
                    Text(item.displayName ?? item.username ?? "").font(.caption).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer(minLength: 12)
                if let move, !move.label.isEmpty {
                    Text(move.label)
                        .font(.caption.weight(.heavy).monospacedDigit())
                        .foregroundStyle(color(move.direction))
                        .frame(width: 90, alignment: .trailing)
                }
            }
            .padding(.horizontal, 16)
            .padding(.vertical, 6)
            .background { TVFocusProbe { focused = item } }
        }
        .buttonStyle(TVPrismCardStyle())
    }

    private func color(_ d: ChartDirection) -> Color {
        switch d {
        case .new: return TVTheme.cyan
        case .up: return .green
        case .down: return TVTheme.ember
        case .same: return TVTheme.mist
        }
    }

    /// The focused entry, large: picture, numbers, who made it.
    private func spotlight(_ item: MediaItem?) -> some View {
        VStack(alignment: .leading, spacing: 18) {
            if let item {
                CachedAsyncImage(url: item.thumbUrl.flatMap(URL.init(string:))) { phase in
                    if case .success(let image) = phase, item.locked != true { image.resizable().scaledToFill() } else { TVTheme.panel }
                }
                .frame(height: 400)
                .frame(maxWidth: .infinity)
                .clipShape(TVSlant(lean: 70))
                .overlay(TVSlant(lean: 70).stroke(TVPrism.aurora, lineWidth: 3))
                .id(item.id)
                .transition(.opacity)
                Text(item.title?.nilIfEmpty ?? "Untitled").font(.title2.bold()).lineLimit(2)
                HStack(spacing: 28) {
                    stat("eye", (item.views ?? 0).compactString, "views")
                    stat("heart.fill", (item.likeCount ?? 0).compactString, "likes")
                    if let move = moves[Int64(item.id)], !move.label.isEmpty { stat("arrow.up.arrow.down", move.label, "since last look") }
                }
                if let d = item.description?.nilIfEmpty {
                    Text(d).font(.callout).foregroundStyle(.secondary).lineLimit(4)
                }
            }
        }
        .animation(.easeInOut(duration: 0.25), value: item?.id)
    }

    private func stat(_ symbol: String, _ value: String, _ label: String) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Label(value, systemImage: symbol).font(.headline)
            Text(label).font(.caption2).foregroundStyle(.secondary)
        }
    }

    // MARK: Podium

    private var podium: some View {
        VStack(alignment: .leading, spacing: 24) {
            TVSectionHeader(title: "Top creators")
            HStack(alignment: .bottom, spacing: 40) {
                ForEach([1, 0, 2], id: \.self) { i in
                    let e = leaders[i]
                    Button { navigator.push(.user(e.username)) } label: {
                        VStack(spacing: 12) {
                            TVRingAvatar(url: e.userAvatarUrl, name: e.displayName ?? e.username, size: i == 0 ? 180 : 140, fill: [1, 0.7, 0.45][i])
                            Text(e.displayName ?? e.username).font(.headline).lineLimit(1)
                            Text("\(e.totalViews.compactString) views · \(e.totalLikes.compactString) likes").font(.caption2).foregroundStyle(.secondary)
                            Text("\(i + 1)")
                                .font(.system(size: 54, weight: .black, design: .rounded))
                                .frame(maxWidth: .infinity)
                                .frame(height: [150, 110, 80][i])
                                .background(LinearGradient(colors: [TVTheme.cyan.opacity(0.8), TVTheme.violet, TVTheme.ember.opacity(0.7)], startPoint: .top, endPoint: .bottom), in: TVSlant(lean: 20))
                        }
                        .frame(width: 300)
                        .padding(16)
                    }
                    .buttonStyle(TVPrismCardStyle())
                }
                if leaders.count > 3 {
                    VStack(alignment: .leading, spacing: 14) {
                        ForEach(Array(leaders.dropFirst(3).prefix(5).enumerated()), id: \.element.id) { n, e in
                            Button { navigator.push(.user(e.username)) } label: {
                                HStack(spacing: 14) {
                                    Text("\(n + 4)").font(.headline.monospacedDigit()).foregroundStyle(TVTheme.mist).frame(width: 40)
                                    TVAvatar(urlString: e.userAvatarUrl, name: e.displayName ?? e.username, size: 56)
                                    Text(e.displayName ?? e.username).font(.callout).lineLimit(1)
                                }
                                .frame(width: 420, alignment: .leading)
                                .padding(8)
                            }
                            .buttonStyle(TVPrismCardStyle())
                        }
                    }
                }
            }
            .focusSection()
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
            struct Board: Decodable { var creators: [LeaderboardEntry] }
            leaders = (try? TVHomeBundle.decoder.decode(Board.self, from: data))?.creators ?? leaders
        }
    }
}
