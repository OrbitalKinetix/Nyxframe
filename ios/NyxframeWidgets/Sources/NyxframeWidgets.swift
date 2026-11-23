import ActivityKit
import SwiftUI
import WidgetKit

// The widget extension: only drawing. The data is the snapshot the app's
// Rust core writes into the App Group (`refreshWidget`): widget.json plus
// small posters. Live Activity state comes from the app
// (UploadActivityController). Swift here because WidgetKit and ActivityKit
// are SwiftUI-only.

@main
struct NyxframeWidgets: WidgetBundle {
    var body: some Widget {
        ShelfWidget()
        UploadActivityWidget()
    }
}

// MARK: - Snapshot (written by rust/core/src/widget.rs)

struct ShelfItem: Codable, Hashable {
    let id: Int64
    let title: String
    let creator: String
    let image: String?
    let progress: Double?
    let isVideo: Bool
    let link: String

    enum CodingKeys: String, CodingKey {
        case id, title, creator, image, progress, link
        case isVideo = "is_video"
    }
}

struct ShelfSection: Codable, Hashable {
    let title: String
    let items: [ShelfItem]
}

struct ShelfSnapshot: Codable {
    let updatedAt: Int64
    let signedIn: Bool
    let sections: [ShelfSection]

    enum CodingKeys: String, CodingKey {
        case sections
        case updatedAt = "updated_at"
        case signedIn = "signed_in"
    }

    static func load() -> ShelfSnapshot? {
        let url = AppGroup.widgetDirectory.appendingPathComponent("widget.json")
        guard let data = try? Data(contentsOf: url) else { return nil }
        return try? JSONDecoder().decode(ShelfSnapshot.self, from: data)
    }

    static func image(_ name: String?) -> UIImage? {
        guard let name else { return nil }
        return UIImage(contentsOfFile: AppGroup.widgetDirectory.appendingPathComponent(name).path)
    }
}

// MARK: - Shelf widget

struct ShelfEntry: TimelineEntry {
    let date: Date
    let snapshot: ShelfSnapshot?
}

struct ShelfProvider: TimelineProvider {
    func placeholder(in context: Context) -> ShelfEntry { ShelfEntry(date: Date(), snapshot: nil) }

    func getSnapshot(in context: Context, completion: @escaping (ShelfEntry) -> Void) {
        completion(ShelfEntry(date: Date(), snapshot: ShelfSnapshot.load()))
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<ShelfEntry>) -> Void) {
        // The app refreshes the snapshot and reloads us; this is a fallback.
        let entry = ShelfEntry(date: Date(), snapshot: ShelfSnapshot.load())
        completion(Timeline(entries: [entry], policy: .after(Date().addingTimeInterval(1800))))
    }
}

private enum Palette {
    static let night = Color(red: 0.043, green: 0.035, blue: 0.11)
    static let violet = Color(red: 0.545, green: 0.361, blue: 1)
    static let ink = Color(red: 0.965, green: 0.953, blue: 1)
    static let mist = Color(red: 0.66, green: 0.635, blue: 0.8)
}

struct ShelfWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "NyxframeShelf", provider: ShelfProvider()) { entry in
            ShelfView(entry: entry)
        }
        .configurationDisplayName("Nyxframe")
        .description("Continue watching and the newest from people you follow.")
        .supportedFamilies([.systemSmall, .systemMedium, .systemLarge, .accessoryRectangular])
    }
}

struct ShelfView: View {
    let entry: ShelfEntry
    @Environment(\.widgetFamily) private var family

    private var section: ShelfSection? { entry.snapshot?.sections.first }

    var body: some View {
        content
            .widgetBackground(Palette.night)
    }

