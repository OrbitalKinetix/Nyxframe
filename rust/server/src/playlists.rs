//! Playlist imports: someone saves a YouTube playlist (or a channel's
//! uploads) with the categories, subcategories and options its videos
//! should get; the server lists it again on its schedule (hourly by
//! default), downloads each new video once with yt-dlp and posts it through
//! the normal upload pipeline (`upload::finalize`) under the video's own
//! title. The source link is the video's YouTube page, so its description,
//! chapters and comments come over too (`external_comments`).
//!
//! Also: every URL entered stays saved (removing archives it), per-playlist
//! schedules, filters (Shorts, length, words), title cleanup, an automatic
//! collection per playlist, notifications for the importer, and per-video
//! skip / retry / move-to-front.
//!
//! Tables: `playlist_imports`, `playlist_import_items`
//! (scripts/pg_add_playlist_imports.sql, scripts/pg_playlist_imports_v2.sql).

use crate::app::{AppRef, uid};
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Default schedule: list each playlist again every hour.
pub const CHECK_EVERY_MINUTES: i64 = 60;
/// Schedules to choose from (minutes).
pub const SCHEDULES: [i64; 7] = [15, 30, 60, 180, 360, 720, 1440];
/// Active (not archived) playlists one account can follow.
const MAX_PER_USER: i64 = 25;
/// Videos taken from one listing (the rest wait for the next one).
const MAX_LISTED: usize = 2000;
/// Downloads per background pass (one at a time).
const DOWNLOADS_PER_PASS: i64 = 4;
/// Tries before a video is left as failed (a retry button resets it).
const MAX_ATTEMPTS: i64 = 4;
/// Words per include / exclude / title-cleanup list.
const MAX_WORDS: usize = 20;
/// Shorts are at most this long when the listing can't say otherwise.
const SHORT_SECONDS: f64 = 60.0;
/// H.264 + AAC first (YouTube has it up to 1080p): the stream copy then
/// plays everywhere without a re-encode. Anything else only as a fallback.
const FORMAT: &str = "bv*[vcodec^=avc1][height<=1080]+ba[acodec^=mp4a]/b[vcodec^=avc1][height<=1080]/bv*[height<=1080]+ba/b";
/// Second pick when the 1080p file is over the upload limit.
const FORMAT_720: &str = "bv*[vcodec^=avc1][height<=720]+ba[acodec^=mp4a]/b[vcodec^=avc1][height<=720]/bv*[height<=720]+ba/b";
/// yt-dlp's answer when YouTube hands back an empty piece of an HLS video:
/// "Did not get any data blocks", then a crash on the missing
/// `.part-FragN` file. Re-running resumes from the `.ytdl` state and
/// fetches the piece again (checked 2026-11-15).
const RESUMES: usize = 3;
/// YouTube clients that download age-restricted videos with an account.
pub(crate) const SIGNED_IN_CLIENTS: &str = "youtube:player_client=tv,web_safari,web";
/// Marks a skip made by the filters (so changing them can undo it).
const FILTERED: &str = "Filtered: ";

static RUNNING: AtomicBool = AtomicBool::new(false);

// ---- sources ---------------------------------------------------------------------------------------

/// What a pasted link points at.
#[derive(Debug, Clone, PartialEq)]
pub struct Source {
    /// "playlist" or "channel".
    pub kind: &'static str,
    /// Stored as `playlist_id`: the list id, "UC…", "@handle", "c/name" or "user/name".
    pub key: String,
    /// What yt-dlp lists.
    pub url: String,
}

fn id_chars(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

/// A YouTube playlist link (or bare id), or a channel link (@handle,
/// /channel/UC…, /c/…, /user/…) whose uploads are imported. Mixes ("RD…")
/// never end, so they're refused.
pub fn parse_source(input: &str) -> Option<Source> {
    let t = input.trim();
    let ok_list = |id: &str| id.len() >= 10 && id.len() <= 64 && id_chars(id) && !id.contains('.') && !id.starts_with("RD");
    let playlist = |id: &str| Source { kind: "playlist", key: id.to_string(), url: playlist_url(id) };
    if !t.contains('/') && !t.contains('=') {
        if let Some(h) = t.strip_prefix('@').filter(|h| id_chars(h) && h.len() <= 100) {
            return Some(Source { kind: "channel", key: format!("@{h}"), url: format!("https://www.youtube.com/@{h}/videos") });
        }
        return ok_list(t).then(|| playlist(t));
    }
    let rest = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")).unwrap_or(t);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_lowercase();
    let host = host.trim_start_matches("www.").trim_start_matches("m.");
    if !matches!(host, "youtube.com" | "music.youtube.com" | "youtu.be") {
        return None;
    }
    let after_host = &rest[rest.find('/').unwrap_or(rest.len())..];
    let path = after_host.split(['?', '#']).next().unwrap_or("");
    if let Some(query) = after_host.split_once('?').map(|(_, q)| q.split('#').next().unwrap_or(q)) {
        if let Some(id) = query.split('&').find_map(|kv| kv.strip_prefix("list=")) {
            return ok_list(id).then(|| playlist(id));
        }
    }
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    let channel = |key: String, base: String| Some(Source { kind: "channel", key, url: format!("https://www.youtube.com/{base}/videos") });
    match parts.as_slice() {
        [h, ..] if h.starts_with('@') && id_chars(&h[1..]) => channel(h.to_string(), h.to_string()),
        ["channel", id, ..] if id.starts_with("UC") && id_chars(id) => channel(id.to_string(), format!("channel/{id}")),
        [kind @ ("c" | "user"), name, ..] if id_chars(name) => channel(format!("{kind}/{name}"), format!("{kind}/{name}")),
        _ => None,
    }
}

pub fn playlist_url(id: &str) -> String {
    format!("https://www.youtube.com/playlist?list={id}")
}

fn video_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

// ---- yt-dlp ----------------------------------------------------------------------------------------

/// yt-dlp on spare CPU/disk time only (crate::ytdlp::command). With `signed_in`, a private copy of the
/// shared signed-in cookies (yt-dlp writes the jar back). Signed-in pages
/// often list no downloadable formats, so cookies are only the fallback
/// for videos and playlists that need an account.
async fn ytdlp(signed_in: bool) -> (tokio::process::Command, Option<std::path::PathBuf>) {
    let cookies = if signed_in { crate::ytdlp::private_copy("pl").await } else { None };
    let mut c = crate::ytdlp::command(crate::ytdlp::Load::Background);
    c.args(["--no-warnings", "--no-progress", "--socket-timeout", "20"]);
    if let Some(p) = &cookies {
        c.arg("--cookies").arg(p);
    }
    c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    (c, cookies)
}

fn ytdlp_error(stderr: &[u8]) -> String {
    let e = String::from_utf8_lossy(stderr);
    let line = e.lines().rev().find(|l| l.contains("ERROR")).unwrap_or("yt-dlp failed").trim();
    line.trim_start_matches("ERROR:").trim().chars().take(300).collect()
}

fn has_cookies() -> bool {
    crate::ytdlp::has_cookies()
}

/// One video in a listing.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Entry {
    pub id: String,
    pub title: Option<String>,
    /// A private or deleted video still listed in the playlist.
    pub unavailable: bool,
    pub duration: Option<f64>,
    /// Listed as a Short (a /shorts/ link).
    pub short: bool,
}

/// yt-dlp's flat playlist JSON: the playlist's title and its videos.
pub fn parse_listing(v: &Value) -> (Option<String>, Vec<Entry>) {
    // A channel's uploads list as "Name - Videos".
    let title = v.s("title").map(|t| nyxframe_forms::clean_title(t.trim_end_matches(" - Videos"))).filter(|t| !t.is_empty());
    let mut seen = std::collections::HashSet::new();
    let entries = v["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let id = e.s("id").filter(|i| i.len() == 11 && i.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))?;
            if !seen.insert(id.clone()) {
                return None;
            }
            let title = e.s("title").map(|t| nyxframe_forms::clean_title(&t)).filter(|t| !t.is_empty());
            let unavailable = title.as_deref().is_some_and(|t| matches!(t, "[Private video]" | "[Deleted video]" | "[Unavailable video]")) || e.s("availability").is_some_and(|a| a == "private" || a == "subscriber_only" || a == "premium_only");
            let duration = e.get("duration").and_then(Value::as_f64).filter(|d| *d > 0.0);
            let short = e.s("url").is_some_and(|u| u.contains("/shorts/"));
            Some(Entry { id, title, unavailable, duration, short })
        })
        .take(MAX_LISTED)
        .collect();
    (title, entries)
}

/// Errors an account (the shared cookies) can get past.
fn needs_account(e: &str) -> bool {
    let l = e.to_lowercase();
    ["sign in", "age", "inappropriate", "private", "does not exist", "login"].iter().any(|k| l.contains(k))
}

async fn list_source(url: &str) -> Result<(Option<String>, Vec<Entry>), String> {
    match list_source_as(url, false).await {
        Err(e) if needs_account(&e) && has_cookies() => list_source_as(url, true).await.map_err(|_| e),
        r => r,
    }
}

async fn list_source_as(url: &str, signed_in: bool) -> Result<(Option<String>, Vec<Entry>), String> {
    let (mut c, cookies) = ytdlp(signed_in).await;
    c.args(["--flat-playlist", "--dump-single-json", "--playlist-end", &MAX_LISTED.to_string()]).arg(url);
    let out = match c.spawn() {
        Ok(child) => tokio::time::timeout(Duration::from_secs(240), child.wait_with_output()).await,
        Err(e) => Ok(Err(e)),
    };
    if let Some(p) = cookies {
        let _ = tokio::fs::remove_file(p).await;
    }
    let out = out.map_err(|_| "Listing the playlist timed out.".to_string())?.map_err(|e| format!("yt-dlp could not start: {e}"))?;
    if !out.status.success() {
        return Err(ytdlp_error(&out.stderr));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| "YouTube sent something unexpected.".to_string())?;
    Ok(parse_listing(&v))
}

// ---- filters and titles ------------------------------------------------------------------------------

/// What a playlist lets through.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Filters {
    pub min_seconds: Option<i64>,
    pub max_seconds: Option<i64>,
    pub skip_shorts: bool,
    /// The title must contain one of these (when any are set).
    pub include: Vec<String>,
    /// The title must contain none of these.
    pub exclude: Vec<String>,
}

