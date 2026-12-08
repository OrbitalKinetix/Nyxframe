import SwiftUI

/// Nyxframe Radio: ONE soundtrack for the whole site; every device plays the
/// same track at the same moment. Shows what's on the air, up next and
/// recently played; the listener sets volume, mute, crossfade and a sleep
/// timer; the site owner can also skip and pick the station for everyone.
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
                    Button { music.toggle() } label: {
                        Image(systemName: music.prefs.muted ? "play.circle.fill" : "pause.circle.fill").font(.system(size: 54))
                    }
                    if music.now?.canSkip == true {
                        Button { music.skip() } label: { Image(systemName: "forward.fill").font(.title2) }
                            .accessibilityLabel("Skip for everyone")
                    }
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
                if music.now?.canSkip == true {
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
                } else {
                    LabeledContent("Station", value: music.now?.stationName ?? "Everything")
                }
                Toggle("Crossfade between tracks", isOn: Binding(get: { music.prefs.crossfade }, set: { music.setCrossfade($0) }))
                Picker("Sleep timer", selection: Binding(get: { sleepChoice }, set: { music.setSleep(minutes: UInt32($0)) })) {
                    Text("Off").tag(0)
                    ForEach([15, 30, 60, 90], id: \.self) { Text("\($0) min").tag($0) }
                }
            } header: {
                Text("NYXFRAME RADIO").font(Nyx.eyebrow).tracking(1.8).foregroundStyle(Nyx.mist)
            } footer: {
                Text(music.now?.canSkip == true
                     ? "You run the station: skips and station changes play for everyone, on every device."
                     : "One soundtrack for the whole site: everyone hears the same song, on every device. Volume, mute and crossfade are yours.")
            }
            .nyxRow()

            trackList("UP NEXT", music.now?.upNext ?? [])
            trackList("RECENTLY PLAYED", music.now?.recent ?? [])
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
                    Text("LIVE · \(max(1, music.now?.listening ?? 1)) LISTENING")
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

    @ViewBuilder
    private func trackList(_ title: String, _ tracks: [MusicTrackInfo]) -> some View {
        if !tracks.isEmpty {
            Section {
                ForEach(tracks, id: \.id) { t in
                    HStack(spacing: 12) {
                        art(t, size: 40)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(t.title).foregroundStyle(Nyx.ink).lineLimit(1)
                            if !t.artist.isEmpty { Text(t.artist).font(.caption).foregroundStyle(Nyx.mist).lineLimit(1) }
                        }
                    }
                }
            } header: {
                Text(title).font(Nyx.eyebrow).tracking(1.8).foregroundStyle(Nyx.mist)
            }
            .nyxRow()
        }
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
        let on = music.now?.station == slug || (slug == "all" && music.now?.station == nil)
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
