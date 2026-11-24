import SwiftUI

/// Watch parties on Apple TV. The room, its clock sync and every sync
/// decision are the Rust core's (`PartySession`, through the shared
/// `WatchPartyController`); these are the TV's views of it.

/// Over the picture during a party: the code (and a QR code to join from a
/// phone), who's here, the latest chat lines and floating reactions. Never
/// takes focus away from the player.
struct TVPartyOverlay: View {
    @ObservedObject var party: WatchPartyController

    var body: some View {
        ZStack(alignment: .topTrailing) {
            GeometryReader { geo in
                ForEach(party.floating) { f in
                    TVFloatingEmoji(emoji: f.emoji)
                        .position(x: geo.size.width * f.x, y: geo.size.height - 80)
                }
            }
            VStack(alignment: .trailing, spacing: 14) {
                HStack(spacing: 14) {
                    Circle().fill(party.hasEnded ? Color.gray : TVTheme.ember).frame(width: 14, height: 14)
                    Text("WATCH PARTY").font(TVTheme.kicker).tracking(3)
                    Text(party.code).font(.system(size: 26, weight: .bold, design: .monospaced))
                        .padding(.horizontal, 12).padding(.vertical, 4)
                        .background(Color.white.opacity(0.12), in: RoundedRectangle(cornerRadius: 8))
                }
                Text(party.statusText).font(.caption).foregroundStyle(TVTheme.mist).lineLimit(2).multilineTextAlignment(.trailing)
                if !party.memberList.isEmpty {
                    Text(party.memberList.map { ($0.host ? "★ " : "") + $0.name }.joined(separator: " · "))
                        .font(.caption).lineLimit(2).multilineTextAlignment(.trailing)
                }
                ForEach(Array(party.messages.suffix(3).enumerated()), id: \.offset) { _, m in
                    Text("\(m.name): \(m.text)").font(.caption).lineLimit(1)
                }
                if party.isHost, party.memberList.count < 2, !party.inviteURL.isEmpty {
                    TVQRCodeView(text: party.inviteURL, size: 200)
                    Text("Scan to join").font(.caption2).foregroundStyle(TVTheme.mist)
                }
            }
            .padding(28)
            .frame(maxWidth: 560, alignment: .trailing)
            .background(TVTheme.skyTop.opacity(0.78), in: RoundedRectangle(cornerRadius: 24))
            .padding(60)
        }
        .allowsHitTesting(false)
    }
}

private struct TVFloatingEmoji: View {
    let emoji: String
    @State private var up = false

    var body: some View {
        Text(emoji)
            .font(.system(size: 72))
            .offset(y: up ? -360 : 0)
            .opacity(up ? 0 : 1)
            .onAppear { withAnimation(.easeOut(duration: 2.5)) { up = true } }
    }
}

/// "Join a Party": type the code from the host's screen (or a phone).
struct TVJoinPartySheet: View {
    let name: String
    @Environment(\.dismiss) private var dismiss
    @State private var code = ""
    @State private var working = false
    @State private var error: String?
    @State private var joined: (mediaId: Int, ticket: TVPartyTicket)?

    var body: some View {
        VStack(alignment: .leading, spacing: 32) {
            Text("Join a watch party").font(.system(size: 64, weight: .heavy))
            Text("Enter the party code shown on the host's screen. Playback follows the room.")
                .foregroundStyle(TVTheme.mist)
            if let error { Label(error, systemImage: "exclamationmark.triangle").foregroundStyle(.orange) }
            HStack(spacing: 24) {
                TextField("Party code", text: $code)
                    .autocorrectionDisabled()
                    .onSubmit(join)
                    .frame(maxWidth: 600)
                Button(action: join) { Label(working ? "Joining…" : "Join", systemImage: "person.3.fill") }
                    .disabled(working || partyCode(text: code) == nil)
            }
        }
        .padding(80)
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        .tvScreenBackground()
        .fullScreenCover(isPresented: Binding(get: { joined != nil }, set: { if !$0 { joined = nil; dismiss() } })) {
            if let joined {
                TVMediaPlayerLoader(mediaId: joined.mediaId, party: joined.ticket)
            }
        }
    }

    private func join() {
        guard let normalized = partyCode(text: code) else {
            error = "That doesn't look like a party code."
            return
        }
        working = true
        error = nil
        Task {
            defer { working = false }
            do {
                let mediaId = try await NyxCoreBridge.shared.partyMedia(code: normalized)
                joined = (Int(mediaId), TVPartyTicket(code: normalized, hostKey: "", inviteURL: "", name: name))
            } catch {
                self.error = error.coreMessage
            }
        }
    }
}

/// Starts a party on a post this TV hosts, then plays it.
@MainActor
enum TVPartyHost {
    static func start(media: MediaItem, name: String) async throws -> TVPartyTicket {
        let ticket = try await NyxCoreBridge.shared.partyCreate(mediaId: Int64(media.id), position: 0)
        return TVPartyTicket(code: ticket.code, hostKey: ticket.hostKey, inviteURL: ticket.url, name: name)
    }
}
