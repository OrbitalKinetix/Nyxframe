import SwiftUI

/// "Me" (Prism, 2026-12-21): sign-in (with two-factor) when signed out;
/// signed in, a profile card with the account's numbers, then one section
/// at a time behind a slanted switch -- the soundtrack's control room,
/// playback, or about -- instead of one long scroll.
struct AccountScreen: View {
    @EnvironmentObject private var session: SessionStore
    @AppStorage("nyxframe_tv_account_section") private var section = AccountSection.soundtrack.rawValue

    enum AccountSection: String, CaseIterable, Identifiable {
        case soundtrack, playback, about
        var id: String { rawValue }
        var title: String {
            switch self {
            case .soundtrack: return "Soundtrack"
            case .playback: return "Playback"
            case .about: return "About"
            }
        }
        var symbol: String {
            switch self {
            case .soundtrack: return "music.note"
            case .playback: return "play.rectangle"
            case .about: return "info.circle"
            }
        }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 48) {
                if let user = session.currentUser {
                    AccountSummary(user: user)
                } else {
                    SignInForm()
                }
                HStack(spacing: 20) {
                    ForEach(AccountSection.allCases) { s in
                        Button { section = s.rawValue } label: { Label(s.title, systemImage: s.symbol) }
                            .tvChip(selected: section == s.rawValue)
                    }
                }
                .focusSection()
                switch AccountSection(rawValue: section) ?? .soundtrack {
                case .soundtrack: MusicSettings()
                case .playback: PlaybackSettings()
                case .about: AboutSection()
                }
            }
            // Prism: every plain button here is a slanted chip (cards keep
            // their own style).
            .tvChip()
            .padding(.horizontal, 80)
            .padding(.vertical, 40)
        }
        .tvScreenBackground()
    }
}

// MARK: - Sign in

