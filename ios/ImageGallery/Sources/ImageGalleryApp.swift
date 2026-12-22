import SwiftUI
import UIKit

@main
struct ImageGalleryApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) private var appDelegate
    @StateObject private var session = SessionStore()
    @StateObject private var biometricLock = BiometricLockService()
    @StateObject private var quickActionRouter = QuickActionRouter.shared
    @StateObject private var unreadCounts = UnreadCountsService()
    @StateObject private var uploadRecovery = UploadRecoveryService()
    @StateObject private var backgroundUploads = BackgroundUploadManager.shared
    @StateObject private var backgroundDownloads = BackgroundDownloadManager.shared

    init() {
        Self.applyNavigationBarTypography()
    }

    /// Nocturne Editorial: serif navigation titles (large and inline) in
    /// paper-white, everywhere a screen uses `.navigationTitle`.
    private static func applyNavigationBarTypography() {
        func serif(_ size: CGFloat, _ weight: UIFont.Weight) -> UIFont {
            let base = UIFont.systemFont(ofSize: size, weight: weight)
            guard let descriptor = base.fontDescriptor.withDesign(.serif) else { return base }
            return UIFont(descriptor: descriptor, size: size)
        }
        let ink = UIColor(red: 0.965, green: 0.953, blue: 1, alpha: 1)
        let bar = UINavigationBar.appearance()
        bar.largeTitleTextAttributes = [.font: serif(34, .bold), .foregroundColor: ink]
        bar.titleTextAttributes = [.font: serif(17, .semibold), .foregroundColor: ink]

        // Segmented pickers (filter sheets, settings): violet selection,
        // monospaced labels.
        let mono = UIFont.monospacedSystemFont(ofSize: 12, weight: .semibold)
        let segmented = UISegmentedControl.appearance()
        segmented.selectedSegmentTintColor = UIColor(red: 0.545, green: 0.361, blue: 1, alpha: 1)
        segmented.backgroundColor = UIColor(red: 0.086, green: 0.071, blue: 0.212, alpha: 1)
        segmented.setTitleTextAttributes([.font: mono, .foregroundColor: UIColor.white], for: .selected)
        segmented.setTitleTextAttributes([.font: mono, .foregroundColor: UIColor(red: 0.66, green: 0.635, blue: 0.8, alpha: 1)], for: .normal)
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environmentObject(session)
                .environmentObject(biometricLock)
                .environmentObject(quickActionRouter)
                .environmentObject(unreadCounts)
                .environmentObject(uploadRecovery)
                .environmentObject(backgroundUploads)
                .environmentObject(backgroundDownloads)
                .onOpenURL { url in quickActionRouter.open(url: url) }
        }
    }
}