fn words(v: &Value) -> Vec<String> {
    let list: Vec<String> = match v {
        Value::Array(a) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Value::String(s) => s.split([',', '\n']).map(str::to_string).collect(),
        _ => vec![],
    };
    let mut out: Vec<String> = Vec::new();
    for w in list {
        let w = crate::util::cut(&nyxframe_forms::clean_text(&w), 80);
        if !w.is_empty() && !out.iter().any(|o| o.to_lowercase() == w.to_lowercase()) && out.len() < MAX_WORDS {
            out.push(w);
        }
    }
    out
}

impl Filters {
    pub fn of(row: &Value) -> Self {
        let secs = |k: &str| row.i(k).filter(|n| *n > 0);
        Filters { min_seconds: secs("min_seconds"), max_seconds: secs("max_seconds"), skip_shorts: row["skip_shorts"].as_bool().unwrap_or(false), include: words(&row["include_words"]), exclude: words(&row["exclude_words"]) }
    }

    /// Why a video is left out, or None when it's imported. Unknown
    /// lengths pass the length checks.
    pub fn reason(&self, title: &str, duration: Option<f64>, short: bool) -> Option<String> {
        let t = title.to_lowercase();
        if self.skip_shorts && (short || duration.is_some_and(|d| d <= SHORT_SECONDS)) {
            return Some(format!("{FILTERED}a Short"));
        }
        if let (Some(min), Some(d)) = (self.min_seconds, duration) {
            if d < min as f64 {
                return Some(format!("{FILTERED}shorter than {}", fmt_len(min)));
            }
        }
        if let (Some(max), Some(d)) = (self.max_seconds, duration) {
            if d > max as f64 {
                return Some(format!("{FILTERED}longer than {}", fmt_len(max)));
            }
        }
        if let Some(w) = self.exclude.iter().find(|w| t.contains(&w.to_lowercase())) {
            return Some(format!("{FILTERED}title has \u{201c}{w}\u{201d}"));
        }
        if !self.include.is_empty() && !self.include.iter().any(|w| t.contains(&w.to_lowercase())) {
            return Some(format!("{FILTERED}title has none of the required words"));
        }
        None
    }
}

fn fmt_len(secs: i64) -> String {
    if secs % 60 == 0 { format!("{} min", secs / 60) } else { format!("{secs} s") }
}

/// The title with the playlist's cleanup phrases taken out (any case),
/// then stray separators trimmed from the ends. Never empty: falls back to
/// the original.
pub fn clean_imported_title(title: &str, remove: &[String]) -> String {
    let mut t = title.to_string();
    for phrase in remove.iter().filter(|p| !p.trim().is_empty()) {
        let lower = phrase.to_lowercase();
        while let Some(i) = t.to_lowercase().find(&lower) {
            // Byte offsets of the lowercase copy can drift for some
            // characters; give up on this phrase if they don't line up.
            if !t.is_char_boundary(i) || !t.is_char_boundary((i + phrase.len()).min(t.len())) {
                break;
            }
            t.replace_range(i..(i + phrase.len()).min(t.len()), " ");
        }
    }
    let seps: &[char] = &['-', '–', '—', '|', ':', '·', '•', '/', '~', ','];
    let mut t = nyxframe_forms::clean_text(&t);
    // "Ep 1 - - Part" -> "Ep 1 - Part"
    for s in [" - - ", " | | ", " -  - "] {
        while t.contains(s) {
            t = t.replace(s, &s[..3]);
        }
    }
    let t = t.trim_matches(|c: char| c.is_whitespace() || seps.contains(&c));
    let t = nyxframe_forms::clean_title(t);
    if t.is_empty() { nyxframe_forms::clean_title(title) } else { t }
}

// ---- listing -------------------------------------------------------------------------------------

/// Add a listing's new videos to a playlist and mark it checked. With
/// `skip_existing` (the first listing of a "new videos only" playlist) what
/// is there now is marked skipped; the filters skip the rest they don't
/// let through. Returns how many were queued.
async fn store_listing(app: &AppRef, id: i64, title: Option<String>, entries: &[Entry], skip_existing: bool, filters: &Filters) -> Result<usize, String> {
    let known: HashMap<String, Option<i64>> = app.db.all("SELECT video_id, position FROM playlist_import_items WHERE import_id=$1", &[id.into()]).await.into_iter().filter_map(|r| Some((r.s("video_id")?, r.i("position")))).collect();
    let mut stmts: Vec<(&str, Vec<P>)> = Vec::new();
    let mut added = 0;
    for (pos, e) in entries.iter().enumerate() {
        if let Some(old) = known.get(&e.id) {
            // Keep each video's place current (the order keeper reads it;
            // a channel's newest video is always first).
            if *old != Some(pos as i64) {
                stmts.push(("UPDATE playlist_import_items SET position=$3 WHERE import_id=$1 AND video_id=$2", vec![id.into(), e.id.as_str().into(), (pos as i64).into()]));
            }
            continue;
        }
        let filtered = filters.reason(e.title.as_deref().unwrap_or(""), e.duration, e.short);
        let (status, error): (&str, Option<String>) = if e.unavailable {
            ("skipped", Some("This video is private or was removed.".into()))
        } else if skip_existing {
            ("skipped", Some("Was already in the playlist (new videos only).".into()))
        } else if let Some(r) = filtered {
            ("skipped", Some(r))
        } else {
            added += 1;
            ("pending", None)
        };
        stmts.push((
            "INSERT INTO playlist_import_items (import_id, video_id, title, position, status, error, duration) VALUES ($1,$2,$3,$4,$5,$6,$7) ON CONFLICT DO NOTHING",
            vec![id.into(), e.id.as_str().into(), e.title.clone().into(), (pos as i64).into(), status.into(), error.into(), e.duration.map(P::Float).unwrap_or(P::Null)],
        ));
    }
    for chunk in stmts.chunks(200) {
        app.db.transaction(chunk).await?;
    }
    let _ = app.db.exec("UPDATE playlist_imports SET last_checked_at=now(), last_error=NULL, title=COALESCE($2, title), updated_at=now() WHERE id=$1", &[id.into(), title.into()]).await;
    Ok(added)
}

/// List one playlist again and queue videos it hasn't seen.
async fn sync(app: &AppRef, row: &Value) -> Result<usize, String> {
    let id = row.i("id").unwrap_or(0);
    let url = row.s("url").unwrap_or_default();
    let skip_existing = row.get("last_checked_at").is_none() && row["import_existing"].as_bool() == Some(false);
    match list_source(&url).await {
        Ok((title, entries)) => store_listing(app, id, title, &entries, skip_existing, &Filters::of(row)).await,
        Err(e) => {
            let _ = app.db.exec("UPDATE playlist_imports SET last_checked_at=now(), last_error=$2, updated_at=now() WHERE id=$1", &[id.into(), e.as_str().into()]).await;
            Err(e)
        }
    }
}

/// After the filters change: queued videos they now leave out are skipped,
/// and videos they skipped before that now pass go back in the queue.
async fn refilter(app: &AppRef, id: i64, filters: &Filters) {
    let rows = app.db.all("SELECT video_id, title, duration, status, error FROM playlist_import_items WHERE import_id=$1 AND (status='pending' OR (status='skipped' AND error LIKE 'Filtered:%'))", &[id.into()]).await;
    let mut stmts: Vec<(&str, Vec<P>)> = Vec::new();
    for r in rows {
        let vid = r.s("video_id").unwrap_or_default();
        let reason = filters.reason(&r.s("title").unwrap_or_default(), r.get("duration").and_then(Value::as_f64), false);
        match (r.s("status").as_deref(), reason) {
            (Some("pending"), Some(why)) => stmts.push(("UPDATE playlist_import_items SET status='skipped', error=$3, updated_at=now() WHERE import_id=$1 AND video_id=$2", vec![id.into(), vid.into(), why.into()])),
            (Some("skipped"), None) => stmts.push(("UPDATE playlist_import_items SET status='pending', error=NULL, attempts=0, retry_at=NULL, updated_at=now() WHERE import_id=$1 AND video_id=$2", vec![id.into(), vid.into()])),
            _ => {}
        }
    }
    for chunk in stmts.chunks(200) {
        let _ = app.db.transaction(chunk).await;
    }
}

// ---- importing one video -------------------------------------------------------------------------

/// A post already on the site for this YouTube video or file (`sha`):
/// the uploader's own first, else anyone's. Deleted posts don't count.
async fn existing_post(app: &AppRef, user_id: i64, video_id: &str, sha: Option<&str>) -> Option<Value> {
    app.db
        .opt(
            "SELECT id, user_id, visibility FROM media_items WHERE deleted_at IS NULL AND (youtube_video_id=$2 OR ($3::text IS NOT NULL AND content_sha256=$3)) \
             ORDER BY (user_id=$1) DESC, id LIMIT 1",
            &[user_id.into(), video_id.into(), sha.map(str::to_string).into()],
        )
        .await
}

/// What happened to one video in a pass (for the importer's notice).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Outcome {
    Posted(i64),
    Failed,
    Other,
}

/// The duplicate check (always on for imports): a video already on
/// Nyxframe is not posted again. The uploader's own copy counts as this
/// video's post; someone else's is a skip that says so.
async fn skip_if_duplicate(app: &AppRef, p: &Value, vid: &str, user_id: i64, sha: Option<&str>) -> bool {
    let import_id = p.i("id").unwrap_or(0);
    let Some(m) = existing_post(app, user_id, vid, sha).await else { return false };
    let id = m.i("id");
    if m.i("user_id") == Some(user_id) {
        set_item(app, import_id, vid, "done", id, Some("Already on your channel.".into()), None).await;
        if let Some(mid) = id {
            add_to_collection(app, p, mid).await;
        }
    } else {
        let public = m.s("visibility").as_deref() == Some("public");
        set_item(app, import_id, vid, "skipped", if public { id } else { None }, Some("Already on Nyxframe (posted by someone else).".into()), None).await;
    }
    true
}

