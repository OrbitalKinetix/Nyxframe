//! Background music (the site, iPhone and Apple TV soundtrack).
//!
//! * Tracks are files, not database rows: `<drive>/_music/<id>/` holds the
//!   upload (`orig.*`), the AAC copy everyone streams (`track.m4a`,
//!   loudness-normalised to -16 LUFS in a two-pass ffmpeg `loudnorm`, so
//!   no track is louder than the next) and the cover (`art.webp`, from the
//!   file's embedded picture or the import's thumbnail). Served with ranges
//!   under versioned URLs (cached for a year). Old BYTEA tracks are moved
//!   out by the `music_migrate` job.
//! * Title / artist / album / length come from the file's tags.
//! * Stations (moods), per-listener settings that follow the account
//!   (`/api/me/music`), "never play this for me", play / skip / complete
//!   counts, a "listening now" count per station (radio mode).
//! * Admin: rename, artist, enable, stations, trims, volume, order,
//!   imports of single links or playlists (yt-dlp), stats, reprocess.
//!
//! The playing itself (queue, crossfade, radio schedule, ducking) is in
//! `nyxframe_player::music`, shared by the website and the apps.

use crate::app::{App, AppRef, uid};
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::media_files::{ffmpeg_bin, ffprobe_bin, run_out};
use crate::routes::admin::audit;
use crate::util::cut;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

const MAX_TRACKS: i64 = 200;
const MAX_TRACK_BYTES: usize = 60 * 1024 * 1024;
const TARGET_LUFS: f64 = -16.0;

fn sniff_audio(c: &[u8]) -> Option<(&'static str, &'static str)> {
    let h = &c[..c.len().min(64)];
    if h.starts_with(b"ID3") || (h.len() >= 2 && h[0] == 0xFF && h[1] & 0xE0 == 0xE0) {
        return Some(("audio/mpeg", ".mp3"));
    }
    if h.starts_with(b"RIFF") && h.get(8..12) == Some(b"WAVE") {
        return Some(("audio/wav", ".wav"));
    }
    if h.starts_with(b"OggS") {
        return Some(("audio/ogg", ".ogg"));
    }
    if h.starts_with(b"fLaC") {
        return Some(("audio/flac", ".flac"));
    }
    if h.starts_with(&[0x1A, 0x45, 0xDF, 0xA3]) {
        return Some(("audio/webm", ".webm"));
    }
    if h.len() >= 12 && &h[4..8] == b"ftyp" {
        return Some(("audio/mp4", ".m4a"));
    }
    None
}

fn music_root() -> String {
    // Wherever music already lives, else the drive with the most room.
    crate::storage::roots().into_iter().map(|r| format!("{r}/_music")).find(|d| Path::new(d).is_dir()).unwrap_or_else(|| format!("{}/_music", crate::storage::pick_root()))
}

fn track_dir(id: i64) -> String {
    format!("{}/{id}", music_root())
}

fn file_url(origin: &str, r: &Value) -> String {
    format!("{origin}/api/background-music/{}/file?v={}", r.i("id").unwrap_or(0), r.i("version").unwrap_or(1))
}

fn art_url(origin: &str, r: &Value) -> Option<String> {
    r.s("art_path").filter(|p| !p.is_empty()).map(|_| format!("{origin}/api/background-music/{}/art?v={}", r.i("id").unwrap_or(0), r.i("version").unwrap_or(1)))
}

const TRACK_COLS: &str = "id, title, artist, album, duration_seconds, trim_start, trim_end, volume_db, stations, version, art_path, storage_path, enabled, sort_order";

fn public_track(origin: &str, r: &Value) -> Value {
    json!({
        "id": r.i("id"), "title": r.s("title").unwrap_or_default(), "artist": r.s("artist").unwrap_or_default(), "album": r.s("album").unwrap_or_default(),
        "duration": r.f("duration_seconds").unwrap_or(0.0), "trim_start": r.f("trim_start").unwrap_or(0.0), "trim_end": r.f("trim_end").unwrap_or(0.0),
        "volume_db": r.f("volume_db").unwrap_or(0.0), "stations": r.get("stations").cloned().unwrap_or(json!([])),
        "url": file_url(origin, r), "art_url": art_url(origin, r),
    })
}

