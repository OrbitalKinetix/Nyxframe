import SwiftUI

/// The see-through Nyxframe mark (the "N" logo + name) every video player
/// shows at the top centre, on iPhone, iPad and Apple TV, like the website's
/// player. Never takes touches or focus.
struct NyxPlayerMark: View {
    var scale: CGFloat = 1

    var body: some View {
        HStack(spacing: 6 * scale) {
            NyxLogoGlyph()
                .stroke(.white, style: StrokeStyle(lineWidth: 2.2 * scale, lineCap: .round, lineJoin: .round))
                .frame(width: 15 * scale, height: 15 * scale)
            Text("NYXFRAME")
                .font(.system(size: 11 * scale, weight: .semibold, design: .rounded))
                .tracking(2.2 * scale)
                .foregroundStyle(.white)
        }
        .shadow(color: .black.opacity(0.55), radius: 3, y: 1)
        .opacity(0.42)
        .padding(.top, 10 * scale)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top)
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// The site's mark ("M19 45V19l26 26V19" on a 64-unit square).
struct NyxLogoGlyph: Shape {
    func path(in rect: CGRect) -> Path {
        let s = min(rect.width, rect.height) / 64
        let o = CGPoint(x: rect.midX - 32 * s, y: rect.midY - 32 * s)
        func p(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: o.x + x * s, y: o.y + y * s) }
        var path = Path()
        path.move(to: p(19, 45))
        path.addLine(to: p(19, 19))
        path.addLine(to: p(45, 45))
        path.addLine(to: p(45, 19))
        return path
    }
}
