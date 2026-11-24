import SwiftUI

/// Sign-in (with two-factor) when signed out; the viewer's account,
/// soundtrack controls and playback settings when signed in.
struct AccountScreen: View {
    @EnvironmentObject private var session: SessionStore

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 48) {
                if let user = session.currentUser {
                    AccountSummary(user: user)
                } else {
                    SignInForm()
                }
                MusicSettings()
                PlaybackSettings()
                AboutSection()
            }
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
                Text("SIGN IN").font(TVTheme.kicker).tracking(4).foregroundStyle(TVTheme.ember)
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

    var body: some View {
        HStack(spacing: 48) {
            TVAvatar(urlString: user.avatarUrl, name: user.displayName ?? user.username, size: 180)
            VStack(alignment: .leading, spacing: 12) {
                Text(user.displayName?.nilIfEmpty ?? user.username).font(.system(size: 56, weight: .heavy))
                Text("@\(user.username)").foregroundStyle(.secondary)
                if user.ageVerifiedAt == nil {
                    Label("Age not verified -- 18+ posts stay hidden. Verify on the website.", systemImage: "lock")
                        .font(.caption).foregroundStyle(.secondary)
                }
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
                .padding(.top, 12)
            }
        }
        .focusSection()
        .confirmationDialog("Sign out of Nyxframe on this Apple TV?", isPresented: $confirmingSignOut) {
            Button("Sign Out", role: .destructive) { Task { await session.logout() } }
            Button("Cancel", role: .cancel) {}
        }
    }
}

// MARK: - Settings

private struct MusicSettings: View {
    @EnvironmentObject private var music: TVBackgroundMusic

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            Text("Background music").font(.title3.bold())
            Text("Plays around the clock. It fades out when a video starts and fades back in when the video ends. The remote's Play/Pause button also turns it on or off while browsing.")
                .font(.caption).foregroundStyle(.secondary)
            TVNowPlayingBadge()
            HStack(spacing: 24) {
                Button {
                    music.toggle()
                } label: {
                    Label(music.isEnabled ? "Music On" : "Music Off", systemImage: music.isEnabled ? "speaker.wave.2.fill" : "speaker.slash.fill")
                }
                Button {
                    music.volume = (music.volume - 0.1).rounded(toPlaces: 1)
                } label: {
                    Label("Quieter", systemImage: "minus")
                }
                .disabled(!music.isEnabled || music.volume <= 0.05)
                Text("Volume \(Int((music.volume * 100).rounded()))%")
                    .font(.callout.monospacedDigit())
                    .frame(minWidth: 220)
                Button {
                    music.volume = (music.volume + 0.1).rounded(toPlaces: 1)
                } label: {
                    Label("Louder", systemImage: "plus")
                }
                .disabled(!music.isEnabled || music.volume >= 0.95)
                Button {
                    music.skip()
                } label: {
                    Label("Next Track", systemImage: "forward.fill")
                }
                .disabled(!music.isEnabled || music.trackCount < 2)
            }
            .focusSection()
            if music.trackCount > 0 {
                Text("\(music.trackCount) track\(music.trackCount == 1 ? "" : "s") in rotation").font(.caption2).foregroundStyle(.secondary)
            }
            TVMusicExtras(music: music.music)
        }
    }
}

/// Stations, crossfade, radio mode, sleep timer, "never play this",
/// recently played: all handled by the Rust core's music engine.
private struct TVMusicExtras: View {
    @ObservedObject var music: NyxMusic