// ---- processing ----------------------------------------------------------------------------------
/// ffprobe: (title, artist, album, duration).
async fn probe(path: &str) -> (String, String, String, f64) {
    let mut c = tokio::process::Command::new(ffprobe_bin());
    c.args(["-v", "error", "-show_entries", "format=duration:format_tags=title,artist,album", "-of", "json"]).arg(path);
    let v: Value = run_out(c).await.and_then(|o| serde_json::from_str(&o).ok()).unwrap_or_default();
    let tags = &v["format"]["tags"];
    let tag = |k: &str| -> String { tags.as_object().and_then(|o| o.iter().find(|(n, _)| n.eq_ignore_ascii_case(k))).and_then(|(_, v)| v.as_str()).unwrap_or("").trim().to_string() };
    let d = v["format"]["duration"].as_str().and_then(|d| d.parse::<f64>().ok()).unwrap_or(0.0);
    (tag("title"), tag("artist"), tag("album"), d)
}

/// First loudnorm pass: the measured values for the second (linear) pass.
async fn measure(path: &str) -> Option<Value> {
    let mut c = tokio::process::Command::new("nice");
    c.args(["-n", "12"]).arg(ffmpeg_bin()).args(["-nostdin", "-hide_banner", "-i"]).arg(path).args(["-vn", "-af", &format!("loudnorm=I={TARGET_LUFS}:TP=-1.5:LRA=11:print_format=json"), "-f", "null", "-"]);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).kill_on_drop(true);
    let out = c.output().await.ok()?;
    let err = String::from_utf8_lossy(&out.stderr);
    let start = err.rfind('{')?;
    let end = err[start..].find('}')? + start + 1;
    serde_json::from_str(&err[start..end]).ok()
}

/// Makes `track.m4a` (normalised AAC 160k) and `art.webp` from `orig`.
/// `thumb`: a cover image to use when the file has none (imports).
async fn process(app: &App, id: i64, orig: &str, thumb: Option<&str>) -> Result<(), String> {
    let dir = Path::new(orig).parent().map(|p| p.to_string_lossy().into_owned()).ok_or("bad path")?;
    let (title, artist, album, duration) = probe(orig).await;
    let m = measure(orig).await;
    let af = match &m {
        Some(m) => format!(
            "loudnorm=I={TARGET_LUFS}:TP=-1.5:LRA=11:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear=true",
            m["input_i"].as_str().unwrap_or("-16"),
            m["input_tp"].as_str().unwrap_or("-1"),
            m["input_lra"].as_str().unwrap_or("7"),
            m["input_thresh"].as_str().unwrap_or("-26"),
            m["target_offset"].as_str().unwrap_or("0")
        ),
        None => format!("loudnorm=I={TARGET_LUFS}:TP=-1.5:LRA=11"),
    };
    let tmp = format!("{dir}/track.m4a.tmp");
    let mut c = tokio::process::Command::new("nice");
    c.args(["-n", "12"]).arg(ffmpeg_bin()).args(["-nostdin", "-v", "error", "-y", "-i"]).arg(orig);
    c.args(["-map", "0:a:0", "-vn", "-af", &af, "-ar", "48000", "-ac", "2", "-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart", "-f", "mp4"]).arg(&tmp);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let ok = tokio::time::timeout(std::time::Duration::from_secs(600), crate::media_files::run_ok(c)).await.unwrap_or(false);
    if !ok || crate::media_files::file_size(&tmp) < 1024 {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err("ffmpeg could not convert this audio".into());
    }
    let track = format!("{dir}/track.m4a");
    tokio::fs::rename(&tmp, &track).await.map_err(|e| e.to_string())?;
    // Cover: the file's own picture, else the import thumbnail.
    let art = format!("{dir}/art.webp");
    let mut made_art = false;
    for src in [Some(orig), thumb].into_iter().flatten() {
        let mut a = tokio::process::Command::new(ffmpeg_bin());
        a.args(["-nostdin", "-v", "error", "-y", "-i"]).arg(src).args(["-map", "0:v:0", "-frames:v", "1", "-vf", "scale=512:512:force_original_aspect_ratio=increase,crop=512:512", "-c:v", "libwebp", "-quality", "82", "-f", "webp"]).arg(&art);
        a.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        if crate::media_files::run_ok(a).await && crate::media_files::file_size(&art) > 0 {
            made_art = true;
            break;
        }
    }
    let lufs = m.as_ref().and_then(|m| m["input_i"].as_str()).and_then(|v| v.parse::<f64>().ok());
    let (_, _, _, out_dur) = probe(&track).await;
    let dur = if out_dur > 0.0 { out_dur } else { duration };
    let _ = app
        .db
        .exec(
            "UPDATE background_music SET storage_path=$2, art_path=$3, duration_seconds=$4, loudness_lufs=$5, \
             title=CASE WHEN $6 <> '' AND (title = '' OR title = regexp_replace(original_filename, '\\.[^.]+$', '')) THEN $6 ELSE title END, \
             artist=CASE WHEN artist = '' THEN $7 ELSE artist END, album=CASE WHEN album = '' THEN $8 ELSE album END, \
             content=NULL, version=version+1, updated_at=now() WHERE id=$1",
            &[id.into(), track.into(), if made_art { Some(art) } else { None::<String> }.into(), dur.into(), lufs.into(), cut(&title, 120).into(), cut(&artist, 120).into(), cut(&album, 120).into()],
        )
        .await;
    Ok(())
}

