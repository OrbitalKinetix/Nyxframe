import SwiftUI

/// List-row counterpart to `SkeletonGridView` — a pulsing avatar + two text
/// bars, standing in for a thread/notification row while its first page
/// loads. Reused by MessagesView/NotificationsView so a cold launch shows a
/// shaped placeholder instead of a single centered spinner.
struct SkeletonRow: View {
    @State private var pulse = false

    var body: some View {
        HStack(spacing: 12) {
            Circle()
                .fill(Nyx.glow.opacity(pulse ? 0.45 : 0.2))
                .frame(width: 44, height: 44)
            VStack(alignment: .leading, spacing: 6) {
                RoundedRectangle(cornerRadius: Metrics.Radius.sm, style: .continuous)
                    .fill(Nyx.glow.opacity(pulse ? 0.45 : 0.2))
                    .frame(width: 140, height: 12)
                RoundedRectangle(cornerRadius: Metrics.Radius.sm, style: .continuous)
                    .fill(Nyx.glow.opacity(pulse ? 0.35 : 0.15))
                    .frame(width: 200, height: 10)
            }
            Spacer()
        }
        .padding(.vertical, 4)
        .onAppear {
            withAnimation(.easeInOut(duration: 0.9).repeatForever(autoreverses: true)) {
                pulse = true
            }
        }
    }
}

struct SkeletonRowList: View {
    var count: Int = 6

    var body: some View {
        ForEach(0..<count, id: \.self) { _ in
            SkeletonRow()
                .listRowSeparator(.hidden)
                .listRowBackground(Color.clear)
        }
    }
}