    var body: some View {
        VStack(alignment: .leading, spacing: 18) {
            if let track = music.now?.track {
                HStack(spacing: 18) {
                    AsyncImage(url: track.artUrl.flatMap(URL.init(string:))) { image in
                        image.resizable().scaledToFill()
                    } placeholder: {
                        LinearGradient(colors: [.purple, .indigo], startPoint: .topLeading, endPoint: .bottomTrailing)
                            .overlay(Image(systemName: "music.note").font(.title))
                    }
                    .frame(width: 120, height: 120)
                    .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
                    VStack(alignment: .leading, spacing: 6) {
                        Text(music.now?.radio == true ? "RADIO · \(max(1, music.now?.listening ?? 1)) LISTENING" : "NOW PLAYING").font(.caption2.bold()).foregroundStyle(.secondary)
                        Text(track.title).font(.headline)
                        if !track.artist.isEmpty { Text(track.artist).font(.callout).foregroundStyle(.secondary) }
                        Text(music.now?.stationName ?? "").font(.caption).foregroundStyle(.secondary)
                    }
                }
            }
            Text("Station").font(.callout.bold())
            ScrollView(.horizontal) {
                HStack(spacing: 16) {
                    stationButton("auto", "Auto")
                    stationButton("all", "Everything")
                    ForEach(music.stations.filter { $0.trackCount > 0 }, id: \.slug) { st in
                        stationButton(st.slug, st.name)
                    }
                }
                .padding(.vertical, 8)
            }
            HStack(spacing: 24) {
                Button { music.previous() } label: { Label("Previous", systemImage: "backward.fill") }
                Button { music.setCrossfade(!music.prefs.crossfade) } label: {
                    Label("Crossfade", systemImage: music.prefs.crossfade ? "checkmark.circle.fill" : "circle")
                }
                Button { music.setRadio(!music.prefs.radio) } label: {
                    Label("Radio mode", systemImage: music.prefs.radio ? "checkmark.circle.fill" : "circle")
                }
                Button { music.hideCurrent() } label: { Label("Never play this", systemImage: "hand.thumbsdown") }
                    .disabled(music.now?.track == nil)
            }
            .focusSection()
            HStack(spacing: 16) {
                Text("Sleep timer").font(.callout)
                ForEach([0, 15, 30, 60, 90], id: \.self) { mins in
                    Button(mins == 0 ? "Off" : "\(mins) min") { music.setSleep(minutes: UInt32(mins)) }
                }
                if let left = music.now?.sleepLeftSeconds, left > 0 {
                    Text("\(Int(left / 60) + 1) min left").font(.caption).foregroundStyle(.secondary)
                }
            }
            .focusSection()
            if let recent = music.now?.recent, !recent.isEmpty {
                Text("Recently played").font(.callout.bold())
                ScrollView(.horizontal) {
                    HStack(spacing: 16) {
                        ForEach(recent, id: \.id) { t in
                            Button { music.play(trackId: t.id) } label: {
                                VStack(alignment: .leading) {
                                    Text(t.title).font(.caption).lineLimit(1)
                                    if !t.artist.isEmpty { Text(t.artist).font(.caption2).foregroundStyle(.secondary).lineLimit(1) }
                                }
                                .frame(width: 260, alignment: .leading)
                            }
                        }
                    }
                    .padding(.vertical, 8)
                }
            }
        }
    }

    private func stationButton(_ slug: String, _ name: String) -> some View {
        Button { music.setStation(slug) } label: {
            Label(name, systemImage: music.prefs.station == slug ? "dot.radiowaves.left.and.right" : "radio")
        }
    }
}

private struct PlaybackSettings: View {
    @State private var quality = PlaybackPreferences.quality

    var body: some View {
        VStack(alignment: .leading, spacing: 20) {
            Text("Video quality").font(.title3.bold())
            Text("Used when a video starts. You can also change it from the player's transport bar.")
                .font(.caption).foregroundStyle(.secondary)
            HStack(spacing: 16) {
                ForEach(TVVideoURLs.qualities, id: \.0) { option in
                    TVPill(title: option.1, isSelected: TVVideoURLs.isSelected(option.0, saved: quality)) {
                        quality = option.0
                        PlaybackPreferences.quality = option.0
                    }
                }
            }
            .focusSection()
        }
    }
}

private struct AboutSection: View {
    @State private var origin = LiveConfigService.shared.currentOrigin

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("About").font(.title3.bold())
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
