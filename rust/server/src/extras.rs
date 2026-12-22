//! Per-video extras (port of the server): seek-preview sprite sheets
//! + WebVTT, auto captions (local Whisper in Rust, see localai.rs), and the
//! caption-aware playlists AVPlayer needs. Jobs run in the background off a
//! finished HLS rendition.

use crate::app::{App, AppRef};
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::media_files::{exists, ffmpeg_bin, ffprobe_bin, run_out};
use crate::serve::{file_reply, hls_access};
use crate::video;
use serde_json::{Value, json};
use std::process::Stdio;
use tokio::process::Command;

const COLS: i64 = 10;
const ROWS: i64 = 10;
const TILE_W: i64 = 160;
const MAX_TILES: i64 = COLS * ROWS;
const JOB_STALE: i64 = 30 * 60;

fn source_playlist(app: &App, id: i64, item: &Value) -> Option<String> {
    let seed = video::digest_seed(id, item);
    ["360p", "480p", "720p", "144p", "1080p", "original"].iter().map(|q| video::variant_dir(app, id, q, &seed)).find(|d| video::variant_ready(d)).map(|d| format!("{d}/playlist.m3u8"))
}

async fn probe_duration(path: &str) -> Option<f64> {
    let mut c = Command::new(ffprobe_bin());
    c.args(["-v", "error", "-allowed_extensions", "ALL", "-show_entries", "format=duration", "-of", "csv=p=0"]).arg(path);
    run_out(c).await?.lines().next()?.trim().parse::<f64>().ok().filter(|d| *d > 0.0)
}

fn mtime(path: &str) -> Option<i64> {
    crate::util::blocking(|| std::fs::metadata(path).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64))
}

fn claim(marker: &str) -> bool {
    if mtime(marker).is_some_and(|t| crate::util::now() - t < JOB_STALE) {
        return false;
    }
    crate::util::blocking(|| {
        if let Some(d) = std::path::Path::new(marker).parent() {
            let _ = std::fs::create_dir_all(d);
        }
        let _ = std::fs::remove_file(marker);
        std::fs::OpenOptions::new().write(true).create_new(true).open(marker).map(|mut f| {
            use std::io::Write;
            let _ = f.write_all(crate::util::now().to_string().as_bytes());
        }).is_ok()
    })
}

struct Paths {
    dir: String,
}
impl Paths {
    fn new(app: &App, id: i64, item: &Value) -> Self {
        Paths { dir: video::extras_dir(app, id, &video::digest_seed(id, item)) }
    }
    fn f(&self, name: &str) -> String {
        format!("{}/{name}", self.dir)
    }
}

fn vtt_time(s: f64) -> String {
    let h = (s / 3600.0).floor();
    let m = ((s % 3600.0) / 60.0).floor();
    format!("{:02}:{:02}:{:06.3}", h as i64, m as i64, s % 60.0)
}

fn write_sprite_vtt(path: &str, duration: f64, interval: i64, tile_h: i64) {
    let mut lines = vec!["WEBVTT".to_string(), String::new()];
    let tiles = MAX_TILES.min(((duration / interval as f64).ceil() as i64).max(1));
    for i in 0..tiles {
        let start = (i * interval) as f64;
        let end = duration.min(start + interval as f64);
        if end <= start {
            break;
        }
        lines.push(format!("{} --> {}", vtt_time(start), vtt_time(end)));
        lines.push(format!("sprite.jpg#xywh={},{},{TILE_W},{tile_h}", (i % COLS) * TILE_W, (i / COLS) * tile_h));
        lines.push(String::new());
    }
    let _ = crate::util::blocking(|| std::fs::write(path, lines.join("\n")));
}

/// Videos whose sprite job is being set up (finding a rendition, probing
/// it): the probe reads the video off a USB disk and can take seconds, so
/// it runs in the background and the player gets "pending" at once.
static SPRITE_STARTING: std::sync::LazyLock<std::sync::Mutex<std::collections::HashSet<i64>>> = std::sync::LazyLock::new(Default::default);

async fn ensure_sprite(app: &AppRef, id: i64, item: &Value) -> &'static str {
    let p = Paths::new(app, id, item);
    if exists(&p.f("sprite.jpg")) && exists(&p.f("sprite.vtt")) {
        return "ready";
    }
    if !SPRITE_STARTING.lock().unwrap_or_else(|e| e.into_inner()).insert(id) {
        return "pending";
    }
    let (app, item) = (app.clone(), item.clone());
    tokio::spawn(async move {
        start_sprite(&app, id, &item, &p).await;
        SPRITE_STARTING.lock().unwrap_or_else(|e| e.into_inner()).remove(&id);
    });
    "pending"
}

