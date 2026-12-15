//! Local AI, all in Rust (crate `nyxframe-ml`: candle on the CPU). Nothing
//! leaves the machine and no other program is needed.
//!
//! * **Auto captions + transcripts** (`auto_captions` job): Whisper turns a
//!   video's speech into timed WebVTT captions (the player's CC button,
//!   AVPlayer's subtitle track) and a transcript, so `/search` also finds
//!   what is *said* in videos. Videos opened by someone go first, then the
//!   newest without one. Replaces the old whisper.cpp subprocess (never
//!   installed in the image, so every attempt ended "unavailable").
//! * **Search by meaning** (`clip_embeddings` job + `GET /api/search/meaning`):
//!   CLIP embeds every picture and video poster; a typed phrase is embedded
//!   the same way and the nearest posts come back ("rainy neon street"
//!   finds one with no such words in its title). The same vectors add
//!   look-alike neighbours to "More like this".
//!
//! Models download once into `<drive>/_models/` (~900 MB in total). One
//! model runs at a time (`ML_LOCK`), on niced threads, and is dropped after
//! 10 idle minutes, so idle RAM stays where it was.
//!
//! Settings: `GALLERY_LOCAL_AI=false` turns it all off; `GALLERY_ML_THREADS`
//! (default 3, nice 15 + SCHED_IDLE); `GALLERY_CAPTION_MAX_MINUTES` (default 90);
//! `GALLERY_CAPTION_BACKLOG_REST` (default 1: after an old video, rest as long
//! as it took);
//! `GALLERY_ML_MAX_LOAD` (default 6, the 1-minute load above which jobs wait).

use crate::app::{App, AppRef};
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use nyxframe_ml as ml;
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, RwLock};
use std::time::{Duration, Instant};

const WHISPER_NAME: &str = "whisper-base";
const CLIP_NAME: &str = "clip-vit-b32";
/// Audio is decoded and transcribed this many seconds at a time (bounded RAM).
const BLOCK_SECS: f64 = 300.0;
const IDLE_UNLOAD: Duration = Duration::from_secs(600);

fn env_on(k: &str, default: bool) -> bool {
    std::env::var(k).map(|v| !matches!(v.to_lowercase().as_str(), "false" | "0" | "no" | "off")).unwrap_or(default)
}

fn env_num(k: &str, d: f64) -> f64 {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

pub fn enabled() -> bool {
    env_on("GALLERY_LOCAL_AI", true)
}

/// Starts the niced inference thread pool (once, at startup).
pub fn init() {
    if enabled() {
        ml::init_threads(env_num("GALLERY_ML_THREADS", 3.0) as usize);
    }
}

/// One model in memory at a time.
static ML_LOCK: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

fn busy() -> bool {
    let load = std::fs::read_to_string("/proc/loadavg").ok().and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok());
    load.is_some_and(|l| l > env_num("GALLERY_ML_MAX_LOAD", 6.0)) || crate::jobs::io_stalled()
}

// ---- model files -----------------------------------------------------------------------------------
/// `<drive>/_models`: wherever models already are, else the drive with the
/// most room (`GALLERY_MODELS_DIR` overrides).
fn models_root() -> String {
    if let Ok(d) = std::env::var("GALLERY_MODELS_DIR") {
        return d;
    }
    crate::storage::roots()
        .into_iter()
        .map(|r| format!("{r}/_models"))
        .find(|d| Path::new(d).is_dir())
        .unwrap_or_else(|| format!("{}/_models", crate::storage::pick_root()))
}

fn model_dir(name: &str) -> PathBuf {
    Path::new(&models_root()).join(name)
}

fn model_ready(name: &str, files: ml::ModelFiles) -> bool {
    let d = model_dir(name);
    files.iter().all(|(f, _)| std::fs::metadata(d.join(f)).is_ok_and(|m| m.len() > 0))
}

static DOWNLOADING: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

