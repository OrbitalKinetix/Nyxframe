import SwiftUI

// Watching & browsing (2026-12-07). Thin views over the Rust core
// (rust/core/src/watching.rs): every request and decision is the core's.

/// Long-press menu on a post card: play next, queue, not interested, watched.
struct CardWatchMenu: View {
    let mediaId: Int
    var creatorId: Int? = nil

    var body: some View {
        Button { run { try await $0.queueAdd(mediaId: Int64(mediaId), playNext: true) } } label: { Label("Play next", systemImage: "text.line.first.and.arrowtriangle.forward") }
        Button { run { try await $0.queueAdd(mediaId: Int64(mediaId), playNext: false) } } label: { Label("Add to queue", systemImage: "text.badge.plus") }
        Button { run { try await $0.setWatched(mediaId: Int64(mediaId), watched: true) } } label: { Label("Mark as watched", systemImage: "checkmark.circle") }
        Button(role: .destructive) { run { try await $0.hidePost(mediaId: Int64(mediaId), undo: false) } } label: { Label("Not interested", systemImage: "eye.slash") }
        if let creatorId {
            Button(role: .destructive) { run { try await $0.muteCreator(creatorId: Int64(creatorId), undo: false) } } label: { Label("Don't show this creator", systemImage: "person.crop.circle.badge.minus") }
        }
    }

    private func run(_ call: @escaping (NyxCore) async throws -> Void) {
        Task { try? await call(NyxCoreBridge.shared) }
    }
}

/// Transcript with find-in-video: tap a line to jump there.
struct TranscriptSheet: View {
    let mediaId: Int
    let accessQuery: String
    let time: Double
    let onSeek: (Double) -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var lines: [TranscriptLine] = []
    @State private var query = ""
    @State private var hits: [Double] = []
    @State private var loading = true

    var body: some View {
        NavigationStack {
            ScrollViewReader { proxy in
                List {
                    if !query.isEmpty {
                        Text(hits.isEmpty ? "No matches" : "\(hits.count) match\(hits.count == 1 ? "" : "es")").font(.caption).foregroundStyle(.secondary)
                    }
                    ForEach(Array(lines.enumerated()), id: \.offset) { i, line in
                        Button { onSeek(line.start); dismiss() } label: {
                            HStack(alignment: .top, spacing: 10) {
                                Text(playerFormatTime(seconds: line.start)).font(.caption.monospacedDigit()).foregroundStyle(.secondary).frame(width: 52, alignment: .leading)
                                Text(line.text).foregroundStyle(.primary)
                            }
                        }
                        .listRowBackground(hits.contains(line.start) ? Color.yellow.opacity(0.18) : (current == i ? Color.accentColor.opacity(0.15) : Color.clear))
                        .id(i)
                    }
                }
                .overlay { if loading { ProgressView() } else if lines.isEmpty { Text("No transcript yet.").foregroundStyle(.secondary) } }
                .searchable(text: $query, prompt: "Find in video")
                .onChange(of: query) { q in
                    hits = transcriptFind(lines: lines, query: q)
                    if let first = hits.first, let i = lines.firstIndex(where: { $0.start == first }) { withAnimation { proxy.scrollTo(i, anchor: .center) } }
                }
                .task {
                    lines = (try? await NyxCoreBridge.shared.transcript(mediaId: Int64(mediaId), accessQuery: accessQuery)) ?? []
                    loading = false
                    if let i = current { proxy.scrollTo(i, anchor: .center) }
                }
            }
            .navigationTitle("Transcript")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }

    private var current: Int? { transcriptLineAt(lines: lines, t: time).map(Int.init) }
}

/// Who's watching: switch viewer profile (PIN-protected ones ask for it).
struct ProfilesView: View {
    @State private var list: ProfileList?
    @State private var pinFor: ViewerProfile?
    @State private var pin = ""
    @State private var message: String?
    @State private var adding = false
    @State private var newName = ""
    @State private var newRating = "adult"
    @State private var emojiFor: ViewerProfile?
    @State private var emoji = ""

