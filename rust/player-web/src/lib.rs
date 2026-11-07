//! The player engine for the website. JavaScript does the I/O (fetch,
//! Media Source appends, DOM); this decides everything else: which
//! playlist or segment to fetch next and at what quality, repackages
//! MPEG-TS segments into fragmented MP4, and answers the UI's questions
//! (scrub thumbnails, resume point, time formatting).

use js_sys::{Array, Object, Reflect, Uint8Array};
use nyxframe_player::abr::Abr;
use nyxframe_player::m3u8::{self, MediaPlaylist, Variant};
use nyxframe_player::transmux::Transmuxer;
use nyxframe_player::{chapters, music, policy, vtt};
use wasm_bindgen::prelude::*;

fn set(o: &Object, k: &str, v: impl Into<JsValue>) {
    let _ = Reflect::set(o, &JsValue::from_str(k), &v.into());
}

/// Seconds of media to keep buffered ahead of the playhead.
const AHEAD: f64 = 30.0;

#[wasm_bindgen]
pub struct Engine {
    master_url: String,
    variants: Vec<Variant>,
    playlists: Vec<Option<MediaPlaylist>>,
    /// Where each media playlist really came from (after redirects); its
    /// segment names resolve against this.
    bases: Vec<Option<String>>,
    unsupported: Vec<bool>,
    abr: Abr,
    /// Bandwidth assumed before anything is measured (bits/s); the page
    /// passes the last video's measurement so Auto doesn't restart low.
    start_guess: f64,
    transmux: Transmuxer,
    /// Fixed quality chosen by the viewer (None = automatic).
    manual: Option<usize>,
    /// Rendition being fetched and the index of its next segment.
    variant: Option<usize>,
    next: Option<usize>,
    thumbs: Vec<vtt::Thumb>,
    thumbs_base: String,
    /// Where to resume fetching after a quality change.
    restart_from: Option<f64>,
}

#[wasm_bindgen]
impl Engine {
    /// `master_text` is the master playlist fetched from `master_url`. A
    /// media playlist works too (a single rendition).
    #[wasm_bindgen(constructor)]
    pub fn new(master_url: String, master_text: String) -> Engine {
        let mut variants = m3u8::parse_master(&master_text);
        if variants.is_empty() {
            variants.push(Variant { name: "Auto".into(), bandwidth: 0, uri: master_url.clone() });
        }
        let n = variants.len();
        let abr = Abr::new(variants.iter().map(|v| v.bandwidth).collect());
        Engine { master_url, variants, playlists: vec![None; n], bases: vec![None; n], unsupported: vec![false; n], abr, start_guess: 2_500_000.0, transmux: Transmuxer::new(), manual: None, variant: None, next: None, thumbs: Vec::new(), thumbs_base: String::new(), restart_from: None }
    }

    /// Quality names in playlist order ("Original", "1080p", ...).
    pub fn qualities(&self) -> Array {
        self.variants.iter().map(|v| JsValue::from_str(&v.name)).collect()
    }

    /// Index of a quality by name, or -1.
    pub fn quality_index(&self, name: &str) -> i32 {
        self.variants.iter().position(|v| v.name.eq_ignore_ascii_case(name)).map(|i| i as i32).unwrap_or(-1)
    }

    pub fn playlist_url(&self, variant: usize) -> String {
        m3u8::resolve(&self.master_url, &self.variants[variant].uri)
    }

    /// A media playlist arrived (first time or a reload of a growing one).
    /// `final_url` is where the request ended up after redirects (the
    /// server sends a busy quality to a ready one).
    pub fn set_playlist(&mut self, variant: usize, text: &str, final_url: Option<String>) {
        if let Some(slot) = self.playlists.get_mut(variant) {
            *slot = Some(m3u8::parse_media(text));
        }
        if let (Some(slot), Some(u)) = (self.bases.get_mut(variant), final_url.filter(|u| !u.is_empty())) {
            *slot = Some(u);
        }
    }

