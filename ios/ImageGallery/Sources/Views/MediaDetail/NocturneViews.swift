import SwiftUI
import UIKit

// The Nocturne features on a post page. Geometry, grouping and rules come
// from the Rust core (`heatCurve`, `momentNear`, clip ranges, palettes);
// these views only draw them.

/// The replay heatmap: a soft glow above the seek bar.
struct HeatGlow: View {
    let values: [Float]

    var body: some View {
        GeometryReader { geo in
            let pts = heatCurve(values: values, width: geo.size.width, height: geo.size.height)
            Path { p in
                guard let first = pts.first, let last = pts.last else { return }
                p.move(to: CGPoint(x: 0, y: geo.size.height))
                p.addLine(to: CGPoint(x: 0, y: first.y))
                for pt in pts { p.addLine(to: CGPoint(x: pt.x, y: pt.y)) }
                p.addLine(to: CGPoint(x: geo.size.width, y: last.y))
                p.addLine(to: CGPoint(x: geo.size.width, y: geo.size.height))
                p.closeSubpath()
            }
            .fill(LinearGradient(colors: [Nyx.ember.opacity(0.55), Nyx.ember.opacity(0.08)], startPoint: .top, endPoint: .bottom))
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// Comment moments: dots on the seek bar (brighter where 3+ people point).
struct MomentDots: View {
    let moments: [CommentMoment]
    let duration: Double
    var onTap: (CommentMoment) -> Void

    var body: some View {
        GeometryReader { geo in
            ForEach(Array(moments.enumerated()), id: \.offset) { _, m in
                if duration > 0, m.start < duration {
                    Circle()
                        .fill(m.count >= 3 ? Nyx.ember : Color.white.opacity(0.7))
                        .frame(width: 7, height: 7)
                        .shadow(color: (m.count >= 3 ? Nyx.ember : .white).opacity(0.8), radius: 4)
                        .position(x: geo.size.width * m.start / duration, y: geo.size.height / 2)
                        .onTapGesture { onTap(m) }
                        .accessibilityLabel("Comment at \(playerFormatTime(seconds: m.start)): \(m.text)")
                }
            }
        }
    }
}

/// Scenes found from the preview frames; tapping one seeks there.
struct SceneStrip: View {
    let scenes: [SceneTile]
    let sheetURL: URL?
    let current: Double
    var onSeek: (Double) -> Void
    @State private var sheet: UIImage?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                Text("SCENES").font(Nyx.eyebrow).tracking(2).foregroundStyle(Nyx.mist)
                Rectangle().fill(Nyx.hairline).frame(height: 1)
            }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 8) {
                    ForEach(Array(scenes.enumerated()), id: \.offset) { i, s in
                        let on = current >= s.start && (i + 1 >= scenes.count || current < scenes[i + 1].start)
                        Button { onSeek(s.start) } label: {
                            ZStack(alignment: .bottomTrailing) {
                                tile(s).frame(width: 128, height: 72).clipShape(RoundedRectangle(cornerRadius: 8))
                                Text(playerFormatTime(seconds: s.start))
                                    .font(Nyx.mono(10, weight: .bold))
                                    .padding(.horizontal, 5).padding(.vertical, 2)
                                    .background(.black.opacity(0.7), in: RoundedRectangle(cornerRadius: 4))
                                    .padding(4)
                            }
                            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(on ? Nyx.ember : .clear, lineWidth: 2))
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("Scene \(i + 1) at \(playerFormatTime(seconds: s.start))")
                    }
                }
            }
        }
        .task(id: sheetURL) {
            guard let url = sheetURL, let reply = try? await URLSession.shared.data(from: url) else { return }
            sheet = UIImage(data: reply.0)
        }
    }

    @ViewBuilder
    private func tile(_ s: SceneTile) -> some View {
        if let cg = sheet?.cgImage, let crop = cg.cropping(to: CGRect(x: s.x, y: s.y, width: s.w, height: s.h)) {
            Image(uiImage: UIImage(cgImage: crop)).resizable().scaledToFill()
        } else {
            Rectangle().fill(Nyx.hairline)
        }
    }
}

/// The post's colour palette; a swatch copies its hex code.
struct PaletteStrip: View {
    let swatches: [PaletteSwatch]
    @State private var copied: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 8) {
                Text("PALETTE").font(Nyx.eyebrow).tracking(2).foregroundStyle(Nyx.mist)
                if let copied { Text("\(copied) copied").font(Nyx.mono(10)).foregroundStyle(Nyx.dim) }
            }
            GeometryReader { geo in
                let total = max(1, swatches.reduce(0) { $0 + max(4, Int($1.percent)) })
                HStack(spacing: 0) {
                    ForEach(swatches, id: \.hex) { sw in
                        Rectangle()
                            .fill(Color(hex: sw.hex))
                            .frame(width: geo.size.width * CGFloat(max(4, Int(sw.percent))) / CGFloat(total))
                            .onTapGesture {
                                UIPasteboard.general.string = sw.hex
                                copied = sw.hex
                            }
                            .accessibilityLabel("\(sw.hex), \(sw.percent) percent")
                    }
                }
                .clipShape(RoundedRectangle(cornerRadius: 6))
            }
            .frame(height: 24)
        }
    }
}