/// A downloaded video.
struct Downloaded {
    path: String,
    title: Option<String>,
    /// Age-restricted on YouTube: posted as 18+.
    adult: bool,
    /// The video's own keywords and channel name (for automatic tags).
    tags: Vec<String>,
    channel: Option<String>,
}

/// YouTube's answer to a signed-out request for an age-restricted video.
fn age_gated(e: &str) -> bool {
    let l = e.to_lowercase();
    ["confirm your age", "inappropriate for some users", "age-restricted", "age restricted"].iter().any(|k| l.contains(k))
}

/// Download a video into `dir`. Signed in, yt-dlp reports age_limit 0 even
/// for age-restricted videos (checked 2026-11-12), so the signed-out
/// attempt's "confirm your age" answer is what marks a video 18+.
async fn download(dir: &str, import_id: i64, video_id: &str, max_bytes: i64) -> Result<Downloaded, String> {
    match download_fmt(dir, import_id, video_id, max_bytes, FORMAT).await {
        // Over the limit at 1080p: 720p usually fits.
        Err(e) if too_large(&e) => {
            println!("[nyxframe] playlist {import_id} video {video_id}: {e}; trying 720p");
            download_fmt(dir, import_id, video_id, max_bytes, FORMAT_720).await
        }
        r => r,
    }
}

async fn download_fmt(dir: &str, import_id: i64, video_id: &str, max_bytes: i64, format: &str) -> Result<Downloaded, String> {
    match download_as(dir, import_id, video_id, max_bytes, false, format).await {
        Err(e) if !too_large(&e) && !fragment_error(&e) && needs_account(&e) && has_cookies() => {
            let gated = age_gated(&e);
            let r = download_as(dir, import_id, video_id, max_bytes, true, format).await;
            // Admin > YouTube shows when the cookies stop working.
            match &r {
                Ok(_) => crate::ytdlp::cookie_worked(),
                Err(e2) if needs_account(e2) && !e2.to_lowercase().contains("private") && !e2.contains("does not exist") => crate::ytdlp::cookie_trouble(e2),
                Err(_) => {}
            }
            r.map(|d| Downloaded { adult: d.adult || gated, ..d })
        }
        r => r,
    }
}

/// File-name tag per format pick and sign-in state, so a resumed part file
/// always continues the same stream (a byte-offset resume of another
/// format would corrupt it). Every tag keeps the `pl<import>_<video>.`
/// prefix that `remove_leftovers` matches.
fn variant_tag(signed_in: bool, format: &str) -> String {
    format!("{}{}", if format == FORMAT_720 { "720." } else { "" }, if signed_in { "si." } else { "" })
}

/// The error `download_as` gives for a file over the limit.
fn too_large(e: &str) -> bool {
    e.contains("larger than the upload limit")
}

/// A lost piece of an HLS download (see `RESUMES`).
fn fragment_error(e: &str) -> bool {
    let l = e.to_lowercase();
    l.contains(".part-frag") || l.contains("did not get any data blocks") || l.contains("fragment not found")
}

fn gb(n: i64) -> String {
    format!("{:.2} GB", n as f64 / 1_073_741_824.0)
}

/// One yt-dlp run, plus up to `RESUMES` re-runs that pick up a download
/// a lost HLS piece stopped.
async fn download_as(dir: &str, import_id: i64, video_id: &str, max_bytes: i64, signed_in: bool, format: &str) -> Result<Downloaded, String> {
    let mut tries = 0;
    loop {
        match download_once(dir, import_id, video_id, max_bytes, signed_in, format).await {
            Err(e) if fragment_error(&e) && tries < RESUMES => {
                tries += 1;
                println!("[nyxframe] playlist {import_id} video {video_id}: {e} (resuming, {tries}/{RESUMES})");
            }
            r => return r,
        }
    }
}

async fn download_once(dir: &str, import_id: i64, video_id: &str, max_bytes: i64, signed_in: bool, format: &str) -> Result<Downloaded, String> {
    let _ = tokio::fs::create_dir_all(dir).await;
    let (mut c, cookies) = ytdlp(signed_in).await;
    if signed_in {
        // Signed in, YouTube's default pick (web_creator) and mweb hand out
        // links that answer 403 for age-restricted videos; tv, web_safari
        // and web download fine (checked 2026-11-12).
        c.args(["--extractor-args", SIGNED_IN_CLIENTS]);
    }
    if let Some(rate) = crate::ytdlp::download_rate() {
        c.args(["--limit-rate", &rate]);
    }
    // --continue (yt-dlp's default) resumes a part file a failed try left.
    // One fragment at a time: half the threads, sockets and write bursts of
    // two, for the same file (the rate cap is the real limit anyway).
    c.args(["--no-playlist", "--no-simulate", "--continue", "--retries", "3", "--fragment-retries", "10", "--concurrent-fragments", "1", "-f", format, "--merge-output-format", "mp4", "--max-filesize"])
        .arg(max_bytes.to_string())
        .arg("-o")
        .arg(format!("{dir}/pl{import_id}_{video_id}.{}%(ext)s", variant_tag(signed_in, format)))
        .args(["--print", "before_dl:nyxsize=%(filesize,filesize_approx)s", "--print", "after_move:nyxpath=%(filepath)s", "--print", "after_move:nyxage=%(age_limit)s", "--print", "after_move:nyxtitle=%(title)s", "--print", "after_move:nyxtags=%(tags)j", "--print", "after_move:nyxchannel=%(channel)s"])
        .arg("--")
        .arg(video_id);
    let out = match c.spawn() {
        Ok(child) => tokio::time::timeout(Duration::from_secs(3600), child.wait_with_output()).await,
        Err(e) => Ok(Err(e)),
    };
    if let Some(p) = cookies {
        let _ = tokio::fs::remove_file(p).await;
    }
    let out = out.map_err(|_| "The download took over an hour.".to_string())?.map_err(|e| format!("yt-dlp could not start: {e}"))?;
    if !out.status.success() {
        return Err(ytdlp_error(&out.stderr));
    }
    parse_output(&String::from_utf8_lossy(&out.stdout), max_bytes)
}

/// Read the `nyx*=` lines `download_once` asks yt-dlp to print.
fn parse_output(text: &str, max_bytes: i64) -> Result<Downloaded, String> {
    let field = |k: &str| text.lines().rev().map(str::trim).find_map(|l| l.strip_prefix(k)).map(str::trim).filter(|v| !v.is_empty() && *v != "NA");
    let size = field("nyxsize=").and_then(|v| v.parse::<f64>().ok()).map(|v| v as i64);
    let path = field("nyxpath=").map(str::to_string).filter(|p| crate::media_files::file_size(p) > 0);
    let adult = field("nyxage=").and_then(|a| a.parse::<i64>().ok()).is_some_and(|a| a >= 18);
    let title = field("nyxtitle=").map(nyxframe_forms::clean_title).filter(|t| !t.is_empty());
    let tags: Vec<String> = field("nyxtags=").and_then(|t| serde_json::from_str::<Vec<String>>(t).ok()).unwrap_or_default().into_iter().take(80).map(|t| crate::util::cut(t.trim(), 80)).filter(|t| !t.is_empty()).collect();
    let channel = field("nyxchannel=").map(|c| crate::util::cut(c, 120)).filter(|c| !c.is_empty());
    match (path, size) {
        (Some(path), _) => Ok(Downloaded { path, title, adult, tags, channel }),
        // --max-filesize skips without an error.
        (None, Some(n)) if n > max_bytes => Err(format!("The video is {}, larger than the upload limit ({}).", gb(n), gb(max_bytes))),
        (None, _) => Err("The download came back empty.".into()),
    }
}

/// Errors that won't fix themselves by trying again later.
fn permanent(e: &str) -> bool {
    let l = e.to_lowercase();
    ["private video", "video unavailable", "has been removed", "members-only", "join this channel", "copyright", "larger than the upload limit", "not available in your country", "premieres in", "this live event"].iter().any(|k| l.contains(k))
}

/// The upload form for one video, from the playlist's settings (`row` is
/// the playlist, plus `is_new`).
pub fn form_for(row: &Value, title: &str, video_id: &str) -> crate::upload::Form {
    // Videos that were already in the playlist when it was added post
    // quietly (no Discord / follower / saved-search notices for a backlog);
    // ones added later announce like any upload.
    let announce = row["is_new"].as_bool().unwrap_or(false);
    let names = |k: &str| -> Vec<String> { row[k].as_array().into_iter().flatten().filter_map(|v| v.as_str()).map(nyxframe_forms::clean_text).filter(|s| !s.is_empty()).collect() };
    let cats = names("category_names");
    let subs = names("subcategory_names");
    let b = |k: &str, d: bool| if row[k].as_bool().unwrap_or(d) { "true" } else { "false" }.to_string();
    let mut f = crate::upload::Form::new();
    f.insert("title".into(), clean_imported_title(title, &words(&row["title_remove"])));
    f.insert("source_url".into(), video_url(video_id));
    // The playlist's tags and subcategories are a menu: upload::finalize
    // gives each video the ones that fit it (autotag::PlaylistMenu).
    f.insert("candidate_tags".into(), row.s("tags").unwrap_or_default());
    if let Some(id) = row.i("id") {
        f.insert("playlist_import_id".into(), id.to_string());
    }
    f.insert("visibility".into(), row.s("visibility").unwrap_or_else(|| "public".into()));
    f.insert("is_adult".into(), b("is_adult", false));
    f.insert("comments_enabled".into(), b("comments_enabled", true));
    f.insert("downloads_enabled".into(), b("downloads_enabled", true));
    // The title comes from YouTube and the categories from the playlist.
    f.insert("auto_ai".into(), "false".into());
    f.insert("check_site_duplicates".into(), "true".into());
    f.insert("notify".into(), if announce { "true" } else { "false" }.into());
    if let Some(main) = cats.first() {
        f.insert("category_name".into(), main.clone());
        f.insert("category_kind".into(), "video".into());
    }
    if cats.len() > 1 {
        f.insert("extra_category_names_json".into(), json!(cats[1..]).to_string());
    }
    if !subs.is_empty() {
        f.insert("candidate_subcategory_names_json".into(), json!(subs).to_string());
    }
    f
}