private struct SignInForm: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var tabs: TVTabRouter
    @State private var username = ""
    @State private var password = ""
    @State private var code = ""
    @State private var pendingToken: String?
    @State private var isWorking = false
    @State private var errorMessage: String?
    /// The remote-typed fallback; signing in with a phone is the default.
    @State private var usePassword = false

    var body: some View {
        if usePassword || pendingToken != nil {
            passwordForm
        } else {
            VStack(alignment: .leading, spacing: 28) {
                TVCodeSignIn()
                Button { usePassword = true } label: { Label("Use a Password Instead", systemImage: "keyboard") }
            }
            .focusSection()
        }
    }

    private var passwordForm: some View {
        VStack(alignment: .leading, spacing: 28) {
            Text(pendingToken == nil ? "Sign in" : "Two-factor code").font(.system(size: 64, weight: .heavy))
            Text(pendingToken == nil
                 ? "Use your Nyxframe username and password. You can browse, watch and listen without an account."
                 : "Enter the 6-digit code from your authenticator app, or a recovery code.")
                .foregroundStyle(.secondary)
            if let message = errorMessage ?? session.lastError {
                Label(message, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            }
            VStack(alignment: .leading, spacing: 20) {
                if pendingToken == nil {
                    TextField("Username", text: $username)
                        .textContentType(.username)
                        .autocorrectionDisabled()
                        .textInputAutocapitalization(.never)
                    SecureField("Password", text: $password)
                        .textContentType(.password)
                        .onSubmit(signIn)
                    Button(action: signIn) {
                        Label(isWorking ? "Signing in…" : "Sign In", systemImage: "arrow.right.circle.fill")
                    }
                    .disabled(isWorking || username.isEmpty || password.isEmpty)
                } else {
                    TextField("Code", text: $code)
                        .textContentType(.oneTimeCode)
                        .keyboardType(.asciiCapable)
                        .onSubmit(verify)
                    HStack(spacing: 24) {
                        Button(action: verify) {
                            Label(isWorking ? "Verifying…" : "Verify", systemImage: "checkmark.shield")
                        }
                        .disabled(isWorking || code.trimmingCharacters(in: .whitespaces).isEmpty)
                        Button("Start Over") {
                            pendingToken = nil
                            code = ""
                            errorMessage = nil
                        }
                    }
                }
            }
            .frame(maxWidth: 900)
            .focusSection()
            if pendingToken == nil {
                Button { usePassword = false } label: { Label("Sign In with Your Phone", systemImage: "qrcode") }
            }
            Text("New to Nyxframe? Create an account on the website or the iPhone app, then sign in here.")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
    }

    private func signIn() {
        guard !isWorking, !username.isEmpty, !password.isEmpty else { return }
        isWorking = true
        errorMessage = nil
        Task {
            defer { isWorking = false }
            do {
                let response = try await session.login(username: username.trimmingCharacters(in: .whitespaces), password: password)
                if response.needs2fa == true, let token = response.pendingToken {
                    pendingToken = token
                } else if session.currentUser != nil {
                    password = ""
                    tabs.selection = .home
                } else {
                    errorMessage = "Sign-in didn't complete. Please try again."
                }
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }

    private func verify() {
        guard let pendingToken, !isWorking else { return }
        isWorking = true
        errorMessage = nil
        Task {
            defer { isWorking = false }
            do {
                try await session.completeTwoFactor(pendingToken: pendingToken, code: code.trimmingCharacters(in: .whitespaces))
                self.pendingToken = nil
                code = ""
                password = ""
                tabs.selection = .home
            } catch {
                errorMessage = error.localizedDescription
            }
        }
    }
}

// MARK: - Sign in with a code

/// The TV shows a code and a QR code; the viewer approves it on a phone or
/// computer where they're signed in (the QR code opens that page). Nothing
/// is typed with the remote, and two-factor was already passed there. The
/// exchange is the Rust core's (`deviceLinkStart` / `deviceLinkPoll`).
private struct TVCodeSignIn: View {
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var tabs: TVTabRouter
    @State private var link: DeviceLink?
    @State private var problem: String?
    @State private var done = false

    var body: some View {
        HStack(alignment: .center, spacing: 70) {
            if let link {
                TVQRCodeView(text: link.verifyUrlComplete, size: 380)
            } else {
                RoundedRectangle(cornerRadius: 24).fill(Color.white.opacity(0.06)).frame(width: 380, height: 380)
                    .overlay(ProgressView())
            }
            VStack(alignment: .leading, spacing: 22) {
                Text("SIGN IN").font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.cyan)
                Text("Use your phone").font(.system(size: 64, weight: .heavy))
                Text("Scan the code with your phone's camera and confirm, or open the page below on any device where you're signed in to Nyxframe and enter the code.")
                    .foregroundStyle(TVTheme.mist)
                    .frame(maxWidth: 900, alignment: .leading)
                if let link {
                    Text(link.userCode)
                        .font(.system(size: 88, weight: .heavy, design: .monospaced))
                        .tracking(8)
                    Text(link.verifyUrl.replacingOccurrences(of: "https://", with: ""))
                        .font(.system(size: 30, weight: .semibold, design: .monospaced))
                        .foregroundStyle(TVTheme.cyan)
                }
                if done {
                    Label("Signed in", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                } else if let problem {
                    Label(problem, systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                }
                Button { Task { await newCode() } } label: { Label("New Code", systemImage: "arrow.clockwise") }
            }
        }
        .task { if link == nil { await newCode() } }
        .task(id: link?.deviceCode) { await poll() }
    }

    private func newCode() async {
        problem = nil
        do {
            link = try await NyxCoreBridge.shared.deviceLinkStart(deviceName: "Apple TV")
        } catch {
            problem = error.coreMessage
        }
    }

    /// Waits for the approval, at the server's pace; a dropped connection
    /// just tries again, an expired code is replaced.
    private func poll() async {
        guard let link else { return }
        var wait = UInt64(max(1, link.intervalSeconds)) * 1_000_000_000
        let deadline = Date().addingTimeInterval(TimeInterval(link.expiresInSeconds))
        while !Task.isCancelled, Date() < deadline {
            try? await Task.sleep(nanoseconds: wait)
            guard !Task.isCancelled else { return }
            do {
                switch try await NyxCoreBridge.shared.deviceLinkPoll(deviceCode: link.deviceCode) {
                case .pending:
                    problem = nil
                case .slowDown:
                    wait += 1_000_000_000
                case .expired:
                    await newCode()
                    return
                case .approved:
                    done = true
                    await session.refreshCurrentUser()
                    tabs.selection = .home
                    return
                }
            } catch {
                problem = "Waiting for the server…"
            }
        }
        if !Task.isCancelled { await newCode() }
    }
}

// MARK: - Signed in

private struct AccountSummary: View {
    let user: GalleryUser
    @EnvironmentObject private var session: SessionStore
    @EnvironmentObject private var navigator: TVNavigator
    @State private var confirmingSignOut = false
    /// The signed-in user from /api/auth/me has no counts; the public profile does.
    @State private var counted: GalleryUser?

    var body: some View {
        HStack(spacing: 56) {
            ZStack {
                Circle().fill(RadialGradient(colors: [TVTheme.violet.opacity(0.55), .clear], center: .center, startRadius: 40, endRadius: 170))
                    .frame(width: 300, height: 300)
                TVRingAvatar(url: user.avatarUrl, name: user.displayName ?? user.username, size: 220, fill: 0.85, lit: true)
            }
            VStack(alignment: .leading, spacing: 14) {
                Text(user.ageVerifiedAt == nil ? "SIGNED IN" : "SIGNED IN · AGE VERIFIED").font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.cyan)
                Text(user.displayName?.nilIfEmpty ?? user.username).font(.system(size: 64, weight: .black)).italic().foregroundStyle(TVTheme.cyan).lineLimit(1).minimumScaleFactor(0.6)
                Text("@\(user.username)").font(.system(size: 28, weight: .semibold, design: .monospaced)).foregroundStyle(TVTheme.mist)
                if user.ageVerifiedAt == nil {
                    Label("Age not verified. 18+ posts stay hidden until you verify on the website.", systemImage: "lock")
                        .font(.caption).foregroundStyle(TVTheme.mist)
                }
                HStack(spacing: 44) {
                    figure((counted ?? user).mediaCount, "POSTS")
                    figure((counted ?? user).followerCount, "FOLLOWERS")
                    figure((counted ?? user).followingCount, "FOLLOWING")
                    figure((counted ?? user).friendCount, "FRIENDS")
                }
                .task(id: user.username) {
                    counted = try? await GalleryAPIClient.shared.publicProfile(username: user.username)
                }
                .padding(.top, 4)
                HStack(spacing: 24) {
                    Button {
                        navigator.push(.user(user.username))
                    } label: {
                        Label("View My Profile", systemImage: "person.crop.square")
                    }
                    Button(role: .destructive) {
                        confirmingSignOut = true
                    } label: {
                        Label("Sign Out", systemImage: "rectangle.portrait.and.arrow.right")
                    }
                }
                .fixedSize()
                .padding(.top, 10)
            }
            Spacer(minLength: 0)
        }
        .padding(.vertical, 30)
        .padding(.leading, 30)
        .padding(.trailing, 60)
        .background {
            // Prism card: a violet-to-night wash with the aurora along the cut edge.
            LinearGradient(colors: [TVTheme.violet.opacity(0.35), TVTheme.panel.opacity(0.85), TVTheme.skyTop.opacity(0.6)], startPoint: .leading, endPoint: .trailing)
                .clipShape(TVNotch(cut: 60))
        }
        .overlay(TVNotch(cut: 60).stroke(TVPrism.aurora, lineWidth: 2).opacity(0.7))
        .focusSection()
        .confirmationDialog("Sign out of Nyxframe on this Apple TV?", isPresented: $confirmingSignOut) {
            Button("Sign Out", role: .destructive) { Task { await session.logout() } }
            Button("Cancel", role: .cancel) {}
        }
    }
}

private extension AccountSummary {
    /// A big number over its label; hidden when the server didn't send it.
    @ViewBuilder
    func figure(_ value: Int?, _ label: String) -> some View {
        if let value {
            VStack(alignment: .leading, spacing: 2) {
                Text(value.compactString).font(.system(size: 40, weight: .black, design: .rounded)).monospacedDigit()
                Text(label).font(TVTheme.kicker).tracking(3).foregroundStyle(TVTheme.mist)
            }
        }
    }
}

// MARK: - Soundtrack ("control room")

/// The always-on soundtrack as a deck: what's playing with its art and
/// progress, the transport, a volume meter, then stations as coloured
/// cards, switches, the sleep timer and recently played. Everything is the
/// Rust core's music engine (`NyxMusic`); this only lays it out.
private struct MusicSettings: View {
    @EnvironmentObject private var music: TVBackgroundMusic

    var body: some View {
        VStack(alignment: .leading, spacing: 30) {
            TVAccountHeader(index: 1, kicker: "SOUNDTRACK", title: "Nyxframe Radio",
                            note: "One soundtrack for the whole site: every device hears the same song at the same moment. It fades out when a video starts and back in when it ends. Play/Pause on the remote turns it on or off while browsing.")
            TVMusicDeck(music: music.music, owner: music)
            if music.music.now?.canSkip == true {
                TVMusicStations(music: music.music)
            }
            TVMusicSwitches(music: music.music)
            TVMusicRecent(music: music.music)
        }
    }
}

/// "01 — SOUNDTRACK" heads, matching the shelves elsewhere.
private struct TVAccountHeader: View {
    let index: Int
    let kicker: String
    let title: String
    var note: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 16) {
                Text(TVTheme.index(index)).foregroundStyle(.black.opacity(0.85))
                    .padding(.horizontal, 14).padding(.vertical, 2)
                    .background(TVSlant(lean: 8).fill(TVPrism.aurora))
                Text(kicker).foregroundStyle(TVTheme.mist)
                Rectangle().fill(TVTheme.mist.opacity(0.25)).frame(height: 1)
            }
            .font(TVTheme.kicker)
            .tracking(4)
            Text(title).font(.system(size: 44, weight: .heavy))
            if let note {
                Text(note).font(.caption).foregroundStyle(TVTheme.mist).frame(maxWidth: 1300, alignment: .leading)
            }
        }
    }
}