/// Other versions of this picture.
struct LookAlikesRail: View {
    let items: [FeedItem]

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Text("LOOK-ALIKES · \(items.count)").font(Nyx.eyebrow).tracking(2).foregroundStyle(Nyx.mist)
                Rectangle().fill(Nyx.hairline).frame(height: 1)
            }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 10) {
                    ForEach(items) { item in
                        NavigationLink { MediaDetailView(mediaId: Int(item.id)) } label: {
                            VStack(alignment: .leading, spacing: 4) {
                                CachedAsyncImage(url: item.posterURL) { phase in
                                    if case .success(let image) = phase { image.resizable().scaledToFill() } else { Rectangle().fill(Nyx.hairline) }
                                }
                                .frame(width: 150, height: 96)
                                .clipShape(RoundedRectangle(cornerRadius: 8))
                                Text(item.displayTitle).font(.caption.weight(.semibold)).lineLimit(1).foregroundStyle(Nyx.ink)
                            }
                            .frame(width: 150)
                        }
                        .buttonStyle(.plain)
                    }
                }
            }
        }
    }
}

/// Make a clip: pick a start and an end, then share the link (it plays and
/// loops that part) or save the clip as a video.
struct ClipSheet: View {
    let mediaId: Int
    let accessQuery: String
    let duration: Double
    let position: Double
    let downloadsAllowed: Bool
    @Environment(\.dismiss) private var dismiss
    @State private var startText = ""
    @State private var endText = ""
    @State private var range: ClipRange?
    @State private var problem: String?
    @State private var sharing: [Any]?
    @State private var saving = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    LabeledContent("Start") {
                        TextField("1:05", text: $startText).multilineTextAlignment(.trailing).keyboardType(.numbersAndPunctuation)
                    }
                    LabeledContent("End") {
                        TextField("1:20", text: $endText).multilineTextAlignment(.trailing).keyboardType(.numbersAndPunctuation)
                    }
                } footer: {
                    Text(problem ?? range.map { "\(Int(($0.end - $0.start).rounded())) seconds · at most \(Int(clipMaxSeconds())) seconds" } ?? "")
                        .foregroundStyle(problem == nil ? Color.secondary : Nyx.ember)
                }
                Section {
                    Button { share() } label: { Label("Share clip link", systemImage: "link") }.disabled(range == nil)
                    if downloadsAllowed {
                        Button { Task { await saveVideo() } } label: {
                            if saving { ProgressView() } else { Label("Save clip video", systemImage: "square.and.arrow.down") }
                        }
                        .disabled(range == nil || saving)
                    }
                }
            }
            .navigationTitle("Make a clip")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Done") { dismiss() } } }
            .onAppear {
                let r = clipFromPosition(position: position, duration: duration)
                range = r
                startText = clipTimeLabel(seconds: r?.start ?? 0)
                endText = clipTimeLabel(seconds: (r?.end ?? 15).rounded(.up))
            }
            .onChange(of: startText) { _ in validate() }
            .onChange(of: endText) { _ in validate() }
            .sheet(isPresented: Binding(get: { sharing != nil }, set: { if !$0 { sharing = nil } })) {
                if let sharing { ShareSheet(activityItems: sharing) }
            }
        }
    }

    private func validate() {
        guard let a = clipParseTime(text: startText), let b = clipParseTime(text: endText) else {
            range = nil
            problem = "Use times like 1:05."
            return
        }
        range = clipFit(start: a, end: b, duration: duration)
        problem = range == nil ? "The end must come after the start." : nil
    }

    private func share() {
        guard let r = range, let url = URL(string: NyxCoreBridge.shared.clipLink(mediaId: Int64(mediaId), start: r.start, end: r.end)) else { return }
        sharing = [url]
    }

    private func saveVideo() async {
        guard let r = range else { return }
        saving = true
        defer { saving = false }
        let dest = FileManager.default.temporaryDirectory.appendingPathComponent("nyxframe-clip-\(mediaId)-\(Int(r.start))-\(Int(r.end)).mp4")
        try? FileManager.default.removeItem(at: dest)
        do {
            _ = try await NyxCoreBridge.shared.downloadClip(mediaId: Int64(mediaId), start: r.start, end: r.end, accessQuery: accessQuery, destination: dest.path)
            sharing = [dest]
        } catch {
            problem = error.coreMessage
        }
    }
}