/// Saves an upload to its folder and processes it in the background.
async fn add_track(app: &AppRef, title: &str, artist: &str, name: &str, mime: &str, ext: &str, data: Vec<u8>, owner: Option<i64>, source: Option<&str>, thumb: Option<String>) -> Result<i64, String> {
    let sort = app.db.opt("SELECT COALESCE(MAX(sort_order), -1) + 1 AS n FROM background_music", &[]).await.and_then(|r| r.i("n")).unwrap_or(0);
    let size = data.len() as i64;
    let id = app
        .db
        .opt(
            "INSERT INTO background_music (title, artist, original_filename, mime_type, content, file_size, sort_order, uploaded_by, source_url) \
             VALUES ($1, $2, $3, $4, NULL, $5, $6, $7, $8) RETURNING id",
            &[title.into(), artist.into(), name.into(), mime.into(), size.into(), sort.into(), owner.into(), source.map(str::to_string).into()],
        )
        .await
        .and_then(|r| r.i("id"))
        .ok_or("could not save the track")?;
    let dir = track_dir(id);
    tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
    let orig = format!("{dir}/orig{ext}");
    tokio::fs::write(&orig, data).await.map_err(|e| e.to_string())?;
    let _ = app.db.exec("UPDATE background_music SET original_path=$2 WHERE id=$1", &[id.into(), orig.clone().into()]).await;
    let app2 = app.clone();
    tokio::spawn(async move {
        if let Err(e) = process(&app2, id, &orig, thumb.as_deref()).await {
            println!("[nyxframe] music: track {id}: {e}");
        }
        if let Some(t) = thumb {
            let _ = tokio::fs::remove_file(t).await;
        }
    });
    Ok(id)
}

/// Job: moves tracks still stored in the database into files (one pass).
pub async fn migrate(app: AppRef) -> Option<Value> {
    if !has_columns(&app).await {
        return None;
    }
    let rows = app.db.all("SELECT id, mime_type FROM background_music WHERE storage_path IS NULL AND content IS NOT NULL ORDER BY id LIMIT 20", &[]).await;
    let mut moved = 0;
    for r in rows {
        let id = r.i("id").unwrap_or(0);
        let Ok(Some(bytes)) = app.db.bytes("SELECT content FROM background_music WHERE id=$1", &[id.into()]).await else { continue };
        let ext = sniff_audio(&bytes).map(|(_, e)| e).unwrap_or(".bin");
        let dir = track_dir(id);
        if tokio::fs::create_dir_all(&dir).await.is_err() {
            continue;
        }
        let orig = format!("{dir}/orig{ext}");
        if tokio::fs::write(&orig, &bytes).await.is_err() {
            continue;
        }
        let _ = app.db.exec("UPDATE background_music SET original_path=$2 WHERE id=$1", &[id.into(), orig.clone().into()]).await;
        match process(&app, id, &orig, None).await {
            Ok(()) => moved += 1,
            Err(e) => println!("[nyxframe] music migrate: track {id}: {e}"),
        }
    }
    (moved > 0).then(|| json!({ "moved": moved }))
}

async fn has_columns(app: &App) -> bool {
    app.db.table_exists("music_stations").await
}

// ---- listeners (radio mode "listening now") ----------------------------------------------------
static LISTENERS: LazyLock<Mutex<HashMap<String, (String, Instant)>>> = LazyLock::new(Default::default);

fn listener_counts() -> HashMap<String, usize> {
    let mut m = LISTENERS.lock().unwrap_or_else(|e| e.into_inner());
    m.retain(|_, (_, t)| t.elapsed().as_secs() < 150);
    let mut out: HashMap<String, usize> = HashMap::new();
    for (st, _) in m.values() {
        *out.entry(st.clone()).or_default() += 1;
    }
    out
}