async fn set_item(app: &AppRef, import_id: i64, video_id: &str, status: &str, media_id: Option<i64>, error: Option<String>, retry_minutes: Option<i64>) {
    let _ = app
        .db
        .exec(
            "UPDATE playlist_import_items SET status=$3, media_id=COALESCE($4, media_id), error=$5, \
               retry_at = CASE WHEN $6::bigint IS NULL THEN NULL ELSE now() + ($6::bigint || ' minutes')::interval END, updated_at=now() \
             WHERE import_id=$1 AND video_id=$2",
            &[import_id.into(), video_id.into(), status.into(), media_id.into(), error.into(), retry_minutes.into()],
        )
        .await;
}

/// The playlist's own collection (made on first use, named after it).
async fn add_to_collection(app: &AppRef, p: &Value, media_id: i64) {
    if p["add_to_collection"].as_bool() != Some(true) {
        return;
    }
    let (import_id, user_id) = (p.i("id").unwrap_or(0), p.i("user_id").unwrap_or(0));
    let current = app.db.opt("SELECT collection_id FROM playlist_imports WHERE id=$1", &[import_id.into()]).await.and_then(|r| r.i("collection_id"));
    let mut cid = match current {
        Some(c) => app.db.opt("SELECT id FROM media_collections WHERE id=$1 AND user_id=$2", &[c.into(), user_id.into()]).await.and_then(|r| r.i("id")),
        None => None,
    };
    if cid.is_none() {
        let name = crate::util::cut(&p.s("title").unwrap_or_else(|| "YouTube playlist".into()), 100);
        let public = p.s("visibility").as_deref() == Some("public");
        cid = app
            .db
            .opt("INSERT INTO media_collections (user_id, name, description, is_public) VALUES ($1, $2, $3, $4) RETURNING id", &[user_id.into(), name.into(), "Imported from a YouTube playlist.".into(), public.into()])
            .await
            .and_then(|r| r.i("id"));
        if let Some(c) = cid {
            let _ = app.db.exec("UPDATE playlist_imports SET collection_id=$2 WHERE id=$1", &[import_id.into(), c.into()]).await;
        }
    }
    if let Some(c) = cid {
        let _ = app.db.exec("INSERT INTO media_collection_items (collection_id, media_id) VALUES ($1, $2) ON CONFLICT DO NOTHING", &[c.into(), media_id.into()]).await;
        let _ = app.db.exec("UPDATE media_collections SET updated_at=now() WHERE id=$1", &[c.into()]).await;
    }
}

/// Download and post one pending video. `item` holds the item's columns
/// and the playlist as `p`.
async fn import_item(app: &AppRef, item: &Value) -> Outcome {
    let mut p = item["p"].clone();
    p["is_new"] = item["is_new"].clone();
    let (import_id, vid) = (item.i("import_id").unwrap_or(0), item.s("video_id").unwrap_or_default());
    let user_id = p.i("user_id").unwrap_or(0);
    // The filters may have changed since it was queued.
    if let Some(why) = Filters::of(&p).reason(&item.s("title").unwrap_or_default(), item.get("duration").and_then(Value::as_f64), false) {
        set_item(app, import_id, &vid, "skipped", None, Some(why), None).await;
        return Outcome::Other;
    }
    // Duplicate check before downloading: the same YouTube video.
    if skip_if_duplicate(app, &p, &vid, user_id, None).await {
        return Outcome::Other;
    }
    let Some((user, banned)) = app.get_user_ban(user_id).await else { return Outcome::Other };
    if banned {
        return Outcome::Other;
    }
    let attempts = item.i("attempts").unwrap_or(0) + 1;
    let _ = app.db.exec("UPDATE playlist_import_items SET status='downloading', attempts=$3, updated_at=now() WHERE import_id=$1 AND video_id=$2", &[import_id.into(), vid.as_str().into(), attempts.into()]).await;
    let dir = downloads_dir(app);
    let t0 = std::time::Instant::now();
    let Downloaded { path, title: yt_title, adult, tags: yt_tags, channel } = match download(&dir, import_id, &vid, app.settings.max_upload_bytes).await {
        Ok(d) => d,
        Err(e) => {
            let outcome = retry_or_fail(app, import_id, &vid, attempts, e).await;
            // A retry resumes the part file; a final failure drops it.
            if outcome == Outcome::Failed {
                remove_leftovers(&dir, &format!("pl{import_id}_{vid}."), 0).await;
            }
            return outcome;
        }
    };
    // And after: the same file under another source (a re-upload).
    let sha = crate::media_files::sha256_file(&path).await;
    if skip_if_duplicate(app, &p, &vid, user_id, sha.as_deref()).await {
        let _ = tokio::fs::remove_file(&path).await;
        return Outcome::Other;
    }
    let title = yt_title.or_else(|| item.s("title")).unwrap_or_else(|| format!("YouTube video {vid}"));
    let mut form = form_for(&p, &title, &vid);
    // For the automatic tags (autotag.rs): what YouTube says about the video
    // and the playlist it came from.
    form.insert("source_tags_json".into(), json!(yt_tags).to_string());
    if let Some(c) = channel {
        form.insert("source_channel".into(), c);
    }
    if let Some(t) = p.s("title") {
        form.insert("source_playlist".into(), t);
    }
    if adult {
        form.insert("is_adult".into(), "true".into());
    }
    let size = crate::media_files::file_size(&path);
    let filename = format!("{}.mp4", crate::util::cut(&form["title"], 100).replace(['/', '\\'], "_"));
    // Links in the post (and any Discord notice) use the site's public address.
    let origin = app.settings.public_origin.trim_end_matches('/');
    let (proto, host) = origin.split_once("://").unwrap_or(("http", origin));
    let req = crate::upload::job_req(app, &json!({ "host": host, "x-forwarded-proto": proto }));
    let moved = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let (status, body) = {
        let moved = moved.clone();
        crate::upload::finalize(&req, &user, path.clone(), size, &filename, &form, move |s| {
            if let crate::upload::Stage::Source(p, _) = s {
                *moved.lock().unwrap_or_else(|e| e.into_inner()) = Some(p);
            }
        })
        .await
    };
    let moved = moved.lock().unwrap_or_else(|e| e.into_inner()).take();
    for p in [Some(path), moved].into_iter().flatten() {
        let _ = tokio::fs::remove_file(p).await;
    }
    let ms = t0.elapsed().as_millis() as i64;
    if status == 200 {
        let media_id = body["media"].i("id");
        app.telemetry.record("playlist_import", Some("video"), Some("success"), Some(ms), Some(json!({ "import_id": import_id, "media_id": media_id, "bytes": size })));
        set_item(app, import_id, &vid, "done", media_id, None, None).await;
        if let Some(m) = media_id {
            add_to_collection(app, &p, m).await;
            return Outcome::Posted(m);
        }
        Outcome::Other
    } else {
        let detail = body.s("detail").unwrap_or_else(|| "Posting the video failed.".into());
        app.telemetry.record("playlist_import", Some("video"), Some("error"), Some(ms), Some(json!({ "import_id": import_id, "status": status, "detail": detail })));
        // A rejected form (4xx) fails the same way every time.
        if status < 500 {
            set_item(app, import_id, &vid, "failed", None, Some(detail), None).await;
            Outcome::Failed
        } else {
            retry_or_fail(app, import_id, &vid, attempts, detail).await
        }
    }
}

/// After a failed try: back in the queue later (30 min, 1 h, 2 h ...) or,
/// for errors that won't go away or after the last try, failed.
async fn retry_or_fail(app: &AppRef, import_id: i64, vid: &str, attempts: i64, e: String) -> Outcome {
    let retry = !permanent(&e) && attempts < MAX_ATTEMPTS;
    println!("[nyxframe] playlist {import_id} video {vid}: {e}{}", if retry { " (will retry)" } else { "" });
    if retry {
        set_item(app, import_id, vid, "pending", None, Some(e), Some(30 * (1 << (attempts - 1)))).await;
        Outcome::Other
    } else {
        set_item(app, import_id, vid, "failed", None, Some(e), None).await;
        Outcome::Failed
    }
}

/// Where videos download to: the large root (the terabyte store) when the
/// pool has one, so big files are renamed into place on the same drive
/// instead of copied across USB drives; else the staging dir.
fn downloads_dir(app: &crate::app::App) -> String {
    let root = crate::storage::large().1.unwrap_or_else(|| crate::serve::staging_dir(app));
    format!("{root}/_playlist_downloads")
}