/// Probe a finished rendition and start the sprite ffmpeg (detached; its
/// `sprite.pending` marker keeps other requests from starting another).
async fn start_sprite(app: &App, id: i64, item: &Value, p: &Paths) {
    let Some(src) = crate::util::blocking(|| source_playlist(app, id, item)) else { return };
    let Some(duration) = probe_duration(&src).await else { return };
    if !claim(&p.f("sprite.pending")) {
        return;
    }
    let interval = 1.max((duration / MAX_TILES as f64).ceil() as i64);
    let _ = crate::util::blocking(|| std::fs::write(p.f("sprite.meta"), format!("{interval}\n{duration:.3}\n")));
    let mut c = Command::new("nice");
    c.args(["-n", "15", "ionice", "-c2", "-n6"]).arg(ffmpeg_bin()).arg("-threads").arg(crate::video::ffmpeg_threads(true)).args(["-nostdin", "-v", "error", "-allowed_extensions", "ALL", "-skip_frame", "nokey", "-i"]).arg(&src);
    c.arg("-vf").arg(format!("fps=1/{interval},scale={TILE_W}:-2,tile={COLS}x{ROWS}")).args(["-frames:v", "1", "-q:v", "6"]).arg(p.f("sprite.jpg")).arg("-y");
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    let marker = p.f("sprite.pending");
    if let Ok(mut child) = c.spawn() {
        let _ = child.wait().await;
    }
    let _ = tokio::fs::remove_file(marker).await;
}

async fn finalize_sprite_vtt(app: &App, id: i64, item: &Value) {
    let p = Paths::new(app, id, item);
    let (sheet, vtt) = (p.f("sprite.jpg"), p.f("sprite.vtt"));
    if exists(&vtt) || !exists(&sheet) {
        return;
    }
    let Ok(meta) = crate::util::blocking(|| std::fs::read_to_string(p.f("sprite.meta"))) else { return };
    let mut it = meta.split_whitespace();
    let (Some(interval), Some(duration)) = (it.next().and_then(|v| v.parse::<i64>().ok()), it.next().and_then(|v| v.parse::<f64>().ok())) else { return };
    if let Some((_, h)) = video::probe_dims(&sheet).await.filter(|d| d.1 > 0) {
        write_sprite_vtt(&vtt, duration, interval, h / ROWS);
    }
}

/// The folder of a video's extras (sprite, scenes, captions).
pub(crate) fn sprite_dir(app: &App, id: i64, item: &Value) -> String {
    Paths::new(app, id, item).dir
}

/// English captions translated from another language (on request).
pub(crate) fn translated_vtt_path(app: &App, id: i64, item: &Value) -> String {
    Paths::new(app, id, item).f("captions.en-x.vtt")
}

pub(crate) fn captions_ready(app: &App, id: i64, item: &Value) -> bool {
    exists(&Paths::new(app, id, item).f("captions.vtt"))
}

/// Where a video's captions live: `captions.vtt`, `captions.lang` (the
/// spoken language's code) and `captions.none` (why there are none:
/// "too_long", "no_speech"; empty = the old whisper.cpp run failed).
pub(crate) struct CaptionPaths {
    pub vtt: String,
    none: String,
    lang: String,
    /// Who made them: "whisper", "youtube" (written), "youtube-auto".
    src: String,
    dir: String,
}

impl CaptionPaths {
    /// The language code saved with the captions.
    pub fn language(&self) -> Option<String> {
        crate::util::blocking(|| std::fs::read_to_string(&self.lang)).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty() && s.len() <= 8)
    }
    pub fn set_source(&self, src: &str) {
        let _ = std::fs::write(&self.src, src);
    }
    /// Written by people (YouTube's own captions), not speech recognition.
    pub fn written(&self) -> bool {
        crate::util::blocking(|| std::fs::read_to_string(&self.src)).is_ok_and(|s| s.trim() == crate::ytcaptions::SRC_WRITTEN)
    }
    pub fn mark_none(&self, why: &str) {
        let _ = std::fs::create_dir_all(&self.dir);
        let _ = std::fs::write(&self.none, why);
    }
    pub fn write(&self, vtt: &str, lang: &str) {
        let _ = std::fs::create_dir_all(&self.dir);
        let tmp = format!("{}.tmp", self.vtt);
        if std::fs::write(&tmp, vtt).is_ok() && std::fs::rename(&tmp, &self.vtt).is_ok() {
            let _ = std::fs::write(&self.lang, lang);
            let _ = std::fs::remove_file(&self.none);
            crate::ramcache::forget(&self.vtt);
        }
    }
}