    @ViewBuilder
    private var content: some View {
        if let section, let first = section.items.first {
            switch family {
            case .accessoryRectangular:
                VStack(alignment: .leading, spacing: 2) {
                    Text(section.title.uppercased()).font(.system(size: 10, weight: .semibold, design: .monospaced))
                    Text(first.title).font(.system(size: 14, weight: .semibold, design: .serif)).lineLimit(2)
                    if let p = first.progress { ProgressView(value: p) }
                }
                .widgetURL(URL(string: first.link))
            case .systemSmall:
                poster(first)
                    .widgetURL(URL(string: first.link))
            case .systemMedium:
                row(section, count: 3)
            default:
                VStack(alignment: .leading, spacing: 10) {
                    ForEach(entry.snapshot?.sections.prefix(2) ?? [], id: \.self) { s in row(s, count: 3) }
                }
            }
        } else {
            VStack(alignment: .leading, spacing: 6) {
                Text("NYXFRAME").font(.system(size: 11, weight: .bold, design: .monospaced)).foregroundStyle(Palette.violet)
                Text("Open the app to fill this shelf.").font(.system(size: 14, weight: .semibold, design: .serif)).foregroundStyle(Palette.ink)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
            .padding()
        }
    }

    private func poster(_ item: ShelfItem) -> some View {
        ZStack(alignment: .bottomLeading) {
            if let img = ShelfSnapshot.image(item.image) {
                Image(uiImage: img).resizable().scaledToFill()
            } else {
                Palette.night
            }
            LinearGradient(colors: [.clear, .black.opacity(0.85)], startPoint: .center, endPoint: .bottom)
            VStack(alignment: .leading, spacing: 4) {
                Text(item.title).font(.system(size: 13, weight: .semibold, design: .serif)).foregroundStyle(Palette.ink).lineLimit(2)
                if let p = item.progress {
                    GeometryReader { g in
                        Capsule().fill(Palette.mist.opacity(0.35))
                            .overlay(alignment: .leading) { Capsule().fill(Palette.violet).frame(width: g.size.width * p) }
                    }
                    .frame(height: 3)
                }
            }
            .padding(10)
        }
    }

    private func row(_ section: ShelfSection, count: Int) -> some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(section.title.uppercased()).font(.system(size: 10, weight: .bold, design: .monospaced)).foregroundStyle(Palette.violet)
            HStack(spacing: 8) {
                ForEach(section.items.prefix(count), id: \.self) { item in
                    Link(destination: URL(string: item.link) ?? URL(string: "nyxframe://")!) {
                        poster(item).clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                    }
                }
            }
        }
        .padding(12)
    }
}

private extension View {
    /// iOS 17 wants containerBackground; older releases a plain background.
    @ViewBuilder
    func widgetBackground(_ color: Color) -> some View {
        if #available(iOS 17.0, *) {
            containerBackground(color, for: .widget)
        } else {
            background(color)
        }
    }
}

// MARK: - Upload Live Activity

struct UploadActivityWidget: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: UploadActivityAttributes.self) { context in
            HStack(spacing: 12) {
                Image(systemName: context.state.finished ? "checkmark.circle.fill" : "arrow.up.circle.fill")
                    .font(.system(size: 28))
                    .foregroundStyle(Palette.violet)
                VStack(alignment: .leading, spacing: 6) {
                    Text(context.state.message).font(.system(size: 15, weight: .semibold, design: .serif)).foregroundStyle(Palette.ink)
                    ProgressView(value: context.state.progress).tint(Palette.violet)
                }
                Text("\(Int(context.state.progress * 100))%").font(.system(size: 13, weight: .bold, design: .monospaced)).foregroundStyle(Palette.mist)
            }
            .padding()
            .activityBackgroundTint(Palette.night)
        } dynamicIsland: { context in
            DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    Image(systemName: context.state.finished ? "checkmark.circle.fill" : "arrow.up.circle.fill").foregroundStyle(Palette.violet)
                }
                DynamicIslandExpandedRegion(.trailing) {
                    Text("\(Int(context.state.progress * 100))%").font(.system(size: 13, weight: .bold, design: .monospaced))
                }
                DynamicIslandExpandedRegion(.bottom) {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(context.state.message).font(.system(size: 14, weight: .semibold))
                        ProgressView(value: context.state.progress).tint(Palette.violet)
                    }
                }
            } compactLeading: {
                Image(systemName: "arrow.up.circle.fill").foregroundStyle(Palette.violet)
            } compactTrailing: {
                Text("\(Int(context.state.progress * 100))%").font(.system(size: 12, weight: .bold, design: .monospaced))
            } minimal: {
                Image(systemName: context.state.finished ? "checkmark" : "arrow.up").foregroundStyle(Palette.violet)
            }
        }
    }
}