// ---- public API -------------------------------------------------------------------------------------
async fn prefs_of(req: &Req, viewer: Option<i64>) -> (Value, Vec<i64>) {
    let Some(v) = viewer else { return (Value::Null, Vec::new()) };
    if !has_columns(&req.app).await {
        return (Value::Null, Vec::new());
    }
    let p = req.app.db.opt("SELECT volume, station, muted, crossfade, radio FROM music_prefs WHERE user_id=$1", &[v.into()]).await.unwrap_or(Value::Null);
    let hidden = req.app.db.all("SELECT track_id FROM music_hidden WHERE user_id=$1", &[v.into()]).await.iter().filter_map(|r| r.i("track_id")).collect();
    (p, hidden)
}

/// GET /api/background-music -> stations, playable tracks, the viewer's
/// settings and hidden tracks, listeners per station, the server clock.
pub async fn catalog(req: Req) -> R<Reply> {
    let origin = req.origin();
    if !has_columns(&req.app).await {
        // Before scripts/pg_music_overhaul.sql: the old list.
        let rows: Vec<Value> = req.app.db.all("SELECT id, title FROM background_music ORDER BY sort_order ASC, id ASC", &[]).await.into_iter().map(|r| json!({ "id": r.i("id"), "title": r.s("title"), "url": format!("{origin}/api/background-music/{}/file", r.i("id").unwrap_or(0)) })).collect();
        return Ok(Reply::ok(json!({ "tracks": rows, "stations": [] })));
    }
    let rows = req.app.db.all(&format!("SELECT {TRACK_COLS} FROM background_music WHERE enabled AND (storage_path IS NOT NULL OR content IS NOT NULL) ORDER BY sort_order ASC, id ASC"), &[]).await;
    let tracks: Vec<Value> = rows.iter().map(|r| public_track(&origin, r)).collect();
    let counts = listener_counts();
    let stations: Vec<Value> = req
        .app
        .db
        .all("SELECT slug, name, description, color FROM music_stations WHERE enabled ORDER BY sort_order, slug", &[])
        .await
        .into_iter()
        .map(|mut s| {
            let slug = s.s("slug").unwrap_or_default();
            s["count"] = json!(rows.iter().filter(|r| r["stations"].as_array().is_some_and(|a| a.iter().any(|x| x.as_str() == Some(slug.as_str())))).count());
            s["listening"] = json!(counts.get(&slug).copied().unwrap_or(0));
            s
        })
        .collect();
    let viewer = req.viewer().await;
    let (prefs, hidden) = prefs_of(&req, viewer).await;
    Ok(Reply::ok(json!({
        "tracks": tracks, "stations": stations, "prefs": prefs, "hidden": hidden,
        "listening_all": counts.get("all").copied().unwrap_or(0),
        "server_now": crate::util::now(),
    }))
    .header("Cache-Control", if viewer.is_some() { "private, max-age=20" } else { "public, max-age=60" }))
}

pub async fn file(req: Req) -> R<Reply> {
    let id = req.pi("track_id").ok_or_else(|| Reply::err(404, "Track not found."))?;
    let r = req.app.db.opt("SELECT mime_type, version, storage_path FROM background_music WHERE id=$1", &[id.into()]).await.ok_or_else(|| Reply::err(404, "Track not found."))?;
    let current = req.q("v").and_then(|v| v.parse::<i64>().ok()) == r.i("version");
    let cc = if current { "public, max-age=31536000, immutable" } else { "public, max-age=3600" };
    if let Some(p) = r.s("storage_path").filter(|p| Path::new(p).is_file()) {
        return crate::serve::file_reply(&req, &p, "audio/mp4", &[("Cache-Control", cc.into())], true).await;
    }
    // Not moved out of the database yet.
    let mime = r.s("mime_type").unwrap_or_else(|| "audio/mpeg".into());
    let content = req.app.db.bytes("SELECT content FROM background_music WHERE id=$1", &[id.into()]).await.ok().flatten().filter(|c| !c.is_empty()).ok_or_else(|| Reply::err(404, "Track not found."))?;
    Ok(Reply::bytes(200, content, &mime).header("Cache-Control", "public, max-age=3600"))
}