    /// Duration of the given (or current) rendition, and whether it's final.
    pub fn duration(&self) -> f64 {
        self.current_playlist().map(|p| p.duration()).unwrap_or(0.0)
    }

    pub fn ended(&self) -> bool {
        self.current_playlist().is_some_and(|p| p.ended)
    }

    /// -1 for automatic, else the quality index.
    pub fn set_quality(&mut self, index: i32) {
        self.manual = (index >= 0 && (index as usize) < self.variants.len()).then_some(index as usize);
    }

    /// Change quality and refetch from `time` (the caller dropped what
    /// was buffered after it).
    pub fn switch_quality(&mut self, index: i32, time: f64) {
        self.set_quality(index);
        self.variant = None;
        self.restart_from = Some(time);
    }

    /// The quality actually being fetched (-1 before the first pick).
    pub fn active_quality(&self) -> i32 {
        self.variant.map(|v| v as i32).unwrap_or(-1)
    }

    /// A rendition the browser can't play (codec); never pick it again.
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

    /// False once every rendition was marked unsupported.
    pub fn playable(&self) -> bool {
        self.unsupported.iter().any(|u| !u)
    }

    /// The playhead jumped to `time` outside the buffer: fetch from there.
    pub fn seek(&mut self, time: f64) {
        self.next = self.current_playlist().and_then(|p| p.segment_at(time));
    }

    /// Record a finished download for the bandwidth estimate.
    pub fn record_download(&mut self, bytes: f64, seconds: f64) {
        self.abr.sample(bytes as u64, seconds);
    }

    /// Seed the bandwidth guess used until the first segment is measured.
    pub fn set_start_estimate(&mut self, bps: f64) {
        if bps.is_finite() && bps > 0.0 {
            self.start_guess = bps;
        }
    }

    /// Estimated bandwidth in bits per second (0 until measured).
    pub fn bandwidth(&self) -> f64 {
        self.abr.estimate().unwrap_or(0.0)
    }

    /// What to do next. `buffered_end` is where the buffer around the
    /// playhead ends. Returns an object with `kind`:
    /// - "playlist": fetch `url` and call set_playlist(`variant`, text)
    /// - "segment": fetch `url`, then push(bytes, `variant`, `index`)
    /// - "wait": nothing to do yet (buffer full, or the rendition is still
    ///   encoding: reload its playlist after `seconds`)
    /// - "end": everything is appended; end the stream
    pub fn plan(&mut self, position: f64, buffered_end: f64) -> Object {
        let o = Object::new();
        let ahead = (buffered_end - position).max(0.0);
        let want = self.pick(ahead);
        let Some(want) = want else {
            set(&o, "kind", "error");
            return o;
        };
        if self.playlists[want].is_none() {
            set(&o, "kind", "playlist");
            set(&o, "variant", want as u32);
            set(&o, "url", self.playlist_url(want));
            return o;
        }
        if self.variant != Some(want) {
            // Switch: continue from the end of what's buffered.
            let from = self.restart_from.take().unwrap_or(buffered_end.max(position));
            self.variant = Some(want);
            self.next = self.playlists[want].as_ref().and_then(|p| p.segment_at(from + 0.05));
            self.transmux.reset_timeline();
        }
        if ahead >= AHEAD {
            set(&o, "kind", "wait");
            set(&o, "seconds", 1.0);
            return o;
        }
        let p = self.playlists[want].as_ref().unwrap();
        let idx = self.next.unwrap_or(0);
        if let Some(seg) = p.segments.get(idx) {
            if seg.start > position + AHEAD {
                // Never run far ahead of the playhead (e.g. past a gap).
                set(&o, "kind", "wait");
                set(&o, "seconds", 1.0);
                return o;
            }
            set(&o, "kind", "segment");
            set(&o, "variant", want as u32);
            set(&o, "index", idx as u32);
            let base = self.bases[want].clone().unwrap_or_else(|| self.playlist_url(want));
            set(&o, "url", m3u8::resolve(&base, &seg.uri));
            set(&o, "start", seg.start);
            set(&o, "duration", seg.duration);
            return o;
        }
        if p.ended {
            set(&o, "kind", "end");
        } else {
            set(&o, "kind", "wait");
            set(&o, "reload", true);
            set(&o, "variant", want as u32);
            set(&o, "url", self.playlist_url(want));
            set(&o, "seconds", (p.target_duration / 2.0).clamp(1.0, 4.0));
        }
        o
    }