pub(crate) fn caption_paths(app: &App, id: i64, item: &Value) -> CaptionPaths {
    let p = Paths::new(app, id, item);
    CaptionPaths { vtt: p.f("captions.vtt"), none: p.f("captions.none"), lang: p.f("captions.lang"), src: p.f("captions.src"), dir: p.dir }
}

/// Cues of an existing WebVTT file (None if missing or empty).
pub(crate) fn read_vtt(path: &str) -> Option<Vec<nyxframe_ml::whisper::Segment>> {
    let text = std::fs::read_to_string(path).ok()?;
    let secs = |t: &str| -> Option<f64> {
        let parts: Vec<&str> = t.trim().split(':').collect();
        let (h, m, s) = match parts.as_slice() {
            [h, m, s] => (h.parse::<f64>().ok()?, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
            [m, s] => (0.0, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
            _ => return None,
        };
        Some(h * 3600.0 + m * 60.0 + s)
    };
    let mut out = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let Some((a, b)) = l.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (secs(a), secs(b.split_whitespace().next().unwrap_or(""))) else { continue };
        let mut words = Vec::new();
        while let Some(t) = lines.peek().filter(|t| !t.trim().is_empty()) {
            words.push(t.trim().to_string());
            lines.next();
        }
        if !words.is_empty() {
            out.push(nyxframe_ml::whisper::Segment { start, end, text: words.join(" ") });
        }
    }
    (!out.is_empty()).then_some(out)
}

/// "ready", "pending" (queued for the local captioner) or "unavailable".
async fn ensure_captions(app: &App, id: i64, item: &Value) -> &'static str {
    let p = caption_paths(app, id, item);
    if exists(&p.vtt) {
        return "ready";
    }
    if exists(&p.none) {
        // A real reason (too long, no speech) stands; an empty marker is
        // an old whisper.cpp failure (the binary was never in the image):
        // try again with the Rust captioner.
        let why = crate::util::blocking(|| std::fs::read_to_string(&p.none)).unwrap_or_default();
        if !why.trim().is_empty() || !crate::localai::enabled() {
            return "unavailable";
        }
        let _ = crate::util::blocking(|| std::fs::remove_file(&p.none));
    }
    if !crate::localai::enabled() {
        return "unavailable";
    }
    crate::localai::want_captions(id);
    "pending"
}

/// Captions menu label: "English (auto)", "Japanese (auto)"; written
/// captions (YouTube's own) without "(auto)". Also says which it is.
fn caption_label(app: &App, id: i64, item: &Value) -> (String, String, bool) {
    let p = caption_paths(app, id, item);
    let code = p.language().unwrap_or_else(|| "en".into());
    let name = nyxframe_ml::whisper::language_name(&code);
    if p.written() { (name.to_string(), code, false) } else { (format!("{name} (auto)"), code, true) }
}

fn qs(req: &Req) -> String {
    req.q("access").map(|a| format!("?access={a}")).unwrap_or_default()
}

fn cc(public: bool) -> String {
    if public { "public, max-age=604800, immutable".into() } else { "private, max-age=604800".into() }
}

fn mid(req: &Req) -> R<i64> {
    req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))
}

