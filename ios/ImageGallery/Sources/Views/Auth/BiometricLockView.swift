import SwiftUI

struct BiometricLockView: View {
    @EnvironmentObject private var biometricLock: BiometricLockService

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            NyxWordmark(size: 22)
                .padding(.top, 24)
            Spacer()
            ZStack {
                Circle()
                    .fill(RadialGradient(colors: [Color.accentColor.opacity(0.5), Nyx.ember.opacity(0.12), .clear], center: .center, startRadius: 4, endRadius: 110))
                    .frame(width: 220, height: 220)
                Circle()
                    .strokeBorder(Nyx.neon(), lineWidth: 1.5)
                    .frame(width: 112, height: 112)
                    .nyxGlow(.accentColor, radius: 16)
                Image(systemName: "lock.fill")
                    .font(.system(size: 40, weight: .light))
                    .foregroundStyle(Nyx.ink)
            }
            .frame(maxWidth: .infinity)
            .accessibilityHidden(true)
            Spacer()
            Text("PRIVATE · \(Nyx.dateline())")
                .font(Nyx.eyebrow)
                .tracking(2)
                .foregroundStyle(Nyx.mist)
            (Text("Locked").foregroundColor(Nyx.ink) + Text(".").foregroundColor(.accentColor))
                .font(Nyx.display(52))
                .padding(.top, 6)
            Text("Unlock to keep watching.")
                .font(.system(size: 16, design: .serif))
                .italic()
                .foregroundStyle(Nyx.mist)
                .padding(.bottom, 28)
            Button {
                Task { await biometricLock.attemptUnlock() }
            } label: {
                Label("Unlock with \(biometricLock.biometryLabel)", systemImage: "faceid")
            }
            .buttonStyle(NyxPrimaryButtonStyle())
            .padding(.bottom, 40)
        }
        .padding(.horizontal, 28)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
        .background(
            ZStack {
                NyxBackdrop(showsStars: false)
                StarfieldView()
            }
            .ignoresSafeArea()
        )
    }
}

/// Shown while the session bootstraps: the wordmark breathing on the sky.
struct LaunchVeilView: View {
    @State private var breathe = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(spacing: 18) {
            NyxWordmark(size: 40)
                .scaleEffect(breathe ? 1.03 : 0.97)
                .opacity(breathe ? 1 : 0.7)
                .nyxGlow(.accentColor, radius: breathe ? 18 : 6)
            Text(Nyx.dateline())
                .font(Nyx.eyebrow)
                .tracking(3)
                .foregroundStyle(Nyx.mist)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(
            NyxBackdrop()
                .ignoresSafeArea()
        )
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("Loading")
        .onAppear {
            guard !reduceMotion else { return }
            withAnimation(.easeInOut(duration: 1.4).repeatForever(autoreverses: true)) { breathe = true }
        }
    }
}