    /// Repackage a fetched segment. Returns `{init, data, codecs, start,
    /// end}` (`init` only when the stream setup changed) and advances to
    /// the next segment. Throws "unsupported: <codec>" when the browser
    /// path can't take this rendition.
    pub fn push(&mut self, bytes: &[u8], variant: usize, index: usize) -> Result<Object, JsValue> {
        let start = self.playlists.get(variant).and_then(|p| p.as_ref()).and_then(|p| p.segments.get(index)).map(|s| s.start).unwrap_or(0.0);
        let name = self.variants.get(variant).map(|v| v.name.clone()).unwrap_or_default();
        let out = self.transmux.push(bytes, &name, start).map_err(|e| JsValue::from_str(&e.to_string()))?;
        if self.variant == Some(variant) {
            self.next = Some(index + 1);
        }
        let o = Object::new();
        if let Some(init) = out.init {
            set(&o, "init", Uint8Array::from(&init[..]));
        }
        set(&o, "data", Uint8Array::from(&out.data[..]));
        set(&o, "codecs", out.codecs);
        set(&o, "start", out.start);
        set(&o, "end", out.end);
        Ok(o)
    }

    /// Sprite-sheet WebVTT for scrub previews; `base` is the VTT's URL.
    pub fn load_thumbnails(&mut self, text: &str, base: &str) {
        self.thumbs = vtt::parse_sprites(text);
        self.thumbs_base = base.to_string();
    }

    /// `{url, x, y, w, h}` for the thumbnail at `time`, or null.
    pub fn thumbnail(&self, time: f64) -> JsValue {
        match vtt::thumb_at(&self.thumbs, time) {
            Some(t) => {
                let o = Object::new();
                set(&o, "url", m3u8::resolve(&self.thumbs_base, &t.url));
                set(&o, "x", t.x);
                set(&o, "y", t.y);
                set(&o, "w", t.w);
                set(&o, "h", t.h);
                o.into()
            }
            None => JsValue::NULL,
        }
    }
}

impl Engine {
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
        // Before anything is measured, start modest (480p) so the first
        // frame comes fast; the first segment's speed then lifts it.
        let choice = self.abr.choose(ahead, self.start_guess);
        if !self.unsupported[choice] {
            return Some(choice);
        }
        // The pick isn't playable here: nearest usable bandwidth below it.
        let bw = self.variants[choice].bandwidth;
        usable.iter().copied().filter(|&i| self.variants[i].bandwidth <= bw).max_by_key(|&i| self.variants[i].bandwidth).or_else(|| usable.first().copied())
    }
}

/// Where to start playing given a saved position.
#[wasm_bindgen]
pub fn resume_position(saved: f64, duration: f64) -> f64 {
    policy::resume_position(saved, duration)
}

#[wasm_bindgen]
pub fn should_save(position: f64, last_saved: f64, playing: bool) -> bool {
    policy::should_save(position, last_saved, playing)
}

#[wasm_bindgen]
pub fn finished(position: f64, duration: f64) -> bool {
    policy::finished(position, duration)
}

#[wasm_bindgen]
pub fn format_time(seconds: f64) -> String {
    policy::format_time(seconds)
}

/// One step up (`dir` > 0) or down the speed ladder.
#[wasm_bindgen]
pub fn step_speed(current: f64, dir: i32) -> f64 {
    policy::step_speed(current, dir)
}

