import SwiftUI
import UIKit

/// Reactions floating up the picture.
struct PartyReactionsOverlay: View {
    @ObservedObject var party: WatchPartyController

    var body: some View {
        GeometryReader { geo in
            ForEach(party.floating) { f in
                FloatingEmoji(emoji: f.emoji)
                    .position(x: geo.size.width * f.x, y: geo.size.height - 30)
            }
        }
        .allowsHitTesting(false)
    }
}

private struct FloatingEmoji: View {
    let emoji: String
    @State private var up = false

    var body: some View {
        Text(emoji)
            .font(.system(size: 30))
            .offset(y: up ? -180 : 0)
            .opacity(up ? 0 : 1)
            .onAppear { withAnimation(.easeOut(duration: 2.5)) { up = true } }
    }
}

/// The party panel: invite, members, chat, reactions, host controls.
struct WatchPartyPanel: View {
    @ObservedObject var party: WatchPartyController
    var onLeave: () -> Void
    @State private var draft = ""
    @State private var sharing = false

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 8) {
                Circle().fill(party.hasEnded ? Nyx.dim : Nyx.ember).frame(width: 8, height: 8).nyxGlow(Nyx.ember, radius: 6)
                Text("WATCH PARTY").font(Nyx.eyebrow).tracking(2).foregroundStyle(Nyx.ink)
                Text(party.code).font(Nyx.mono(12, weight: .bold)).padding(.horizontal, 8).padding(.vertical, 3).background(Nyx.hairline, in: RoundedRectangle(cornerRadius: 6))
                Spacer()
                Button { sharing = true } label: { Image(systemName: "person.badge.plus") }.accessibilityLabel("Invite")
                Button { onLeave() } label: { Image(systemName: "xmark") }.accessibilityLabel("Leave the party")
            }
            Text(party.statusText).font(.footnote).foregroundStyle(Nyx.mist)
            if party.isHost && !party.hasEnded {
                HStack {
                    Toggle("Let everyone control playback", isOn: Binding(get: { party.anyoneControls }, set: { party.setAnyoneControls($0) }))
                        .font(.footnote)
                    Button("End") { party.endParty() }.buttonStyle(.bordered).tint(Nyx.ember)
                }
            }
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(party.memberList, id: \.id) { m in
                        Text((m.host ? "★ " : "") + m.name)
                            .font(.caption)
                            .padding(.horizontal, 9).padding(.vertical, 4)
                            .background(Nyx.hairline, in: Capsule())
                            .foregroundStyle(m.host ? Nyx.ember : Nyx.mist)
                    }
                }
            }
            HStack(spacing: 6) {
                ForEach(partyReactions(), id: \.self) { e in
                    Button { party.react(e) } label: { Text(e).font(.title3).frame(maxWidth: .infinity) }
                        .buttonStyle(.bordered)
                }
            }
            ScrollViewReader { proxy in
                ScrollView {
                    LazyVStack(alignment: .leading, spacing: 4) {
                        ForEach(Array(party.messages.enumerated()), id: \.offset) { i, m in
                            (Text(m.name).bold().foregroundColor(m.member == party.memberId ? Nyx.ember : Nyx.mist) + Text(" \(m.text)").foregroundColor(Nyx.ink))
                                .font(.footnote)
                                .id(i)
                        }
                    }
                }
                .frame(maxHeight: 180)
                .onChange(of: party.messages.count) { n in proxy.scrollTo(n - 1, anchor: .bottom) }
            }
            HStack {
                TextField("Say something…", text: $draft).textFieldStyle(.roundedBorder).onSubmit(send)
                Button(action: send) { Image(systemName: "paperplane.fill") }.disabled(draft.trimmingCharacters(in: .whitespaces).isEmpty)
            }
        }
        .padding(14)
        .nyxGlass(radius: Nyx.Radius.panel)
        .sheet(isPresented: $sharing) {
            if let url = URL(string: party.inviteURL) { ShareSheet(activityItems: [url]) }
        }
    }

    private func send() {
        party.send(draft)
        draft = ""
    }
}

/// "Join a watch party": type the room code someone shared.
struct JoinPartyView: View {
    @State private var code = ""
    @State private var problem: String?
    @State private var target: (media: Int, code: String)?
    @State private var busy = false

    var body: some View {
        Form {
            Section {
                TextField("Room code (e.g. M2QQT8)", text: $code)
                    .textInputAutocapitalization(.characters)
                    .autocorrectionDisabled()
                    .font(Nyx.mono(18, weight: .bold))
            } footer: {
                Text(problem ?? "Codes are 6 letters and numbers. Invite links work in Safari too.")
                    .foregroundStyle(problem == nil ? Color.secondary : Nyx.ember)
            }
            Section {
                Button { Task { await join() } } label: { if busy { ProgressView() } else { Text("Join") } }
                    .disabled(partyCode(text: code) == nil || busy)
            }
        }
        .navigationTitle("Join a watch party")
        .navigationDestination(isPresented: Binding(get: { target != nil }, set: { if !$0 { target = nil } })) {
            if let t = target { MediaDetailView(mediaId: t.media, partyCode: t.code) }
        }
    }

    private func join() async {
        guard let c = partyCode(text: code) else { return }
        busy = true
        defer { busy = false }
        do {
            let media = try await NyxCoreBridge.shared.partyMedia(code: c)
            problem = nil
            target = (Int(media), c)
        } catch {
            problem = error.coreMessage
        }
    }
}