/// Top-level chooser between the auth flow and the signed-in app shell.
/// Mirrors the web app's `ctx.user` gate in `frontend/src/App.jsx`.
struct RootView: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var biometricLock: BiometricLockService
    @EnvironmentObject private var unreadCounts: UnreadCountsService
    @EnvironmentObject private var uploadRecovery: UploadRecoveryService
    @EnvironmentObject private var backgroundUploads: BackgroundUploadManager
    @EnvironmentObject private var backgroundDownloads: BackgroundDownloadManager
    @AppStorage("theme_mode") private var themeMode = "system"
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        Group {
            if biometricLock.isEnabled && !biometricLock.isUnlocked {
                BiometricLockView()
            } else if session.isBootstrapping {
                LaunchVeilView()
            } else if session.currentUser != nil {
                AppShellView()
                    .transition(.opacity)
            } else {
                AuthContainerView()
                    .transition(.opacity)
            }
        }
        .animation(.easeInOut(duration: 0.35), value: session.currentUser?.id)
        .preferredColorScheme(colorScheme)
        .tint(accent)
        .accentColor(accent)
        .modifier(GalleryFontDesign(galleryFont: session.currentUser?.userSettings?.galleryFont))
        .background(NyxBackdrop().ignoresSafeArea())
        // gallery_bg_color -- mirrors web's --gallery-bg-override. Handed to
        // the Nocturne backdrop (see NyxBackdrop) as an environment value,
        // which every screen paints behind itself via `.nyxScreen()` --
        // including List/Form screens, whose own opaque grouped background
        // `.nyxScreen()` hides, so the override now reaches those too.
        .environment(\.nyxBackdropHex, session.currentUser?.userSettings?.galleryBgColor)
        .environment(\.nyxReduceMotion, session.currentUser?.userSettings?.reduceMotion == true)
        // reduce_motion: nils out the animation on every transaction that
        // flows through this point in the tree, including ones descendant
        // views set with explicit withAnimation(...) calls -- the
        // documented way to suppress animations app-wide from one place
        // instead of threading a flag through every file that calls
        // withAnimation/.animation individually.
        .transaction { transaction in
            if session.currentUser?.userSettings?.reduceMotion == true {
                transaction.animation = nil
            }
        }
        .task {
            BadgeService.requestAuthorization()
            await session.bootstrap()
            await biometricLock.attemptUnlock()
            updatePolling()
            await ServerConfig.shared.refresh()
            BackgroundMusicService.shared.startIfNeeded()
            await uploadRecovery.checkPendingJobs()
            WidgetRefresher.refresh()
        }
        .onChange(of: session.currentUser?.id) { _ in
            updatePolling()
            WidgetRefresher.refresh()
            BackgroundMusicService.shared.accountChanged()
        }
        // A chunked upload's transfer finishing (BackgroundUploadManager
        // hands off a job id to PendingUploadJobStore right as this fires)
        // is exactly the moment worth checking uploadJobStatus promptly,
        // rather than waiting for the next unrelated foreground transition
        // below -- see UploadRecoveryService's doc comment.
        .onChange(of: backgroundUploads.completionNotice) { _ in
            Task { await uploadRecovery.checkPendingJobs() }
        }
        .onChange(of: scenePhase) { newPhase in
            if newPhase == .active {
                Task {
                    await session.refreshCurrentUser()
                    await biometricLock.attemptUnlock()
                    await unreadCounts.refresh()
                    await uploadRecovery.checkPendingJobs()
                    // Offline copies the owner has since removed or made private go.
                    await OfflineStore.shared.revalidate()
                }
            } else if newPhase == .background {
                biometricLock.lock()
                // The home-screen widget shows what was just watched.
                WidgetRefresher.refresh()
            }
        }
        .alert(
            "Upload update",
            isPresented: Binding(
                get: { uploadRecovery.recoveredMessage != nil },
                set: { isPresented in if !isPresented { uploadRecovery.recoveredMessage = nil } }
            )
        ) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(uploadRecovery.recoveredMessage ?? "")
        }
        // Sibling to the alert above, not a merge into it: this one covers
        // an upload's own transfer finishing/failing (BackgroundUploadManager),
        // the other covers the separate server-side finish job resolving
        // after the app was relaunched (UploadRecoveryService) -- see each
        // service's header comment. A single upload can raise either, or
        // neither, but never both for the same event.
        .alert(
            "Upload update",
            isPresented: Binding(
                get: { backgroundUploads.completionNotice != nil },
                set: { isPresented in if !isPresented { backgroundUploads.completionNotice = nil } }
            )
        ) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(backgroundUploads.completionNotice ?? "")
        }
        // Sibling to the two upload alerts above, for the symmetric
        // download side (BackgroundDownloadManager) -- same "transfer
        // itself finished/failed" scope, its own completion notice.
        .alert(
            "Download",
            isPresented: Binding(
                get: { backgroundDownloads.completionNotice != nil },
                set: { isPresented in if !isPresented { backgroundDownloads.completionNotice = nil } }
            )
        ) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(backgroundDownloads.completionNotice ?? "")
        }
    }

    /// The viewer's accent, or Nocturne's neon violet when they haven't
    /// picked one (or picked the old default ember).
    private var accent: Color {
        guard let hex = session.currentUser?.userSettings?.accentColor?.trimmingCharacters(in: .whitespaces), !hex.isEmpty,
              hex.lowercased() != Appearance.defaultAccentHex.lowercased() else { return Nyx.violet }
        return Color(hex: hex)
    }

    /// The Nocturne look is dark only, like the website.
    private var colorScheme: ColorScheme? { .dark }

    private func updatePolling() {
        if let user = session.currentUser {
            unreadCounts.startPolling()
            // Live sync: other devices' changes, handoffs, remote sign-out.
            NyxCoreBridge.shared.rememberAccount(userId: Int64(user.id), username: user.username, displayName: user.displayName ?? "")
            SyncService.shared.onHandoff = { h in
                QuickActionRouter.shared.open(url: URL(string: "nyxframe://media/\(h.mediaId)?t=\(Int(h.t))")!)
            }
            SyncService.shared.onSignedOut = { Task { await session.logout() } }
            SyncService.shared.start()
            Task { await OfflineStore.shared.syncWithAccount() }
            Task {
                if let h = try? await NyxCoreBridge.shared.handoffTake() {
                    QuickActionRouter.shared.open(url: URL(string: "nyxframe://media/\(h.mediaId)?t=\(Int(h.t))")!)
                }
            }
        } else {
            SyncService.shared.stop()
            unreadCounts.stopPolling()
            unreadCounts.reset()
        }
    }
}

/// `gallery_font` -- mirrors web's FONT_MAP (frontend/src/utils/
/// appearance.js): serif/mono/rounded/system map directly onto SwiftUI's
/// `Font.Design` cases. `.fontDesign(_:)` is iOS 16.1+ but this app's
/// deployment target is 16.0, so it's gated behind `#available` -- on 16.0
/// itself this is a no-op (system font design), not a crash or build error.
private struct GalleryFontDesign: ViewModifier {
    let galleryFont: String?

    func body(content: Content) -> some View {
        if #available(iOS 16.1, *) {
            content.fontDesign(design)
        } else {
            content
        }
    }

    @available(iOS 16.1, *)
    private var design: Font.Design {
        switch galleryFont {
        case "serif": return .serif
        case "mono": return .monospaced
        case "rounded": return .rounded
        default: return .default
        }
    }
}