pub async fn art(req: Req) -> R<Reply> {
    let id = req.pi("track_id").ok_or_else(|| Reply::err(404, "Track not found."))?;
    let p = req.app.db.opt("SELECT art_path FROM background_music WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("art_path")).filter(|p| Path::new(p).is_file()).ok_or_else(|| Reply::err(404, "No artwork."))?;
    crate::serve::file_reply(&req, &p, "image/webp", &[("Cache-Control", "public, max-age=31536000, immutable".into())], false).await
}

/// POST /api/background-music/:id/event `{kind: play|skip|complete}`.
pub async fn event(req: Req) -> R<Reply> {
    let id = req.pi("track_id").ok_or_else(|| Reply::err(404, "Track not found."))?;
    req.app.rate_check(&format!("music-ev:{}", req.client_ip), 600, 3600).await?;
    let col = match req.js("kind").as_deref() {
        Some("play") => "plays",
        Some("skip") => "skips",
        Some("complete") => "completes",
        _ => return Err(Reply::err(400, "kind must be play, skip or complete")),
    };
    let _ = req.app.db.exec(&format!("UPDATE background_music SET {col}={col}+1 WHERE id=$1"), &[id.into()]).await;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// POST /api/background-music/listen `{client, station}` (every minute
/// while music plays) -> `{listening}` on that station.
pub async fn listen(req: Req) -> R<Reply> {
    let client = cut(&req.js("client").unwrap_or_default(), 64);
    if client.len() < 8 {
        return Err(Reply::err(400, "client is required"));
    }
    let station = cut(&req.js("station").unwrap_or_else(|| "all".into()), 32);
    let key = format!("{}:{client}", req.client_ip);
    {
        let mut m = LISTENERS.lock().unwrap_or_else(|e| e.into_inner());
        if m.len() > 20_000 && !m.contains_key(&key) {
            return Ok(Reply::ok(json!({ "listening": 0 })));
        }
        m.insert(key, (station.clone(), Instant::now()));
    }
    Ok(Reply::ok(json!({ "listening": listener_counts().get(&station).copied().unwrap_or(1) })))
}

/// GET / PUT /api/me/music: the listener's settings (any subset on PUT).
pub async fn prefs(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let u = uid(&user);
    if req.method == axum::http::Method::PUT || req.method == axum::http::Method::POST {
        let cur = req.app.db.opt("SELECT volume, station, muted, crossfade, radio FROM music_prefs WHERE user_id=$1", &[u.into()]).await.unwrap_or_else(|| json!({ "volume": 1.0, "station": "auto", "muted": false, "crossfade": true, "radio": false }));
        let volume = req.json.get("volume").and_then(Value::as_f64).or(cur.f("volume")).unwrap_or(1.0).clamp(0.0, 1.0);
        let station = req.js("station").map(|s| cut(&s, 32)).or(cur.s("station")).unwrap_or_else(|| "auto".into());
        let flag = |k: &str| req.json.get(k).and_then(Value::as_bool).unwrap_or_else(|| cur.b(k));
        let (muted, crossfade, radio) = (flag("muted"), flag("crossfade"), flag("radio"));
        let _ = req
            .app
            .db
            .exec(
                "INSERT INTO music_prefs (user_id, volume, station, muted, crossfade, radio, updated_at) VALUES ($1, $2, $3, $4, $5, $6, now()) \
                 ON CONFLICT (user_id) DO UPDATE SET volume=EXCLUDED.volume, station=EXCLUDED.station, muted=EXCLUDED.muted, crossfade=EXCLUDED.crossfade, radio=EXCLUDED.radio, updated_at=now()",
                &[u.into(), volume.into(), station.as_str().into(), muted.into(), crossfade.into(), radio.into()],
            )
            .await;
        return Ok(Reply::ok(json!({ "prefs": { "volume": volume, "station": station, "muted": muted, "crossfade": crossfade, "radio": radio } })));
    }
    let (p, hidden) = prefs_of(&req, Some(u)).await;
    Ok(Reply::ok(json!({ "prefs": p, "hidden": hidden })))
}

/// POST /api/me/music/hidden `{track_id, hidden}`.
pub async fn hide(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = req.ji("track_id").ok_or_else(|| Reply::err(400, "track_id is required"))?;
    if req.json.get("hidden").and_then(Value::as_bool).unwrap_or(true) {
        let _ = req.app.db.exec("INSERT INTO music_hidden (user_id, track_id) VALUES ($1, $2) ON CONFLICT DO NOTHING", &[uid(&user).into(), id.into()]).await;
    } else {
        let _ = req.app.db.exec("DELETE FROM music_hidden WHERE user_id=$1 AND track_id=$2", &[uid(&user).into(), id.into()]).await;
    }
    Ok(Reply::ok(json!({ "ok": true })))
}

// ---- admin ------------------------------------------------------------------------------------------------
pub async fn admin_list(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let origin = req.origin();
    let migrated = has_columns(&req.app).await;
    let sql = if migrated {
        "SELECT bm.id, bm.title, bm.artist, bm.album, bm.original_filename, bm.file_size, bm.sort_order, bm.created_at, bm.duration_seconds, bm.loudness_lufs, \
         bm.storage_path, bm.original_path, bm.art_path, bm.enabled, bm.trim_start, bm.trim_end, bm.volume_db, bm.stations, bm.plays, bm.skips, bm.completes, \
         bm.source_url, bm.version, u.username AS uploaded_by_username FROM background_music bm LEFT JOIN users u ON u.id = bm.uploaded_by ORDER BY bm.sort_order ASC, bm.id ASC"
    } else {
        "SELECT bm.id, bm.title, bm.original_filename, bm.file_size, bm.sort_order, bm.created_at, u.username AS uploaded_by_username FROM background_music bm LEFT JOIN users u ON u.id = bm.uploaded_by ORDER BY bm.sort_order ASC, bm.id ASC"
    };
    let rows: Vec<Value> = req
        .app
        .db
        .all(sql, &[])
        .await
        .into_iter()
        .map(|mut r| {
            r["url"] = json!(file_url(&origin, &r));
            r["art_url"] = json!(art_url(&origin, &r));
            r["processing"] = json!(migrated && r["storage_path"].is_null());
            let plays = r.i("plays").unwrap_or(0).max(1);
            r["skip_rate"] = json!((r.i("skips").unwrap_or(0) as f64 / plays as f64 * 100.0).round());
            r
        })
        .collect();
    let stations = if migrated { req.app.db.all("SELECT * FROM music_stations ORDER BY sort_order, slug", &[]).await } else { Vec::new() };
    Ok(Reply::ok(json!({ "tracks": rows, "stations": stations, "max_tracks": MAX_TRACKS, "migrated": migrated, "listening": listener_counts() })))
}

async fn track_count(req: &Req) -> i64 {
    req.app.db.opt("SELECT COUNT(*) AS n FROM background_music", &[]).await.and_then(|r| r.i("n")).unwrap_or(0)
}

pub async fn admin_upload(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    if track_count(&req).await >= MAX_TRACKS {
        return Err(Reply::err(400, format!("Only {MAX_TRACKS} background tracks are allowed -- remove one first.")));
    }
    let Some(f) = req.file("file").filter(|f| !f.data.is_empty()) else { return Err(Reply::err(400, "Upload is empty.")) };
    if f.data.len() > MAX_TRACK_BYTES {
        return Err(Reply::err(413, "Tracks must be 60MB or smaller."));
    }
    let (mime, ext) = sniff_audio(&f.data).ok_or_else(|| Reply::err(400, "Unsupported audio format. Use MP3, M4A, WAV, OGG, FLAC or WebM."))?;
    let name = crate::sniff::clean_filename(&f.filename, "track");
    let mut title = cut(req.form.get("title").map(|t| t.trim()).unwrap_or(""), 120);
    if title.is_empty() {
        title = name.rfind('.').map(|i| name[..i].to_string()).unwrap_or_else(|| name.clone());
    }
    if !has_columns(&req.app).await {
        return Err(Reply::err(503, "Apply scripts/pg_music_overhaul.sql first."));
    }
    let id = add_track(&req.app, &title, "", &name, mime, ext, f.data.to_vec(), Some(uid(&owner)), None, None).await.map_err(|e| Reply::err(500, e))?;
    audit(&req.app, Some(uid(&owner)), "background_music_upload", "background_music", Some(id), Some(title.clone())).await;
    Ok(Reply::ok(json!({ "id": id, "title": title, "processing": true })))
}

/// PATCH /api/admin/background-music/:id: title, artist, album, enabled,
/// stations, trim_start, trim_end, volume_db.
pub async fn admin_update(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let id = req.pi("track_id").ok_or_else(|| Reply::err(404, "Track not found."))?;
    let cur = req.app.db.opt("SELECT title, artist, album, enabled, stations, trim_start, trim_end, volume_db FROM background_music WHERE id=$1", &[id.into()]).await.ok_or_else(|| Reply::err(404, "Track not found."))?;
    let text = |k: &str, max: usize| req.js(k).map(|v| cut(v.trim(), max)).or(cur.s(k)).unwrap_or_default();
    let num = |k: &str, lo: f64, hi: f64| req.json.get(k).and_then(Value::as_f64).or(cur.f(k)).unwrap_or(0.0).clamp(lo, hi);
    let stations: Vec<String> = match req.json.get("stations").and_then(Value::as_array) {
        Some(a) => a.iter().filter_map(|s| s.as_str()).map(|s| cut(s, 32)).filter(|s| !s.is_empty()).take(12).collect(),
        None => cur["stations"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default(),
    };
    let title = text("title", 120);
    if title.is_empty() {
        return Err(Reply::err(400, "A track needs a title."));
    }
    let enabled = req.json.get("enabled").and_then(Value::as_bool).unwrap_or_else(|| cur.b("enabled"));
    let _ = req
        .app
        .db
        .exec(
            "UPDATE background_music SET title=$2, artist=$3, album=$4, enabled=$5, stations=string_to_array($6, ','), trim_start=$7, trim_end=$8, volume_db=$9, updated_at=now() WHERE id=$1",
            &[id.into(), title.as_str().into(), text("artist", 120).into(), text("album", 120).into(), enabled.into(), stations.iter().map(|s| s.replace(',', "")).collect::<Vec<_>>().join(",").into(), num("trim_start", 0.0, 3600.0).into(), num("trim_end", 0.0, 7200.0).into(), num("volume_db", -12.0, 6.0).into()],
        )
        .await
        .map_err(|e| Reply::err(400, e))?;
    audit(&req.app, Some(uid(&owner)), "background_music_edit", "background_music", Some(id), Some(title)).await;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// POST /api/admin/background-music/reorder `{ids: [...]}`.
pub async fn admin_reorder(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let ids: Vec<i64> = req.json.get("ids").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_i64).take(MAX_TRACKS as usize).collect()).unwrap_or_default();
    for (i, id) in ids.iter().enumerate() {
        let _ = req.app.db.exec("UPDATE background_music SET sort_order=$2 WHERE id=$1", &[(*id).into(), (i as i64).into()]).await;
    }
    Ok(Reply::ok(json!({ "ok": true, "count": ids.len() })))
}

pub async fn admin_delete(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let id = req.pi("track_id").ok_or_else(|| Reply::err(404, "Track not found."))?;
    let row = req.app.db.opt("SELECT id, title FROM background_music WHERE id=$1", &[id.into()]).await.ok_or_else(|| Reply::err(404, "Track not found."))?;
    let _ = req.app.db.exec("DELETE FROM background_music WHERE id=$1", &[id.into()]).await;
    let _ = tokio::fs::remove_dir_all(track_dir(id)).await;
    audit(&req.app, Some(uid(&owner)), "background_music_delete", "background_music", Some(id), row.s("title")).await;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// POST /api/admin/background-music/:id/reprocess: convert again from the upload.
pub async fn admin_reprocess(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let id = req.pi("track_id").ok_or_else(|| Reply::err(404, "Track not found."))?;
    let orig = req.app.db.opt("SELECT original_path FROM background_music WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("original_path")).filter(|p| Path::new(p).is_file()).ok_or_else(|| Reply::err(409, "The original upload isn't kept for this track."))?;
    let app = req.app.clone();
    tokio::spawn(async move {
        if let Err(e) = process(&app, id, &orig, None).await {
            println!("[nyxframe] music reprocess {id}: {e}");
        }
    });
    Ok(Reply::json(202, json!({ "processing": true })))
}

/// PATCH /api/admin/music-stations/:slug `{name, description, color, enabled}`.
pub async fn admin_station(req: Req) -> R<Reply> {
    req.require_site_owner().await?;
    let slug = req.p("slug");
    let cur = req.app.db.opt("SELECT * FROM music_stations WHERE slug=$1", &[slug.as_str().into()]).await.ok_or_else(|| Reply::err(404, "Station not found."))?;
    let color = req.js("color").filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|x| x.is_ascii_hexdigit())).or(cur.s("color")).unwrap_or_default();
    let _ = req
        .app
        .db
        .exec(
            "UPDATE music_stations SET name=$2, description=$3, color=$4, enabled=$5 WHERE slug=$1",
            &[slug.as_str().into(), req.js("name").map(|n| cut(n.trim(), 40)).filter(|n| !n.is_empty()).or(cur.s("name")).into(), req.js("description").map(|d| cut(d.trim(), 120)).or(cur.s("description")).into(), color.into(), req.json.get("enabled").and_then(Value::as_bool).unwrap_or_else(|| cur.b("enabled")).into()],
        )
        .await;
    Ok(Reply::ok(json!({ "ok": true })))
}

fn ytdlp() -> String {
    std::env::var("GALLERY_YTDLP_BIN").unwrap_or_else(|_| "yt-dlp".into())
}

/// Downloads one link's audio + thumbnail and adds it as a track.
async fn import_one(app: &AppRef, url: &str, owner: i64) -> Result<i64, String> {
    let dir = crate::media_files::tmp_path(".music");
    tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
    let mut c = tokio::process::Command::new("timeout");
    c.args(["300", "nice", "-n", "15"]).arg(ytdlp()).args(["--no-playlist", "-f", "bestaudio/best", "--write-thumbnail", "--convert-thumbnails", "jpg"]);
    c.args(["--print-to-file", "%(title)s\n%(uploader)s"]).arg(format!("{dir}/meta.txt")).arg("-o").arg(format!("{dir}/audio.%(ext)s")).arg(url);
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    let _ = c.status().await;
    let mut audio = None;
    let mut thumb = None;
    if let Ok(mut rd) = tokio::fs::read_dir(&dir).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            let n = e.file_name().to_string_lossy().to_string();
            if n.ends_with(".jpg") {
                thumb = Some(e.path().to_string_lossy().into_owned());
            } else if n.starts_with("audio.") && !n.ends_with(".part") {
                audio = Some(e.path().to_string_lossy().into_owned());
            }
        }
    }
    let result = async {
        let audio = audio.ok_or("the link gave no audio")?;
        let data = tokio::fs::read(&audio).await.map_err(|e| e.to_string())?;
        if data.len() > MAX_TRACK_BYTES {
            return Err("the audio is over 60MB".to_string());
        }
        let meta = tokio::fs::read_to_string(format!("{dir}/meta.txt")).await.unwrap_or_default();
        let mut lines = meta.lines();
        let title = cut(lines.next().unwrap_or("").trim(), 120);
        let artist = cut(lines.next().unwrap_or("").trim().trim_end_matches(" - Topic"), 120);
        let (mime, ext) = sniff_audio(&data).unwrap_or(("audio/mp4", ".m4a"));
        // Keep the thumbnail past this folder: processing reads it later.
        let kept = match &thumb {
            Some(t) => {
                let k = crate::media_files::tmp_path(".jpg");
                tokio::fs::copy(t, &k).await.ok().map(|_| k)
            }
            None => None,
        };
        add_track(app, if title.is_empty() { "Untitled" } else { &title }, &artist, &format!("import{ext}"), mime, ext, data, Some(owner), Some(url), kept).await
    }
    .await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    result
}

