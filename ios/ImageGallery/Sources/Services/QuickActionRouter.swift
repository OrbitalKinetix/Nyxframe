import AVFoundation
import Combine
import Foundation
import UIKit

/// Bridges UIKit home-screen quick actions (handled by `AppDelegate`, which
/// has no direct line to SwiftUI's view state) into the destination
/// `AppShellView` owns. `AppDelegate` posts into `QuickActionRouter.shared`;
/// `AppShellView` observes it via the environment. Views inside the shell
/// use it too, to jump to another dock destination instead of pushing a
/// second copy of it onto their own stack.
@MainActor
final class QuickActionRouter: ObservableObject {
    static let shared = QuickActionRouter()

    /// Where a quick action (or an in-app shortcut) lands. Upload isn't a
    /// dock tab any more -- it opens the Create sheet over whatever is on
    /// screen -- and Messages lands on the Inbox's Messages segment.
    enum Destination: Equatable {
        case discover
        case messages
        case activity
        case you
        case upload
    }

    @Published var pendingDestination: Destination?
    /// A link the app was opened with (`nyxframe://...`), shown by AppShellView.
    @Published var pendingLink: DeepLink?

    /// `.onOpenURL`: links the Rust core understands become `pendingLink`.
    func open(url: URL) {
        if let link = parseDeepLink(url: url.absoluteString) { pendingLink = link }
    }

    func handle(shortcutType: String) {
        switch shortcutType {
        case "com.imagegallery.ios.upload": pendingDestination = .upload
        case "com.imagegallery.ios.messages": pendingDestination = .messages
        default: break
        }
    }
}

final class AppDelegate: NSObject, UIApplicationDelegate {
    func application(_ application: UIApplication, didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        // Picture in Picture requires the audio session category to be
        // .playback (plus the "audio" UIBackgroundModes capability, see
        // Info.plist) -- without it, AVKit's PiP either never activates or
        // stops playback the moment the app is backgrounded, which is the
        // entire point of PiP. This was previously ONLY ever set as a side
        // effect of BackgroundMusicService.startIfNeeded() -- which only
        // runs, and only sets the category, when the admin has actually
        // uploaded at least one background-music track -- so PiP silently
        // had no reliable audio session at all on any install where that
        // feature happens to be unused. Set unconditionally, as early as
        // possible, independent of that unrelated feature.
        try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .default, options: [.mixWithOthers])
        try? AVAudioSession.sharedInstance().setActive(true)

        if let shortcutItem = launchOptions?[.shortcutItem] as? UIApplicationShortcutItem {
            Task { @MainActor in QuickActionRouter.shared.handle(shortcutType: shortcutItem.type) }
        }

        // Touches BackgroundUploadManager.shared as early as possible on
        // EVERY launch path (cold user launch, not just a background-event
        // relaunch) -- its background URLSession has to exist with its
        // delegate attached before iOS can replay any queued transfer
        // events to this process. Without this, a launch specifically to
        // deliver those events (see the method below) could race the first
        // screen that happens to touch BackgroundUploadManager.shared.
        _ = BackgroundUploadManager.shared

        // Upload progress on the Lock Screen / Dynamic Island.
        if #available(iOS 16.2, *) {
            Task { @MainActor in UploadActivityController.shared.start() }
        }

        return true
    }

    func application(_ application: UIApplication, performActionFor shortcutItem: UIApplicationShortcutItem, completionHandler: @escaping (Bool) -> Void) {
        Task { @MainActor in QuickActionRouter.shared.handle(shortcutType: shortcutItem.type) }
        completionHandler(true)
    }

    /// iOS relaunches (or wakes) the app to deliver this when a background
    /// `URLSession` transfer finishes while the app wasn't running to see
    /// it directly -- `identifier` tells us which of the two background
    /// sessions this app creates it's for (upload or download). Stashing
    /// the completion handler on the owning manager (rather than calling it
    /// here) is required: iOS expects it called only after every queued
    /// delegate event has been replayed and handled, which each manager
    /// finds out via its own `urlSessionDidFinishEvents(forBackgroundURLSession:)`.
    func application(_ application: UIApplication, handleEventsForBackgroundURLSession identifier: String, completionHandler: @escaping () -> Void) {
        if identifier == BackgroundDownloadManager.sessionIdentifier {
            BackgroundDownloadManager.shared.backgroundCompletionHandler = completionHandler
        } else {
            BackgroundUploadManager.shared.backgroundCompletionHandler = completionHandler
        }
    }
}
