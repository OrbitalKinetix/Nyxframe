import PhotosUI
import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var biometricLock: BiometricLockService
    @StateObject private var viewModel = SettingsViewModel()
    @ObservedObject private var backgroundMusic = BackgroundMusicService.shared
    @AppStorage("theme_mode") private var themeMode = "system"
    @State private var biometricLockEnabled = false
    @State private var exportURL: URL?
    @State private var showingShareSheet = false
    @State private var showingAgeVerification = false
    @State private var showingTotpEnroll = false
    @State private var passkeyMessage: String?
    @State private var avatarPickerItem: PhotosPickerItem?
    @State private var isUploadingAvatar = false
    @State private var accentColor = Color(hex: Appearance.defaultAccentHex)
    // Unlike accentColor, this stays nil when unset -- an optional second
    // color, not a color with a fallback default (mirrors accent_secondary
    // being able to be cleared back to "no gradient" on web).
    @State private var accentSecondary: Color?
    @State private var profileLayout = "spotlight"
    @State private var avatarShape = AvatarShape.circle
    @State private var autoplayPreviews = false
    @State private var mutedPreviews = true
    @State private var blurVideoPreviews = false
    @State private var reduceMotion = false
    @State private var gridDensity = "comfortable"
    @State private var defaultSort = "new"
    @State private var profileShowFollowCounts = true
    @State private var profileShowJoinedDate = true
    @State private var watermarkText = ""
    @State private var discordWebhookUrl = ""
    @State private var cardAspectRatio = "free"
    @State private var mediaBorderStyle = "none"
    @State private var cardInfoDisplay = "overlay"
    @State private var columnGap = "normal"
    @State private var galleryFont = "system"
    @State private var profileHeaderStyle = "solid"
    @State private var openOriginalInNewTab = false
    @State private var profileHeroAlignment = "split"
    @State private var profileStatStyle = "tiles"
    @State private var profileNameStyle = "display"
    @State private var profileContentFocus = "balanced"
    @State private var profileFeaturedPanel = "uploads"
    @State private var profileSocialLayout = "rail"
    @State private var profileCardStyle = "glass"
    @State private var profileBannerStyle = "gradient"
    @State private var galleryBgColor: Color?
    @State private var profileBgColor: Color?
    @State private var profileBackdropImageUrl = ""
    @State private var profileBackdropStrength = 0.18
    @State private var profileSurfaceOpacity = 1.0
    @State private var profileSurfaceBlur = 0.0
    @State private var isSavingAppearance = false
    @State private var loadedAppearance = false
    @State private var showingLogoutConfirm = false
    @State private var searchPendingDelete: SavedSearch?
    @State private var oldPassword = ""
    @State private var newPassword = ""
    @State private var isChangingPassword = false
    @State private var passwordMessage: String?
    @State private var discordStatus: DiscordVerifyStatus?
    @State private var discordUserId = ""
    @State private var discordCode = ""
    @State private var isDiscordBusy = false
    @State private var discordMessage: String?

    var body: some View {
        Form {
            Section {
                NyxMasthead(kicker: "Preferences", title: "Settings", subtitle: "How Nyxframe looks, plays and keeps you safe.", size: 40)
                    .padding(.horizontal, -20)
                    .padding(.vertical, 4)
            }
            .listRowBackground(Color.clear)
            .listRowInsets(EdgeInsets(top: 0, leading: 20, bottom: 0, trailing: 20))
            Section {
                CommunityCard()
            }
            .listRowBackground(Color.clear)
            .listRowInsets(EdgeInsets(top: 4, leading: 16, bottom: 4, trailing: 16))
            Group {
                Section {
                    ColorPicker("Accent color", selection: $accentColor, supportsOpacity: false)
                } header: {
                    NyxFormHeader(title: "Look")
                } footer: {
                    Text("Used for buttons, badges and highlights here and on the website.")
                }

                // These sections share the same "Save appearance" action as the
                // Appearance section above -- one PATCH sends the whole
                // SettingsUpdateBody, so a button per section would just be the
                // same save repeated with no independent effect. Grouped as
                // separate Form sections purely for scannability; the single
                // save button lives at the bottom of this group.
                Section {
                    Toggle("Autoplay grid previews", isOn: $autoplayPreviews)
                    Toggle("Mute previews", isOn: $mutedPreviews)
                    Toggle("Blur video thumbnails", isOn: $blurVideoPreviews)
                    Toggle("Reduce motion", isOn: $reduceMotion)
                    Toggle("Open originals in Safari", isOn: $openOriginalInNewTab)
                    if backgroundMusic.hasTracks {
                        Toggle("Background music", isOn: Binding(
                            get: { !backgroundMusic.isMuted },
                            set: { _ in backgroundMusic.toggleMuted() }
                        ))
                        NavigationLink { MusicPanelView() } label: {
                            Label("Music player, stations & sleep timer", systemImage: "music.note.list")
                        }
                    }
                } header: { NyxFormHeader(title: "Playback & Previews") }

                WatchingSettingsSection()

                Section {
                    Toggle("Show follow counts", isOn: $profileShowFollowCounts)
                    Toggle("Show joined date", isOn: $profileShowJoinedDate)
                } header: { NyxFormHeader(title: "Profile Visibility") }

                Section {
                    Button {
                        Task { await saveAppearance() }
                    } label: {
                        if isSavingAppearance {
                            ProgressView().tint(.white)
                        } else {
                            Text("Save").frame(maxWidth: .infinity)
                        }
                    }
                    .buttonStyle(NyxPrimaryButtonStyle())
                }
                .listRowBackground(Color.clear)

                Section {
                    HStack {
                        AvatarView(urlString: session.currentUser?.avatarUrl, fallbackInitial: String(session.currentUser?.username.prefix(1) ?? "?"), shape: avatarShape, size: 44)
                        PhotosPicker(selection: $avatarPickerItem, matching: .images) {
                            if isUploadingAvatar {
                                ProgressView()
                            } else {
                                Text("Change avatar")
                            }
                        }
                        .onChange(of: avatarPickerItem) { _ in
                            Task { await uploadAvatar() }
                        }
                    }
                    if session.currentUser?.ageVerifiedAt == nil {
                        Button("Verify Age (18+)") { showingAgeVerification = true }
                    } else {
                        Label("Age verified", systemImage: "checkmark.seal.fill")
                    }
                    NavigationLink { LinkTVView() } label: {
                        Label("Sign in an Apple TV", systemImage: "appletv")
                    }
                    NavigationLink { DevicesView() } label: {
                        Label("Devices & accounts", systemImage: "laptopcomputer.and.iphone")
                    }
                    NavigationLink("Backend") { BackendSettingsView() }
                    Toggle("Require \(biometricLock.biometryLabel) to open", isOn: $biometricLockEnabled)
                        .onChange(of: biometricLockEnabled) { newValue in
                            biometricLock.isEnabled = newValue
                        }
                    Button("Log Out", role: .destructive) {
                        showingLogoutConfirm = true
                    }
                } header: { NyxFormHeader(title: "Account") }

                Section {
                    Button {
                        Task {
                            do {
                                try await session.signInInBrowser(createPasskey: true)
                                passkeyMessage = "Passkey saved. Use \"Sign in with a passkey\" if you ever forget your password."
                            } catch {
                                if !error.isBrowserSignInCancel { passkeyMessage = error.localizedDescription }
                            }
                        }
                    } label: {
                        Label("Set up a passkey", systemImage: "person.badge.key.fill")
                    }
                    if let passkeyMessage {
                        Text(passkeyMessage).font(.caption).foregroundStyle(Nyx.mist)
                    }
                } header: { NyxFormHeader(title: "Passkeys") } footer: {
                    Text("Sign in with Face ID or Touch ID instead of a password; it's saved in iCloud Keychain. Manage passkeys on the website under Settings.")
                }

                Section {
                    if viewModel.totp?.enabled == true {
                        Text("Enabled — \(viewModel.totp?.recoveryCodesRemaining ?? 0) recovery codes remaining")
                    } else {
                        Button("Enable 2FA") { showingTotpEnroll = true }
                    }
                } header: { NyxFormHeader(title: "Two-Factor Authentication") }

                Section {
                    SecureField("Current password", text: $oldPassword)
                    SecureField("New password (8+ characters)", text: $newPassword)
                    if let passwordMessage {
                        Text(passwordMessage).font(.caption).foregroundStyle(Nyx.mist)
                    }
                    Button {
                        Task { await changePassword() }
                    } label: {
                        if isChangingPassword {
                            ProgressView()
                        } else {
                            Text("Change Password")
                        }
                    }
                    .disabled(isChangingPassword || oldPassword.isEmpty || newPassword.count < 8)
                } header: { NyxFormHeader(title: "Change Password") }

                // Backs both "Send Code to My Webhook" right below and the
                // per-creator upload-notification digest (the server's upload
                // webhook + the server) -- previously configurable only from the
                // web Settings page, so that webhook button here always failed
                // silently for anyone who'd never touched the web app.
                Section {
                    TextField("https://discord.com/api/webhooks/…", text: $discordWebhookUrl)
                        .keyboardType(.URL)
                        .textInputAutocapitalization(.never)
                        .autocorrectionDisabled()
                    Button {
                        Task { await saveAppearance() }
                    } label: {
                        if isSavingAppearance {
                            ProgressView()
                        } else {
                            Text("Save webhook URL")
                        }
                    }
                } header: { NyxFormHeader(title: "Discord Webhook") }

                Section {
                    if discordStatus?.verified == true {
                        HStack {
                            Label(
                                discordStatus?.discordUsername.map { "Verified as @\($0)" } ?? "Verified",
                                systemImage: "checkmark.seal.fill"
                            )
                            Spacer()
                            Button("Unlink", role: .destructive) { Task { await unlinkDiscord() } }
                        }
                    } else {
                        TextField("Discord User ID (for a DM code)", text: $discordUserId)
                            .keyboardType(.numberPad)
                        Button("Send Code via DM") { Task { await startDiscordVerify(method: "dm") } }
                            .disabled(isDiscordBusy || discordUserId.isEmpty || discordStatus?.dmAvailable == false)
                        Button("Send Code to My Webhook") { Task { await startDiscordVerify(method: "webhook") } }
                            .disabled(isDiscordBusy)
                        if let pending = discordStatus?.pending {
                            TextField("Enter code (\(pending.method == "dm" ? "sent via DM" : "posted to your webhook"))", text: $discordCode)
                            Button("Confirm") { Task { await confirmDiscordVerify() } }
                                .disabled(isDiscordBusy || discordCode.isEmpty)
                        }
                    }
                    if let discordMessage {
                        Text(discordMessage).font(.caption).foregroundStyle(Nyx.mist)
                    }
                } header: { NyxFormHeader(title: "Discord Verification") }

                Section {
                    if viewModel.savedSearches.isEmpty {
                        Text("No saved searches yet").foregroundStyle(Nyx.mist)
                    }
                    ForEach(viewModel.savedSearches) { search in
                        HStack {
                            Text(search.name)
                            Spacer()
                            Button(role: .destructive) {
                                searchPendingDelete = search
                            } label: {
                                Image(systemName: "trash")
                            }
                            .accessibilityLabel("Delete saved search \(search.name)")
                        }
                    }
                } header: { NyxFormHeader(title: "Saved Searches") }

                Section {
                    if viewModel.blocks.isEmpty {
                        Text("No blocked or muted accounts").foregroundStyle(Nyx.mist)
                    }
                    ForEach(viewModel.blocks) { entry in
                        HStack {
                            Text(entry.user.displayName ?? entry.user.username)
                            Text(entry.kind).font(.caption).foregroundStyle(Nyx.mist)
                            Spacer()
                            Button("Undo") { Task { await viewModel.unblock(entry) } }
                        }
                    }
                } header: { NyxFormHeader(title: "Blocked & Muted") }

                APIKeysSection()

                Section {
                    Button {
                        Task {
                            if let url = await viewModel.exportData() {
                                exportURL = url
                                showingShareSheet = true
                            }
                        }
                    } label: {
                        if viewModel.isExporting {
                            ProgressView()
                        } else {
                            Text("Download my data")
                        }
                    }
                } header: { NyxFormHeader(title: "Your Data") }

                if let vision = viewModel.visionStatus {
                    Section {
                        Text("Every time you correct an AI-suggested title, tags, or category on upload, that correction is saved as a training example — this is where those accumulate.")
                            .font(.caption)
                            .foregroundStyle(Nyx.mist)
                        LabeledContent("Provider", value: vision.activeModel.map { "\(vision.provider) — \($0)" } ?? vision.provider)
                        LabeledContent("Status", value: visionStatusText(vision))
                        LabeledContent("Training examples", value: "\(vision.trainingExamplesAvailable)")
                        Button {
                            Task {
                                if let url = await viewModel.exportTrainingData() {
                                    exportURL = url
                                    showingShareSheet = true
                                }
                            }
                        } label: {
                            if viewModel.isExportingTraining {
                                ProgressView()
                            } else {
                                Text("Export training data (JSONL)")
                            }
                        }
                        .disabled(vision.trainingExamplesAvailable == 0)
                    } header: { NyxFormHeader(title: "AI Training") }
                }

                if let errorMessage = viewModel.errorMessage {
                    Section {
                        Text(errorMessage).foregroundStyle(Nyx.ember)
                    }
                }
            }
            .nyxRow()
        }
        .navigationTitle("Settings")
        .nyxScreen()
        .task {
            await viewModel.loadAll()
            loadAppearanceFromCurrentUser()
            biometricLockEnabled = biometricLock.isEnabled
            discordStatus = try? await GalleryAPIClient.shared.discordVerifyStatus()
        }
        .onChange(of: session.currentUser?.id) { _ in
            loadAppearanceFromCurrentUser()
        }
        .sheet(isPresented: $showingAgeVerification) { AgeVerificationView() }
        .sheet(isPresented: $showingTotpEnroll) { TotpEnrollmentView() }
        .sheet(isPresented: $showingShareSheet) {
            if let exportURL {
                ShareSheet(activityItems: [exportURL])
            }
        }
        .confirmationDialog("Log out?", isPresented: $showingLogoutConfirm, titleVisibility: .visible) {
            Button("Log Out", role: .destructive) {
                Task { await session.logout() }
            }
            Button("Cancel", role: .cancel) {}
        }
        .confirmationDialog(
            "Delete \"\(searchPendingDelete?.name ?? "")\"?",
            isPresented: Binding(
                get: { searchPendingDelete != nil },
                set: { active in if !active { searchPendingDelete = nil } }
            ),
            titleVisibility: .visible
        ) {
            Button("Delete", role: .destructive) {
                if let search = searchPendingDelete {
                    Task { await viewModel.deleteSavedSearch(search) }
                }
                searchPendingDelete = nil
            }
            Button("Cancel", role: .cancel) { searchPendingDelete = nil }
        }
    }

    private func visionStatusText(_ vision: AIVisionStatus) -> String {
        guard vision.aiEnabled else { return "Disabled" }
        if vision.reachable == false { return vision.reason ?? "Unreachable" }
        return "Reachable"
    }

    /// Seeds the appearance controls from the account's stored settings —
    /// only once per login, so it doesn't stomp on in-progress edits every
    /// time `session.currentUser` gets refreshed in the background.
    private func loadAppearanceFromCurrentUser() {
        guard !loadedAppearance, let settings = session.currentUser?.userSettings else { return }
        loadedAppearance = true
        if let theme = settings.themeMode, !theme.isEmpty { themeMode = theme }
        accentColor = Color(hex: settings.accentColor)
        accentSecondary = (settings.accentSecondary?.isEmpty == false) ? Color(hex: settings.accentSecondary) : nil
        profileLayout = settings.profileLayout ?? "spotlight"
        avatarShape = AvatarShape(settings.profileAvatarShape)
        autoplayPreviews = settings.autoplayPreviews ?? false
        mutedPreviews = settings.mutedPreviews ?? true
        blurVideoPreviews = settings.blurVideoPreviews ?? false
        reduceMotion = settings.reduceMotion ?? false
        gridDensity = settings.gridDensity ?? "comfortable"
        defaultSort = settings.defaultSort ?? "new"
        profileShowFollowCounts = settings.profileShowFollowCounts ?? true
        profileShowJoinedDate = settings.profileShowJoinedDate ?? true
        watermarkText = settings.watermarkText ?? ""
        discordWebhookUrl = settings.discordWebhookUrl ?? ""
        cardAspectRatio = settings.cardAspectRatio ?? "free"
        mediaBorderStyle = settings.mediaBorderStyle ?? "none"
        cardInfoDisplay = settings.cardInfoDisplay ?? "overlay"
        columnGap = settings.columnGap ?? "normal"
        galleryFont = settings.galleryFont ?? "system"
        profileHeaderStyle = settings.profileHeaderStyle ?? "solid"
        openOriginalInNewTab = settings.openOriginalInNewTab ?? false
        profileHeroAlignment = settings.profileHeroAlignment ?? "split"
        profileStatStyle = settings.profileStatStyle ?? "tiles"
        profileNameStyle = settings.profileNameStyle ?? "display"
        profileContentFocus = settings.profileContentFocus ?? "balanced"
        profileFeaturedPanel = settings.profileFeaturedPanel ?? "uploads"
        profileSocialLayout = settings.profileSocialLayout ?? "rail"
        profileCardStyle = settings.profileCardStyle ?? "glass"
        profileBannerStyle = settings.profileBannerStyle ?? "gradient"
        galleryBgColor = (settings.galleryBgColor?.isEmpty == false) ? Color(hex: settings.galleryBgColor) : nil
        profileBgColor = (settings.profileBgColor?.isEmpty == false) ? Color(hex: settings.profileBgColor) : nil
        profileBackdropImageUrl = settings.profileBackdropImageUrl ?? ""
        profileBackdropStrength = settings.profileBackdropStrength ?? 0.18
        profileSurfaceOpacity = settings.profileSurfaceOpacity ?? 1.0
        profileSurfaceBlur = settings.profileSurfaceBlur ?? 0.0
    }

    private func saveAppearance() async {
        isSavingAppearance = true
        defer { isSavingAppearance = false }
        do {
            let body = GalleryAPIClient.SettingsUpdateBody(
                themeMode: themeMode,
                accentColor: accentColor.toHexString(),
                // Always sent, never omitted -- "" is what actually clears
                // it server-side (the server's COLOR_FIELDS handling
                // treats an explicit empty string as "no color", but omitting
                // the key entirely just leaves whatever was already stored).
                accentSecondary: accentSecondary?.toHexString() ?? "",
                profileLayout: profileLayout,
                profileAvatarShape: avatarShape.rawValue,
                autoplayPreviews: autoplayPreviews,
                mutedPreviews: mutedPreviews,
                blurVideoPreviews: blurVideoPreviews,
                reduceMotion: reduceMotion,
                gridDensity: gridDensity,
                defaultSort: defaultSort,
                profileShowFollowCounts: profileShowFollowCounts,
                profileShowJoinedDate: profileShowJoinedDate,
                watermarkText: watermarkText,
                discordWebhookUrl: discordWebhookUrl,
                cardAspectRatio: cardAspectRatio,
                mediaBorderStyle: mediaBorderStyle,
                cardInfoDisplay: cardInfoDisplay,
                columnGap: columnGap,
                galleryFont: galleryFont,
                profileHeaderStyle: profileHeaderStyle,
                openOriginalInNewTab: openOriginalInNewTab,
                profileHeroAlignment: profileHeroAlignment,
                profileStatStyle: profileStatStyle,
                profileNameStyle: profileNameStyle,
                profileContentFocus: profileContentFocus,
                profileFeaturedPanel: profileFeaturedPanel,
                profileSocialLayout: profileSocialLayout,
                profileCardStyle: profileCardStyle,
                profileBannerStyle: profileBannerStyle,
                // Always sent, never omitted -- "" is what actually clears
                // these server-side, same reasoning as accentSecondary above.
                galleryBgColor: galleryBgColor?.toHexString() ?? "",
                profileBgColor: profileBgColor?.toHexString() ?? "",
                profileBackdropImageUrl: profileBackdropImageUrl,
                profileBackdropStrength: profileBackdropStrength,
                profileSurfaceOpacity: profileSurfaceOpacity,
                profileSurfaceBlur: profileSurfaceBlur
            )
            let user = try await GalleryAPIClient.shared.updateSettings(body)
            session.setCurrentUser(user)
        } catch {
            viewModel.errorMessage = error.localizedDescription
        }
    }

    private func uploadAvatar() async {
        guard let avatarPickerItem else { return }
        isUploadingAvatar = true
        defer { isUploadingAvatar = false }
        do {
            guard let data = try await avatarPickerItem.loadTransferable(type: Data.self) else {
                viewModel.errorMessage = "Could not read that image. Try picking it again."
                return
            }
            let user = try await GalleryAPIClient.shared.uploadAvatar(data: data, fileName: "avatar.jpg", mimeType: "image/jpeg")
            session.setCurrentUser(user)
        } catch {
            viewModel.errorMessage = error.localizedDescription
        }
    }

    private func changePassword() async {
        isChangingPassword = true
        defer { isChangingPassword = false }
        passwordMessage = nil
        do {
            try await GalleryAPIClient.shared.changePassword(oldPassword: oldPassword, newPassword: newPassword)
            oldPassword = ""
            newPassword = ""
            passwordMessage = "Password changed."
        } catch {
            passwordMessage = error.localizedDescription
        }
    }

    private func refreshDiscordStatus() async {
        discordStatus = try? await GalleryAPIClient.shared.discordVerifyStatus()
    }

    private func startDiscordVerify(method: String) async {
        isDiscordBusy = true
        defer { isDiscordBusy = false }
        discordMessage = nil
        do {
            let response = try await GalleryAPIClient.shared.discordVerifyStart(method: method, discordUserId: method == "dm" ? discordUserId : nil)
            discordMessage = "Code sent via \(response.method == "dm" ? "Discord DM" : "your Discord webhook")."
            await refreshDiscordStatus()
        } catch {
            discordMessage = error.localizedDescription
        }
    }

    private func confirmDiscordVerify() async {
        isDiscordBusy = true
        defer { isDiscordBusy = false }
        do {
            let user = try await GalleryAPIClient.shared.discordVerifyConfirm(code: discordCode)
            session.setCurrentUser(user)
            discordCode = ""
            discordMessage = "Discord verified."
            await refreshDiscordStatus()
        } catch {
            discordMessage = error.localizedDescription
        }
    }

    private func unlinkDiscord() async {
        isDiscordBusy = true
        defer { isDiscordBusy = false }
        do {
            let user = try await GalleryAPIClient.shared.discordUnlink()
            session.setCurrentUser(user)
            discordMessage = "Discord unlinked."
            await refreshDiscordStatus()
        } catch {
            discordMessage = error.localizedDescription
        }
    }
}