/// POST /api/admin/background-music/import `{url, mode: "single"|"playlist", count}`.
pub async fn admin_import(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    if !has_columns(&req.app).await {
        return Err(Reply::err(503, "Apply scripts/pg_music_overhaul.sql first."));
    }
    let url = req.js("url").unwrap_or_default().trim().to_string();
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err(Reply::err(400, "Enter a valid link."));
    }
    let remaining = MAX_TRACKS - track_count(&req).await;
    if remaining <= 0 {
        return Err(Reply::err(400, format!("Only {MAX_TRACKS} background tracks are allowed -- remove one first.")));
    }
    let playlist = req.js("mode").as_deref() == Some("playlist") || url.contains("list=") && !url.contains("watch?v=") || url.contains("/playlist");
    let want = remaining.min(req.ji("count").unwrap_or(10)).clamp(1, 25);
    let (app, u2, who) = (req.app.clone(), url.clone(), uid(&owner));
    tokio::spawn(async move {
        let urls = if playlist {
            let list = tokio::process::Command::new(ytdlp()).args(["--flat-playlist", "--print", "%(webpage_url)s"]).arg(&u2).stderr(std::process::Stdio::null()).output().await;
            let mut urls: Vec<String> = list.map(|o| String::from_utf8_lossy(&o.stdout).lines().map(str::trim).filter(|l| l.starts_with("http")).map(str::to_string).collect()).unwrap_or_default();
            use rand::seq::SliceRandom;
            urls.shuffle(&mut rand::rng());
            urls.truncate(want as usize);
            urls
        } else {
            vec![u2.clone()]
        };
        for v in urls {
            if let Err(e) = import_one(&app, &v, who).await {
                println!("[nyxframe] music import {v}: {e}");
            }
        }
    });
    audit(&req.app, Some(uid(&owner)), "background_music_import", "background_music", None, Some(cut(&url, 200))).await;
    Ok(Reply::json(202, json!({ "status": "importing", "playlist": playlist, "requested": if playlist { want } else { 1 } })))
}