pub async fn playback_extras(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    let (item, _) = hls_access(&req, id).await?;
    let app = req.app.clone();
    // The file checks (USB drive) and the description (database) don't
    // wait on each other. ensure_sprite says "ready" only when both sprite
    // files are there (it was checked a second time here before).
    let files = async {
        finalize_sprite_vtt(&app, id, &item).await;
        tokio::join!(ensure_sprite(&app, id, &item), ensure_captions(&app, id, &item))
    };
    let own_p = [id.into()];
    let own_q = app.db.opt("SELECT description FROM media_items WHERE id=$1", &own_p);
    let ((sprite, captions), own_row) = tokio::join!(files, own_q);
    let p = Paths::new(&app, id, &item);
    let q = qs(&req);
    let mut s = json!({ "status": sprite });
    if sprite == "ready" {
        s["sheet_url"] = json!(format!("/api/media/{id}/sprite.jpg{q}"));
        s["vtt_url"] = json!(format!("/api/media/{id}/sprite.vtt{q}"));
    }
    let (label, code, auto) = caption_label(&app, id, &item);
    let mut c = json!({ "status": captions, "language": code, "label": label, "auto_generated": auto });
    if captions == "ready" {
        c["vtt_url"] = json!(format!("/api/media/{id}/captions/en.vtt{q}"));
    }
    let own = own_row.and_then(|r| r.s("description")).unwrap_or_default();
    // Nocturne extras: replay heatmap, crowd moments, scene strip.
    let scenes_dir = (sprite == "ready").then(|| p.dir.clone());
    let scenes_task = async move {
        match scenes_dir {
            Some(d) => tokio::task::spawn_blocking(move || crate::nocturne::scenes::load(&d)).await.ok().flatten(),
            None => None,
        }
    };
    let ((mut chapters, heat, moments, scenes, end_cards), (auto_chapters, audio, skips, sponsor, series, translation)) = tokio::join!(
        async { tokio::join!(crate::external_comments::chapters(&app, id, &own), crate::nocturne::heat::load(&app, id), crate::nocturne::moments::load(&app, id), scenes_task, crate::endcards::load(&app, id)) },
        // Watching (watch/): loudness + silences, skip intro/credits,
        // SponsorBlock, series, auto chapters, translated captions.
        async {
            tokio::join!(
                crate::watch::chapters::load(&app, id),
                crate::watch::audio::load(&app, id),
                crate::watch::skips::load(&app, id),
                crate::watch::sponsor::load(&app, id),
                crate::watch::series::for_media(&app, id),
                crate::watch::transcript::translation_info(&app, id, &item, &q)
            )
        }
    );
    let auto = chapters.is_empty() && !auto_chapters.is_empty();
    if auto {
        chapters = auto_chapters;
    }
    Ok(Reply::ok(json!({
        "sprite": s, "captions": c, "chapters": chapters, "chapters_auto": auto, "heat": heat, "moments": moments, "scenes": scenes, "end_cards": end_cards,
        "audio": audio, "skips": skips, "sponsor": sponsor, "series": series, "translation": translation,
        "transcript_url": (captions == "ready").then(|| format!("/api/media/{id}/transcript{q}")),
        "audio_only_url": format!("/api/media/{id}/hls/audio/playlist.m3u8{q}"),
    })))
}

pub async fn sprite_sheet(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    let (item, public) = hls_access(&req, id).await?;
    let path = Paths::new(&req.app, id, &item).f("sprite.jpg");
    if !crate::ramcache::has(&path) && !exists(&path) {
        return Err(Reply::err(404, "No preview sprite for this video yet."));
    }
    file_reply(&req, &path, "image/jpeg", &[("Cache-Control", cc(public))], false).await
}

pub async fn sprite_vtt(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    let (item, public) = hls_access(&req, id).await?;
    finalize_sprite_vtt(&req.app, id, &item).await;
    let path = Paths::new(&req.app, id, &item).f("sprite.vtt");
    if !crate::ramcache::has(&path) && !exists(&path) {
        return Err(Reply::err(404, "No preview sprite for this video yet."));
    }
    file_reply(&req, &path, "text/vtt; charset=utf-8", &[("Cache-Control", cc(public))], false).await
}

pub async fn captions(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    let (item, public) = hls_access(&req, id).await?;
    let path = Paths::new(&req.app, id, &item).f("captions.vtt");
    if !crate::ramcache::has(&path) && !exists(&path) {
        return Err(Reply::err(404, "No captions for this video."));
    }
    file_reply(&req, &path, "text/vtt; charset=utf-8", &[("Cache-Control", cc(public))], false).await
}

pub async fn captions_playlist(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    let (item, public) = hls_access(&req, id).await?;
    let app = req.app.clone();
    if !captions_ready(&app, id, &item) {
        return Err(Reply::err(404, "No captions for this video."));
    }
    let duration = match source_playlist(&app, id, &item) {
        Some(s) => probe_duration(&s).await.unwrap_or(3600.0),
        None => 3600.0,
    };
    let q = qs(&req);
    let lines = [
        "#EXTM3U".to_string(),
        "#EXT-X-VERSION:3".into(),
        "#EXT-X-PLAYLIST-TYPE:VOD".into(),
        format!("#EXT-X-TARGETDURATION:{}", duration.ceil() as i64),
        "#EXT-X-MEDIA-SEQUENCE:0".into(),
        format!("#EXTINF:{duration:.3},"),
        format!("/api/media/{id}/captions/en.vtt{q}"),
        "#EXT-X-ENDLIST".into(),
    ];
    Ok(Reply::text(200, lines.join("\n") + "\n", "application/vnd.apple.mpegurl").header("Cache-Control", if public { "public, max-age=3600" } else { "no-cache" }))
}

/// The `#EXT-X-MEDIA` subtitles line (name + language from the captions).
pub(crate) fn subtitles_media(app: &App, id: i64, item: &Value, q: &str) -> String {
    let (label, code, _) = caption_label(app, id, item);
    format!("#EXT-X-MEDIA:TYPE=SUBTITLES,GROUP-ID=\"subs\",NAME=\"{label}\",LANGUAGE=\"{code}\",DEFAULT=NO,AUTOSELECT=YES,FORCED=NO,URI=\"/api/media/{id}/captions/subs.m3u8{q}\"")
}