/// Downloads whatever files of a model are missing (one model at a time,
/// `.part` then rename). Ok(dir) once every file is there.
async fn ensure_model(name: &str, files: ml::ModelFiles) -> Result<PathBuf, String> {
    let dir = model_dir(name);
    if model_ready(name, files) {
        return Ok(dir);
    }
    let _g = DOWNLOADING.lock().await;
    tokio::fs::create_dir_all(&dir).await.map_err(|e| format!("{}: {e}", dir.display()))?;
    // Big files, slow links: no overall timeout, only a stall timeout.
    let client = reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(90)).user_agent("nyxframe-ml/1.0").build().map_err(|e| e.to_string())?;
    for (file, urls) in files {
        let path = dir.join(file);
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > 0) {
            continue;
        }
        let mut last = String::from("no URL");
        let mut done = false;
        for url in urls.iter() {
            match download(&client, url, &path).await {
                Ok(n) => {
                    println!("[nyxframe] local ai: downloaded {name}/{file} ({n} bytes)");
                    done = true;
                    break;
                }
                Err(e) => last = format!("{url}: {e}"),
            }
        }
        if !done {
            return Err(format!("{name}/{file}: {last}"));
        }
    }
    crate::storage::invalidate();
    Ok(dir)
}

async fn download(client: &reqwest::Client, url: &str, to: &Path) -> Result<u64, String> {
    use futures_util::StreamExt;
    use tokio::io::AsyncWriteExt;
    let resp = client.get(url).send().await.map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let part = to.with_extension("part");
    let mut f = tokio::fs::File::create(&part).await.map_err(|e| e.to_string())?;
    let mut n = 0u64;
    let mut body = resp.bytes_stream();
    while let Some(chunk) = body.next().await {
        let chunk = chunk.map_err(|e| e.to_string())?;
        n += chunk.len() as u64;
        f.write_all(&chunk).await.map_err(|e| e.to_string())?;
    }
    f.flush().await.map_err(|e| e.to_string())?;
    drop(f);
    if n == 0 {
        let _ = tokio::fs::remove_file(&part).await;
        return Err("empty download".into());
    }
    tokio::fs::rename(&part, to).await.map_err(|e| e.to_string())?;
    Ok(n)
}

// ---- loaded models -----------------------------------------------------------------------------
static WHISPER: Mutex<Option<(Instant, ml::whisper::Whisper)>> = Mutex::new(None);
static CLIP_TEXT: Mutex<Option<(Instant, Arc<ml::clip::ClipText>)>> = Mutex::new(None);

/// Drops models nobody used for 10 minutes (their RAM goes back).
fn unload_idle() {
    let mut w = WHISPER.lock().unwrap_or_else(|e| e.into_inner());
    if w.as_ref().is_some_and(|(t, _)| t.elapsed() > IDLE_UNLOAD) {
        *w = None;
    }
    drop(w);
    let mut c = CLIP_TEXT.lock().unwrap_or_else(|e| e.into_inner());
    if c.as_ref().is_some_and(|(t, _)| t.elapsed() > IDLE_UNLOAD) {
        *c = None;
    }
}

// ---- captions + transcripts ------------------------------------------------------------------------
/// Videos someone opened that have no captions yet (served first).
static WANTED: Mutex<VecDeque<i64>> = Mutex::new(VecDeque::new());
/// When the next backlog video may start (see captions_sweep).
static NEXT_BACKLOG: Mutex<Option<Instant>> = Mutex::new(None);

/// Videos someone asked to have translated to English (on request only:
/// Whisper's translate task costs as much as the captions did).
static TRANSLATE: Mutex<VecDeque<i64>> = Mutex::new(VecDeque::new());

/// Queues an English translation of a video's speech; false when the queue is full.
pub fn want_translation(id: i64) -> bool {
    let mut q = TRANSLATE.lock().unwrap_or_else(|e| e.into_inner());
    if q.contains(&id) {
        return true;
    }
    if q.len() >= 50 {
        return false;
    }
    q.push_back(id);
    true
}

pub fn translation_queued(id: i64) -> bool {
    TRANSLATE.lock().unwrap_or_else(|e| e.into_inner()).contains(&id)
}

/// Puts a video at the front of the captioning queue (playback extras).
pub fn want_captions(id: i64) {
    let mut q = WANTED.lock().unwrap_or_else(|e| e.into_inner());
    if !q.contains(&id) && q.len() < 500 {
        q.push_back(id);
    }
}

const MEDIA_COLS: &str = "id, user_id, storage_path, mime_type, original_filename, file_size, media_kind, updated_at, created_at, content_sha256, video_codecs, youtube_video_id";