private struct TVMusicDeck: View {
    @ObservedObject var music: NyxMusic
    let owner: TVBackgroundMusic

    var body: some View {
        let now = music.now
        let on = !music.prefs.muted
        HStack(alignment: .center, spacing: 44) {
            art(now?.track)
            VStack(alignment: .leading, spacing: 14) {
                Text(status(now, on: on)).font(TVTheme.kicker).tracking(3).foregroundStyle(on ? TVTheme.cyan : TVTheme.mist)
                Text(now?.track?.title ?? (now?.trackCount == 0 ? "No soundtrack yet" : "Starting…"))
                    .font(.system(size: 44, weight: .heavy)).lineLimit(2).minimumScaleFactor(0.7)
                if let artist = now?.track?.artist, !artist.isEmpty {
                    Text(artist).font(.title3).foregroundStyle(TVTheme.mist).lineLimit(1)
                } else if now?.trackCount == 0 {
                    Text("The site owner adds tracks in Admin → Music (uploads or links, up to 4 hours each).")
                        .font(.callout).foregroundStyle(TVTheme.mist)
                }
                if let n = now, n.length > 0 {
                    ProgressView(value: min(1, n.position / n.length)).tint(TVTheme.ember).frame(maxWidth: 640)
                }
                // Transport: one row, fixed labels, never squeezed.
                HStack(spacing: 22) {
                    Button { owner.toggle() } label: {
                        Label(on ? "Music On" : "Music Off", systemImage: on ? "speaker.wave.2.fill" : "speaker.slash.fill")
                    }
                    .tint(on ? TVTheme.accent : nil)
                    if now?.canSkip == true {
                        Button { owner.skip() } label: { Label("Skip for Everyone", systemImage: "forward.fill") }
                            .disabled(owner.trackCount < 2)
                            // Changes the radio for every listener: the UI tests leave it alone.
                            .accessibilityIdentifier("nyx.broadcast.skip")
                    }
                }
                .fixedSize()
                volume(on: on)
            }
            Spacer(minLength: 0)
        }
        .padding(36)
        .background(TVTheme.panel.opacity(0.8), in: TVNotch(cut: 40))
        .overlay(TVNotch(cut: 40).stroke(Color.white.opacity(0.1), lineWidth: 1))
        .focusSection()
    }

