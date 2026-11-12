//! Playlist imports: someone saves a YouTube playlist with the categories,
//! subcategories and options its videos should get; the server lists the
//! playlist every [`CHECK_EVERY_MINUTES`], downloads each new video once
//! with yt-dlp and posts it through the normal upload pipeline
//! (`upload::finalize`) under the video's own title. The source link is the
//! video's YouTube page, so its description, chapters and comments come
//! over too (`external_comments`).
//!
//! Tables: `playlist_imports`, `playlist_import_items`
//! (scripts/pg_add_playlist_imports.sql).

use crate::app::{AppRef, uid};
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// How often each playlist is listed again for new videos.
pub const CHECK_EVERY_MINUTES: i64 = 30;
/// Playlists one account can follow.
const MAX_PER_USER: i64 = 25;
/// Videos taken from one listing (the rest wait for the next one).
const MAX_LISTED: usize = 2000;
/// Downloads per background pass (one at a time).
const DOWNLOADS_PER_PASS: i64 = 4;
/// Tries before a video is left as failed (a retry button resets it).
const MAX_ATTEMPTS: i64 = 4;
/// H.264 + AAC first (YouTube has it up to 1080p): the stream copy then
/// plays everywhere without a re-encode. Anything else only as a fallback.
const FORMAT: &str = "bv*[vcodec^=avc1][height<=1080]+ba[acodec^=mp4a]/b[vcodec^=avc1][height<=1080]/bv*[height<=1080]+ba/b";

static RUNNING: AtomicBool = AtomicBool::new(false);

/// The playlist id in a YouTube playlist link (or a bare id). Mixes ("RD…")
/// never end, so they're refused.
pub fn playlist_id(input: &str) -> Option<String> {
    let t = input.trim();
    let ok = |id: &str| id.len() >= 10 && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') && !id.starts_with("RD");
    if !t.contains('/') && !t.contains('=') {
        return ok(t).then(|| t.to_string());
    }
    let rest = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")).unwrap_or(t);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("").to_lowercase();
    let host = host.trim_start_matches("www.").trim_start_matches("m.");
    if !matches!(host, "youtube.com" | "music.youtube.com" | "youtu.be") {
        return None;
    }
    let query = rest.split_once('?').map(|(_, q)| q.split('#').next().unwrap_or(q))?;
    let id = query.split('&').find_map(|kv| kv.strip_prefix("list="))?;
    ok(id).then(|| id.to_string())
}

pub fn playlist_url(id: &str) -> String {
    format!("https://www.youtube.com/playlist?list={id}")
}

fn video_url(id: &str) -> String {
    format!("https://www.youtube.com/watch?v={id}")
}

/// yt-dlp at low CPU/IO priority. With `signed_in`, a private copy of the
/// shared signed-in cookies (yt-dlp writes the jar back). Signed-in pages
/// often list no downloadable formats, so cookies are only the fallback
/// for videos and playlists that need an account.
async fn ytdlp(signed_in: bool) -> (tokio::process::Command, Option<std::path::PathBuf>) {
    let cookies = match std::env::var("GALLERY_YTDLP_COOKIES").ok().filter(|p| signed_in && !p.trim().is_empty()) {
        Some(src) => {
            let copy = std::env::temp_dir().join(format!("nyx-pl-cookies-{}.txt", rand::random_range(100000..999999)));
            tokio::fs::copy(src.trim(), &copy).await.ok().map(|_| copy)
        }
        None => None,
    };
    let mut c = tokio::process::Command::new("nice");
    c.args(["-n", "15", "ionice", "-c2", "-n6", "yt-dlp", "--no-warnings", "--no-progress", "--socket-timeout", "20"]);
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

/// One video in a listing.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub title: Option<String>,
    /// A private or deleted video still listed in the playlist.
    pub unavailable: bool,
}