/// Job: captions one video per pass (every 2 minutes while there is work).
pub async fn captions_sweep(app: AppRef) -> Option<Value> {
    unload_idle();
    if !enabled() || busy() || !app.db.table_exists("media_transcripts").await {
        return None;
    }
    let next = WANTED.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
    // Translations someone is waiting for come right after opened videos.
    if next.is_none() {
        let queued = TRANSLATE.lock().unwrap_or_else(|e| e.into_inner()).pop_front();
        if let Some(id) = queued {
            let t0 = Instant::now();
            let r = translate_video(&app, id).await;
            let status = if r.is_ok() { "done" } else { "failed" };
            let _ = app.db.exec("UPDATE media_transcripts SET translation_status=$2, translated_at=now() WHERE media_id=$1", &[id.into(), status.into()]).await;
            return Some(json!({ "media_id": id, "translate": true, "seconds": t0.elapsed().as_secs(), "result": r.unwrap_or_else(|e| json!({ "error": e })) }));
        }
    }
    let backlog = next.is_none();
    if backlog && NEXT_BACKLOG.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| Instant::now() < t) {
        return None;
    }
    let id = match next {
        Some(id) => id,
        None => app
            .db
            .opt(
                "SELECT m.id FROM media_items m LEFT JOIN media_transcripts t ON t.media_id = m.id \
                 WHERE m.media_kind='video' AND m.deleted_at IS NULL AND (t.media_id IS NULL OR (t.status='failed' AND t.created_at < now() - interval '7 days')) \
                 ORDER BY (COALESCE(m.youtube_video_id, '') <> '') DESC, m.id DESC LIMIT 1",
                &[],
            )
            .await?
            .i("id")?,
    };
    let t0 = Instant::now();
    let r = caption_video(&app, id, backlog).await;
    let secs = t0.elapsed().as_secs_f64();
    if backlog {
        // YouTube-sourced videos go first (their captions are one quick
        // request, no Whisper). Old videos nobody asked for: rest as long as the work took (times
        // GALLERY_CAPTION_BACKLOG_REST, default 1) so the catch-up never
        // holds the CPU for days on end. Opened videos skip the wait.
        let rest = (secs * env_num("GALLERY_CAPTION_BACKLOG_REST", 1.0)).clamp(0.0, 6.0 * 3600.0);
        *NEXT_BACKLOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now() + Duration::from_secs_f64(rest));
    }
    match r {
        Ok(v) => Some(json!({ "media_id": id, "seconds": secs.round(), "result": v })),
        Err(e) => {
            println!("[nyxframe] auto captions: post {id}: {e}");
            let _ = app
                .db
                .exec(
                    "INSERT INTO media_transcripts (media_id, status, model, seconds_taken) VALUES ($1, 'failed', $2, $3) \
                     ON CONFLICT (media_id) DO UPDATE SET status='failed', created_at=now(), seconds_taken=EXCLUDED.seconds_taken",
                    &[id.into(), WHISPER_NAME.into(), secs.into()],
                )
                .await;
            Some(json!({ "media_id": id, "error": e }))
        }
    }
}

async fn save_transcript(app: &App, id: i64, status: &str, lang: Option<&str>, segments: &[ml::whisper::Segment], secs: f64) {
    save_transcript_by(app, id, status, lang, segments, secs, WHISPER_NAME).await
}

/// The saved transcript, made by Whisper or taken from YouTube.
async fn save_transcript_by(app: &App, id: i64, status: &str, lang: Option<&str>, segments: &[ml::whisper::Segment], secs: f64, model: &str) {
    let text: String = segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ");
    let segs: Vec<Value> = segments.iter().map(|s| json!({ "start": (s.start * 100.0).round() / 100.0, "end": (s.end * 100.0).round() / 100.0, "text": s.text })).collect();
    let _ = app
        .db
        .exec(
            "INSERT INTO media_transcripts (media_id, status, language, text, segments, model, seconds_taken) VALUES ($1, $2, $3, $4, $5, $6, $7) \
             ON CONFLICT (media_id) DO UPDATE SET status=EXCLUDED.status, language=EXCLUDED.language, text=EXCLUDED.text, segments=EXCLUDED.segments, \
             model=EXCLUDED.model, seconds_taken=EXCLUDED.seconds_taken, created_at=now()",
            &[id.into(), status.into(), lang.map(str::to_string).into(), text.into(), P::Json(Value::Array(segs)), model.into(), secs.into()],
        )
        .await;
}

/// 16 kHz mono f32 PCM of `len` seconds from `start` (ffmpeg, niced).
async fn decode_pcm(src: &str, start: f64, len: f64) -> Option<Vec<f32>> {
    let mut c = tokio::process::Command::new("nice");
    c.args(["-n", "15"]).arg(crate::media_files::ffmpeg_bin()).args(["-nostdin", "-v", "error", "-ss"]).arg(format!("{start:.3}")).arg("-t").arg(format!("{len:.3}"));
    c.arg("-i").arg(src).args(["-vn", "-ac", "1", "-ar", "16000", "-f", "f32le", "-"]);
    c.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
    let out = c.output().await.ok()?;
    Some(ml::from_bytes(&out.stdout))
}

