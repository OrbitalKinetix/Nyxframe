import SwiftUI

/// The background music player: what's playing, controls, volume, stations,
/// crossfade, radio mode, sleep timer, "never play this", recently played.
/// Every action goes to the Rust core's music engine (NyxMusic).
struct MusicPanelView: View {
    @ObservedObject private var music = NyxMusic.shared
    @State private var volume = 1.0

    var body: some View {
        List {
            Section {
                nowPlaying
                HStack(spacing: 28) {
                    Spacer()
                    Button { music.previous() } label: { Image(systemName: "backward.fill").font(.title2) }
                    Button { music.toggle() } label: {
                        Image(systemName: music.prefs.muted ? "play.circle.fill" : "pause.circle.fill").font(.system(size: 54))
                    }
                    Button { music.skip() } label: { Image(systemName: "forward.fill").font(.title2) }
                    Spacer()
                }
                .buttonStyle(.plain)
                .foregroundStyle(Nyx.ink)
                .padding(.vertical, 6)
                HStack {
                    Image(systemName: "speaker.fill").foregroundStyle(Nyx.dim)
                    Slider(value: $volume, in: 0...1) { editing in if !editing { music.setVolume(volume) } }
                    Image(systemName: "speaker.wave.3.fill").foregroundStyle(Nyx.dim)
                }
            }
            .nyxRow()

            Section {
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 8) {
                        chip("auto", "Auto", nil)
                        chip("all", "Everything", nil)
                        ForEach(music.stations.filter { $0.trackCount > 0 }, id: \.slug) { st in
                            chip(st.slug, st.name, Color(hex: st.color))
                        }
                    }
                    .padding(.vertical, 4)
                }
                Toggle("Crossfade between tracks", isOn: Binding(get: { music.prefs.crossfade }, set: { music.setCrossfade($0) }))
                Toggle("Radio mode (everyone hears the same track)", isOn: Binding(get: { music.prefs.radio }, set: { music.setRadio($0) }))
            } header: {
                Text("STATION").font(Nyx.eyebrow).tracking(1.8).foregroundStyle(Nyx.mist)
            } footer: {
                Text("Auto plays the Night station from 22:00 to 06:00. Your choices follow your account to the website and the Apple TV.")
            }
            .nyxRow()

            Section {
                Picker("Sleep timer", selection: Binding(get: { sleepChoice }, set: { music.setSleep(minutes: UInt32($0)) })) {
                    Text("Off").tag(0)
                    ForEach([15, 30, 60, 90], id: \.self) { Text("\($0) min").tag($0) }
                }
                Button(role: .destructive) { music.hideCurrent() } label: { Label("Never play this track for me", systemImage: "hand.thumbsdown") }
                    .disabled(music.now?.track == nil)
            }
            .nyxRow()

            if let recent = music.now?.recent, !recent.isEmpty {
                Section {
                    ForEach(recent, id: \.id) { t in
                        Button { music.play(trackId: t.id) } label: {
                            HStack(spacing: 12) {
                                art(t, size: 40)
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(t.title).foregroundStyle(Nyx.ink).lineLimit(1)
                                    if !t.artist.isEmpty { Text(t.artist).font(.caption).foregroundStyle(Nyx.mist).lineLimit(1) }
                                }
                            }
                        }
                    }
                } header: {
                    Text("RECENTLY PLAYED").font(Nyx.eyebrow).tracking(1.8).foregroundStyle(Nyx.mist)
                }
                .nyxRow()
            }
        }
        .nyxScreen()
        .navigationTitle("Music")
        .onAppear { volume = music.prefs.volume; music.start() }
    }

    private var sleepChoice: Int {
        let left = music.now?.sleepLeftSeconds ?? 0
        guard left > 0 else { return 0 }
        return [15, 30, 60, 90].min(by: { abs(Double($0 * 60) - left) < abs(Double($1 * 60) - left) }) ?? 0
    }

    private var nowPlaying: some View {
        HStack(spacing: 14) {
            if let t = music.now?.track {
                art(t, size: 84)
                VStack(alignment: .leading, spacing: 4) {
                    Text(music.now?.radio == true ? "RADIO · \(max(1, music.now?.listening ?? 1)) LISTENING" : "NOW PLAYING")
                        .font(Nyx.mono(10, weight: .bold)).foregroundStyle(Color.accentColor)
                    Text(t.title).font(.system(size: 17, weight: .semibold, design: .serif)).foregroundStyle(Nyx.ink).lineLimit(2)
                    Text(t.artist.isEmpty ? (music.now?.stationName ?? "") : "\(t.artist) · \(music.now?.stationName ?? "")")
                        .font(.caption).foregroundStyle(Nyx.mist).lineLimit(1)
                    if let now = music.now, now.length > 0 {
                        ProgressView(value: min(now.position, now.length), total: now.length).tint(Color.accentColor)
                    }
                }
            } else {
                Text(music.prefs.muted ? "Music is off." : "Nothing playing yet.").foregroundStyle(Nyx.mist)
            }
        }
        .padding(.vertical, 4)
    }

    private func art(_ t: MusicTrackInfo, size: CGFloat) -> some View {
        AsyncImage(url: t.artUrl.flatMap(URL.init(string:))) { image in
            image.resizable().scaledToFill()
        } placeholder: {
            LinearGradient(colors: [Nyx.violet, Nyx.ember], startPoint: .topLeading, endPoint: .bottomTrailing)
                .overlay(Image(systemName: "music.note").foregroundStyle(.white))
        }
        .frame(width: size, height: size)
        .clipShape(RoundedRectangle(cornerRadius: size / 6, style: .continuous))
    }

    private func chip(_ slug: String, _ name: String, _ color: Color?) -> some View {
        let on = music.prefs.station == slug
        return Button { music.setStation(slug) } label: {
            Text(name)
                .font(.system(size: 13, weight: .semibold))
                .padding(.horizontal, 12).padding(.vertical, 6)
                .background((color ?? Nyx.violet).opacity(on ? 0.35 : 0.08), in: Capsule())
                .overlay(Capsule().stroke(on ? (color ?? Nyx.violet) : Nyx.hairline, lineWidth: 1))
                .foregroundStyle(Nyx.ink)
        }
        .buttonStyle(.plain)
    }
}