/// Delete files in `dir` starting with `prefix` that are older than
/// `min_age_secs` (0 = all).
async fn remove_leftovers(dir: &str, prefix: &str, min_age_secs: u64) {
    if let Ok(mut rd) = tokio::fs::read_dir(dir).await {
        let now = std::time::SystemTime::now();
        while let Ok(Some(e)) = rd.next_entry().await {
            if !e.file_name().to_string_lossy().starts_with(prefix) {
                continue;
            }
            let age = e.metadata().await.ok().and_then(|m| m.modified().ok()).and_then(|m| now.duration_since(m).ok()).map_or(u64::MAX, |d| d.as_secs());
            if age >= min_age_secs {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
}

/// The importer's notice for one pass: "Nekopara Vol 1: 3 new videos
/// posted", "…: 1 video failed".
pub fn notice_text(title: &str, posted: usize, failed: usize) -> Option<String> {
    let n = |k: usize, one: &str, many: &str| format!("{k} {}", if k == 1 { one } else { many });
    let parts: Vec<String> = [(posted > 0).then(|| format!("{} posted", n(posted, "new video", "new videos"))), (failed > 0).then(|| format!("{} failed", n(failed, "video", "videos")))].into_iter().flatten().collect();
    (!parts.is_empty()).then(|| format!("{title}: {}", parts.join(", ")))
}

// ---- the background pass ---------------------------------------------------------------------------

struct Running;
impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

const ACTIVE: &str = "enabled AND archived_at IS NULL";

/// Background pass: list playlists that are due, then download a few
/// pending videos, one at a time. Only one pass runs at once.
pub async fn sweep(app: AppRef) -> Option<Value> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return None;
    }
    let _running = Running;
    if crate::jobs::io_stalled() {
        return None;
    }
    // Videos left "downloading" by a restart go back in the queue: right
    // away on this process's first pass (nothing of ours can be running
    // yet), else only when clearly stuck.
    static BOOTED: AtomicBool = AtomicBool::new(false);
    let first = !BOOTED.swap(true, Ordering::SeqCst);
    let stuck = if first { "status='downloading'" } else { "status='downloading' AND updated_at < now() - interval '2 hours'" };
    let _ = app.db.exec(&format!("UPDATE playlist_import_items SET status='pending' WHERE {stuck}"), &[]).await;
    // Part files are kept between tries (the next try resumes them);
    // ones nobody came back for in a day go. Also the old staging location.
    remove_leftovers(&downloads_dir(&app), "pl", 86400).await;
    if first {
        remove_leftovers(&format!("{}/_playlist_downloads", crate::serve::staging_dir(&app)), "pl", 86400).await;
    }
    let due = app
        .db
        .all(
            &format!("SELECT * FROM playlist_imports WHERE {ACTIVE} AND (last_checked_at IS NULL OR last_checked_at < now() - make_interval(mins => check_every_minutes)) ORDER BY last_checked_at NULLS FIRST LIMIT 5"),
            &[],
        )
        .await;
    let (mut listed, mut added, mut imported) = (0, 0, 0);
    for row in &due {
        match sync(&app, row).await {
            Ok(n) => {
                listed += 1;
                added += n;
            }
            Err(e) => println!("[nyxframe] playlist {} listing failed: {e}", row.i("id").unwrap_or(0)),
        }
    }
    let items = app
        .db
        .all(
            &format!(
                "SELECT i.import_id, i.video_id, i.title, i.attempts, i.duration, (i.created_at > p.created_at + interval '10 minutes') AS is_new, to_jsonb(p) AS p \
                 FROM playlist_import_items i JOIN playlist_imports p ON p.id = i.import_id \
                 WHERE p.{ACTIVE} AND i.status='pending' AND (i.retry_at IS NULL OR i.retry_at <= now()) \
                 ORDER BY i.priority DESC, i.attempts, i.created_at, CASE WHEN p.source_kind = 'channel' THEN -i.position ELSE i.position END LIMIT $1"
            ),
            &[DOWNLOADS_PER_PASS.into()],
        )
        .await;
    // Per playlist: (posted, failed, last post, the playlist row).
    let mut notes: HashMap<i64, (usize, usize, Option<i64>, Value)> = HashMap::new();
    for item in items {
        if crate::jobs::io_stalled() {
            break;
        }
        let outcome = import_item(&app, &item).await;
        imported += 1;
        let e = notes.entry(item.i("import_id").unwrap_or(0)).or_insert_with(|| (0, 0, None, item["p"].clone()));
        match outcome {
            Outcome::Posted(m) => {
                e.0 += 1;
                e.2 = Some(m);
            }
            Outcome::Failed => e.1 += 1,
            Outcome::Other => {}
        }
    }
    for (posted, failed, last, p) in notes.into_values() {
        if p["notify_owner"].as_bool() == Some(false) {
            continue;
        }
        if let Some(text) = notice_text(&p.s("title").unwrap_or_else(|| "YouTube playlist".into()), posted, failed) {
            crate::routes::notify::create(&app, p.i("user_id").unwrap_or(0), None, "playlist_import", last, Some(&text)).await;
        }
    }
    (listed + added + imported > 0).then(|| json!({ "listed": listed, "new_videos": added, "processed": imported }))
}

/// Start a pass now (after a playlist is added or "Check now").
fn kick(app: &AppRef) {
    let a = app.clone();
    tokio::spawn(async move {
        let _ = sweep(a).await;
    });
}

// ---- API ------------------------------------------------------------------------------------------

/// Settings from a create/update body, checked. Fields the body leaves out
/// keep `prev`'s value (older apps send only part of them).
struct Settings {
    categories: Vec<String>,
    subcategories: Vec<String>,
    tags: String,
    visibility: String,
    check_every: i64,
    filters: Filters,
    title_remove: Vec<String>,
    add_to_collection: bool,
    notify_owner: bool,
}

fn names(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).into_iter().flatten().filter_map(|x| x.as_str()).map(nyxframe_forms::clean_text).filter(|s| !s.is_empty()).map(|s| crate::util::cut(&s, 80)).collect()
}

fn read_settings(req: &Req, prev: Option<&Value>) -> Result<Settings, Reply> {
    let empty = json!({});
    let prev = prev.unwrap_or(&empty);
    let pick = |k: &str| req.json.get(k).unwrap_or(&prev[k]).clone();
    let categories = names(Some(&pick("category_names")));
    let subcategories = names(Some(&pick("subcategory_names")));
    if categories.is_empty() {
        return Err(Reply::err(400, "Pick the main category the videos go in."));
    }
    if let Some(e) = nyxframe_forms::placement_error(&categories, &subcategories) {
        return Err(Reply::err(400, e));
    }
    let visibility = vstr_or(&pick("visibility"), "public").to_lowercase();
    if !matches!(visibility.as_str(), "public" | "unlisted" | "private") {
        return Err(Reply::err(400, "Visibility must be public, unlisted, or private."));
    }
    let tags = crate::media::parse_tags(&vstr_or(&pick("tags"), ""), req.app.settings.max_tag_length, req.app.settings.max_tags_per_upload).join(", ");
    let check_every = num(&pick("check_every_minutes")).unwrap_or(CHECK_EVERY_MINUTES);
    if !SCHEDULES.contains(&check_every) {
        return Err(Reply::err(400, "Pick how often to check: 15 or 30 minutes, or 1, 3, 6, 12 or 24 hours."));
    }
    let secs = |k: &str| num(&pick(k)).filter(|n| *n > 0);
    let (min_seconds, max_seconds) = (secs("min_seconds"), secs("max_seconds"));
    if let (Some(a), Some(b)) = (min_seconds, max_seconds) {
        if a > b {
            return Err(Reply::err(400, "The shortest length is longer than the longest one."));
        }
    }
    let bool_of = |k: &str, d: bool| match pick(k) {
        Value::Bool(b) => b,
        Value::String(s) => matches!(s.as_str(), "true" | "1" | "on" | "yes"),
        _ => d,
    };
    let filters = Filters { min_seconds, max_seconds, skip_shorts: bool_of("skip_shorts", false), include: words(&pick("include_words")), exclude: words(&pick("exclude_words")) };
    Ok(Settings {
        categories,
        subcategories,
        tags,
        visibility,
        check_every,
        filters,
        title_remove: words(&pick("title_remove")),
        add_to_collection: bool_of("add_to_collection", false),
        notify_owner: bool_of("notify_owner", true),
    })
}

fn vstr_or(v: &Value, d: &str) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => d.to_string(),
        other => other.to_string(),
    }
}

fn num(v: &Value) -> Option<i64> {
    match v {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f as i64)),
        Value::String(s) => s.trim().parse::<f64>().ok().map(|f| f as i64),
        _ => None,
    }
}

fn flag(req: &Req, k: &str, d: bool) -> bool {
    match req.json.get(k) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.as_str(), "true" | "1" | "on" | "yes"),
        _ => d,
    }
}

const SELECT: &str = "SELECT p.*, \
   p.last_checked_at + make_interval(mins => p.check_every_minutes) AS next_check_at, \
   (SELECT COUNT(*) FROM playlist_import_items i WHERE i.import_id=p.id AND i.status='done') AS done_count, \
   (SELECT COUNT(*) FROM playlist_import_items i WHERE i.import_id=p.id AND i.status IN ('pending','downloading')) AS pending_count, \
   (SELECT COUNT(*) FROM playlist_import_items i WHERE i.import_id=p.id AND i.status='failed') AS failed_count, \
   (SELECT COUNT(*) FROM playlist_import_items i WHERE i.import_id=p.id AND i.status='skipped') AS skipped_count \
 FROM playlist_imports p";

async fn owned(req: &Req, user_id: i64) -> R<Value> {
    let id = req.pi("playlist_id").ok_or_else(|| Reply::err(404, "Playlist not found."))?;
    req.app.db.opt(&format!("{SELECT} WHERE p.id=$1 AND p.user_id=$2"), &[id.into(), user_id.into()]).await.ok_or_else(|| Reply::err(404, "Playlist not found."))
}

async fn one(app: &AppRef, id: i64) -> Option<Value> {
    app.db.opt(&format!("{SELECT} WHERE p.id=$1"), &[id.into()]).await
}

/// GET /api/playlists: the signed-in user's playlists (active and saved /
/// archived) with counts.
pub async fn list(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let rows = req.app.db.all(&format!("{SELECT} WHERE p.user_id=$1 ORDER BY p.archived_at IS NOT NULL, p.created_at DESC"), &[uid(&user).into()]).await;
    Ok(Reply::ok(json!({
        "playlists": rows, "check_every_minutes": CHECK_EVERY_MINUTES, "schedules": SCHEDULES,
        "max_categories": nyxframe_forms::MAX_CATEGORIES, "max_subcategories": nyxframe_forms::MAX_SUBCATEGORIES,
    })))
}

