import SwiftUI

struct LoginView: View {
    @EnvironmentObject private var session: SessionStore
    @Binding var showingRegister: Bool

    @State private var username = ""
    @State private var password = ""
    @State private var isLoading = false
    @State private var errorMessage: String?
    @State private var pendingTwoFactorToken: String?

    var body: some View {
        if let pendingTwoFactorToken {
            TwoFactorView(pendingToken: pendingTwoFactorToken) {
                self.pendingTwoFactorToken = nil
            }
        } else {
            loginForm
        }
    }

    private var loginForm: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("01 — SIGN IN").font(Nyx.eyebrow).tracking(2).foregroundStyle(Color.accentColor)
            (Text("Welcome back").foregroundColor(Nyx.ink) + Text(".").foregroundColor(.accentColor))
                .font(Nyx.display(32))
            Text("Sign in to pick up where you left off.")
                .font(.system(size: 15, design: .serif))
                .italic()
                .foregroundStyle(Nyx.mist)
                .padding(.bottom, 6)

            NyxField(systemImage: "person", placeholder: "Username", text: $username, contentType: .username)
            NyxField(systemImage: "key", placeholder: "Password", text: $password, isSecure: true, contentType: .password)
                .onSubmit { Task { await login() } }

            if let errorMessage {
                NyxFormError(message: errorMessage)
            }

            Button {
                Task { await login() }
            } label: {
                if isLoading {
                    ProgressView().tint(.white)
                } else {
                    Text("Log In")
                }
            }
            .buttonStyle(NyxPrimaryButtonStyle())
            .disabled(username.isEmpty || password.isEmpty || isLoading)
            .padding(.top, 4)

            // Forgot the password? A passkey (made on the site or in Settings) gets you in.
            Button {
                Task { await passkeyLogin() }
            } label: {
                Label("Sign in with a passkey", systemImage: "person.badge.key.fill")
                    .frame(maxWidth: .infinity)
            }
            .buttonStyle(.bordered)
            .disabled(isLoading)
            .accessibilityHint("Opens Nyxframe's sign-in page, where you can use a passkey or your password.")

            Button {
                showingRegister = true
            } label: {
                (Text("New here? ").foregroundColor(Nyx.mist) + Text("Create an account →").foregroundColor(.accentColor).bold())
                    .font(.system(size: 14, design: .serif))
                    .frame(maxWidth: .infinity)
            }
            .padding(.top, 2)
        }
        .padding(24)
        .nyxGlass(radius: Nyx.Radius.hero, elevated: true)
    }

    private func login() async {
        guard !username.isEmpty, !password.isEmpty, !isLoading else { return }
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            let response = try await session.login(username: username, password: password)
            if response.needs2fa == true, let token = response.pendingToken {
                pendingTwoFactorToken = token
            }
        } catch {
            Haptics.error()
            errorMessage = error.localizedDescription
        }
    }

    private func passkeyLogin() async {
        isLoading = true
        errorMessage = nil
        defer { isLoading = false }
        do {
            try await session.signInInBrowser(createPasskey: false)
        } catch {
            if !error.isBrowserSignInCancel {
                errorMessage = error.localizedDescription
            }
        }
    }
}
