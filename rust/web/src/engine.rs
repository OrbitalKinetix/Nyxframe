//! The streaming engine (formerly the `player-web` crate's `Engine`, now a
//! plain Rust type): what to fetch next and at what quality, MPEG-TS to
//! fragmented MP4, and scrub thumbnails from the sprite WebVTT.

use nyxframe_player::abr::Abr;
use nyxframe_player::m3u8::{self, MediaPlaylist, Variant};
use nyxframe_player::transmux::Transmuxer;
use nyxframe_player::vtt;

/// Seconds of media to keep buffered ahead of the playhead.
const AHEAD: f64 = 30.0;

#[derive(Debug, Clone, PartialEq)]
pub enum Plan {
    /// Fetch the media playlist `url` for `variant`.
    Playlist { variant: usize, url: String },
    /// Fetch segment `index` of `variant` from `url`.
    Segment { variant: usize, index: usize, url: String },
    /// Nothing to do yet: wait `seconds` (and reload `url` for a growing rendition).
    Wait { seconds: f64, reload: Option<(usize, String)> },
    /// Everything is appended: end the stream.
    End,
    /// No rendition can play here.
    Error,
}

pub struct Out {
    pub init: Option<Vec<u8>>,
    pub data: Vec<u8>,
    pub codecs: String,
}

pub struct Engine {
    master_url: String,
    variants: Vec<Variant>,
    playlists: Vec<Option<MediaPlaylist>>,
    bases: Vec<Option<String>>,
    unsupported: Vec<bool>,
    abr: Abr,
    start_guess: f64,
    transmux: Transmuxer,
    manual: Option<usize>,
    height_cap: Option<u32>,
    variant: Option<usize>,
    next: Option<usize>,
    thumbs: Vec<vtt::Thumb>,
    thumbs_base: String,
    restart_from: Option<f64>,
}