    var body: some View {
        ScrollView {
            LazyVGrid(columns: [GridItem(.adaptive(minimum: 110), spacing: 20)], spacing: 22) {
                ForEach(list?.profiles ?? [], id: \.id) { p in
                    Button { switchTo(p, pin: nil) } label: {
                        VStack(spacing: 8) {
                            Text(p.avatar.isEmpty ? String(p.name.prefix(1)).uppercased() : p.avatar)
                                .font(.system(size: 38, weight: .heavy))
                                .frame(width: 96, height: 96)
                                .background(Color(hex: p.color), in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                                .overlay(RoundedRectangle(cornerRadius: 20, style: .continuous).strokeBorder(p.current ? Color.white : .clear, lineWidth: 3))
                                .foregroundStyle(.white)
                            HStack(spacing: 4) {
                                Text(p.name).font(.subheadline.weight(.semibold))
                                if p.hasPin { Image(systemName: "lock.fill").font(.caption2) }
                            }
                            if p.rating == "kids" { Text("Kids").font(.caption2.weight(.bold)).foregroundStyle(.secondary) }
                            else if p.rating == "teen" { Text("Teen").font(.caption2.weight(.bold)).foregroundStyle(.secondary) }
                        }
                    }
                    .buttonStyle(.plain)
                    .contextMenu {
                        if list?.canManage == true && p.id > 0 {
                            Picker("Rating", selection: Binding(get: { p.rating }, set: { r in change { try await NyxCoreBridge.shared.updateProfile(profileId: p.id, name: nil, rating: r, avatar: nil) } })) {
                                Text("Kids").tag("kids"); Text("Teen").tag("teen"); Text("18+").tag("adult")
                            }
                            Button("Emoji…") { emoji = p.avatar; emojiFor = p }
                            Button("Remove", role: .destructive) { change { try await NyxCoreBridge.shared.deleteProfile(profileId: p.id) } }
                        }
                    }
                }
            }
            .padding(24)
            if list?.canManage == true && (list?.profiles.count ?? 0) < 6 {
                Button { adding = true } label: { Label("Add a profile", systemImage: "plus") }.buttonStyle(.bordered)
            }
            if let message { Text(message).font(.footnote).foregroundStyle(.secondary) }
            Text("Each profile has its own Continue watching, queue, notes and recommendations. Kids profiles hide 18+ posts, comments and messages; Teen profiles hide 18+ posts. Touch and hold a profile to change it.")
                .font(.footnote).foregroundStyle(.secondary).multilineTextAlignment(.center).padding(.horizontal, 24)
        }
        .navigationTitle("Who's watching?")
        .task { list = try? await NyxCoreBridge.shared.profiles() }
        .alert("Enter PIN", isPresented: Binding(get: { pinFor != nil }, set: { if !$0 { pinFor = nil } })) {
            SecureField("PIN", text: $pin).keyboardType(.numberPad)
            Button("Switch") { if let p = pinFor { switchTo(p, pin: pin) }; pin = "" }
            Button("Cancel", role: .cancel) { pin = "" }
        }
        .alert("New profile", isPresented: $adding) {
            TextField("Name", text: $newName)
            Button("Kids") { add("kids") }
            Button("Teen") { add("teen") }
            Button("18+") { add("adult") }
            Button("Cancel", role: .cancel) { newName = "" }
        }
        .alert("Profile emoji", isPresented: Binding(get: { emojiFor != nil }, set: { if !$0 { emojiFor = nil } })) {
            TextField("One emoji", text: $emoji)
            Button("Save") { if let p = emojiFor { let e = emoji; change { try await NyxCoreBridge.shared.updateProfile(profileId: p.id, name: nil, rating: nil, avatar: e) } } }
            Button("Cancel", role: .cancel) {}
        }
    }

    private func add(_ rating: String) {
        let name = newName.trimmingCharacters(in: .whitespaces)
        newName = ""
        guard !name.isEmpty else { return }
        change { try await NyxCoreBridge.shared.createProfile(name: name, rating: rating, avatar: "") }
    }

    private func change(_ work: @escaping () async throws -> Void) {
        Task {
            do { try await work() } catch { message = error.coreMessage }
            list = try? await NyxCoreBridge.shared.profiles()
        }
    }

    private func switchTo(_ p: ViewerProfile, pin: String?) {
        Task {
            do {
                switch try await NyxCoreBridge.shared.switchProfile(profileId: p.id, pin: pin) {
                case .needsPin:
                    pinFor = p
                case .switched:
                    WatchingPreferences.profileId = p.id
                    if p.id == 0 { NyxCoreBridge.shared.setProfile(profileId: nil) }
                    message = "Watching as \(p.name)."
                    list = try? await NyxCoreBridge.shared.profiles()
                }
            } catch {
                message = error.coreMessage
            }
        }
    }
}

/// The play queue ("Up next" before recommendations).
struct QueueView: View {
    @State private var items: [FeedItem] = []
    @State private var loaded = false