/// POST /api/playlists {url, category_names, subcategory_names, tags, visibility, is_adult, comments_enabled,
/// downloads_enabled, import_existing, check_every_minutes, min_seconds, max_seconds, skip_shorts, include_words,
/// exclude_words, title_remove, add_to_collection, notify_owner}
///
/// Reads the playlist or channel (so a wrong or private link is caught here)
/// and saves it with its videos queued. That runs in its own task: once the
/// request is in, closing the page can't cancel it, and the downloads after
/// it are all server-side. A link saved before (archived) is restored with
/// the new settings, keeping track of the videos it already did.
pub async fn create(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let u = uid(&user);
    let url = req.js("url").unwrap_or_default();
    let Some(src) = parse_source(&url) else {
        return Err(Reply::err(400, "Paste a YouTube playlist link (it has \u{201c}list=\u{201d} in it) or a channel link (youtube.com/@name). Mixes aren't supported."));
    };
    let s = read_settings(&req, None)?;
    let count = req.app.db.opt("SELECT COUNT(*) AS n FROM playlist_imports WHERE user_id=$1 AND archived_at IS NULL", &[u.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
    // The site owner follows as many as they like (2026-12-08: every saved playlist re-imports).
    if count >= MAX_PER_USER && !crate::app::is_site_owner(&user) {
        return Err(Reply::err(400, format!("You can follow up to {MAX_PER_USER} playlists at once. Remove one first (it stays saved).")));
    }
    let existing = req.app.db.opt("SELECT id, archived_at FROM playlist_imports WHERE user_id=$1 AND playlist_id=$2", &[u.into(), src.key.as_str().into()]).await;
    if existing.as_ref().is_some_and(|r| r.get("archived_at").is_none()) {
        return Err(Reply::err(409, "You already import this playlist."));
    }
    let flags = (flag(&req, "is_adult", false), flag(&req, "comments_enabled", true), flag(&req, "downloads_enabled", true), flag(&req, "import_existing", true));
    let restore = existing.and_then(|r| r.i("id"));
    let app = req.app.clone();
    let job = tokio::spawn(async move { add_playlist(app, u, src, s, flags, restore).await });
    match job.await {
        Ok(r) => r,
        Err(_) => Err(Reply::err(500, "Could not save the playlist.")),
    }
}

async fn add_playlist(app: AppRef, u: i64, src: Source, s: Settings, (is_adult, comments, downloads, import_existing): (bool, bool, bool, bool), restore: Option<i64>) -> R<Reply> {
    let (title, entries) = list_source(&src.url).await.map_err(|e| Reply::err(400, format!("Couldn't read that {}: {e}", if src.kind == "channel" { "channel" } else { "playlist" })))?;
    let f = &s.filters;
    let params: Vec<P> = vec![
        u.into(),
        src.url.as_str().into(),
        src.key.as_str().into(),
        title.clone().into(),
        P::Json(json!(s.categories)),
        P::Json(json!(s.subcategories)),
        s.tags.clone().into(),
        s.visibility.clone().into(),
        is_adult.into(),
        comments.into(),
        downloads.into(),
        import_existing.into(),
        s.check_every.into(),
        src.kind.into(),
        f.min_seconds.into(),
        f.max_seconds.into(),
        f.skip_shorts.into(),
        P::Json(json!(f.include)),
        P::Json(json!(f.exclude)),
        P::Json(json!(s.title_remove)),
        s.add_to_collection.into(),
        s.notify_owner.into(),
    ];
    let id = match restore {
        Some(id) => {
            app.db
                .exec(
                    "UPDATE playlist_imports SET url=$2, title=COALESCE($4, title), category_names=$5, subcategory_names=$6, tags=$7, visibility=$8, is_adult=$9, comments_enabled=$10, downloads_enabled=$11, \
                       check_every_minutes=$13, source_kind=$14, min_seconds=$15, max_seconds=$16, skip_shorts=$17, include_words=$18, exclude_words=$19, title_remove=$20, add_to_collection=$21, notify_owner=$22, \
                       archived_at=NULL, enabled=true, last_error=NULL, updated_at=now() WHERE id=$23 AND user_id=$1 AND playlist_id=$3 AND $12::bool IS NOT NULL",
                    &params.into_iter().chain([id.into()]).collect::<Vec<_>>(),
                )
                .await
                .map_err(|e| Reply::err(500, format!("Could not save the playlist: {e}")))?;
            id
        }
        None => app
            .db
            .one(
                "INSERT INTO playlist_imports (user_id, url, playlist_id, title, category_names, subcategory_names, tags, visibility, is_adult, comments_enabled, downloads_enabled, import_existing, \
                   check_every_minutes, source_kind, min_seconds, max_seconds, skip_shorts, include_words, exclude_words, title_remove, add_to_collection, notify_owner) \
                 VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22) ON CONFLICT (user_id, playlist_id) DO NOTHING RETURNING id",
                &params,
            )
            .await
            .map_err(|e| Reply::err(500, format!("Could not save the playlist: {e}")))?
            .and_then(|r| r.i("id"))
            .ok_or_else(|| Reply::err(409, "You already import this playlist."))?,
    };
    // This listing is the first check: no second read of the playlist. A
    // restored one only queues what it hasn't seen.
    let queued = store_listing(&app, id, title.clone(), &entries, restore.is_none() && !import_existing, &s.filters).await.unwrap_or(0);
    kick(&app);
    let videos = entries.iter().filter(|e| !e.unavailable).count();
    Ok(Reply::json(201, json!({ "playlist": one(&app, id).await, "videos": videos, "queued": queued, "title": title, "restored": restore.is_some() })))
}

/// PATCH /api/playlists/{id}: change its settings, pause/resume
/// (`enabled`), or restore a saved one (`archived: false`).
pub async fn update(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let row = owned(&req, uid(&user)).await?;
    let id = row.i("id").unwrap_or(0);
    let db = &req.app.db;
    let mut applied = 0usize;
    let settings_keys = ["category_names", "subcategory_names", "tags", "visibility", "check_every_minutes", "min_seconds", "max_seconds", "skip_shorts", "include_words", "exclude_words", "title_remove", "add_to_collection", "notify_owner", "is_adult", "comments_enabled", "downloads_enabled"];
    if settings_keys.iter().any(|k| req.json.get(*k).is_some()) {
        let s = read_settings(&req, Some(&row))?;
        let f = &s.filters;
        db.exec(
            "UPDATE playlist_imports SET category_names=$2, subcategory_names=$3, tags=$4, visibility=$5, is_adult=$6, comments_enabled=$7, downloads_enabled=$8, check_every_minutes=$9, \
               min_seconds=$10, max_seconds=$11, skip_shorts=$12, include_words=$13, exclude_words=$14, title_remove=$15, add_to_collection=$16, notify_owner=$17, updated_at=now() WHERE id=$1",
            &[
                id.into(),
                P::Json(json!(s.categories)),
                P::Json(json!(s.subcategories)),
                s.tags.into(),
                s.visibility.into(),
                flag(&req, "is_adult", row["is_adult"].as_bool().unwrap_or(false)).into(),
                flag(&req, "comments_enabled", row["comments_enabled"].as_bool().unwrap_or(true)).into(),
                flag(&req, "downloads_enabled", row["downloads_enabled"].as_bool().unwrap_or(true)).into(),
                s.check_every.into(),
                f.min_seconds.into(),
                f.max_seconds.into(),
                f.skip_shorts.into(),
                P::Json(json!(f.include)),
                P::Json(json!(f.exclude)),
                P::Json(json!(s.title_remove)),
                s.add_to_collection.into(),
                s.notify_owner.into(),
            ],
        )
        .await
        .map_err(crate::media::query_failed)?;
        if *f != Filters::of(&row) {
            refilter(&req.app, id, f).await;
        }
        // New / removed categories and subcategories reach the videos this
        // playlist already posted (and your own posts it matched).
        let old = (names(row.get("category_names")), names(row.get("subcategory_names")));
        if !same_list(&old.0, &s.categories) || !same_list(&old.1, &s.subcategories) {
            applied = apply_placement(&req.app, id, uid(&user), &old, (&s.categories, &s.subcategories)).await;
            if applied > 0 {
                db.clear_cached();
            }
        }
    }
    if let Some(Value::Bool(false)) = req.json.get("archived") {
        let active = db.opt("SELECT COUNT(*) AS n FROM playlist_imports WHERE user_id=$1 AND archived_at IS NULL", &[uid(&user).into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
        if row.get("archived_at").is_some() && active >= MAX_PER_USER && !crate::app::is_site_owner(&user) {
            return Err(Reply::err(400, format!("You can follow up to {MAX_PER_USER} playlists at once. Remove one first (it stays saved).")));
        }
        // Back to work: listed again on the next pass.
        db.exec("UPDATE playlist_imports SET archived_at=NULL, enabled=true, last_checked_at = CASE WHEN last_checked_at IS NULL THEN NULL ELSE now() - interval '2 days' END, updated_at=now() WHERE id=$1", &[id.into()])
            .await
            .map_err(crate::media::query_failed)?;
        kick(&req.app);
    }
    if let Some(Value::Bool(on)) = req.json.get("enabled") {
        db.exec("UPDATE playlist_imports SET enabled=$2, updated_at=now() WHERE id=$1", &[id.into(), (*on).into()]).await.map_err(crate::media::query_failed)?;
        if *on {
            kick(&req.app);
        }
    }
    Ok(Reply::ok(json!({ "playlist": one(&req.app, id).await, "applied": applied })))
}

fn same_list(a: &[String], b: &[String]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| nyxframe_forms::same_name(x, y))
}

/// What a post's placement becomes when its playlist's lists go from `old`
/// to `new` (names). Only the difference is applied, so a category or
/// subcategory added to one post by hand stays. `cur` = (main id, extra
/// ids, [(sub id, sub name)]). Category ids by playlist name come in
/// `old_ids` / `new_ids` (main first). Returns (main, extras, sub names to
/// keep, sub names to add); `None` subs = leave them alone.
pub fn placement_diff(
    cur: (Option<i64>, &[i64], &[(i64, String)]),
    old_ids: &[i64],
    new_ids: &[i64],
    old_subs: &[String],
    new_subs: &[String],
) -> (Option<i64>, Vec<i64>, Option<(Vec<i64>, Vec<String>)>) {
    let (cur_main, cur_extras, cur_subs) = cur;
    // Main: follows the playlist's main if the post still has the old one.
    let main = match (old_ids.first(), new_ids.first()) {
        (old_main, Some(new_main)) if old_main != Some(new_main) && (cur_main == old_main.copied() || cur_main.is_none()) => Some(*new_main),
        _ => cur_main,
    };
    let removed: Vec<i64> = old_ids.iter().filter(|i| !new_ids.contains(i)).copied().collect();
    let mut extras: Vec<i64> = cur_extras.iter().filter(|i| !removed.contains(i) && Some(**i) != main).copied().collect();
    // Every category the playlist lists now (a main it moved off of stays
    // only if it's still listed).
    for i in new_ids {
        if Some(*i) != main && !extras.contains(i) {
            extras.push(*i);
        }
    }
    extras.truncate(crate::media::MAX_EXTRA_CATEGORIES);
    let subs = if main != cur_main {
        // Subcategories live under the main category: the new main gets the playlist's.
        Some((vec![], new_subs.to_vec()))
    } else if !same_list(old_subs, new_subs) {
        let gone = |n: &str| old_subs.iter().any(|o| nyxframe_forms::same_name(o, n)) && !new_subs.iter().any(|x| nyxframe_forms::same_name(x, n));
        let keep: Vec<i64> = cur_subs.iter().filter(|(_, n)| !gone(n)).map(|(i, _)| *i).collect();
        let add: Vec<String> = new_subs.iter().filter(|n| !cur_subs.iter().any(|(_, c)| nyxframe_forms::same_name(c, n))).cloned().collect();
        Some((keep, add))
    } else {
        None
    };
    (main, extras, subs)
}

/// Apply a playlist's changed categories / subcategories to every post it
/// is tied to (posted by it, or your own post it found already on the
/// site). Returns how many posts changed.
async fn apply_placement(app: &AppRef, import_id: i64, user_id: i64, old: &(Vec<String>, Vec<String>), new: (&[String], &[String])) -> usize {
    let db = &app.db;
    let lookup = |n: String| async move {
        let slug = crate::util::slugify(&n);
        db.opt("SELECT id FROM categories WHERE name=$1 OR slug=$2", &[n.into(), slug.into()]).await.and_then(|r| r.i("id"))
    };
    let mut old_ids = Vec::new();
    for n in &old.0 {
        if let Some(i) = lookup(n.clone()).await {
            old_ids.push(i);
        }
    }
    let mut new_ids = Vec::new();
    for n in new.0 {
        if let Some(i) = crate::media::find_or_create_category(db, n, "video", user_id).await {
            if !new_ids.contains(&i) {
                new_ids.push(i);
            }
        }
    }
    let posts = db
        .all(
            "SELECT m.id, m.category_id FROM playlist_import_items i JOIN media_items m ON m.id = i.media_id \
             WHERE i.import_id=$1 AND i.status='done' AND m.user_id=$2 AND m.deleted_at IS NULL",
            &[import_id.into(), user_id.into()],
        )
        .await;
    if posts.is_empty() {
        return 0;
    }
    let ids: Vec<i64> = posts.iter().filter_map(|r| r.i("id")).collect();
    let extra_rows = db.all("SELECT media_id, category_id FROM media_item_categories WHERE media_id = ANY($1) ORDER BY media_id, position", &[P::IntArray(ids.clone())]).await;
    let sub_rows = db
        .all("SELECT ms.media_id, ms.subcategory_id, s.name FROM media_item_subcategories ms JOIN subcategories s ON s.id = ms.subcategory_id WHERE ms.media_id = ANY($1) ORDER BY ms.media_id, ms.position", &[P::IntArray(ids)])
        .await;
    let mut changed = 0;
    for p in &posts {
        let mid = p.i("id").unwrap_or(0);
        let cur_main = p.i("category_id");
        let cur_extras: Vec<i64> = extra_rows.iter().filter(|r| r.i("media_id") == Some(mid)).filter_map(|r| r.i("category_id")).collect();
        let cur_subs: Vec<(i64, String)> = sub_rows.iter().filter(|r| r.i("media_id") == Some(mid)).filter_map(|r| Some((r.i("subcategory_id")?, r.s("name").unwrap_or_default()))).collect();
        let (main, extras, subs) = placement_diff((cur_main, &cur_extras, &cur_subs), &old_ids, &new_ids, &old.1, new.1);
        let mut did = false;
        if main != cur_main {
            if let Some(m) = main {
                let _ = db.exec("UPDATE media_items SET category_id=$2 WHERE id=$1", &[mid.into(), m.into()]).await;
                did = true;
            }
        }
        if extras != cur_extras {
            crate::media::write_extra_categories(db, mid, &extras).await;
            did = true;
        }
        if let (Some((keep, add)), Some(m)) = (subs, main) {
            let mut want = keep;
            if let Ok(made) = crate::media::resolve_subcategory_ids(db, m, vec![], add, user_id).await {
                for i in made {
                    if !want.contains(&i) {
                        want.push(i);
                    }
                }
            }
            want.truncate(crate::media::MAX_SUBCATEGORIES);
            let cur: Vec<i64> = cur_subs.iter().map(|s| s.0).collect();
            if want != cur {
                crate::media::write_subcategories(db, mid, &want).await;
                did = true;
            }
        }
        if did {
            changed += 1;
        }
    }
    println!("[nyxframe] playlist {import_id}: new categories applied to {changed} of {} posts", posts.len());
    changed
}

/// DELETE /api/playlists/{id}: stop importing. The playlist stays saved
/// (archived, restorable; posts already made stay). `?forever=1` on a
/// saved one deletes it for good.
pub async fn remove(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let row = owned(&req, uid(&user)).await?;
    let id = row.i("id").unwrap_or(0);
    if req.q("forever").as_deref() == Some("1") && row.get("archived_at").is_some() {
        req.app.db.exec("DELETE FROM playlist_imports WHERE id=$1", &[id.into()]).await.map_err(crate::media::query_failed)?;
        return Ok(Reply::ok(json!({ "ok": true, "deleted": true })));
    }
    req.app.db.exec("UPDATE playlist_imports SET archived_at=now(), enabled=false, updated_at=now() WHERE id=$1", &[id.into()]).await.map_err(crate::media::query_failed)?;
    Ok(Reply::ok(json!({ "ok": true, "archived": true })))
}

/// POST /api/playlists/{id}/check: list it again now, and retry failed videos.
pub async fn check_now(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let row = owned(&req, uid(&user)).await?;
    let id = row.i("id").unwrap_or(0);
    // Keep "never checked" (NULL) as is: it decides what "new videos only" skips.
    let _ = req.app.db.exec("UPDATE playlist_imports SET last_checked_at = CASE WHEN last_checked_at IS NULL THEN NULL ELSE now() - interval '2 days' END WHERE id=$1", &[id.into()]).await;
    if req.jb("retry_failed") {
        let _ = req.app.db.exec("UPDATE playlist_import_items SET status='pending', attempts=0, retry_at=NULL, error=NULL, updated_at=now() WHERE import_id=$1 AND status='failed'", &[id.into()]).await;
    }
    kick(&req.app);
    Ok(Reply::ok(json!({ "ok": true, "busy": RUNNING.load(Ordering::SeqCst) })))
}

/// POST /api/playlists/check-all: every active playlist of yours, now.
pub async fn check_all(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let n = req
        .app
        .db
        .exec(&format!("UPDATE playlist_imports SET last_checked_at = now() - interval '2 days' WHERE user_id=$1 AND {ACTIVE} AND last_checked_at IS NOT NULL"), &[uid(&user).into()])
        .await
        .unwrap_or(0);
    kick(&req.app);
    Ok(Reply::ok(json!({ "ok": true, "playlists": n })))
}

/// POST /api/playlists/{id}/items/{video_id} {action: skip | retry | front}:
/// leave a video out, try it again, or download it next.
pub async fn item_action(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let row = owned(&req, uid(&user)).await?;
    let id = row.i("id").unwrap_or(0);
    let vid = req.p("video_id");
    let db = &req.app.db;
    let action = req.js("action").unwrap_or_default();
    let (sql, msg) = match action.as_str() {
        "skip" => ("UPDATE playlist_import_items SET status='skipped', error='Skipped by you.', retry_at=NULL, updated_at=now() WHERE import_id=$1 AND video_id=$2 AND status IN ('pending','failed')", "That video can't be skipped now."),
        "retry" => (
            "UPDATE playlist_import_items SET status='pending', attempts=0, retry_at=NULL, error=NULL, priority=GREATEST(priority, 1), updated_at=now() WHERE import_id=$1 AND video_id=$2 AND status IN ('failed','skipped')",
            "Only failed or skipped videos can be retried.",
        ),
        "front" => (
            "UPDATE playlist_import_items SET priority=(SELECT COALESCE(MAX(priority), 0) + 1 FROM playlist_import_items), retry_at=NULL, updated_at=now() WHERE import_id=$1 AND video_id=$2 AND status='pending'",
            "Only waiting videos can be moved to the front.",
        ),
        _ => return Err(Reply::err(400, "Unknown action: use skip, retry or front.")),
    };
    let n = db.exec(sql, &[id.into(), vid.as_str().into()]).await.map_err(crate::media::query_failed)?;
    if n == 0 {
        return Err(Reply::err(409, msg));
    }
    if action != "skip" {
        kick(&req.app);
    }
    Ok(Reply::ok(json!({ "ok": true })))
}

/// GET /api/playlists/{id}/items: its videos (in progress first).
pub async fn items(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let row = owned(&req, uid(&user)).await?;
    let rows = req
        .app
        .db
        .all(
            "SELECT i.video_id, i.title, i.position, i.status, i.media_id, i.attempts, i.error, i.retry_at, i.updated_at, i.duration, i.priority, m.title AS media_title \
             FROM playlist_import_items i LEFT JOIN media_items m ON m.id = i.media_id AND m.deleted_at IS NULL \
             WHERE i.import_id=$1 ORDER BY CASE i.status WHEN 'downloading' THEN 0 WHEN 'pending' THEN 1 WHEN 'failed' THEN 2 WHEN 'done' THEN 3 ELSE 4 END, i.priority DESC, i.updated_at DESC LIMIT 500",
            &[row.i("id").unwrap_or(0).into()],
        )
        .await;
    Ok(Reply::ok(json!({ "playlist": row, "items": rows })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(s: &str) -> Option<(String, String)> {
        parse_source(s).map(|x| (x.kind.to_string(), x.key))
    }

    #[test]
    fn playlist_and_channel_links() {
        let pl = |k: &str| Some(("playlist".to_string(), k.to_string()));
        let ch = |k: &str| Some(("channel".to_string(), k.to_string()));
        assert_eq!(key("https://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"), pl("PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"));
        assert_eq!(key("https://youtube.com/watch?v=abcdefghijk&list=PLxyz1234567&index=3"), pl("PLxyz1234567"));
        assert_eq!(key("https://music.youtube.com/playlist?list=OLAK5uy_abcdefghij"), pl("OLAK5uy_abcdefghij"));
        assert_eq!(key("  PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI "), pl("PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"));
        assert_eq!(key("https://www.youtube.com/watch?v=abcdefghijk&list=RDabcdefghijk"), None, "mixes never end");
        assert_eq!(key("https://example.com/playlist?list=PLxyz1234567"), None);
        assert_eq!(key("https://www.youtube.com/watch?v=abcdefghijk"), None);
        assert_eq!(key("https://www.youtube.com/@LostPause"), ch("@LostPause"));
        assert_eq!(key("https://youtube.com/@Lost.Pause/videos?view=0"), ch("@Lost.Pause"));
        assert_eq!(key("@LostPause"), ch("@LostPause"));
        assert_eq!(key("https://www.youtube.com/channel/UCabcdefghijklmnopqrstuv"), ch("UCabcdefghijklmnopqrstuv"));
        assert_eq!(key("https://www.youtube.com/c/SomeName/featured"), ch("c/SomeName"));
        assert_eq!(parse_source("https://www.youtube.com/@LostPause/shorts").unwrap().url, "https://www.youtube.com/@LostPause/videos");
        assert_eq!(parse_source("https://www.youtube.com/channel/UCabcdefghijklmnopqrstuv").unwrap().url, "https://www.youtube.com/channel/UCabcdefghijklmnopqrstuv/videos");
    }

    #[test]
    fn listing_keeps_order_and_marks_unavailable() {
        assert_eq!(parse_listing(&json!({ "title": "Lost Pause - Videos", "entries": [] })).0.as_deref(), Some("Lost Pause"));
        let v = json!({ "title": "  My   list ", "entries": [
            { "id": "aaaaaaaaaaa", "title": "One", "duration": 890 },
            { "id": "bbbbbbbbbbb", "title": "[Private video]" },
            { "id": "aaaaaaaaaaa", "title": "One again" },
            { "id": "bad" },
            { "id": "ccccccccccc", "title": "Three", "availability": "subscriber_only" },
            { "id": "ddddddddddd", "title": "Short", "url": "https://www.youtube.com/shorts/ddddddddddd", "duration": 30 },
        ]});
        let (title, e) = parse_listing(&v);
        assert_eq!(title.as_deref(), Some("My list"));
        assert_eq!(e.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc", "ddddddddddd"]);
        assert_eq!(e.iter().map(|x| x.unavailable).collect::<Vec<_>>(), [false, true, true, false]);
        assert_eq!(e[0].duration, Some(890.0));
        assert!(e[3].short && !e[0].short);
    }

    #[test]
    fn filters_say_why() {
        let f = Filters { min_seconds: Some(120), max_seconds: Some(3600), skip_shorts: true, include: vec!["Ep".into()], exclude: vec!["trailer".into()] };
        assert_eq!(f.reason("Ep 1", Some(890.0), false), None);
        assert_eq!(f.reason("Ep 1", None, false), None, "unknown length passes");
        assert!(f.reason("Ep 1", Some(45.0), false).unwrap().contains("a Short"));
        assert!(f.reason("Ep 1", Some(400.0), true).unwrap().contains("a Short"));
        assert!(f.reason("Ep 1", Some(90.0), false).unwrap().contains("shorter than 2 min"));
        assert!(f.reason("Ep 1", Some(4000.0), false).unwrap().contains("longer than 60 min"));
        assert!(f.reason("Ep 1 TRAILER", Some(400.0), false).unwrap().contains("trailer"));
        assert!(f.reason("Behind the scenes", Some(400.0), false).unwrap().contains("required words"));
        assert!(f.reason("x", Some(1.0), true).unwrap().starts_with(FILTERED));
        assert_eq!(Filters::default().reason("anything", Some(5.0), true), None);
        let row = json!({ "min_seconds": 60, "skip_shorts": true, "include_words": ["a", "A", " "], "exclude_words": "b, c" });
        let f = Filters::of(&row);
        assert_eq!((f.min_seconds, f.max_seconds, f.skip_shorts), (Some(60), None, true));
        assert_eq!(f.include, ["a"]);
        assert_eq!(f.exclude, ["b", "c"]);
    }

    #[test]
    fn title_cleanup() {
        let rm = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(clean_imported_title("RETURN OF THE JIGGLE! - Ep 1 - Nekopara Vol. 0", &rm(&["Nekopara Vol. 0"])), "RETURN OF THE JIGGLE! - Ep 1");
        assert_eq!(clean_imported_title("[HD] Ep 2 | Show", &rm(&["[hd]", "| show"])), "Ep 2");
        assert_eq!(clean_imported_title("Only this", &rm(&["only this"])), "Only this", "never empty");
        assert_eq!(clean_imported_title("A - Remove - B", &rm(&["remove"])), "A - B");
        assert_eq!(clean_imported_title("Untouched", &[]), "Untouched");
    }

    #[test]
    fn notices() {
        assert_eq!(notice_text("Vol 1", 3, 0).as_deref(), Some("Vol 1: 3 new videos posted"));
        assert_eq!(notice_text("Vol 1", 1, 1).as_deref(), Some("Vol 1: 1 new video posted, 1 video failed"));
        assert_eq!(notice_text("Vol 1", 0, 0), None);
    }

    #[test]
    fn form_uses_the_playlist_settings() {
        let row = json!({ "category_names": ["Music", "Live", "", "Concerts"], "subcategory_names": ["Pop", "2026"], "tags": "a, b", "visibility": "unlisted", "is_adult": false, "comments_enabled": false, "title_remove": [" - Vol 0"] });
        let f = form_for(&row, "A title - Vol 0", "abcdefghijk");
        assert_eq!(f["title"], "A title");
        assert_eq!(f["category_name"], "Music");
        assert_eq!(f["extra_category_names_json"], r#"["Live","Concerts"]"#);
        assert_eq!(f["candidate_subcategory_names_json"], r#"["Pop","2026"]"#);
        assert_eq!(f["candidate_tags"], "a, b");
        assert!(!f.contains_key("tags") && !f.contains_key("subcategory_names_json"));
        assert_eq!(f["source_url"], "https://www.youtube.com/watch?v=abcdefghijk");
        // The source link is each video's own page, and it parses back to the video.
        assert_eq!(crate::upload::youtube_id(&f["source_url"]).as_deref(), Some("abcdefghijk"));
        assert_eq!(crate::routes::media_actions::normalize_source_url(Some(&json!(f["source_url"]))).unwrap().as_deref(), Some("https://www.youtube.com/watch?v=abcdefghijk"));
        assert_eq!(f["check_site_duplicates"], "true");
        assert_eq!(f["comments_enabled"], "false");
        assert_eq!(f["downloads_enabled"], "true");
        assert_eq!(f["auto_ai"], "false");
        assert_eq!(f["notify"], "false", "backlog videos post quietly");
        let mut row = row;
        row["is_new"] = json!(true);
        assert_eq!(form_for(&row, "t", "abcdefghijk")["notify"], "true");
        assert!(age_gated("ERROR: [youtube] x: Sign in to confirm your age. This video may be inappropriate for some users."));
        assert!(!age_gated("Private video. Sign in if you've been granted access") && !age_gated("Video unavailable"));
    }

    #[test]
    fn placement_follows_the_playlist() {
        let subs = vec![(50, "Season 1".to_string()), (51, "Mine".to_string())];
        // Adding a second category: added as an extra, main and subs untouched.
        let (m, e, s) = placement_diff((Some(1), &[], &subs), &[1], &[1, 2], &["Season 1".into()], &["Season 1".into()]);
        assert_eq!((m, e, s), (Some(1), vec![2], None));
        // A hand-added extra (9) stays; a removed playlist category (2) goes.
        let (m, e, _) = placement_diff((Some(1), &[9, 2], &subs), &[1, 2], &[1, 3], &[], &[]);
        assert_eq!((m, e), (Some(1), vec![9, 3]));
        // New main: the post moves to it, the old main is dropped (not listed any more).
        let (m, e, s) = placement_diff((Some(1), &[2], &subs), &[1, 2], &[4, 2], &["Season 1".into()], &["Season 1".into()]);
        assert_eq!((m, e), (Some(4), vec![2]));
        assert_eq!(s, Some((vec![], vec!["Season 1".to_string()])));
        // A post whose main was changed by hand keeps it; the playlist's main becomes an extra.
        let (m, e, _) = placement_diff((Some(7), &[], &subs), &[1], &[4], &[], &[]);
        assert_eq!((m, e), (Some(7), vec![4]));
        // Subcategory added and one removed; a hand-added one ("Mine") stays.
        let (_, _, s) = placement_diff((Some(1), &[], &subs), &[1], &[1], &["Season 1".into()], &["Season 2".into()]);
        assert_eq!(s, Some((vec![51], vec!["Season 2".to_string()])));
    }

    #[test]
    fn download_output_and_errors() {
        let ok_path = std::env::temp_dir().join(format!("nyx-pl-test-{}.mp4", std::process::id()));
        std::fs::write(&ok_path, "x").unwrap();
        let out = format!("nyxsize=2776012757\nnyxpath={}\nnyxage=18\nnyxtitle=Some Video\n", ok_path.display());
        let d = parse_output(&out, 1 << 40).unwrap();
        assert!(d.adult);
        assert_eq!(d.title.as_deref(), Some("Some Video"));
        let _ = std::fs::remove_file(&ok_path);
        // Skipped by --max-filesize: only the size line.
        let e = parse_output("nyxsize=2776012757\n", 2147483648).err().unwrap();
        assert!(too_large(&e) && permanent(&e), "{e}");
        assert!(e.contains("2.59 GB") && e.contains("2.00 GB"), "{e}");
        assert_eq!(parse_output("nyxsize=NA\n", 2147483648).err().unwrap(), "The download came back empty.");
        assert!(fragment_error("Unable to download video: [Errno 2] No such file or directory: '/data/x/_playlist_downloads/pl12_-WXJX2ci6VM.mp4.part-Frag379'"));
        assert!(fragment_error("Did not get any data blocks"));
        assert!(!fragment_error("HTTP Error 403: Forbidden"));
        assert_ne!(variant_tag(false, FORMAT), variant_tag(true, FORMAT));
        assert_ne!(variant_tag(false, FORMAT), variant_tag(false, FORMAT_720));
        assert_eq!(variant_tag(false, FORMAT), "");
    }

    #[test]
    fn permanent_errors() {
        assert!(permanent("Private video. Sign in if you've been granted access"));
        assert!(permanent("Video unavailable. This video has been removed by the uploader"));
        assert!(!permanent("HTTP Error 503: Service Unavailable"));
    }
}
