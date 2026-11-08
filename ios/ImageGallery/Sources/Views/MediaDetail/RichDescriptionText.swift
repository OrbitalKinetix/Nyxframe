import SwiftUI

/// A description with tappable links and timestamps, split by the Rust
/// core (`descriptionPieces`, the website's rich-text rules). Timestamps
/// open `nyxseek://seek/<seconds>`, which `MediaDetailView` turns into a
/// seek in its player.
struct RichDescriptionText: View {
    let text: String
    var collapsedLines = 8

    @State private var expanded = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(Self.attributed(text))
                .font(.callout)
                .foregroundStyle(Color.primary.opacity(0.9))
                .tint(Color.accentColor)
                .lineLimit(expanded ? nil : collapsedLines)
                .fixedSize(horizontal: false, vertical: true)
            if !expanded && Self.lineCount(text) > collapsedLines {
                Button("Show more") { withAnimation(.easeOut(duration: 0.2)) { expanded = true } }
                    .font(.footnote.weight(.semibold))
                    .foregroundStyle(Nyx.mist)
            }
        }
    }

    private static func lineCount(_ text: String) -> Int {
        // Long lines wrap too: count roughly 60 characters as a line.
        text.split(separator: "\n", omittingEmptySubsequences: false).reduce(0) { $0 + max(1, ($1.count + 59) / 60) }
    }

    static func attributed(_ text: String) -> AttributedString {
        var out = AttributedString()
        for piece in descriptionPieces(text: text) {
            switch piece {
            case .plain(let t):
                out += AttributedString(t)
            case .link(let url, let rest):
                var link = AttributedString(url.count > 80 ? String(url.prefix(80)) + "…" : url)
                link.link = URL(string: url)
                out += link
                out += AttributedString(rest)
            case .stamp(let seconds, let t):
                var stamp = AttributedString(t)
                stamp.link = URL(string: "nyxseek://seek/\(seconds)")
                stamp.font = .callout.monospacedDigit().weight(.semibold)
                out += stamp
            }
        }
        return out
    }
}