    private func status(_ now: MusicNowPlaying?, on: Bool) -> String {
        guard on else { return "OFF" }
        guard let now else { return "TUNING IN" }
        if now.silencedForVideo { return "PAUSED FOR A VIDEO" }
        let station = now.stationName.isEmpty ? "" : " · \(now.stationName.uppercased())"
        return "LIVE · \(max(1, now.listening)) LISTENING\(station)"
    }

    private func art(_ track: MusicTrackInfo?) -> some View {
        ZStack {
            LinearGradient(colors: [TVTheme.violet, TVTheme.glowAlt], startPoint: .topLeading, endPoint: .bottomTrailing)
            Image(systemName: "music.note").font(.system(size: 70)).foregroundStyle(.white.opacity(0.7))
            if let url = track?.artUrl.flatMap(URL.init(string:)) {
                CachedAsyncImage(url: url) { phase in
                    if case .success(let image) = phase { image.resizable().scaledToFill() }
                }
            }
        }
        .frame(width: 280, height: 280)
        .clipShape(RoundedRectangle(cornerRadius: 28, style: .continuous))
        .shadow(color: TVTheme.violet.opacity(0.45), radius: 30, y: 12)
    }

    /// Ten-step meter between Quieter and Louder.
    private func volume(on: Bool) -> some View {
        let level = Int((music.prefs.volume * 10).rounded())
        return HStack(spacing: 18) {
            Button { owner.volume = max(0, Double(level - 1) / 10) } label: { Image(systemName: "minus") }
                .disabled(!on || level <= 0)
            HStack(spacing: 6) {
                ForEach(0..<10, id: \.self) { i in
                    RoundedRectangle(cornerRadius: 3)
                        .fill(i < level ? AnyShapeStyle(LinearGradient(colors: [TVTheme.cyan, TVTheme.violet], startPoint: .bottom, endPoint: .top)) : AnyShapeStyle(TVTheme.mist.opacity(0.2)))
                        .frame(width: 14, height: CGFloat(14 + i * 3))
                }
            }
            .frame(height: 46, alignment: .bottom)
            .accessibilityElement()
            .accessibilityLabel("Volume \(level * 10) percent")
            Button { owner.volume = min(1, Double(level + 1) / 10) } label: { Image(systemName: "plus") }
                .disabled(!on || level >= 10)
            Text("\(level * 10)%").font(.system(size: 26, weight: .semibold, design: .monospaced)).foregroundStyle(TVTheme.mist)
        }
        .fixedSize()
    }
}

