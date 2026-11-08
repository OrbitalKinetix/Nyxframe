import SwiftUI

struct TwoFactorView: View {
    @EnvironmentObject private var session: SessionStore
    let pendingToken: String
    var onCancel: () -> Void

    @State private var code = ""
    @State private var isLoading = false
    @State private var errorMessage: String?
    // Mirrors the backend's TOTP_PENDING_TTL_SECONDS (the server) — the
    // pending-login token this view is verifying against expires server-side
    // after 5 minutes, so this counts down to explain a stale attempt instead
    // of the code just mysteriously failing.
    @State private var remainingSeconds = 300

    private var countdownText: String {
        String(format: "%d:%02d", remainingSeconds / 60, remainingSeconds % 60)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            HStack(spacing: 10) {
                Text("02 — VERIFY").font(Nyx.eyebrow).tracking(2).foregroundStyle(Color.accentColor)
                Spacer()
                Image(systemName: "lock.shield.fill")
                    .font(.system(size: 20))
                    .foregroundStyle(Nyx.neon())
                    .nyxGlow(.accentColor, radius: 10)
            }
            (Text("Two-factor check").foregroundColor(Nyx.ink) + Text(".").foregroundColor(.accentColor))
                .font(Nyx.display(30))
            Text("Enter the 6-digit code from your authenticator app.")
                .font(.system(size: 15, design: .serif))
                .italic()
                .foregroundStyle(Nyx.mist)

            NyxField(systemImage: "number", placeholder: "Code", text: $code, contentType: .oneTimeCode, keyboard: .numberPad)

            Text(remainingSeconds > 0 ? "Expires in \(countdownText)" : "This sign-in attempt has expired — cancel and log in again.")
                .font(Nyx.mono(11))
                .foregroundStyle(remainingSeconds > 0 ? Nyx.mist : Color.accentColor)

            if let errorMessage {
                NyxFormError(message: errorMessage)
            }

            Button {
                Task { await verify() }
            } label: {
                if isLoading {
                    ProgressView().tint(.white)
                } else {
                    Text("Verify")
                }
            }
            .buttonStyle(NyxPrimaryButtonStyle())
            .disabled(code.isEmpty || isLoading || remainingSeconds <= 0)

            Button("Cancel", role: .cancel, action: onCancel)
                .font(.footnote.weight(.semibold))
                .frame(maxWidth: .infinity)
        }
        .padding(24)
        .nyxGlass(radius: Nyx.Radius.hero, elevated: true)
        .task {
            while !Task.isCancelled && remainingSeconds > 0 {
                try? await Task.sleep(nanoseconds: 1_000_000_000)
                if Task.isCancelled { break }
                remainingSeconds -= 1
            }
        }
    }

    private func verify() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            try await session.completeTwoFactor(pendingToken: pendingToken, code: code)
        } catch {
            errorMessage = error.localizedDescription
        }
    }
}