/// The loudest 30 s of a block (for language detection).
fn loudest_window(pcm: &[f32]) -> &[f32] {
    const W: usize = 30 * 16_000;
    if pcm.len() <= W {
        return pcm;
    }
    let mut best = (0usize, 0f32);
    let mut i = 0;
    while i + W <= pcm.len() {
        let e = pcm[i..i + W].iter().step_by(8).map(|x| x * x).sum::<f32>();
        if e > best.1 {
            best = (i, e);
        }
        i += W / 2;
    }
    &pcm[best.0..best.0 + W]
}

/// A finished transcript's cues and language (saved by an earlier run).
async fn saved_transcript(app: &App, id: i64) -> Option<(Vec<ml::whisper::Segment>, String, String)> {
    let r = app.db.opt("SELECT language, segments, model FROM media_transcripts WHERE media_id=$1 AND status='done'", &[id.into()]).await?;
    let segs: Vec<ml::whisper::Segment> = r["segments"]
        .as_array()?
        .iter()
        .filter_map(|c| Some(ml::whisper::Segment { start: c["start"].as_f64()?, end: c["end"].as_f64()?, text: c["text"].as_str()?.to_string() }))
        .collect();
    (!segs.is_empty()).then(|| (segs, r.s("language").unwrap_or_else(|| "en".into()), r.s("model").unwrap_or_default()))
}