/// Stations as cards with their own colour.
private struct TVMusicStations: View {
    /// The station just pressed, shown as on air right away (the engine confirms a moment later).
    @State private var picked: String?
    @ObservedObject var music: NyxMusic

    var body: some View {
        VStack(alignment: .leading, spacing: 14) {
            Text("STATION").font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.mist)
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 28) {
                    card("auto", "Auto", "Night after dark, everything else by day", "#4fe3ff")
                    card("all", "Everything", "Every track in rotation", "#a8a2cc")
                    ForEach(music.stations.filter { $0.trackCount > 0 }, id: \.slug) { st in
                        card(st.slug, st.name, st.description.isEmpty ? "\(st.trackCount) tracks" : st.description, st.color)
                    }
                }
                .padding(.vertical, 24)
            }
            .scrollClipDisabled()
        }
        .focusSection()
    }

    private func card(_ slug: String, _ name: String, _ note: String, _ hex: String) -> some View {
        let on = (picked ?? music.now?.station) == slug
        let tint = Color(hex: hex.isEmpty ? "#8b5cff" : hex)
        return Button {
            picked = slug
            music.setStation(slug)
        } label: {
            VStack(alignment: .leading, spacing: 10) {
                HStack {
                    Circle().fill(tint).frame(width: 18, height: 18)
                    Spacer()
                    if on { Image(systemName: "dot.radiowaves.left.and.right").foregroundStyle(tint) }
                }
                Text(name).font(.headline).lineLimit(1)
                Text(note).font(.caption2).foregroundStyle(TVTheme.mist).lineLimit(2)
            }
            .padding(24)
            .frame(width: 330, height: 180, alignment: .topLeading)
            .background(LinearGradient(colors: [tint.opacity(on ? 0.45 : 0.18), TVTheme.panel], startPoint: .topLeading, endPoint: .bottomTrailing))
        }
        .buttonStyle(TVPrismCardStyle())
        .accessibilityValue(on ? "On air" : "")
        .accessibilityIdentifier("nyx.broadcast.station")
        .accessibilityAddTraits(on ? .isSelected : [])
        .onChange(of: music.now?.station) { _, now in
            if now == picked { picked = nil }
        }
    }
}

/// Crossfade and the sleep timer (the listener's own; the broadcast is shared).
private struct TVMusicSwitches: View {
    @ObservedObject var music: NyxMusic
    @State private var chosenSleep = 0