pub async fn quality_master(req: Req) -> R<Reply> {
    let id = mid(&req)?;
    crate::squeeze::refuse_play(id)?;
    let (item, public) = hls_access(&req, id).await?;
    let quality = req.p("quality");
    let quality = if quality.is_empty() { "original".to_string() } else { video::normalize_quality(Some(&quality)) };
    let q = qs(&req);
    let has = captions_ready(&req.app, id, &item);
    let info = video::source_info(&req.app, id, &item).await;
    // The rung that really plays: a size the source doesn't exceed is the
    // stream copy (its playlist redirects there anyway).
    let base = video::hevc_base(&quality).unwrap_or(&quality).to_string();
    let plays = if base != "original" && info.is_some_and(|i| video::upscale_or_same(&base, &i)) { "original".to_string() } else { base.clone() };
    // Apple players get the HEVC rung of that size when the warmer has made
    // it (same picture at ~60% of the bandwidth); never encoded on request.
    let seed = video::digest_seed(id, &item);
    let hevc = format!("{plays}-hevc");
    let use_hevc = plays != "original"
        && crate::serve::apple_player(&req)
        && crate::serve::hevc_enabled()
        && video::hevc_base(&hevc).is_some()
        && video::variant_ready(&video::variant_dir(&req.app, id, &hevc, &seed));
    let variant = if use_hevc { hevc.clone() } else { plays.clone() };
    let profile = video::profile(&variant);
    // BANDWIDTH as the full master states it, so AVPlayer's buffer sizing
    // matches; RESOLUTION + FRAME-RATE let Apple TV switch the TV's mode
    // (frame-rate matching) before the first frame.
    let bandwidth = match (&profile, info) {
        (Some(p), Some(i)) => ((p.peak_bps as f64 * video::px_ratio(i.width, i.height, p).min(1.0)) as i64 + 192_000).max(64_000),
        (Some(p), None) => p.peak_bps + 192_000,
        (None, Some(i)) if i.bitrate > 0 => i.bitrate,
        _ => 8_000_000,
    };
    let mut attrs = format!("BANDWIDTH={bandwidth}");
    if let Some(i) = info {
        let (w, h) = profile.as_ref().map(|p| video::out_dims(i.width, i.height, p)).unwrap_or((i.width, i.height));
        attrs.push_str(&format!(",RESOLUTION={w}x{h}"));
        if let Some(fr) = video::rung_frame_rate(&variant, &i) {
            attrs.push_str(&format!(",FRAME-RATE={fr}"));
        }
    }
    if use_hevc {
        if let Some(c) = video::hevc_codecs(&hevc) {
            attrs.push_str(&format!(",CODECS=\"{c}\""));
        }
    }
    let mut lines = vec!["#EXTM3U".to_string(), "#EXT-X-VERSION:6".into(), "#EXT-X-INDEPENDENT-SEGMENTS".into()];
    if has {
        lines.push(subtitles_media(&req.app, id, &item, &q));
        attrs.push_str(",SUBTITLES=\"subs\"");
    }
    lines.push(format!("#EXT-X-STREAM-INF:{attrs}"));
    lines.push(crate::serve::variant_url(id, &variant, &q));
    // Scrub previews: keyframes of the H.264 rendition, once it has segments.
    if let Some((rung, _)) = crate::serve::iframe_rung(&req.app, id, &item, &plays, info).await {
        let mut iattrs = format!("BANDWIDTH={}", (bandwidth / 8).max(32_000));
        if let Some(i) = info {
            let (w, h) = video::profile(&rung).map(|p| video::out_dims(i.width, i.height, &p)).unwrap_or((i.width, i.height));
            iattrs.push_str(&format!(",RESOLUTION={w}x{h}"));
        }
        lines.push(format!("#EXT-X-I-FRAME-STREAM-INF:{iattrs},URI=\"/api/media/{id}/hls/{rung}/iframes.m3u8{q}\""));
    }
    // Differs by player (HEVC) and grows (captions, I-frames): short-lived,
    // never in a shared cache when it names an HEVC rung.
    let cache = if use_hevc { "private, max-age=60" } else if public { "public, max-age=60" } else { "no-cache" };
    Ok(Reply::text(200, lines.join("\n") + "\n", "application/vnd.apple.mpegurl").header("Cache-Control", cache).header("Vary", "User-Agent"))
}