/// Captions for one video, made once and kept for every viewer: the file
/// already there; else the saved transcript (the file was lost: no new
/// run); else YouTube's own captions for an imported video; else Whisper.
/// `backlog`: nobody is watching it, so a YouTube hiccup waits for a later
/// pass instead of falling back to Whisper.
async fn caption_video(app: &App, id: i64, backlog: bool) -> Result<Value, String> {
    let item = app.db.opt(&format!("SELECT {MEDIA_COLS} FROM media_items WHERE id=$1 AND deleted_at IS NULL"), &[id.into()]).await.ok_or("post is gone")?;
    if item.s("media_kind").as_deref() != Some("video") {
        return Err("not a video".into());
    }
    let paths = crate::extras::caption_paths(app, id, &item);
    // Captions made earlier (whisper.cpp days): keep them, index their text.
    if let Some(old) = crate::extras::read_vtt(&paths.vtt) {
        // Keep who made them (YouTube or Whisper) when the database knows.
        if saved_transcript(app, id).await.is_none() {
            save_transcript(app, id, "done", Some(&paths.language().unwrap_or_else(|| "en".into())), &old, 0.0).await;
        }
        return Ok(json!({ "imported": old.len() }));
    }
    if let Some((segs, lang, model)) = saved_transcript(app, id).await {
        paths.write(&ml::whisper::to_vtt(&segs), &lang);
        paths.set_source(if model.starts_with("youtube") { &model } else { "whisper" });
        return Ok(json!({ "restored": segs.len() }));
    }
    if let Some(yt) = item.s("youtube_video_id").filter(|v| !v.trim().is_empty()) {
        let t0 = Instant::now();
        match crate::ytcaptions::fetch(&app.http, yt.trim()).await {
            Ok(Some(c)) => {
                let model = if c.auto { crate::ytcaptions::SRC_AUTO } else { crate::ytcaptions::SRC_WRITTEN };
                paths.write(&ml::whisper::to_vtt(&c.segments), &c.language);
                paths.set_source(model);
                let secs = t0.elapsed().as_secs_f64();
                save_transcript_by(app, id, "done", Some(&c.language), &c.segments, secs, model).await;
                if let Some(en) = &c.english {
                    let path = crate::extras::translated_vtt_path(app, id, &item);
                    let tmp = format!("{path}.tmp");
                    if std::fs::write(&tmp, ml::whisper::to_vtt(en)).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
                        crate::ramcache::forget(&path);
                        let _ = app.db.exec("UPDATE media_transcripts SET translation_status='done', translated_at=now() WHERE media_id=$1", &[id.into()]).await;
                    }
                }
                println!("[nyxframe] captions: post {id}: {} cues from YouTube ({model}, {})", c.segments.len(), c.language);
                return Ok(json!({ "segments": c.segments.len(), "language": c.language, "source": model, "english": c.english.is_some() }));
            }
            // YouTube has none: Whisper makes them.
            Ok(None) => {}
            Err(e) if backlog => return Err(format!("YouTube captions: {e}")),
            Err(e) => println!("[nyxframe] captions: post {id}: YouTube didn't answer ({e}); Whisper makes them"),
        }
    }
    let src = crate::serve::source_or_blob(app, &item).await.ok_or("the video file is missing")?;
    let (duration, _) = crate::video::probe_duration_bitrate(&src).await;
    let duration = duration.filter(|d| *d > 0.0).ok_or("could not read the video's length")?;
    if duration > env_num("GALLERY_CAPTION_MAX_MINUTES", 90.0) * 60.0 {
        paths.mark_none("too_long");
        save_transcript(app, id, "too_long", None, &[], 0.0).await;
        return Ok(json!({ "skipped": "too_long" }));
    }
    let dir = ensure_model(WHISPER_NAME, ml::WHISPER_FILES).await?;
    let _g = ML_LOCK.lock().await;
    let t0 = Instant::now();
    let mut lang: Option<String> = None;
    let mut segments = Vec::new();
    let mut start = 0.0;
    while start < duration {
        let len = BLOCK_SECS.min(duration - start);
        let pcm = decode_pcm(&src, start, len).await.ok_or("ffmpeg could not decode the audio")?;
        if pcm.is_empty() {
            if start == 0.0 {
                break; // no audio track
            }
            start += len;
            continue;
        }
        let (dir2, lang_in) = (dir.clone(), lang.clone());
        let (segs, found) = tokio::task::spawn_blocking(move || -> Result<(Vec<ml::whisper::Segment>, Option<String>), String> {
            let mut g = WHISPER.lock().unwrap_or_else(|e| e.into_inner());
            if g.is_none() {
                let w = ml::whisper::Whisper::load(&dir2).map_err(|e| format!("loading whisper: {e:#}"))?;
                *g = Some((Instant::now(), w));
            }
            let (used, w) = g.as_mut().unwrap();
            *used = Instant::now();
            let lang = match lang_in {
                Some(l) => Some(l),
                None => w.detect_language(loudest_window(&pcm)).map_err(|e| format!("language: {e:#}"))?.map(str::to_string),
            };
            let segs = w.transcribe(&pcm, start, lang.as_deref()).map_err(|e| format!("transcribe: {e:#}"))?;
            Ok((segs, lang))
        })
        .await
        .map_err(|e| e.to_string())??;
        if lang.is_none() {
            lang = found;
        }
        segments.extend(segs);
        start += len;
    }
    let secs = t0.elapsed().as_secs_f64();
    if segments.is_empty() {
        paths.mark_none("no_speech");
        save_transcript(app, id, "none", lang.as_deref(), &[], secs).await;
        return Ok(json!({ "segments": 0, "language": lang }));
    }
    paths.write(&ml::whisper::to_vtt(&segments), lang.as_deref().unwrap_or("en"));
    paths.set_source("whisper");
    save_transcript(app, id, "done", lang.as_deref(), &segments, secs).await;
    println!("[nyxframe] auto captions: post {id}: {} cues, {} ({:.0} s of video in {secs:.0} s)", segments.len(), lang.as_deref().unwrap_or("?"), duration);
    Ok(json!({ "segments": segments.len(), "language": lang, "speed": (duration / secs.max(0.1) * 10.0).round() / 10.0 }))
}

