import SwiftUI

/// Nyx Channels: always-on themed channels (one per category plus
/// "Everything"). The schedule is the server's, the same on every screen,
/// so pressing a channel joins it where it is right now.
struct ChannelsScreen: View {
    @State private var channels: [ChannelNow] = []
    @State private var failed: String?
    @State private var tuned: Tuned?

    struct Tuned: Identifiable {
        let id: Int
        let offset: Double
    }

    var body: some View {
        ScrollView {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 520), spacing: 48)], spacing: 56) {
                ForEach(channels, id: \.slug) { ch in
                    Button { tune(ch.slug) } label: {
                        VStack(alignment: .leading, spacing: 12) {
                            ZStack(alignment: .topLeading) {
                                CachedAsyncImage(url: URL(string: ch.current.thumbUrl)) { phase in
                                    if case .success(let image) = phase { image.resizable().scaledToFill() } else { Color.black }
                                }
                                .frame(width: 520, height: 292)
                                .clipped()
                                Text("LIVE").font(.caption.weight(.heavy)).padding(.horizontal, 10).padding(.vertical, 4)
                                    .background(Color.red, in: RoundedRectangle(cornerRadius: 6)).foregroundStyle(.white).padding(14)
                            }
                            VStack(alignment: .leading, spacing: 8) {
                                Text(ch.title.uppercased()).font(.title3.weight(.black)).tracking(2).foregroundStyle(TVTheme.cyan)
                                Text("Now: \(ch.current.title)").font(.callout).lineLimit(1)
                                if let next = ch.next.first {
                                    Text("Next: \(next.title)").font(.caption).foregroundStyle(TVTheme.mist).lineLimit(1)
                                }
                            }
                            .padding(.horizontal, 20)
                            .padding(.bottom, 18)
                        }
                        .frame(width: 520, alignment: .leading)
                    }
                    .buttonStyle(TVPrismCardStyle())
                }
            }
            .padding(60)
        }
        .overlay {
            if let failed, channels.isEmpty { TVMessageView(systemImage: "tv", title: "Couldn't load channels", message: failed) }
        }
        .task { await load() }
        .fullScreenCover(item: $tuned) { t in
            TVMediaPlayerLoader(mediaId: t.id, startAt: max(1, t.offset))
        }
    }

    private func load() async {
        do { channels = try await NyxCoreBridge.shared.channels() } catch { failed = error.coreMessage }
    }

    /// Ask again at press time: the schedule moved on since the grid loaded.
    private func tune(_ slug: String) {
        Task {
            guard let now = try? await NyxCoreBridge.shared.channelNow(slug: slug) else { return }
            tuned = Tuned(id: Int(now.current.id), offset: now.current.offset)
        }
    }
}