/// yt-dlp's flat playlist JSON: the playlist's title and its videos.
pub fn parse_listing(v: &Value) -> (Option<String>, Vec<Entry>) {
    let title = v.s("title").map(|t| nyxframe_forms::clean_title(&t)).filter(|t| !t.is_empty());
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
            Some(Entry { id, title, unavailable })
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

async fn list_playlist(id: &str) -> Result<(Option<String>, Vec<Entry>), String> {
    match list_playlist_as(id, false).await {
        Err(e) if needs_account(&e) && std::env::var("GALLERY_YTDLP_COOKIES").is_ok_and(|c| !c.trim().is_empty()) => list_playlist_as(id, true).await.map_err(|_| e),
        r => r,
    }
}

async fn list_playlist_as(id: &str, signed_in: bool) -> Result<(Option<String>, Vec<Entry>), String> {
    let (mut c, cookies) = ytdlp(signed_in).await;
    c.args(["--flat-playlist", "--dump-single-json", "--playlist-end", &MAX_LISTED.to_string()]).arg(playlist_url(id));
    let out = match c.spawn() {
        Ok(child) => tokio::time::timeout(Duration::from_secs(180), child.wait_with_output()).await,
        Err(e) => {
            if let Some(p) = cookies {
                let _ = tokio::fs::remove_file(p).await;
            }
            return Err(format!("yt-dlp could not start: {e}"));
        }
    };
    if let Some(p) = cookies {
        let _ = tokio::fs::remove_file(p).await;
    }
    let out = out.map_err(|_| "Listing the playlist timed out.".to_string())?.map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(ytdlp_error(&out.stderr));
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|_| "YouTube sent something unexpected.".to_string())?;
    Ok(parse_listing(&v))
}

/// Add a listing's new videos to a playlist and mark it checked. With
/// `skip_existing` (the first listing of a "new videos only" playlist) what
/// is there now is marked skipped. Returns how many were queued.
async fn store_listing(app: &AppRef, id: i64, title: Option<String>, entries: &[Entry], skip_existing: bool) -> Result<usize, String> {
    let known: std::collections::HashSet<String> = app.db.all("SELECT video_id FROM playlist_import_items WHERE import_id=$1", &[id.into()]).await.into_iter().filter_map(|r| r.s("video_id")).collect();
    let mut stmts: Vec<(&str, Vec<P>)> = Vec::new();
    for (pos, e) in entries.iter().enumerate() {
        if known.contains(&e.id) {
            continue;
        }
        let status = if skip_existing || e.unavailable { "skipped" } else { "pending" };
        let error: Option<String> = e.unavailable.then(|| "This video is private or was removed.".into());
        stmts.push((
            "INSERT INTO playlist_import_items (import_id, video_id, title, position, status, error) VALUES ($1,$2,$3,$4,$5,$6) ON CONFLICT DO NOTHING",
            vec![id.into(), e.id.as_str().into(), e.title.clone().into(), (pos as i64).into(), status.into(), error.into()],
        ));
    }
    let added = stmts.iter().filter(|(_, p)| matches!(p.get(4), Some(P::Text(s)) if s == "pending")).count();
    for chunk in stmts.chunks(200) {
        app.db.transaction(chunk).await?;
    }
    let _ = app.db.exec("UPDATE playlist_imports SET last_checked_at=now(), last_error=NULL, title=COALESCE($2, title), updated_at=now() WHERE id=$1", &[id.into(), title.into()]).await;
    Ok(added)
}

/// List one playlist again and queue videos it hasn't seen.
async fn sync(app: &AppRef, row: &Value) -> Result<usize, String> {
    let id = row.i("id").unwrap_or(0);
    let pid = row.s("playlist_id").unwrap_or_default();
    let skip_existing = row.get("last_checked_at").is_none() && row["import_existing"].as_bool() == Some(false);
    match list_playlist(&pid).await {
        Ok((title, entries)) => store_listing(app, id, title, &entries, skip_existing).await,
        Err(e) => {
            let _ = app.db.exec("UPDATE playlist_imports SET last_checked_at=now(), last_error=$2, updated_at=now() WHERE id=$1", &[id.into(), e.as_str().into()]).await;
            Err(e)
        }
    }
}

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

