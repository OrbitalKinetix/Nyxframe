//! HLS playlists: the master (one line per quality) and media playlists
//! (the segment list). Media playlists of a rendition that is still
//! encoding have no `#EXT-X-ENDLIST` yet and must be re-fetched.

/// What every player calls the untouched original (the server's master
/// names its top rung this, URL key "original"). It used to be named by its
/// size ("1080p"), which read as a re-encoded 1080p copy.
pub const ORIGIN_NAME: &str = "Nyx Origin";

/// A quality saved before the Nyx Origin ladder (2026-12-20), as it is
/// named now: the original's old names (its size, "original", "high", the
/// old "direct" source file) are Nyx Origin, retired 480p is 360p. Names
/// that still exist come back unchanged.
pub fn current_quality_name(saved: &str) -> String {
    let s = saved.trim();
    match s.to_ascii_lowercase().as_str() {
        "original" | "high" | "direct" | "1080p" | "1440p" | "2160p" | "4320p" => ORIGIN_NAME.to_string(),
        "480p" | "low" => "360p".to_string(),
        "medium" => "720p".to_string(),
        _ => s.to_string(),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Variant {
    /// "Nyx Origin", "720p", ... (from NAME=, else the resolution or index).
    pub name: String,
    pub bandwidth: u64,
    pub uri: String,
    /// Picture lines (the short side of RESOLUTION=), when given.
    pub height: Option<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Segment {
    pub uri: String,
    pub duration: f64,
    /// Start time on the playlist timeline.
    pub start: f64,
    /// Media sequence number.
    pub sequence: u64,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MediaPlaylist {
    pub target_duration: f64,
    pub segments: Vec<Segment>,
    /// True once the playlist is complete (ENDLIST or a VOD playlist).
    pub ended: bool,
    /// `#EXT-X-MAP` URI: the init segment of fragmented MP4 (CMAF)
    /// segments. None = MPEG-TS.
    pub map: Option<String>,
}

impl MediaPlaylist {
    pub fn duration(&self) -> f64 {
        self.segments.last().map(|s| s.start + s.duration).unwrap_or(0.0)
    }

    /// Index of the segment that contains `t` (the last one if past the end).
    pub fn segment_at(&self, t: f64) -> Option<usize> {
        if self.segments.is_empty() {
            return None;
        }
        let i = self.segments.partition_point(|s| s.start + s.duration <= t + 1e-6);
        Some(i.min(self.segments.len() - 1))
    }
}

/// `KEY=VALUE,KEY="quoted, value"` attribute lists.
fn attributes(s: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = s;
    while !rest.is_empty() {
        let Some(eq) = rest.find('=') else { break };
        let key = rest[..eq].trim().to_string();
        rest = &rest[eq + 1..];
        let value;
        if let Some(r) = rest.strip_prefix('"') {
            let end = r.find('"').unwrap_or(r.len());
            value = r[..end].to_string();
            rest = r.get(end + 1..).unwrap_or("");
            rest = rest.strip_prefix(',').unwrap_or(rest);
        } else {
            let end = rest.find(',').unwrap_or(rest.len());
            value = rest[..end].trim().to_string();
            rest = rest.get(end + 1..).unwrap_or("");
        }
        out.push((key, value));
    }
    out
}

pub fn parse_master(text: &str) -> Vec<Variant> {
    let mut out = Vec::new();
    let mut pending: Option<(String, u64, Option<u32>)> = None;
    for line in text.lines().map(str::trim) {
        if let Some(a) = line.strip_prefix("#EXT-X-STREAM-INF:") {
            let attrs = attributes(a);
            let get = |k: &str| attrs.iter().find(|(key, _)| key == k).map(|(_, v)| v.clone());
            let bandwidth = get("BANDWIDTH").and_then(|b| b.parse().ok()).unwrap_or(0);
            let name = get("NAME").or_else(|| get("RESOLUTION").map(|r| format!("{}p", r.rsplit('x').next().unwrap_or(&r)))).unwrap_or_default();
            let height = get("RESOLUTION").and_then(|r| {
                let (w, h) = r.split_once('x')?;
                Some(w.trim().parse::<u32>().ok()?.min(h.trim().parse().ok()?))
            });
            pending = Some((name, bandwidth, height));
        } else if !line.is_empty() && !line.starts_with('#') {
            if let Some((name, bandwidth, height)) = pending.take() {
                let name = if name.is_empty() { format!("Level {}", out.len() + 1) } else { name };
                out.push(Variant { name, bandwidth, uri: line.to_string(), height });
            }
        }
    }
    out
}

pub fn parse_media(text: &str) -> MediaPlaylist {
    let mut p = MediaPlaylist::default();
    let mut seq: u64 = 0;
    let mut start = 0.0;
    let mut next_duration: Option<f64> = None;
    for line in text.lines().map(str::trim) {
        if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            p.target_duration = v.trim().parse().unwrap_or(6.0);
        } else if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            seq = v.trim().parse().unwrap_or(0);
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            next_duration = v.split(',').next().and_then(|d| d.trim().parse().ok());
        } else if let Some(v) = line.strip_prefix("#EXT-X-MAP:") {
            if p.map.is_none() {
                p.map = attributes(v).into_iter().find(|(k, _)| k == "URI").map(|(_, u)| u).filter(|u| !u.is_empty());
            }
        } else if line == "#EXT-X-ENDLIST" || line == "#EXT-X-PLAYLIST-TYPE:VOD" {
            p.ended = true;
        } else if !line.is_empty() && !line.starts_with('#') {
            let duration = next_duration.take().unwrap_or(p.target_duration);
            p.segments.push(Segment { uri: line.to_string(), duration, start, sequence: seq });
            start += duration;
            seq += 1;
        }
    }
    p
}

/// One entry of an I-frame playlist: the segment it lives in (URI as the
/// media playlist names it), how long until the next one, and the byte
/// length of the frame from the segment's start (`ts::first_frame_len`).
#[derive(Debug, Clone, PartialEq)]
pub struct IFrame {
    pub uri: String,
    pub duration: f64,
    pub length: usize,
}

/// An `#EXT-X-I-FRAMES-ONLY` playlist (one keyframe per segment, as byte
/// ranges). Apple TV scrubbing shows these frames as previews; without one
/// the scrub bar is blank. `query` is appended to every URI (the access
/// token), `ended` closes it (else it is an EVENT playlist that grows).
/// `map`: the init segment of fragmented-MP4 segments (with its query).
pub fn iframe_playlist(frames: &[IFrame], query: &str, ended: bool, map: Option<&str>) -> String {
    let target = frames.iter().map(|f| f.duration).fold(1.0_f64, f64::max).ceil() as u64;
    let mut out = format!(
        "#EXTM3U\n#EXT-X-VERSION:{}\n#EXT-X-TARGETDURATION:{target}\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:{}\n#EXT-X-I-FRAMES-ONLY\n",
        if map.is_some() { 6 } else { 4 },
        if ended { "VOD" } else { "EVENT" }
    );
    if let Some(m) = map {
        out.push_str(&format!("#EXT-X-MAP:URI=\"{m}\"\n"));
    }
    for f in frames {
        out.push_str(&format!("#EXTINF:{:.3},\n#EXT-X-BYTERANGE:{}@0\n{}{}\n", f.duration, f.length, f.uri, query));
    }
    if ended {
        out.push_str("#EXT-X-ENDLIST\n");
    }
    out
}

/// Resolves a playlist line against the playlist's own URL.
pub fn resolve(base: &str, uri: &str) -> String {
    if uri.starts_with("http://") || uri.starts_with("https://") {
        return uri.to_string();
    }
    let origin_end = base.find("://").map(|i| base[i + 3..].find('/').map(|j| i + 3 + j).unwrap_or(base.len())).unwrap_or(0);
    if uri.starts_with('/') {
        return format!("{}{}", &base[..origin_end], uri);
    }
    let path_end = base.find('?').unwrap_or(base.len());
    let dir_end = base[..path_end].rfind('/').map(|i| i + 1).unwrap_or(path_end);
    let mut out = format!("{}{}", &base[..dir_end], uri);
    // Carry the access token (?access=...) over when the line has none.
    if !uri.contains('?') {
        if let Some(q) = base.get(path_end..).filter(|q| q.len() > 1) {
            out.push_str(q);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn master_heights_and_origin_name() {
        let v = parse_master("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=5000000,NAME=\"Nyx Origin\",RESOLUTION=1080x1920\n/api/media/1/hls/original/playlist.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=900000,NAME=\"360p\",RESOLUTION=640x360\n/api/media/1/hls/360p/playlist.m3u8\n#EXT-X-STREAM-INF:BANDWIDTH=200000,NAME=\"144p\"\n144p.m3u8\n");
        assert_eq!(v.iter().map(|v| (v.name.as_str(), v.height)).collect::<Vec<_>>(), [(ORIGIN_NAME, Some(1080)), ("360p", Some(360)), ("144p", None)]);
    }

    #[test]
    fn saved_names_move_to_the_ladder() {
        for old in ["1080p", "1440p", "original", "High", "direct", "2160p"] {
            assert_eq!(current_quality_name(old), ORIGIN_NAME, "{old}");
        }
        assert_eq!(current_quality_name("480p"), "360p");
        assert_eq!(current_quality_name("medium"), "720p");
        for kept in ["auto", "720p", "360p", "144p", ORIGIN_NAME] {
            assert_eq!(current_quality_name(kept), kept);
        }
    }

    #[test]
    fn master_and_media() {
        let m = parse_master("#EXTM3U\n#EXT-X-STREAM-INF:BANDWIDTH=8000000,NAME=\"Original\"\n/api/media/1/hls/original/playlist.m3u8?access=x\n#EXT-X-STREAM-INF:BANDWIDTH=2800000,NAME=\"720p\"\n/api/media/1/hls/720p/playlist.m3u8\n");
        assert_eq!(m.len(), 2);
        assert_eq!(m[1].name, "720p");
        assert_eq!(m[0].bandwidth, 8_000_000);
        let p = parse_media("#EXTM3U\n#EXT-X-TARGETDURATION:6\n#EXT-X-PLAYLIST-TYPE:EVENT\n#EXTINF:6.0,\nseg_00000.ts\n#EXTINF:4.5,\nseg_00001.ts\n");
        assert!(!p.ended);
        assert_eq!(p.segments[1].start, 6.0);
        assert_eq!(p.duration(), 10.5);
        assert_eq!(p.segment_at(7.0), Some(1));
        assert_eq!(p.segment_at(0.0), Some(0));
        assert_eq!(resolve("https://g/api/media/1/hls/720p/playlist.m3u8?access=a", "seg_00001.ts"), "https://g/api/media/1/hls/720p/seg_00001.ts?access=a");
        assert_eq!(resolve("https://g/api/x/master.m3u8", "/api/media/1/hls/720p/playlist.m3u8?access=a"), "https://g/api/media/1/hls/720p/playlist.m3u8?access=a");
    }
    #[test]
    fn iframe_playlist_lists_byte_ranges() {
        let frames = vec![IFrame { uri: "seg_00000.ts".into(), duration: 6.0, length: 30080 }, IFrame { uri: "seg_00001.ts".into(), duration: 4.5, length: 25004 }];
        let text = iframe_playlist(&frames, "?access=abc", true, None);
        assert!(text.contains("#EXT-X-I-FRAMES-ONLY"));
        assert!(text.contains("#EXT-X-TARGETDURATION:6"));
        assert!(text.contains("#EXT-X-BYTERANGE:30080@0\nseg_00000.ts?access=abc"));
        assert!(text.contains("#EXT-X-PLAYLIST-TYPE:VOD"));
        assert!(text.ends_with("#EXT-X-ENDLIST\n"));
        let open = iframe_playlist(&frames[..1], "", false, Some("init.mp4"));
        assert!(open.contains("EVENT") && !open.contains("ENDLIST"));
    }
}
