import SwiftUI

struct BiometricLockView: View {
    @EnvironmentObject private var biometricLock: BiometricLockService

    var body: some View {
        VStack(spacing: 22) {
            Spacer()
            ZStack {
                Circle()
                    .fill(RadialGradient(colors: [Color.accentColor.opacity(0.45), .clear], center: .center, startRadius: 4, endRadius: 80))
                    .frame(width: 160, height: 160)
                Image(systemName: "lock.fill")
                    .font(.system(size: 48, weight: .semibold))
                    .foregroundStyle(.white)
            }
            .accessibilityHidden(true)
            VStack(spacing: 6) {
                Text("Nyxframe is locked")
                    .font(Nyx.display(26))
                Text("Unlock to keep watching.")
                    .font(.subheadline)
                    .foregroundStyle(Nyx.mist)
            }
            Spacer()
            Button {
                Task { await biometricLock.attemptUnlock() }
            } label: {
                Label("Unlock with \(biometricLock.biometryLabel)", systemImage: "faceid")
            }
            .buttonStyle(NyxPrimaryButtonStyle())
            .padding(.horizontal, 32)
            .padding(.bottom, 40)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(
            NyxBackdrop(showsStars: false)
                .ignoresSafeArea()
        )
    }
}

/// Shown while the session bootstraps: the wordmark breathing on black.
struct LaunchVeilView: View {
    @State private var breathe = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        VStack(spacing: 18) {
            (Text("NYX").foregroundColor(.white) + Text("FRAME").foregroundColor(Color.accentColor))
                .font(.system(size: 34, weight: .bold))
                .scaleEffect(breathe ? 1.03 : 0.97)
                .opacity(breathe ? 1 : 0.7)
            ProgressView()
                .tint(Nyx.mist)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(
            NyxBackdrop(showsStars: false)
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
