import SwiftUI

/// Titled card wrapper used to group each stage of the upload form —
/// replaces the plain `Form` section headers with a self-contained visual
/// block, matching the card idiom used across the redesigned Discover tab.
struct UploadCardSection<Content: View>: View {
    let title: String
    let systemImage: String
    let content: Content

    init(_ title: String, _ systemImage: String, @ViewBuilder content: () -> Content) {
        self.title = title
        self.systemImage = systemImage
        self.content = content()
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Image(systemName: systemImage)
                    .font(.system(size: 12, weight: .semibold))
                    .foregroundStyle(Color.accentColor)
                Text(title.uppercased())
                    .font(Nyx.eyebrow)
                    .tracking(1.8)
                    .foregroundStyle(Nyx.mist)
                Rectangle().fill(Nyx.hairline).frame(height: 1)
            }
            content
                .tint(.accentColor)
        }
        .padding(16)
        .nyxGlass(radius: Nyx.Radius.panel)
    }
}
