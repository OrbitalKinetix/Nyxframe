import AVKit
import SwiftUI

/// Videos saved in the app to watch without a connection. Playing,
/// removing and the storage limit; the saving itself is the Rust core's.
struct OfflineView: View {
    @ObservedObject private var store = OfflineStore.shared
    @State private var playing: OfflineItem?

    private let limits: [(String, UInt64)] = [("No limit", 0), ("1 GB", 1 << 30), ("2 GB", 2 << 30), ("5 GB", 5 << 30), ("10 GB", 10 << 30)]

    var body: some View {
        List {
            Section {
                if store.items.isEmpty {
                    NyxEmptyState(title: "Nothing saved yet", systemImage: "arrow.down.circle", hint: "Open a video, tap ··· and choose Save offline.")
                        .listRowBackground(Color.clear)
                }
                ForEach(store.items) { item in
                    Button { if item.state == .ready { playing = item } else if item.state == .failed { retry(item) } } label: { row(item) }
                        .swipeActions {
                            Button(role: .destructive) { store.remove(item.mediaId) } label: { Label("Remove", systemImage: "trash") }
                        }
                }
            }
            .nyxRow()
            Section {
                Picker("Quality for new saves", selection: Binding(get: { store.defaultQuality }, set: { store.defaultQuality = $0 })) {
                    ForEach(offlineQualities(), id: \.self) { q in Text(q == "original" ? "Nyx Origin" : q == "720p-hevc" ? "720p HEVC (smaller)" : q).tag(q) }
                }
                Picker("Storage limit", selection: Binding(get: { store.limitBytes }, set: { store.limitBytes = $0 })) {
                    ForEach(limits, id: \.1) { l in Text(l.0).tag(l.1) }
                }
                Toggle("Smart downloads", isOn: Binding(get: { store.smart }, set: { store.smart = $0 }))
                Toggle("Only on Wi-Fi", isOn: Binding(get: { store.wifiOnly }, set: { store.wifiOnly = $0 }))
            } header: {
                Text("USING \(ByteCountFormatter.string(fromByteCount: Int64(store.usageBytes), countStyle: .file))").font(Nyx.eyebrow).tracking(1.8).foregroundStyle(Nyx.mist)
            } footer: {
                Text("Over the limit, the videos you haven't watched for longest make room. Smart downloads delete a video once you've watched it and save the next ones from Up next. Saved videos the owner later removes or makes private disappear here too.")
            }
            .nyxRow()
        }
        .nyxScreen()
        .navigationTitle("Offline")
        .task { await store.revalidate() }
        .fullScreenCover(item: $playing) { item in
            OfflinePlayer(url: store.localURL(Int(item.mediaId)), mediaId: item.mediaId)
        }
    }

    private func row(_ item: OfflineItem) -> some View {
        HStack(spacing: 12) {
            Group {
                if let p = item.posterPath, let img = UIImage(contentsOfFile: p) {
                    Image(uiImage: img).resizable().scaledToFill()
                } else {
                    Rectangle().fill(Nyx.hairline).overlay(Image(systemName: "film").foregroundStyle(Nyx.dim))
                }
            }
            .frame(width: 96, height: 54)
            .clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous))
            VStack(alignment: .leading, spacing: 4) {
                Text(item.title).font(.system(size: 15, weight: .semibold, design: .serif)).foregroundStyle(Nyx.ink).lineLimit(2)
                Text(item.creator.isEmpty ? item.quality : "\(item.creator) · \(item.quality)").font(Nyx.mono(11)).foregroundStyle(Nyx.mist).lineLimit(1)
                Text(item.statusText).font(Nyx.mono(11)).foregroundStyle(item.state == .failed ? Nyx.ember : Nyx.dim).lineLimit(2)
                if item.state == .downloading {
                    ProgressView(value: item.progress).tint(Nyx.violet)
                }
            }
            Spacer(minLength: 0)
            Image(systemName: icon(item.state)).foregroundStyle(item.state == .failed ? Nyx.ember : Nyx.violet)
        }
    }

    private func icon(_ s: OfflineState) -> String {
        switch s {
        case .ready: return "play.circle.fill"
        case .failed: return "arrow.clockwise.circle"
        case .downloading: return "arrow.down.circle"
        default: return "clock"
        }
    }

    private func retry(_ item: OfflineItem) {
        store.library.save(mediaId: item.mediaId, quality: item.quality, title: item.title, creator: item.creator, durationSeconds: item.durationSeconds)
    }
}

/// Full-screen system player for a saved file.
private struct OfflinePlayer: View {
    let url: URL?
    let mediaId: Int64
    @Environment(\.dismiss) private var dismiss
    @State private var player = AVPlayer()

    var body: some View {
        ZStack(alignment: .topLeading) {
            VideoPlayer(player: player).ignoresSafeArea()
            NyxPlayerMark()
            Button { dismiss() } label: { NyxOrb(systemImage: "xmark", size: 36) }
                .padding()
                .accessibilityLabel("Close")
        }
        .background(Color.black)
        .onAppear {
            if let url { player.replaceCurrentItem(with: AVPlayerItem(url: url)); player.play() }
        }
        .onDisappear {
            player.pause()
            // Progress watched here reaches the account once online; played
            // to the end, smart downloads make room for the next one.
            let t = player.currentTime().seconds, d = player.currentItem?.duration.seconds ?? 0
            guard t.isFinite, d.isFinite, d > 0 else { return }
            OfflineStore.shared.recordProgress(mediaId, position: t, duration: d)
            Task {
                await OfflineStore.shared.catchUp()
                if t >= d * 0.92 { await OfflineStore.shared.finishedWatching(mediaId) }
            }
        }
    }
}