/// English captions of a video's speech (Whisper translate), written next
/// to its captions as `captions.en-x.vtt`.
async fn translate_video(app: &App, id: i64) -> Result<Value, String> {
    let item = app.db.opt(&format!("SELECT {MEDIA_COLS} FROM media_items WHERE id=$1 AND deleted_at IS NULL"), &[id.into()]).await.ok_or("post is gone")?;
    let lang = app.db.opt("SELECT language FROM media_transcripts WHERE media_id=$1 AND status='done'", &[id.into()]).await.and_then(|r| r.s("language")).ok_or("no transcript yet")?;
    if lang == "en" {
        return Err("already English".into());
    }
    let src = crate::serve::source_or_blob(app, &item).await.ok_or("the video file is missing")?;
    let (duration, _) = crate::video::probe_duration_bitrate(&src).await;
    let duration = duration.filter(|d| *d > 0.0).ok_or("could not read the video's length")?;
    if duration > env_num("GALLERY_CAPTION_MAX_MINUTES", 90.0) * 60.0 {
        return Err("too long".into());
    }
    let dir = ensure_model(WHISPER_NAME, ml::WHISPER_FILES).await?;
    let _g = ML_LOCK.lock().await;
    let mut segments = Vec::new();
    let mut start = 0.0;
    while start < duration {
        let len = BLOCK_SECS.min(duration - start);
        let pcm = decode_pcm(&src, start, len).await.ok_or("ffmpeg could not decode the audio")?;
        if !pcm.is_empty() {
            let (dir2, lang2) = (dir.clone(), lang.clone());
            let segs = tokio::task::spawn_blocking(move || -> Result<Vec<ml::whisper::Segment>, String> {
                let mut g = WHISPER.lock().unwrap_or_else(|e| e.into_inner());
                if g.is_none() {
                    let w = ml::whisper::Whisper::load(&dir2).map_err(|e| format!("loading whisper: {e:#}"))?;
                    *g = Some((Instant::now(), w));
                }
                let (used, w) = g.as_mut().unwrap();
                *used = Instant::now();
                w.translate(&pcm, start, Some(&lang2)).map_err(|e| format!("translate: {e:#}"))
            })
            .await
            .map_err(|e| e.to_string())??;
            segments.extend(segs);
        }
        start += len;
    }
    if segments.is_empty() {
        return Err("no speech".into());
    }
    let path = crate::extras::translated_vtt_path(app, id, &item);
    let tmp = format!("{path}.tmp");
    std::fs::write(&tmp, ml::whisper::to_vtt(&segments)).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())?;
    crate::ramcache::forget(&path);
    println!("[nyxframe] translated captions: post {id}: {} cues from {lang}", segments.len());
    Ok(json!({ "segments": segments.len(), "from": lang }))
}

// ---- CLIP embeddings ---------------------------------------------------------------------------------
/// Every embedded post: (id, unit vector). ~2 KB each; brute-force cosine
/// over a few thousand posts takes well under a millisecond.
static INDEX: LazyLock<RwLock<Vec<(i64, Vec<f32>)>>> = LazyLock::new(Default::default);
static INDEX_LOADED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

async fn load_index(app: &App) {
    if INDEX_LOADED.load(std::sync::atomic::Ordering::Relaxed) || !app.db.table_exists("media_embeddings").await {
        return;
    }
    let rows = app.db.all("SELECT media_id, encode(embedding, 'base64') AS e FROM media_embeddings WHERE model=$1 AND length(embedding) > 0", &[ml::clip::MODEL.into()]).await;
    use base64::Engine;
    let mut v: Vec<(i64, Vec<f32>)> = rows
        .iter()
        .filter_map(|r| {
            let b = base64::engine::general_purpose::STANDARD.decode(r.s("e")?.replace(['\n', '\r'], "")).ok()?;
            let e = ml::from_bytes(&b);
            (e.len() == ml::clip::DIM).then(|| (r.i("media_id").unwrap_or(0), e))
        })
        .collect();
    v.sort_by_key(|(id, _)| *id);
    *INDEX.write().unwrap_or_else(|e| e.into_inner()) = v;
    INDEX_LOADED.store(true, std::sync::atomic::Ordering::Relaxed);
}

fn index_put(id: i64, e: Vec<f32>) {
    let mut ix = INDEX.write().unwrap_or_else(|e| e.into_inner());
    match ix.binary_search_by_key(&id, |(i, _)| *i) {
        Ok(p) => ix[p].1 = e,
        Err(p) => ix.insert(p, (id, e)),
    }
}

/// A post's picture changed (new thumbnail): embed it again next pass.
pub async fn forget_embedding(app: &App, id: i64) {
    {
        let mut ix = INDEX.write().unwrap_or_else(|e| e.into_inner());
        if let Ok(p) = ix.binary_search_by_key(&id, |(i, _)| *i) {
            ix.remove(p);
        }
    }
    if app.db.table_exists("media_embeddings").await {
        let _ = app.db.exec("DELETE FROM media_embeddings WHERE media_id=$1", &[id.into()]).await;
    }
}