/// The speed ladder for the menu.
#[wasm_bindgen]
pub fn speeds() -> Vec<f64> {
    policy::SPEEDS.to_vec()
}

#[wasm_bindgen]
pub fn hold_speed() -> f64 {
    policy::HOLD_SPEED
}

#[wasm_bindgen]
pub fn frame_seconds(fps: f64) -> f64 {
    policy::frame_seconds(fps)
}

#[wasm_bindgen]
pub fn estimate_fps(frames: f64, seconds: f64) -> f64 {
    policy::estimate_fps(frames, seconds)
}

/// A-B repeat: the time to jump back to, or -1.
#[wasm_bindgen]
pub fn ab_jump(position: f64, a: f64, b: f64) -> f64 {
    policy::ab_jump(position, a, b).unwrap_or(-1.0)
}

#[wasm_bindgen]
pub fn skip_amount(repeats: u32) -> f64 {
    policy::skip_amount(repeats)
}

/// A video's chapters (from its description, worked out by the server or
/// parsed here from text).
#[wasm_bindgen]
pub struct Chapters {
    list: Vec<chapters::Chapter>,
}

#[wasm_bindgen]
impl Chapters {
    /// From parallel lists of start times and titles.
    #[wasm_bindgen(constructor)]
    pub fn new(starts: Vec<f64>, titles: Vec<String>) -> Chapters {
        let mut list: Vec<chapters::Chapter> = starts.into_iter().zip(titles).map(|(start, title)| chapters::Chapter { start, title }).collect();
        list.sort_by(|a, b| a.start.total_cmp(&b.start));
        Chapters { list }
    }

    /// Parsed from description text.
    pub fn parse(text: &str) -> Chapters {
        Chapters { list: chapters::parse(text) }
    }

    /// Keep only the chapters that fit a video this long.
    pub fn fit(&mut self, duration: f64) {
        self.list = chapters::fit(std::mem::take(&mut self.list), duration);
    }

    pub fn len(&self) -> usize {
        self.list.len()
    }

    pub fn start(&self, index: usize) -> f64 {
        self.list.get(index).map_or(0.0, |c| c.start)
    }

    pub fn title(&self, index: usize) -> String {
        self.list.get(index).map(|c| c.title.clone()).unwrap_or_default()
    }

    /// Chapter playing at `time`, or -1.
    pub fn at(&self, time: f64) -> i32 {
        chapters::at(&self.list, time).map_or(-1, |i| i as i32)
    }

    /// Start of the next chapter, or -1.
    pub fn next_start(&self, time: f64) -> f64 {
        chapters::next_start(&self.list, time).unwrap_or(-1.0)
    }

    /// Start of this chapter (or the previous one near its start), or -1.
    pub fn previous_start(&self, time: f64) -> f64 {
        chapters::previous_start(&self.list, time).unwrap_or(-1.0)
    }
}

/// Background music queue and volume rules (shared with the apps).
#[wasm_bindgen]
pub struct Music {
    queue: music::MusicQueue,
}

#[wasm_bindgen]
impl Music {
    #[wasm_bindgen(constructor)]
    pub fn new(count: usize, seed: f64) -> Music {
        Music { queue: music::MusicQueue::new(count, seed as u64) }
    }

    /// Next track index, or -1 with no tracks.
    pub fn next(&mut self) -> i32 {
        self.queue.next().map(|i| i as i32).unwrap_or(-1)
    }

    pub fn start_at(&mut self, index: usize) {
        self.queue.start_at(index);
    }

    pub fn normal_volume() -> f64 {
        music::NORMAL_VOLUME
    }

    pub fn duck_volume() -> f64 {
        music::DUCK_VOLUME
    }

    pub fn fade_seconds() -> f64 {
        music::FADE_SECONDS
    }

    pub fn fade_volume(from: f64, to: f64, t: f64) -> f64 {
        music::fade_volume(from, to, t)
    }
}