/// The duplicate check (always on for imports): a video already on
/// Nyxframe is not posted again. The uploader's own copy counts as this
/// video's post; someone else's is a skip that says so.
async fn skip_if_duplicate(app: &AppRef, import_id: i64, vid: &str, user_id: i64, sha: Option<&str>) -> bool {
    let Some(m) = existing_post(app, user_id, vid, sha).await else { return false };
    let id = m.i("id");
    if m.i("user_id") == Some(user_id) {
        set_item(app, import_id, vid, "done", id, Some("Already on your channel.".into()), None).await;
    } else {
        let public = m.s("visibility").as_deref() == Some("public");
        set_item(app, import_id, vid, "skipped", if public { id } else { None }, Some("Already on Nyxframe (posted by someone else).".into()), None).await;
    }
    true
}

/// Download a video into `dir`; returns (file path, title).
async fn download(dir: &str, import_id: i64, video_id: &str, max_bytes: i64) -> Result<(String, Option<String>), String> {
    match download_as(dir, import_id, video_id, max_bytes, false).await {
        Err(e) if needs_account(&e) && std::env::var("GALLERY_YTDLP_COOKIES").is_ok_and(|c| !c.trim().is_empty()) => download_as(dir, import_id, video_id, max_bytes, true).await,
        r => r,
    }
}

async fn download_as(dir: &str, import_id: i64, video_id: &str, max_bytes: i64, signed_in: bool) -> Result<(String, Option<String>), String> {
    let _ = tokio::fs::create_dir_all(dir).await;
    let (mut c, cookies) = ytdlp(signed_in).await;
    c.args(["--no-playlist", "--no-simulate", "--retries", "3", "--concurrent-fragments", "2", "-f", FORMAT, "--merge-output-format", "mp4", "--max-filesize"])
        .arg(max_bytes.to_string())
        .arg("-o")
        .arg(format!("{dir}/pl{import_id}_{video_id}.%(ext)s"))
        .args(["--print", "after_move:filepath", "--print", "after_move:title"])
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
    let text = String::from_utf8_lossy(&out.stdout);
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let path = lines.next().map(str::to_string).filter(|p| crate::media_files::file_size(p) > 0);
    let title = lines.next().map(nyxframe_forms::clean_title).filter(|t| !t.is_empty());
    match path {
        Some(p) => Ok((p, title)),
        // --max-filesize skips without an error.
        None => Err("The video is larger than the upload limit, or the download came back empty.".into()),
    }
}

/// Errors that won't fix themselves by trying again later.
fn permanent(e: &str) -> bool {
    let l = e.to_lowercase();
    ["private video", "video unavailable", "has been removed", "members-only", "join this channel", "copyright", "larger than the upload limit", "not available in your country", "premieres in", "this live event"].iter().any(|k| l.contains(k))
}

/// The upload form for one video, from the playlist's settings.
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
    f.insert("title".into(), title.to_string());
    f.insert("source_url".into(), video_url(video_id));
    f.insert("tags".into(), row.s("tags").unwrap_or_default());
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
        f.insert("subcategory_names_json".into(), json!(subs).to_string());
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

/// Download and post one pending video.
async fn import_item(app: &AppRef, item: &Value) {
    let (import_id, vid) = (item.i("import_id").unwrap_or(0), item.s("video_id").unwrap_or_default());
    let user_id = item.i("user_id").unwrap_or(0);
    // Duplicate check before downloading: the same YouTube video.
    if skip_if_duplicate(app, import_id, &vid, user_id, None).await {
        return;
    }
    let Some((user, banned)) = app.get_user_ban(user_id).await else { return };
    if banned {
        return;
    }
    let attempts = item.i("attempts").unwrap_or(0) + 1;
    let _ = app.db.exec("UPDATE playlist_import_items SET status='downloading', attempts=$3, updated_at=now() WHERE import_id=$1 AND video_id=$2", &[import_id.into(), vid.as_str().into(), attempts.into()]).await;
    let dir = format!("{}/_playlist_downloads", crate::serve::staging_dir(app));
    let t0 = std::time::Instant::now();
    let (path, yt_title) = match download(&dir, import_id, &vid, app.settings.max_upload_bytes).await {
        Ok(d) => d,
        Err(e) => {
            // A part file left by a stopped download.
            remove_leftovers(&dir, &format!("pl{import_id}_{vid}.")).await;
            return retry_or_fail(app, import_id, &vid, attempts, e).await;
        }
    };
    // And after: the same file under another source (a re-upload).
    let sha = crate::media_files::sha256_file(&path).await;
    if skip_if_duplicate(app, import_id, &vid, user_id, sha.as_deref()).await {
        let _ = tokio::fs::remove_file(&path).await;
        return;
    }
    let title = yt_title.or_else(|| item.s("title")).unwrap_or_else(|| format!("YouTube video {vid}"));
    let form = form_for(item, &title, &vid);
    let size = crate::media_files::file_size(&path);
    let filename = format!("{}.mp4", crate::util::cut(&title, 100).replace(['/', '\\'], "_"));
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
    } else {
        let detail = body.s("detail").unwrap_or_else(|| "Posting the video failed.".into());
        app.telemetry.record("playlist_import", Some("video"), Some("error"), Some(ms), Some(json!({ "import_id": import_id, "status": status, "detail": detail })));
        // A rejected form (4xx) fails the same way every time.
        if status < 500 {
            set_item(app, import_id, &vid, "failed", None, Some(detail), None).await;
        } else {
            retry_or_fail(app, import_id, &vid, attempts, detail).await;
        }
    }
}