    var body: some View {
        VStack(alignment: .leading, spacing: 22) {
            HStack(spacing: 24) {
                toggle("Crossfade", "wave.3.right", music.prefs.crossfade) { music.setCrossfade(!music.prefs.crossfade) }
            }
            .fixedSize()
            .focusSection()
            HStack(spacing: 16) {
                Text("SLEEP").font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.mist).frame(width: 130, alignment: .leading)
                ForEach([0, 15, 30, 60, 90], id: \.self) { mins in
                    TVPill(title: mins == 0 ? "Off" : "\(mins) min", isSelected: isSleep(mins)) {
                        chosenSleep = mins
                        music.setSleep(minutes: UInt32(mins))
                    }
                }
                if let left = music.now?.sleepLeftSeconds, left > 0 {
                    Text("\(Int(left / 60) + 1) min left").font(.caption).foregroundStyle(TVTheme.cyan)
                }
            }
            .fixedSize()
            .focusSection()
        }
    }

    /// The timer the viewer picked, while one is running.
    private func isSleep(_ mins: Int) -> Bool {
        let running = (music.now?.sleepLeftSeconds ?? 0) > 0
        return mins == 0 ? !running : running && chosenSleep == mins
    }

    private func toggle(_ title: String, _ icon: String, _ on: Bool, _ action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 14) {
                Image(systemName: icon)
                Text(title)
                Capsule()
                    .fill(on ? TVTheme.cyan : TVTheme.mist.opacity(0.3))
                    .frame(width: 58, height: 32)
                    .overlay(Circle().fill(.white).frame(width: 26).offset(x: on ? 12 : -12))
            }
        }
        .accessibilityValue(on ? "On" : "Off")
    }
}

private struct TVMusicRecent: View {
    @ObservedObject var music: NyxMusic

    var body: some View {
        if let recent = music.now?.recent, !recent.isEmpty {
            VStack(alignment: .leading, spacing: 14) {
                Text("RECENTLY PLAYED").font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.mist)
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 24) {
                        ForEach(recent, id: \.id) { t in
                            Button { music.play(trackId: t.id) } label: {
                                HStack(spacing: 16) {
                                    ZStack {
                                        TVTheme.panel
                                        if let url = t.artUrl.flatMap(URL.init(string:)) {
                                            CachedAsyncImage(url: url) { phase in
                                                if case .success(let image) = phase { image.resizable().scaledToFill() } else { Image(systemName: "music.note") }
                                            }
                                        } else {
                                            Image(systemName: "music.note")
                                        }
                                    }
                                    .frame(width: 84, height: 84)
                                    .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                                    VStack(alignment: .leading, spacing: 4) {
                                        Text(t.title).font(.caption).lineLimit(1)
                                        if !t.artist.isEmpty { Text(t.artist).font(.caption2).foregroundStyle(TVTheme.mist).lineLimit(1) }
                                    }
                                }
                                .frame(width: 380, alignment: .leading)
                            }
                            // For the site owner this plays the track for everyone.
                            .accessibilityIdentifier(music.now?.canSkip == true ? "nyx.broadcast.play" : "")
                        }
                    }
                    .padding(.vertical, 16)
                }
                .scrollClipDisabled()
            }
            .focusSection()
        }
    }
}

private struct PlaybackSettings: View {
    @State private var quality = PlaybackPreferences.quality
    @State private var shower = WatchingPreferences.commentShower

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            TVAccountHeader(index: 2, kicker: "PICTURE", title: "Video quality",
                            note: "Used when a video starts. You can also change it from the player's transport bar.")
            HStack(spacing: 16) {
                ForEach(TVVideoURLs.qualities, id: \.0) { option in
                    TVPill(title: option.1, isSelected: TVVideoURLs.isSelected(option.0, saved: quality)) {
                        quality = option.0
                        PlaybackPreferences.quality = option.0
                    }
                }
            }
            .focusSection()
            HStack(spacing: 16) {
                Text("COMMENTS ON THE VIDEO").font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.mist)
                TVPill(title: "On", isSelected: shower) { shower = true; WatchingPreferences.commentShower = true }
                TVPill(title: "Off", isSelected: !shower) { shower = false; WatchingPreferences.commentShower = false }
            }
            .focusSection()
        }
    }
}

private struct AboutSection: View {
    @State private var origin = LiveConfigService.shared.currentOrigin

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            TVAccountHeader(index: 3, kicker: "ABOUT", title: "Nyxframe")
            Text("Nyxframe for Apple TV \(Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")")
                .foregroundStyle(.secondary)
            Label(origin.isEmpty ? "Looking for the server…" : origin, systemImage: "server.rack")
                .font(.caption).foregroundStyle(.secondary)
        }
        .task {
            origin = await LiveConfigService.shared.refresh()
        }
    }
}

private extension Double {
    func rounded(toPlaces places: Int) -> Double {
        let factor = pow(10, Double(places))
        return (self * factor).rounded() / factor
    }
}
