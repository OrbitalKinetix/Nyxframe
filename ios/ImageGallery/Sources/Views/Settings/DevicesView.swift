import SwiftUI

/// Settings > Devices & accounts: where this account is signed in (sign one
/// out, all others, or everywhere) and the other accounts saved on this
/// iPhone (switch between them). Everything is the Rust core's
/// (`sessions`, `revokeSession`, `signOutOtherDevices`, `savedAccounts`...).
struct DevicesView: View {
    @EnvironmentObject private var session: SessionStore
    @State private var devices: [DeviceSession] = []
    @State private var accounts: [SavedAccount] = []
    @State private var problem: String?
    @State private var confirmEverywhere = false

    var body: some View {
        Form {
            Section {
                ForEach(devices, id: \.id) { d in
                    HStack {
                        Image(systemName: d.kind == "tvos" ? "appletv" : d.kind == "ios" ? "iphone" : "laptopcomputer")
                            .foregroundStyle(Nyx.mist)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(d.device + (d.current ? " · This device" : ""))
                            Text(d.online ? "Open now" : "Last active \(Self.ago(d.lastSeenAt))")
                                .font(.caption).foregroundStyle(Nyx.dim)
                        }
                        Spacer()
                        if !d.current {
                            Button("Sign out") { Task { await revoke(d) } }.font(.caption)
                        }
                    }
                }
                Button("Sign out all other devices") { Task { await others() } }
                Button("Sign out everywhere", role: .destructive) { confirmEverywhere = true }
            } header: { NyxFormHeader(title: "Signed-in devices") }

            if accounts.count > 1 {
                Section {
                    ForEach(accounts, id: \.userId) { a in
                        HStack {
                            VStack(alignment: .leading) {
                                Text(a.displayName.isEmpty ? a.username : a.displayName)
                                Text("@\(a.username)").font(.caption).foregroundStyle(Nyx.dim)
                            }
                            Spacer()
                            if a.current {
                                Text("Using now").font(.caption).foregroundStyle(Nyx.dim)
                            } else {
                                Button("Switch") { Task { await switchTo(a) } }
                            }
                        }
                        .swipeActions { if !a.current { Button("Remove", role: .destructive) { NyxCoreBridge.shared.forgetAccount(userId: a.userId); load() } } }
                    }
                } header: { NyxFormHeader(title: "Accounts on this iPhone") }
            }
            Section {
                Button("Add another account") {
                    // Keeps this one saved; signing in again adds the next.
                    Task { await session.logout() }
                }
            } footer: {
                Text("Progress, your queue, notes and settings update on every device the moment they change. The newest change wins, and a finished video stays finished.")
            }
            if let problem { Text(problem).foregroundStyle(.red).font(.caption) }
        }
        .navigationTitle("Devices & accounts")
        .nyxScreen()
        .task { load() }
        .onReceive(NotificationCenter.default.publisher(for: .nyxSyncChanged)) { _ in load() }
        .confirmationDialog("Sign out everywhere, this iPhone included?", isPresented: $confirmEverywhere, titleVisibility: .visible) {
            Button("Sign out everywhere", role: .destructive) { Task { await everywhere() } }
        }
    }

    private func load() {
        accounts = NyxCoreBridge.shared.savedAccounts()
        Task {
            do { devices = try await NyxCoreBridge.shared.sessions() } catch { problem = error.coreMessage }
        }
    }

    private func revoke(_ d: DeviceSession) async {
        do { try await NyxCoreBridge.shared.revokeSession(id: d.id); load() } catch { problem = error.coreMessage }
    }

    private func others() async {
        do { try await NyxCoreBridge.shared.signOutOtherDevices(); load() } catch { problem = error.coreMessage }
    }

    private func everywhere() async {
        do { try await NyxCoreBridge.shared.signOutEverywhere(); await session.logout() } catch { problem = error.coreMessage }
    }

    private func switchTo(_ a: SavedAccount) async {
        if await NyxCoreBridge.shared.switchAccount(userId: a.userId) {
            await session.refreshCurrentUser()
            load()
        } else {
            problem = "That account needs you to sign in again."
            load()
        }
    }

    static func ago(_ iso: String?) -> String {
        guard let iso, let d = ISO8601DateFormatter().date(from: iso) ?? Self.plain.date(from: String(iso.prefix(19))) else { return "a while ago" }
        return RelativeDateTimeFormatter().localizedString(for: d, relativeTo: Date())
    }

    private static let plain: DateFormatter = {
        let f = DateFormatter()
        f.dateFormat = "yyyy-MM-dd'T'HH:mm:ss"
        f.timeZone = TimeZone(identifier: "UTC")
        return f
    }()
}

/// "Continue on…": sends the video at this moment to another signed-in device.
struct HandoffSheet: View {
    let mediaId: Int64
    let seconds: Double
    @Environment(\.dismiss) private var dismiss
    @State private var devices: [DeviceSession] = []
    @State private var note: String?

    var body: some View {
        NavigationStack {
            List {
                ForEach(devices.filter { !$0.current }, id: \.id) { d in
                    Button {
                        Task {
                            let live = (try? await NyxCoreBridge.shared.handoffSend(mediaId: mediaId, t: seconds, deviceId: d.id)) ?? false
                            note = live ? "Sent. It's ready on \(d.device)." : "Sent. It opens there the next time Nyxframe is open."
                            try? await Task.sleep(nanoseconds: 900_000_000)
                            dismiss()
                        }
                    } label: {
                        HStack {
                            Circle().fill(d.online ? Color.green : Color.gray).frame(width: 8, height: 8)
                            Text(d.device)
                            Spacer()
                            Text(d.online ? "Open now" : "").font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
                if let note { Text(note).font(.caption) }
            }
            .navigationTitle("Continue on…")
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
            .task { devices = (try? await NyxCoreBridge.shared.sessions()) ?? [] }
        }
    }
}
