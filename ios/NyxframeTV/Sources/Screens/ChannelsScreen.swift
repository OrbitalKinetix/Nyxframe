import SwiftUI

/// Nyx Channels -- the guide (Prism, 2026-12-21): always-on themed
/// channels (one per category plus "Everything") as a numbered list on the
/// left; the one focus is on fills the right: what's on with a live bar and
/// the time left, then what's coming up. The schedule is the server's, the
/// same on every screen, so pressing a channel joins it where it is right
/// now. Numbers, progress and "in 12 min" are the core's (`channel_guide`).
struct ChannelsScreen: View {
    @State private var channels: [ChannelNow] = []
    @State private var failed: String?
    @State private var tuned: Tuned?
    @State private var picked = 0
    /// Opened as a page of its own: once the guide has loaded, focus goes onto the first
    /// channel (it would otherwise stay up in the tab bar, where Back leaves the app).
    /// Inside Explore focus stays on the switch that was pressed.
    private let takesFocus: Bool
    @FocusState private var firstRowFocused: Bool
    @State private var placedFocus = false

    init(takesFocus: Bool = false) {
        self.takesFocus = takesFocus
    }

    struct Tuned: Identifiable {
        let id: Int
        let offset: Double
    }

    var body: some View {
        HStack(alignment: .top, spacing: 56) {
            ScrollView {
                LazyVStack(alignment: .leading, spacing: 18) {
                    ForEach(Array(channels.enumerated()), id: \.element.slug) { i, ch in
                        row(ch, index: i)
                    }
                }
                .padding(.vertical, 30)
                .padding(.horizontal, 20)
            }
            .frame(width: 640)
            .focusSection()
            if channels.indices.contains(picked) {
                preview(channels[picked], index: picked)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.top, 30)
                    .id(channels[picked].slug)
                    .transition(.opacity)
            }
        }
        .padding(.horizontal, 60)
        .animation(.easeInOut(duration: 0.25), value: picked)
        .overlay {
            if let failed, channels.isEmpty { TVMessageView(systemImage: "tv", title: "Couldn't load channels", message: failed) }
        }
        .task {
            // The guide moves on: ask again every minute while it's up.
            while !Task.isCancelled {
                await load()
                if takesFocus, !placedFocus, !channels.isEmpty {
                    placedFocus = true
                    try? await Task.sleep(for: .milliseconds(150))
                    firstRowFocused = true
                }
                try? await Task.sleep(nanoseconds: 60_000_000_000)
            }
        }
        .fullScreenCover(item: $tuned) { t in
            TVMediaPlayerLoader(mediaId: t.id, startAt: max(1, t.offset))
        }
    }

    // MARK: Guide rows

    private func row(_ ch: ChannelNow, index: Int) -> some View {
        let g = channelGuide(channel: ch, index: UInt32(index))
        return Button { tune(ch.slug) } label: {
            HStack(spacing: 22) {
                Text(g.number)
                    .font(.system(size: 22, weight: .black, design: .monospaced))
                    .foregroundStyle(.black.opacity(0.85))
                    .frame(width: 92, height: 44)
                    .background(TVSlant(lean: 12).fill(index == picked ? AnyShapeStyle(TVPrism.aurora) : AnyShapeStyle(TVTheme.mist.opacity(0.7))))
                VStack(alignment: .leading, spacing: 6) {
                    Text(ch.title.uppercased()).font(.headline.weight(.black)).tracking(1.5).foregroundStyle(TVTheme.cyan).lineLimit(1)
                    Text(ch.current.title).font(.caption).lineLimit(1)
                    TVLiveBar(progress: g.progress).frame(height: 5)
                }
                Spacer(minLength: 0)
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 16)
            .background { TVFocusProbe { picked = index } }
        }
        .buttonStyle(TVPrismCardStyle(cut: 20))
        .modifier(TVFirstFocus(binding: index == 0 ? $firstRowFocused : nil))
    }

    // MARK: Preview

    private func preview(_ ch: ChannelNow, index: Int) -> some View {
        let g = channelGuide(channel: ch, index: UInt32(index))
        return VStack(alignment: .leading, spacing: 22) {
            ZStack(alignment: .bottomLeading) {
                Color.clear
                    .overlay {
                        CachedAsyncImage(url: URL(string: ch.current.thumbUrl)) { phase in
                            if case .success(let image) = phase { image.resizable().scaledToFill() } else { TVTheme.panel }
                        }
                    }
                    .clipped()
                LinearGradient(colors: [.clear, .black.opacity(0.75)], startPoint: .center, endPoint: .bottom)
                VStack(alignment: .leading, spacing: 10) {
                    HStack(spacing: 14) {
                        Text("LIVE").font(.caption.weight(.heavy)).padding(.horizontal, 14).padding(.vertical, 4)
                            .background(Color.red, in: TVSlant(lean: 8))
                        Text(g.number + " · " + ch.title.uppercased()).font(TVTheme.kicker).tracking(3)
                        Spacer()
                        Text(g.left.uppercased()).font(TVTheme.kicker).tracking(2).foregroundStyle(TVTheme.mist).lineLimit(1).fixedSize()
                    }
                    TVLiveBar(progress: g.progress).frame(height: 8)
                }
                .padding(.leading, TVPrism.lean + 24)
                .padding(.trailing, 70 + 40)
                .padding(.bottom, 26)
            }
            .frame(height: 470)
            .clipShape(TVSlant(lean: 70))
            .overlay(TVSlant(lean: 70).stroke(TVPrism.aurora, lineWidth: 3))
            VStack(alignment: .leading, spacing: 6) {
                Text(ch.current.title).font(.system(size: 42, weight: .black)).italic().lineLimit(2)
                Text(ch.current.creator).font(.headline).foregroundStyle(TVTheme.cyan)
            }
            if !g.upcoming.isEmpty {
                TVSectionHeader(title: "Coming up")
                HStack(alignment: .top, spacing: 26) {
                    ForEach(g.upcoming, id: \.id) { s in
                        VStack(alignment: .leading, spacing: 8) {
                            Color.clear
                                .frame(width: 250, height: 140)
                                .overlay {
                                    CachedAsyncImage(url: URL(string: s.thumbUrl)) { phase in
                                        if case .success(let image) = phase { image.resizable().scaledToFill() } else { TVTheme.panel }
                                    }
                                }
                                .clipped()
                                .clipShape(TVSlant(lean: 22))
                                .saturation(0.4)
                            Text(s.when.uppercased()).font(.caption2.weight(.heavy)).tracking(2).foregroundStyle(TVTheme.cyan)
                            Text(s.title).font(.caption).lineLimit(2).frame(width: 250, alignment: .leading)
                        }
                    }
                }
            }
        }
    }

    private func load() async {
        do { channels = try await NyxCoreBridge.shared.channels() } catch { failed = error.coreMessage }
        picked = min(picked, max(0, channels.count - 1))
    }

    /// Ask again at press time: the schedule moved on since the guide loaded.
    private func tune(_ slug: String) {
        Task {
            guard let now = try? await NyxCoreBridge.shared.channelNow(slug: slug) else { return }
            tuned = Tuned(id: Int(now.current.id), offset: now.current.offset)
        }
    }
}

/// How far into what's on air: an aurora bar on a faint track.
struct TVLiveBar: View {
    let progress: Double

    var body: some View {
        GeometryReader { g in
            ZStack(alignment: .leading) {
                Capsule().fill(Color.white.opacity(0.15))
                Capsule().fill(TVPrism.aurora).frame(width: max(6, g.size.width * min(1, max(0, progress))))
            }
        }
    }
}
