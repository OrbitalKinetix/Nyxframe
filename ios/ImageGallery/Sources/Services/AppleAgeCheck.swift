import UIKit
#if canImport(DeclaredAgeRange)
import DeclaredAgeRange
#endif

/// Apple's Declared Age Range (iOS 26+), asked against an 18 gate. Swift only
/// because Apple's API is Swift-only; the answer goes straight to the Rust
/// core (`verifyAgeApple`), which sends it to the server.
enum AppleAgeCheck {
    enum Outcome {
        case shared(AppleAgeRange)
        case declined
    }

    struct Failure: LocalizedError {
        let errorDescription: String?
    }

    static var isAvailable: Bool {
        #if canImport(DeclaredAgeRange)
        if #available(iOS 26.0, *) { return true }
        #endif
        return false
    }

    @MainActor
    static func ask() async throws -> Outcome {
        #if canImport(DeclaredAgeRange)
        if #available(iOS 26.0, *) {
            guard let presenter = topViewController() else {
                throw Failure(errorDescription: "Couldn't show Apple's age check. Try again.")
            }
            do {
                switch try await AgeRangeService.shared.requestAgeRange(ageGates: 18, nil, nil, in: presenter) {
                case .declinedSharing:
                    return .declined
                case .sharing(let range):
                    var controls = false
                    if #available(iOS 26.2, *) { controls = !range.activeParentalControls.isEmpty }
                    return .shared(AppleAgeRange(
                        lowerBound: range.lowerBound.map { Int32(clamping: $0) },
                        upperBound: range.upperBound.map { Int32(clamping: $0) },
                        declaration: range.ageRangeDeclaration.map { String(describing: $0) } ?? "",
                        parentalControls: controls
                    ))
                @unknown default:
                    return .declined
                }
            } catch let error as AgeRangeService.Error {
                // Matched by name: the cases differ between iOS 26 SDKs
                // (Xcode 26.3's has no invalidAccount / network).
                let kind = String(describing: error)
                if kind.contains("invalidAccount") {
                    throw Failure(errorDescription: "This Apple Account can't share an age range. Use your birthdate instead.")
                }
                if kind.contains("network") {
                    throw Failure(errorDescription: "Couldn't reach Apple. Check your connection and try again.")
                }
                throw Failure(errorDescription: "Apple's age check isn't available in this copy of the app. Use your birthdate instead.")
            }
        }
        #endif
        throw Failure(errorDescription: "Apple's age check needs iOS 26 or later.")
    }

    @MainActor
    private static func topViewController() -> UIViewController? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        let window = scenes.flatMap(\.windows).first(where: \.isKeyWindow) ?? scenes.first?.windows.first
        var top = window?.rootViewController
        while let next = top?.presentedViewController { top = next }
        return top
    }
}