/// Job: embeds up to 96 posts without an embedding (every 15 minutes).
pub async fn embed_sweep(app: AppRef) -> Option<Value> {
    unload_idle();
    if !enabled() || !app.db.table_exists("media_embeddings").await {
        return None;
    }
    load_index(&app).await;
    if busy() {
        return None;
    }
    let rows = app
        .db
        .all(
            "SELECT m.id, m.media_kind FROM media_items m LEFT JOIN media_embeddings e ON e.media_id = m.id AND e.model = $1 \
             WHERE e.media_id IS NULL AND m.deleted_at IS NULL AND m.media_kind IN ('image', 'video') ORDER BY m.id DESC LIMIT 96",
            &[ml::clip::MODEL.into()],
        )
        .await;
    if rows.is_empty() {
        return None;
    }
    let dir = match ensure_model(CLIP_NAME, ml::CLIP_FILES).await {
        Ok(d) => d,
        Err(e) => {
            println!("[nyxframe] local ai: CLIP model: {e}");
            return None;
        }
    };
    let items: Vec<(i64, Vec<String>)> = rows.iter().map(|r| (r.i("id").unwrap_or(0), crate::nocturne::palette::thumb_candidates(&app, r.i("id").unwrap_or(0), &r.s("media_kind").unwrap_or_default()))).collect();
    let _g = ML_LOCK.lock().await;
    let out = tokio::task::spawn_blocking(move || -> Result<Vec<(i64, Option<Vec<f32>>)>, String> {
        let model = ml::clip::ClipVision::load(&dir).map_err(|e| format!("loading CLIP: {e:#}"))?;
        let mut out = Vec::new();
        for chunk in items.chunks(16) {
            let mut ids = Vec::new();
            let mut imgs = Vec::new();
            for (id, paths) in chunk {
                match paths.iter().find(|p| Path::new(p).is_file()).and_then(|p| image::open(p).ok()) {
                    Some(img) => {
                        ids.push(*id);
                        imgs.push(img);
                    }
                    // No thumbnail yet: marked empty so the pass moves on;
                    // a new thumbnail clears the mark (forget_embedding).
                    None => out.push((*id, None)),
                }
            }
            let vecs = model.embed(&imgs).map_err(|e| format!("embed: {e:#}"))?;
            out.extend(ids.into_iter().zip(vecs).map(|(i, v)| (i, Some(v))));
        }
        Ok(out)
    })
    .await
    .ok()?;
    let out = match out {
        Ok(o) => o,
        Err(e) => {
            println!("[nyxframe] local ai: embeddings: {e}");
            return None;
        }
    };
    let (mut done, mut missing) = (0, 0);
    for (id, v) in out {
        let bytes = v.as_deref().map(ml::to_bytes).unwrap_or_default();
        let _ = app
            .db
            .exec(
                "INSERT INTO media_embeddings (media_id, model, embedding) VALUES ($1, $2, $3) \
                 ON CONFLICT (media_id) DO UPDATE SET model=EXCLUDED.model, embedding=EXCLUDED.embedding, created_at=now()",
                &[id.into(), ml::clip::MODEL.into(), P::Bytes(bytes)],
            )
            .await;
        match v {
            Some(v) => {
                index_put(id, v);
                done += 1;
            }
            None => missing += 1,
        }
    }
    Some(json!({ "embedded": done, "no_thumbnail": missing }))
}

/// Search by meaning is offered (the page shows the row) once posts are embedded.
pub fn search_ready() -> bool {
    enabled() && !INDEX.read().unwrap_or_else(|e| e.into_inner()).is_empty()
}

/// The `k` posts whose pictures look most like post `id`'s (cosine >= `min`).
pub fn neighbours(id: i64, k: usize, min: f32) -> Vec<(i64, f32)> {
    let ix = INDEX.read().unwrap_or_else(|e| e.into_inner());
    let Ok(p) = ix.binary_search_by_key(&id, |(i, _)| *i) else { return Vec::new() };
    let me = &ix[p].1;
    top(ix.iter().filter(|(i, _)| *i != id).map(|(i, v)| (*i, ml::dot(me, v))), k, min)
}

fn top(scores: impl Iterator<Item = (i64, f32)>, k: usize, min: f32) -> Vec<(i64, f32)> {
    let mut v: Vec<(i64, f32)> = scores.filter(|(_, s)| *s >= min).collect();
    v.sort_by(|a, b| b.1.total_cmp(&a.1));
    v.truncate(k);
    v
}

/// Phrase -> embedding, with a small cache (repeat searches are free).
static QUERY_CACHE: LazyLock<Mutex<HashMap<String, Vec<f32>>>> = LazyLock::new(Default::default);