/// After a failed try: back in the queue later (30 min, 1 h, 2 h ...) or,
/// for errors that won't go away or after the last try, failed.
async fn retry_or_fail(app: &AppRef, import_id: i64, vid: &str, attempts: i64, e: String) {
    let retry = !permanent(&e) && attempts < MAX_ATTEMPTS;
    println!("[nyxframe] playlist {import_id} video {vid}: {e}{}", if retry { " (will retry)" } else { "" });
    if retry {
        set_item(app, import_id, vid, "pending", None, Some(e), Some(30 * (1 << (attempts - 1)))).await;
    } else {
        set_item(app, import_id, vid, "failed", None, Some(e), None).await;
    }
}

async fn remove_leftovers(dir: &str, prefix: &str) {
    if let Ok(mut rd) = tokio::fs::read_dir(dir).await {
        while let Ok(Some(e)) = rd.next_entry().await {
            if e.file_name().to_string_lossy().starts_with(prefix) {
                let _ = tokio::fs::remove_file(e.path()).await;
            }
        }
    }
}

struct Running;
impl Drop for Running {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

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
    if first {
        remove_leftovers(&format!("{}/_playlist_downloads", crate::serve::staging_dir(&app)), "pl").await;
    }
    let due = app
        .db
        .all(
            &format!(
                "SELECT * FROM playlist_imports WHERE enabled AND (last_checked_at IS NULL OR last_checked_at < now() - interval '{CHECK_EVERY_MINUTES} minutes') ORDER BY last_checked_at NULLS FIRST LIMIT 5"
            ),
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
            "SELECT i.import_id, i.video_id, i.title, i.attempts, p.user_id, (i.created_at > p.created_at + interval '10 minutes') AS is_new, p.category_names, p.subcategory_names, p.tags, p.visibility, p.is_adult, p.comments_enabled, p.downloads_enabled \
             FROM playlist_import_items i JOIN playlist_imports p ON p.id = i.import_id \
             WHERE p.enabled AND i.status='pending' AND (i.retry_at IS NULL OR i.retry_at <= now()) \
             ORDER BY i.attempts, i.created_at, i.position LIMIT $1",
            &[DOWNLOADS_PER_PASS.into()],
        )
        .await;
    for item in items {
        if crate::jobs::io_stalled() {
            break;
        }
        import_item(&app, &item).await;
        imported += 1;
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

/// Settings from a create/update body, checked.
struct Settings {
    categories: Vec<String>,
    subcategories: Vec<String>,
    tags: String,
    visibility: String,
}

fn names(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array).into_iter().flatten().filter_map(|x| x.as_str()).map(nyxframe_forms::clean_text).filter(|s| !s.is_empty()).map(|s| crate::util::cut(&s, 80)).collect()
}

fn read_settings(req: &Req) -> Result<Settings, Reply> {
    let categories = names(req.json.get("category_names"));
    let subcategories = names(req.json.get("subcategory_names"));
    if categories.is_empty() {
        return Err(Reply::err(400, "Pick the main category the videos go in."));
    }
    if let Some(e) = nyxframe_forms::placement_error(&categories, &subcategories) {
        return Err(Reply::err(400, e));
    }
    let visibility = req.js("visibility").map(|v| v.to_lowercase()).unwrap_or_else(|| "public".into());
    if !matches!(visibility.as_str(), "public" | "unlisted" | "private") {
        return Err(Reply::err(400, "Visibility must be public, unlisted, or private."));
    }
    let tags = crate::media::parse_tags(&req.js("tags").unwrap_or_default(), req.app.settings.max_tag_length, req.app.settings.max_tags_per_upload).join(", ");
    Ok(Settings { categories, subcategories, tags, visibility })
}

fn flag(req: &Req, k: &str, d: bool) -> bool {
    match req.json.get(k) {
        Some(Value::Bool(b)) => *b,
        Some(Value::String(s)) => matches!(s.as_str(), "true" | "1" | "on" | "yes"),
        _ => d,
    }
}

const SELECT: &str = "SELECT p.*, \
   (SELECT COUNT(*) FROM playlist_import_items i WHERE i.import_id=p.id AND i.status='done') AS done_count, \
   (SELECT COUNT(*) FROM playlist_import_items i WHERE i.import_id=p.id AND i.status IN ('pending','downloading')) AS pending_count, \
   (SELECT COUNT(*) FROM playlist_import_items i WHERE i.import_id=p.id AND i.status='failed') AS failed_count, \
   (SELECT COUNT(*) FROM playlist_import_items i WHERE i.import_id=p.id AND i.status='skipped') AS skipped_count \
 FROM playlist_imports p";

async fn owned(req: &Req, user_id: i64) -> R<Value> {
    let id = req.pi("playlist_id").ok_or_else(|| Reply::err(404, "Playlist not found."))?;
    req.app.db.opt(&format!("{SELECT} WHERE p.id=$1 AND p.user_id=$2"), &[id.into(), user_id.into()]).await.ok_or_else(|| Reply::err(404, "Playlist not found."))
}

/// GET /api/playlists: the signed-in user's playlists with counts.
pub async fn list(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let rows = req.app.db.all(&format!("{SELECT} WHERE p.user_id=$1 ORDER BY p.created_at DESC"), &[uid(&user).into()]).await;
    Ok(Reply::ok(json!({ "playlists": rows, "check_every_minutes": CHECK_EVERY_MINUTES, "max_categories": nyxframe_forms::MAX_CATEGORIES, "max_subcategories": nyxframe_forms::MAX_SUBCATEGORIES })))
}

/// POST /api/playlists {url, category_names, subcategory_names, tags, visibility, is_adult, comments_enabled, downloads_enabled, import_existing}
///
/// Reads the playlist (so a wrong or private link is caught here) and saves
/// it with its videos queued. That runs in its own task: once the request
/// is in, closing the page can't cancel it, and the downloads after it are
/// all server-side.
pub async fn create(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let u = uid(&user);
    let url = req.js("url").unwrap_or_default();
    let Some(pid) = playlist_id(&url) else { return Err(Reply::err(400, "Paste a YouTube playlist link (it has \u{201c}list=\u{201d} in it). Mixes aren't supported.")) };
    let s = read_settings(&req)?;
    let count = req.app.db.opt("SELECT COUNT(*) AS n FROM playlist_imports WHERE user_id=$1", &[u.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
    if count >= MAX_PER_USER {
        return Err(Reply::err(400, format!("You can follow up to {MAX_PER_USER} playlists. Remove one first.")));
    }
    if req.app.db.opt("SELECT id FROM playlist_imports WHERE user_id=$1 AND playlist_id=$2", &[u.into(), pid.as_str().into()]).await.is_some() {
        return Err(Reply::err(409, "You already import this playlist."));
    }
    let flags = (flag(&req, "is_adult", false), flag(&req, "comments_enabled", true), flag(&req, "downloads_enabled", true), flag(&req, "import_existing", true));
    let app = req.app.clone();
    let job = tokio::spawn(async move { add_playlist(app, u, pid, s, flags).await });
    match job.await {
        Ok(r) => r,
        Err(_) => Err(Reply::err(500, "Could not save the playlist.")),
    }
}

async fn add_playlist(app: AppRef, u: i64, pid: String, s: Settings, (is_adult, comments, downloads, import_existing): (bool, bool, bool, bool)) -> R<Reply> {
    let (title, entries) = list_playlist(&pid).await.map_err(|e| Reply::err(400, format!("Couldn't read that playlist: {e}")))?;
    let id = app
        .db
        .one(
            "INSERT INTO playlist_imports (user_id, url, playlist_id, title, category_names, subcategory_names, tags, visibility, is_adult, comments_enabled, downloads_enabled, import_existing) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) ON CONFLICT (user_id, playlist_id) DO NOTHING RETURNING id",
            &[
                u.into(),
                playlist_url(&pid).into(),
                pid.as_str().into(),
                title.clone().into(),
                P::Json(json!(s.categories)),
                P::Json(json!(s.subcategories)),
                s.tags.into(),
                s.visibility.into(),
                is_adult.into(),
                comments.into(),
                downloads.into(),
                import_existing.into(),
            ],
        )
        .await
        .map_err(|e| Reply::err(500, format!("Could not save the playlist: {e}")))?
        .and_then(|r| r.i("id"))
        .ok_or_else(|| Reply::err(409, "You already import this playlist."))?;
    // This listing is the first check: no second read of the playlist.
    let queued = store_listing(&app, id, title.clone(), &entries, !import_existing).await.unwrap_or(0);
    kick(&app);
    let videos = entries.iter().filter(|e| !e.unavailable).count();
    let playlist = app.db.opt(&format!("{SELECT} WHERE p.id=$1"), &[id.into()]).await;
    Ok(Reply::json(201, json!({ "playlist": playlist, "videos": videos, "queued": queued, "title": title })))
}

/// PATCH /api/playlists/{id}: change its settings or pause it.
pub async fn update(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let row = owned(&req, uid(&user)).await?;
    let id = row.i("id").unwrap_or(0);
    let db = &req.app.db;
    if req.json.get("category_names").is_some() {
        let s = read_settings(&req)?;
        db.exec(
            "UPDATE playlist_imports SET category_names=$2, subcategory_names=$3, tags=$4, visibility=$5, is_adult=$6, comments_enabled=$7, downloads_enabled=$8, updated_at=now() WHERE id=$1",
            &[
                id.into(),
                P::Json(json!(s.categories)),
                P::Json(json!(s.subcategories)),
                s.tags.into(),
                s.visibility.into(),
                flag(&req, "is_adult", row["is_adult"].as_bool().unwrap_or(false)).into(),
                flag(&req, "comments_enabled", row["comments_enabled"].as_bool().unwrap_or(true)).into(),
                flag(&req, "downloads_enabled", row["downloads_enabled"].as_bool().unwrap_or(true)).into(),
            ],
        )
        .await
        .map_err(crate::media::query_failed)?;
    }
    if let Some(Value::Bool(on)) = req.json.get("enabled") {
        db.exec("UPDATE playlist_imports SET enabled=$2, updated_at=now() WHERE id=$1", &[id.into(), (*on).into()]).await.map_err(crate::media::query_failed)?;
        if *on {
            kick(&req.app);
        }
    }
    Ok(Reply::ok(json!({ "playlist": db.opt(&format!("{SELECT} WHERE p.id=$1"), &[id.into()]).await })))
}

/// DELETE /api/playlists/{id}: stop importing (posts already made stay).
pub async fn remove(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let row = owned(&req, uid(&user)).await?;
    req.app.db.exec("DELETE FROM playlist_imports WHERE id=$1", &[row.i("id").unwrap_or(0).into()]).await.map_err(crate::media::query_failed)?;
    Ok(Reply::ok(json!({ "ok": true })))
}

/// POST /api/playlists/{id}/check: list it again now, and retry failed videos.
pub async fn check_now(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let row = owned(&req, uid(&user)).await?;
    let id = row.i("id").unwrap_or(0);
    // Keep "never checked" (NULL) as is: it decides what "new videos only" skips.
    let _ = req.app.db.exec("UPDATE playlist_imports SET last_checked_at = CASE WHEN last_checked_at IS NULL THEN NULL ELSE now() - interval '1 day' END WHERE id=$1", &[id.into()]).await;
    if req.jb("retry_failed") {
        let _ = req.app.db.exec("UPDATE playlist_import_items SET status='pending', attempts=0, retry_at=NULL, error=NULL, updated_at=now() WHERE import_id=$1 AND status='failed'", &[id.into()]).await;
    }
    kick(&req.app);
    Ok(Reply::ok(json!({ "ok": true, "busy": RUNNING.load(Ordering::SeqCst) })))
}

/// GET /api/playlists/{id}/items: its videos, newest activity first.
pub async fn items(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let row = owned(&req, uid(&user)).await?;
    let rows = req
        .app
        .db
        .all(
            "SELECT i.video_id, i.title, i.position, i.status, i.media_id, i.attempts, i.error, i.retry_at, i.updated_at, m.title AS media_title \
             FROM playlist_import_items i LEFT JOIN media_items m ON m.id = i.media_id AND m.deleted_at IS NULL \
             WHERE i.import_id=$1 ORDER BY CASE i.status WHEN 'downloading' THEN 0 WHEN 'pending' THEN 1 WHEN 'failed' THEN 2 WHEN 'done' THEN 3 ELSE 4 END, i.updated_at DESC LIMIT 300",
            &[row.i("id").unwrap_or(0).into()],
        )
        .await;
    Ok(Reply::ok(json!({ "playlist": row, "items": rows })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playlist_ids_from_links() {
        assert_eq!(playlist_id("https://www.youtube.com/playlist?list=PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI").as_deref(), Some("PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"));
        assert_eq!(playlist_id("https://youtube.com/watch?v=abcdefghijk&list=PLxyz1234567&index=3").as_deref(), Some("PLxyz1234567"));
        assert_eq!(playlist_id("https://music.youtube.com/playlist?list=OLAK5uy_abcdefghij").as_deref(), Some("OLAK5uy_abcdefghij"));
        assert_eq!(playlist_id("  PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI ").as_deref(), Some("PLFgquLnL59alCl_2TQvOiD5Vgm1hCaGSI"));
        assert_eq!(playlist_id("https://www.youtube.com/watch?v=abcdefghijk&list=RDabcdefghijk"), None, "mixes never end");
        assert_eq!(playlist_id("https://example.com/playlist?list=PLxyz1234567"), None);
        assert_eq!(playlist_id("https://www.youtube.com/watch?v=abcdefghijk"), None);
    }

    #[test]
    fn listing_keeps_order_and_marks_unavailable() {
        let v = json!({ "title": "  My   list ", "entries": [
            { "id": "aaaaaaaaaaa", "title": "One" },
            { "id": "bbbbbbbbbbb", "title": "[Private video]" },
            { "id": "aaaaaaaaaaa", "title": "One again" },
            { "id": "bad" },
            { "id": "ccccccccccc", "title": "Three", "availability": "subscriber_only" },
        ]});
        let (title, e) = parse_listing(&v);
        assert_eq!(title.as_deref(), Some("My list"));
        assert_eq!(e.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"]);
        assert_eq!(e.iter().map(|x| x.unavailable).collect::<Vec<_>>(), [false, true, true]);
    }

    #[test]
    fn form_uses_the_playlist_settings() {
        let row = json!({ "category_names": ["Music", "Live", "", "Concerts"], "subcategory_names": ["Pop", "2026"], "tags": "a, b", "visibility": "unlisted", "is_adult": false, "comments_enabled": false });
        let f = form_for(&row, "A title", "abcdefghijk");
        assert_eq!(f["title"], "A title");
        assert_eq!(f["category_name"], "Music");
        assert_eq!(f["extra_category_names_json"], r#"["Live","Concerts"]"#);
        assert_eq!(f["subcategory_names_json"], r#"["Pop","2026"]"#);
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
    }

    #[test]
    fn permanent_errors() {
        assert!(permanent("Private video. Sign in if you've been granted access"));
        assert!(permanent("Video unavailable. This video has been removed by the uploader"));
        assert!(!permanent("HTTP Error 503: Service Unavailable"));
    }
}
