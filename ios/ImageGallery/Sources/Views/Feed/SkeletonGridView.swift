import SwiftUI

/// Placeholder shown while a grid's first page loads, shaped like the
/// mosaic's opening blocks (feature, pair, trio) so nothing jumps when
/// real tiles arrive.
struct SkeletonGridView: View {
    var lanes: Int = 2
    var count: Int = 10

    @State private var pulse = false

    var body: some View {
        VStack(spacing: 10) {
            block.aspectRatio(4 / 3, contentMode: .fit)
            HStack(spacing: 10) { block; block }
                .aspectRatio(6 / 4, contentMode: .fit)
            HStack(spacing: 10) {
                block.frame(maxWidth: .infinity)
                VStack(spacing: 10) { block; block }
                    .frame(maxWidth: .infinity)
            }
            .aspectRatio(1, contentMode: .fit)
        }
        .padding(.horizontal, 16)
        .accessibilityLabel("Loading")
        .onAppear {
            withAnimation(.easeInOut(duration: 0.9).repeatForever(autoreverses: true)) {
                pulse = true
            }
        }
    }

    private var block: some View {
        RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous)
            .fill(LinearGradient(colors: [Nyx.panel, Nyx.glow.opacity(pulse ? 0.45 : 0.18)], startPoint: .topLeading, endPoint: .bottomTrailing))
            .overlay(RoundedRectangle(cornerRadius: Nyx.Radius.card, style: .continuous).strokeBorder(Nyx.hairline))
    }
}