async fn embed_text(q: &str) -> Result<Vec<f32>, Reply> {
    let key = q.trim().to_lowercase();
    if let Some(v) = QUERY_CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return Ok(v.clone());
    }
    if !model_ready(CLIP_NAME, ml::CLIP_FILES) {
        return Err(Reply::err(503, "Search by meaning is still getting ready."));
    }
    let dir = model_dir(CLIP_NAME);
    let k2 = key.clone();
    let v = tokio::task::spawn_blocking(move || -> Result<Vec<f32>, String> {
        let model = {
            let mut g = CLIP_TEXT.lock().unwrap_or_else(|e| e.into_inner());
            if g.is_none() {
                *g = Some((Instant::now(), Arc::new(ml::clip::ClipText::load(&dir).map_err(|e| format!("{e:#}"))?)));
            }
            let (used, m) = g.as_mut().unwrap();
            *used = Instant::now();
            m.clone()
        };
        model.embed(&k2).map_err(|e| format!("{e:#}"))
    })
    .await
    .map_err(|_| Reply::err(500, "Search failed."))?
    .map_err(|e| {
        println!("[nyxframe] local ai: text embedding: {e}");
        Reply::err(500, "Search failed.")
    })?;
    let mut c = QUERY_CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() > 500 {
        c.clear();
    }
    c.insert(key, v.clone());
    Ok(v)
}

/// GET /api/search/meaning?q=&limit=&offset= -> `{ media: [...] }`, the
/// posts whose pictures best match the phrase, best first, with the same
/// visibility rules as every listing.
pub async fn meaning(req: Req) -> R<Reply> {
    let q = req.q("q").unwrap_or_default();
    let q = q.trim();
    if q.chars().count() < 2 || q.chars().count() > 200 {
        return Err(Reply::err(400, "Type 2 to 200 characters."));
    }
    if !enabled() {
        return Err(Reply::err(404, "Search by meaning is off on this site."));
    }
    req.app.rate_check(&format!("meaning:{}", req.client_ip), 120, 60).await?;
    let limit = req.qi("limit").unwrap_or(24).clamp(1, 60) as usize;
    let offset = req.qi("offset").unwrap_or(0).clamp(0, 600) as usize;
    let v = embed_text(q).await?;
    // CLIP's text-picture cosines sit around 0.15-0.35; below 0.19 is noise.
    let hits = {
        let ix = INDEX.read().unwrap_or_else(|e| e.into_inner());
        top(ix.iter().map(|(i, e)| (*i, ml::dot(&v, e))), (offset + limit) * 3 + 30, 0.19)
    };
    let ids: Vec<i64> = hits.iter().map(|(i, _)| *i).collect();
    if ids.is_empty() {
        return Ok(Reply::ok(json!({ "media": [], "limit": limit, "offset": offset })));
    }
    let viewer = req.viewer().await;
    let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let order = format!("array_position(ARRAY[{list}]::bigint[], m.id)");
    let ids2 = ids.clone();
    let rows = crate::media::fetch_feed(&req, viewer, move |q| Some(format!("m.id = ANY({})", q.bind(P::IntArray(ids2)))), &order, (offset + limit) as i64, 0).await.map_err(crate::media::query_failed)?;
    let rows: Vec<Value> = rows.into_iter().skip(offset).take(limit).collect();
    Ok(Reply::ok(json!({ "media": rows, "limit": limit, "offset": offset })).header("Cache-Control", "private, max-age=60"))
}

/// GET /api/ai/local/status (site owner): what the local AI has done.
pub async fn status(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let db = &req.app.db;
    let transcripts = if db.table_exists("media_transcripts").await { db.all("SELECT status, COUNT(*) AS n, COALESCE(SUM(seconds_taken), 0)::float8 AS seconds FROM media_transcripts GROUP BY status", &[]).await } else { Vec::new() };
    let videos = db.opt("SELECT COUNT(*) AS n FROM media_items WHERE media_kind='video' AND deleted_at IS NULL", &[]).await.and_then(|r| r.i("n")).unwrap_or(0);
    Ok(Reply::ok(json!({
        "enabled": enabled(),
        "models": { "whisper": model_ready(WHISPER_NAME, ml::WHISPER_FILES), "clip": model_ready(CLIP_NAME, ml::CLIP_FILES), "dir": models_root() },
        "loaded": { "whisper": WHISPER.lock().map(|g| g.is_some()).unwrap_or(false), "clip_text": CLIP_TEXT.lock().map(|g| g.is_some()).unwrap_or(false) },
        "captions": { "videos": videos, "by_status": transcripts, "queued": WANTED.lock().map(|q| q.len()).unwrap_or(0) },
        "embeddings": INDEX.read().map(|i| i.len()).unwrap_or(0),
    })))
}