    var body: some View {
        List {
            ForEach(items) { item in
                NavigationLink { MediaDetailView(mediaId: Int(item.id)) } label: {
                    HStack(spacing: 12) {
                        CachedAsyncImage(url: item.posterURL) { phase in
                            if case .success(let image) = phase { image.resizable().scaledToFill() } else { Color.black }
                        }
                        .frame(width: 96, height: 54).clipShape(RoundedRectangle(cornerRadius: 6))
                        VStack(alignment: .leading) {
                            Text(item.displayTitle).lineLimit(2)
                            Text(item.creator).font(.caption).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            .onDelete { idx in
                let ids = idx.map { items[$0].id }
                items.remove(atOffsets: idx)
                Task { for id in ids { try? await NyxCoreBridge.shared.queueRemove(mediaId: id) } }
            }
        }
        .overlay { if loaded && items.isEmpty { Text("Long-press a video and choose Play next or Add to queue.").foregroundStyle(.secondary).multilineTextAlignment(.center).padding() } }
        .navigationTitle("Your queue")
        .toolbar {
            if !items.isEmpty {
                Button("Clear") { items = []; Task { try? await NyxCoreBridge.shared.queueClear() } }
            }
        }
        .task { items = (try? await NyxCoreBridge.shared.queue()) ?? []; loaded = true }
    }
}

/// Settings: the watching switches.
struct WatchingSettingsSection: View {
    @State private var skipSponsors = WatchingPreferences.skipSponsors
    @State private var smartSpeed = WatchingPreferences.smartSpeed
    @State private var evenVolume = WatchingPreferences.evenVolume
    @State private var binge = WatchingPreferences.binge
    @State private var dataSaver = WatchingPreferences.dataSaver

    var body: some View {
        Section {
            Toggle("Skip sponsors automatically", isOn: $skipSponsors).onChange(of: skipSponsors) { WatchingPreferences.skipSponsors = $0 }
            Toggle("Smart speed (skip through silences)", isOn: $smartSpeed).onChange(of: smartSpeed) { WatchingPreferences.smartSpeed = $0 }
            Toggle("Even volume", isOn: $evenVolume).onChange(of: evenVolume) { WatchingPreferences.evenVolume = $0 }
            Toggle("Play next episode when credits start", isOn: $binge).onChange(of: binge) { WatchingPreferences.binge = $0 }
            Toggle("Data saver on cellular (360p)", isOn: $dataSaver).onChange(of: dataSaver) { WatchingPreferences.dataSaver = $0 }
            NavigationLink { QueueView() } label: { Label("Your queue", systemImage: "list.bullet.rectangle") }
            NavigationLink { ProfilesView() } label: { Label("Switch profile", systemImage: "person.2.crop.square.stack") }
        } header: { NyxFormHeader(title: "Watching") }
    }
}
