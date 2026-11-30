import AuthenticationServices
import UIKit

/// Apple-required glue for passkey sign-in: presents the site's /app-auth
/// page in Apple's sign-in sheet (ASWebAuthenticationSession, where Safari's
/// passkeys work for sideloaded apps too) and returns the `nyxframe://auth`
/// callback URL. The flow itself (state, PKCE, code exchange) is in the Rust
/// core: `appSigninStart` / `appSigninFinish`.
@MainActor
final class BrowserSignIn: NSObject, ASWebAuthenticationPresentationContextProviding {
    private var session: ASWebAuthenticationSession?

    func run(url: URL, callbackScheme: String) async throws -> URL {
        try await withCheckedThrowingContinuation { continuation in
            let s = ASWebAuthenticationSession(url: url, callbackURLScheme: callbackScheme) { callback, error in
                if let callback {
                    continuation.resume(returning: callback)
                } else {
                    continuation.resume(throwing: error ?? CancellationError())
                }
            }
            s.presentationContextProvider = self
            // Share Safari's cookies: already signed in on the site = one tap.
            s.prefersEphemeralWebBrowserSession = false
            session = s
            if !s.start() {
                continuation.resume(throwing: CancellationError())
            }
        }
    }

    nonisolated func presentationAnchor(for session: ASWebAuthenticationSession) -> ASPresentationAnchor {
        MainActor.assumeIsolated {
            UIApplication.shared.connectedScenes
                .compactMap { $0 as? UIWindowScene }
                .flatMap(\.windows)
                .first { $0.isKeyWindow } ?? ASPresentationAnchor()
        }
    }
}

extension Error {
    /// The user closed the sign-in sheet.
    var isBrowserSignInCancel: Bool {
        (self as? ASWebAuthenticationSessionError)?.code == .canceledLogin || self is CancellationError
    }
}