pub struct Thumb {
    pub url: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Engine {
    pub fn new(master_url: &str, master_text: &str) -> Engine {
        let mut variants = m3u8::parse_master(master_text);
        if variants.is_empty() {
            variants.push(Variant { name: "Auto".into(), bandwidth: 0, uri: master_url.to_string() });
        }
        let n = variants.len();
        let abr = Abr::new(variants.iter().map(|v| v.bandwidth).collect());
        Engine {
            master_url: master_url.to_string(),
            variants,
            playlists: vec![None; n],
            bases: vec![None; n],
            unsupported: vec![false; n],
            abr,
            start_guess: 2_500_000.0,
            transmux: Transmuxer::new(),
            manual: None,
            height_cap: None,
            variant: None,
            next: None,
            thumbs: Vec::new(),
            thumbs_base: String::new(),
            restart_from: None,
        }
    }

    /// An engine with no stream (scrub thumbnails only).
    pub fn thumbnails_only() -> Engine {
        Engine::new("", "")
    }

    pub fn qualities(&self) -> Vec<String> {
        self.variants.iter().map(|v| v.name.clone()).collect()
    }

    pub fn quality_index(&self, name: &str) -> Option<usize> {
        self.variants.iter().position(|v| v.name.eq_ignore_ascii_case(name))
    }

    pub fn playlist_url(&self, variant: usize) -> String {
        m3u8::resolve(&self.master_url, &self.variants[variant].uri)
    }

    pub fn set_playlist(&mut self, variant: usize, text: &str, final_url: Option<String>) {
        if let Some(slot) = self.playlists.get_mut(variant) {
            *slot = Some(m3u8::parse_media(text));
        }
        if let (Some(slot), Some(u)) = (self.bases.get_mut(variant), final_url.filter(|u| !u.is_empty())) {
            *slot = Some(u);
        }
    }

    pub fn duration(&self) -> f64 {
        self.current_playlist().map(|p| p.duration()).unwrap_or(0.0)
    }

    pub fn ended(&self) -> bool {
        self.current_playlist().is_some_and(|p| p.ended)
    }

    /// The tallest picture worth fetching on automatic (the player's size
    /// on screen in device pixels, with some room): a small window or the
    /// mini player doesn't pull 1080p. None = no limit (fullscreen).
    pub fn set_height_cap(&mut self, cap: Option<u32>) {
        self.height_cap = cap;
    }

    /// None for automatic.
    pub fn set_quality(&mut self, index: Option<usize>) {
        self.manual = index.filter(|i| *i < self.variants.len());
    }

    pub fn switch_quality(&mut self, index: Option<usize>, time: f64) {
        self.set_quality(index);
        self.variant = None;
        self.restart_from = Some(time);
    }

    pub fn active_quality(&self) -> Option<usize> {
        self.variant
    }

    pub fn mark_unsupported(&mut self, variant: usize) {
        if let Some(u) = self.unsupported.get_mut(variant) {
            *u = true;
        }
        if self.variant == Some(variant) {
            self.variant = None;
        }
        if self.manual == Some(variant) {
            self.manual = None;
        }
    }

    pub fn playable(&self) -> bool {
        self.unsupported.iter().any(|u| !u)
    }

    pub fn seek(&mut self, time: f64) {
        self.next = self.current_playlist().and_then(|p| p.segment_at(time));
    }

    pub fn record_download(&mut self, bytes: f64, seconds: f64) {
        self.abr.sample(bytes as u64, seconds);
    }

    pub fn set_start_estimate(&mut self, bps: f64) {
        if bps.is_finite() && bps > 0.0 {
            self.start_guess = bps;
        }
    }

    pub fn bandwidth(&self) -> f64 {
        self.abr.estimate().unwrap_or(0.0)
    }

    pub fn plan(&mut self, position: f64, buffered_end: f64) -> Plan {
        let ahead = (buffered_end - position).max(0.0);
        let Some(want) = self.pick(ahead) else { return Plan::Error };
        if self.playlists[want].is_none() {
            return Plan::Playlist { variant: want, url: self.playlist_url(want) };
        }
        if self.variant != Some(want) {
            let from = self.restart_from.take().unwrap_or(buffered_end.max(position));
            self.variant = Some(want);
            self.next = self.playlists[want].as_ref().and_then(|p| p.segment_at(from + 0.05));
            self.transmux.reset_timeline();
        }
        if ahead >= AHEAD {
            return Plan::Wait { seconds: 1.0, reload: None };
        }
        let p = self.playlists[want].as_ref().unwrap();
        let idx = self.next.unwrap_or(0);
        if let Some(seg) = p.segments.get(idx) {
            if seg.start > position + AHEAD {
                return Plan::Wait { seconds: 1.0, reload: None };
            }
            let base = self.bases[want].clone().unwrap_or_else(|| self.playlist_url(want));
            return Plan::Segment { variant: want, index: idx, url: m3u8::resolve(&base, &seg.uri) };
        }
        if p.ended {
            Plan::End
        } else {
            Plan::Wait { seconds: (p.target_duration / 2.0).clamp(1.0, 4.0), reload: Some((want, self.playlist_url(want))) }
        }
    }

    /// Repackages a segment; Err("unsupported: …") for a codec the browser path can't take.
    pub fn push(&mut self, bytes: &[u8], variant: usize, index: usize) -> Result<Out, String> {
        let start = self.playlists.get(variant).and_then(|p| p.as_ref()).and_then(|p| p.segments.get(index)).map(|s| s.start).unwrap_or(0.0);
        let name = self.variants.get(variant).map(|v| v.name.clone()).unwrap_or_default();
        let out = self.transmux.push(bytes, &name, start).map_err(|e| e.to_string())?;
        if self.variant == Some(variant) {
            self.next = Some(index + 1);
        }
        Ok(Out { init: out.init, data: out.data, codecs: out.codecs })
    }

    pub fn load_thumbnails(&mut self, text: &str, base: &str) {
        self.thumbs = vtt::parse_sprites(text);
        self.thumbs_base = base.to_string();
    }

    pub fn thumbnail(&self, time: f64) -> Option<Thumb> {
        vtt::thumb_at(&self.thumbs, time).map(|t| Thumb { url: m3u8::resolve(&self.thumbs_base, &t.url), x: t.x as f64, y: t.y as f64, w: t.w as f64, h: t.h as f64 })
    }

    fn current_playlist(&self) -> Option<&MediaPlaylist> {
        self.variant.or(self.manual).and_then(|v| self.playlists.get(v)).and_then(|p| p.as_ref()).or_else(|| self.playlists.iter().flatten().next())
    }

    fn pick(&mut self, ahead: f64) -> Option<usize> {
        if let Some(m) = self.manual.filter(|m| !self.unsupported[*m]) {
            return Some(m);
        }
        let usable: Vec<usize> = (0..self.variants.len()).filter(|i| !self.unsupported[*i]).collect();
        if usable.is_empty() {
            return None;
        }
        let mut choice = self.abr.choose(ahead, self.start_guess);
        if let Some(cap) = self.height_cap {
            let fits = |i: usize| variant_height(&self.variants[i].name).is_some_and(|h| h <= cap);
            if !fits(choice) {
                let bw = self.variants[choice].bandwidth;
                // The best rendition at or under the cap (never above what bandwidth allows).
                if let Some(c) = usable.iter().copied().filter(|&i| fits(i) && self.variants[i].bandwidth <= bw).max_by_key(|&i| self.variants[i].bandwidth) {
                    choice = c;
                }
            }
        }
        if !self.unsupported[choice] {
            return Some(choice);
        }
        let bw = self.variants[choice].bandwidth;
        usable.iter().copied().filter(|&i| self.variants[i].bandwidth <= bw).max_by_key(|&i| self.variants[i].bandwidth).or_else(|| usable.first().copied())
    }
}

/// "720p" -> 720; "Original" or anything else -> None (no known height).
pub fn variant_height(name: &str) -> Option<u32> {
    name.trim().strip_suffix('p').and_then(|n| n.parse().ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn height_cap_limits_auto() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,NAME=\"480p\"\n480p/playlist.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000,NAME=\"1080p\"\n1080p/playlist.m3u8\n";
        let mut e = Engine::new("https://x/api/media/1/hls/master.m3u8", master);
        e.set_start_estimate(50_000_000.0);
        e.set_height_cap(Some(600));
        let Plan::Playlist { variant, .. } = e.plan(0.0, 0.0) else { panic!() };
        assert_eq!(variant, 0, "capped to 480p");
        assert_eq!(variant_height("Original"), None);
    }
    #[test]
    fn plans_playlist_then_segment() {
        let master = "#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=800000,NAME=\"480p\"\n480p/playlist.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=3000000,NAME=\"1080p\"\n1080p/playlist.m3u8\n";
        let mut e = Engine::new("https://x/api/media/1/hls/master.m3u8", master);
        assert_eq!(e.qualities(), vec!["480p", "1080p"]);
        e.set_quality(Some(0));
        let Plan::Playlist { variant, url } = e.plan(0.0, 0.0) else { panic!() };
        assert_eq!(variant, 0);
        assert!(url.ends_with("/480p/playlist.m3u8"), "{url}");
        e.set_playlist(0, "#EXTM3U\n#EXT-X-TARGETDURATION:4\n#EXTINF:4,\na.ts\n#EXTINF:4,\nb.ts\n#EXT-X-ENDLIST\n", None);
        let Plan::Segment { index, url, .. } = e.plan(0.0, 0.0) else { panic!() };
        assert_eq!(index, 0);
        assert!(url.ends_with("/480p/a.ts"));
        assert_eq!(e.duration(), 8.0);
    }
}
