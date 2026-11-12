//! Comments and the description imported from a post's original source.
//! For a post whose source link is a YouTube video, the video's top
//! comments (and a few replies each), its description and its chapters
//! are fetched with yt-dlp (one run) and kept as JSON files next to the
//! other per-post caches: `<id>.json` (comments) and `<id>.about.json`
//! (description, chapters). Pages and the API show the comments after the
//! post's own, credited to the YouTube author, and the description under
//! the post's own (or in its place when the post has none). They're
//! refreshed every few days; nothing is written to the comments table or
//! the post, so they never count towards notifications or trending.

use crate::app::{App, AppRef};
use crate::db::J;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};

/// Refresh an import after this long.
const REFRESH_SECONDS: u64 = 3 * 24 * 3600;
/// Top-level comments to keep, and replies per thread.
const MAX_COMMENTS: usize = 300;
const YT_ARGS: &str = "youtube:max_comments=300,150,150,5;comment_sort=top";

static RUNNING: LazyLock<Mutex<HashSet<i64>>> = LazyLock::new(Default::default);

fn dir(app: &App) -> String {
    format!("{}/_external_comments", app.settings.uploads_dir)
}

fn path(app: &App, media_id: i64) -> String {
    format!("{}/{media_id}.json", dir(app))
}

fn about_path(app: &App, media_id: i64) -> String {
    format!("{}/{media_id}.about.json", dir(app))
}

/// Shaped files by path, reused while the file is unchanged (watch pages
/// read them on every view; a comments file can be a few hundred KB).
static PARSED: LazyLock<Mutex<HashMap<String, (SystemTime, Arc<Value>)>>> = LazyLock::new(Default::default);
const PARSED_MAX: usize = 96;

/// The file at `p` parsed and passed through `shape`, cached by mtime.
async fn read_cached(p: &str, shape: impl FnOnce(Value) -> Value) -> Option<Arc<Value>> {
    let modified = tokio::fs::metadata(p).await.ok()?.modified().ok()?;
    if let Some((m, v)) = PARSED.lock().unwrap_or_else(|e| e.into_inner()).get(p) {
        if *m == modified {
            return Some(v.clone());
        }
    }
    let text = tokio::fs::read(p).await.ok()?;
    let v: Arc<Value> = Arc::new(shape(serde_json::from_slice(&text).unwrap_or_default()));
    let mut cache = PARSED.lock().unwrap_or_else(|e| e.into_inner());
    if cache.len() >= PARSED_MAX {
        // Drop the oldest-modified half; cheap and good enough here.
        let mut keys: Vec<(SystemTime, String)> = cache.iter().map(|(k, (m, _))| (*m, k.clone())).collect();
        keys.sort();
        for (_, k) in keys.into_iter().take(PARSED_MAX / 2) {
            cache.remove(&k);
        }
    }
    cache.insert(p.to_string(), (modified, v.clone()));
    Some(v)
}

async fn write_atomic(p: &str, v: &Value) -> Result<(), String> {
    let tmp = format!("{p}.tmp");
    tokio::fs::write(&tmp, v.to_string()).await.map_err(|e| e.to_string())?;
    tokio::fs::rename(&tmp, p).await.map_err(|e| e.to_string())
}

fn age_seconds(p: &str) -> Option<u64> {
    crate::util::blocking(|| std::fs::metadata(p).ok()?.modified().ok()?.elapsed().ok().map(|d| d.as_secs()))
}

/// What one yt-dlp run brings back: comments and the video's own details.
struct Fetched {
    comments: Vec<Value>,
    about: Value,
}

/// The video's description, chapters and channel from yt-dlp's JSON.
fn about_of(v: &Value, video_id: &str) -> Value {
    let description = nyxframe_forms::clean_multiline(&v.s("description").unwrap_or_default());
    let description = crate::util::cut(&description, 8000);
    // yt-dlp lists chapters when YouTube has them; otherwise read the
    // timestamps in the description.
    let mut chapters: Vec<Value> = v["chapters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| {
            let title = nyxframe_forms::clean_text(&c.s("title")?);
            let start = c.get("start_time").and_then(Value::as_f64)?;
            (!title.is_empty() && start.is_finite() && start >= 0.0).then(|| json!({ "start": start, "title": crate::util::cut(&title, 100) }))
        })
        .collect();
    if chapters.len() < 2 {
        chapters = nyxframe_player::chapters::parse(&description).into_iter().map(|c| json!({ "start": c.start, "title": c.title })).collect();
    }
    json!({
        "source": "youtube", "video_id": video_id, "fetched_at": crate::util::iso_now(),
        "title": v.s("title").map(|t| nyxframe_forms::clean_title(&t)),
        "channel": v.s("channel").or_else(|| v.s("uploader")),
        "channel_url": v.s("channel_url").or_else(|| v.s("uploader_url")),
        "duration": v.get("duration").and_then(Value::as_f64),
        "description": description,
        "chapters": chapters,
    })
}

/// Runs yt-dlp for one video and returns its comments, oldest threads
/// first by like count (top comments first), and its details.
async fn fetch_youtube(video_id: &str) -> Result<Fetched, String> {
    let url = format!("https://www.youtube.com/watch?v={video_id}");
    // Signed-in cookies (Netscape cookies.txt) get age-restricted videos.
    // yt-dlp writes the jar back when it exits, so it gets a private copy
    // and the shared file is never changed.
    let cookies = match std::env::var("GALLERY_YTDLP_COOKIES").ok().filter(|p| !p.trim().is_empty()) {
        Some(src) => {
            let copy = std::env::temp_dir().join(format!("nyx-yt-cookies-{}.txt", rand::random_range(100000..999999)));
            tokio::fs::copy(src.trim(), &copy).await.ok().map(|_| copy)
        }
        None => None,
    };
    let mut cmd = tokio::process::Command::new("yt-dlp");
    // --ignore-no-formats-error: we only want metadata, and signed-in or
    // age-restricted pages often list no playable formats.
    cmd.args(["--skip-download", "--no-warnings", "--no-playlist", "--ignore-no-formats-error", "--write-comments", "--dump-single-json", "--extractor-args", YT_ARGS]);
    if let Some(c) = &cookies {
        cmd.arg("--cookies").arg(c);
    }
    let child = cmd
        .arg(&url)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("yt-dlp could not start: {e}"))?;
    let out = tokio::time::timeout(Duration::from_secs(240), child.wait_with_output()).await;
    if let Some(c) = cookies {
        let _ = tokio::fs::remove_file(c).await;
    }
    let out = out.map_err(|_| "yt-dlp timed out".to_string())?.map_err(|e| e.to_string())?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(err.lines().rev().find(|l| l.contains("ERROR")).unwrap_or("yt-dlp failed").chars().take(300).collect());
    }
    let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("bad yt-dlp output: {e}"))?;
    let mut comments: Vec<Value> = v["comments"]
        .as_array()
        .cloned()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|c| {
            let text = c.s("text")?.trim().to_string();
            if text.is_empty() {
                return None;
            }
            let parent = c.s("parent").filter(|p| p != "root");
            Some(json!({
                "id": c.s("id")?,
                "parent": parent,
                "author": c.s("author").unwrap_or_else(|| "YouTube user".into()).trim_start_matches('@').to_string(),
                "avatar": c.s("author_thumbnail"),
                "body": crate::util::cut(&text, 2000),
                "likes": c.i("like_count").unwrap_or(0),
                "timestamp": c.i("timestamp"),
                "uploader": c.get("author_is_uploader").and_then(Value::as_bool).unwrap_or(false),
                "pinned": c.get("is_pinned").and_then(Value::as_bool).unwrap_or(false),
            }))
        })
        .collect();
    comments.truncate(MAX_COMMENTS * 6);
    Ok(Fetched { comments, about: about_of(&v, video_id) })
}

/// Import (or refresh) the comments for one post. Returns how many.
pub async fn import(app: &App, media_id: i64, video_id: &str) -> Result<usize, String> {
    {
        let mut running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
        if !running.insert(media_id) {
            return Err("already importing".into());
        }
    }
    let result = async {
        let f = fetch_youtube(video_id).await?;
        let _ = tokio::fs::create_dir_all(dir(app)).await;
        let doc = json!({ "source": "youtube", "video_id": video_id, "fetched_at": crate::util::iso_now(), "comments": f.comments });
        write_atomic(&about_path(app, media_id), &f.about).await?;
        write_atomic(&path(app, media_id), &doc).await?;
        Ok(f.comments.len())
    }
    .await;
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).remove(&media_id);
    result
}

/// Start an import in the background (new upload, or a source link
/// changed). No-op without a YouTube id.
pub fn queue(app: &AppRef, media_id: i64, video_id: Option<String>) {
    let Some(vid) = video_id.filter(|v| !v.is_empty()) else { return };
    let app = app.clone();
    tokio::spawn(async move {
        match import(&app, media_id, &vid).await {
            Ok(n) => println!("[nyxframe] imported {n} YouTube comments for post {media_id}"),
            Err(e) => println!("[nyxframe] YouTube comments for post {media_id}: {e}"),
        }
    });
}

/// Imported comments for a post, shaped like site comments, with replies
/// nested under their thread. Empty when there are none.
pub async fn load(app: &App, media_id: i64) -> Value {
    match read_cached(&path(app, media_id), shape_comments).await {
        Some(v) => (*v).clone(),
        None => json!({ "source": null, "comments": [] }),
    }
}

fn shape_comments(doc: Value) -> Value {
    let empty = vec![];
    let all = doc["comments"].as_array().unwrap_or(&empty);
    let to_comment = |c: &Value| {
        let created = c.i("timestamp").and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string());
        json!({
            "id": format!("yt:{}", c.s("id").unwrap_or_default()),
            "body": c["body"], "author": c["author"], "avatar_url": c["avatar"], "likes": c["likes"],
            "created_at": created, "uploader": c["uploader"], "pinned": c["pinned"],
        })
    };
    let mut replies: HashMap<String, Vec<Value>> = HashMap::new();
    for r in all.iter().filter(|c| !c["parent"].is_null()) {
        if let Some(p) = r.s("parent") {
            replies.entry(p).or_default().push(to_comment(r));
        }
    }
    let mut threads: Vec<Value> = all.iter().filter(|c| c["parent"].is_null()).take(MAX_COMMENTS).map(|c| {
        let mut t = to_comment(c);
        t["replies"] = Value::Array(replies.remove(&c.s("id").unwrap_or_default()).unwrap_or_default());
        t
    }).collect();
    // Pinned first, then by likes.
    threads.sort_by_key(|t| (!t["pinned"].as_bool().unwrap_or(false), -t.i("likes").unwrap_or(0)));
    json!({
        "source": doc["source"], "video_id": doc["video_id"], "fetched_at": doc["fetched_at"],
        "video_url": doc.s("video_id").map(|v| format!("https://www.youtube.com/watch?v={v}")),
        "count": all.len(), "comments": threads,
    })
}

/// The source video's description and chapters, or null before an import
/// (or when the video had neither).
pub async fn load_about(app: &App, media_id: i64) -> Value {
    match read_cached(&about_path(app, media_id), shape_about).await {
        Some(v) => (*v).clone(),
        None => Value::Null,
    }
}

fn shape_about(doc: Value) -> Value {
    let description = doc.s("description").unwrap_or_default();
    let chapters = doc["chapters"].as_array().cloned().unwrap_or_default();
    if description.is_empty() && chapters.is_empty() {
        return Value::Null;
    }
    json!({
        "source": doc["source"], "video_id": doc["video_id"], "fetched_at": doc["fetched_at"],
        "video_url": doc.s("video_id").map(|v| format!("https://www.youtube.com/watch?v={v}")),
        "title": doc["title"], "channel": doc["channel"], "channel_url": doc["channel_url"],
        "description": description, "chapters": chapters,
    })
}

/// A post's chapters: from its own description when that lists them,
/// otherwise from the source video. Each is {start, title}.
pub async fn chapters(app: &App, media_id: i64, own_description: &str) -> Vec<Value> {
    let own = nyxframe_player::chapters::parse(own_description);
    if !own.is_empty() {
        return own.into_iter().map(|c| json!({ "start": c.start, "title": c.title })).collect();
    }
    load_about(app, media_id).await["chapters"].as_array().cloned().unwrap_or_default()
}

/// Seconds to wait before retrying a video after its `attempts`-th failure.
fn retry_delay(attempts: i64) -> i64 {
    86_400 * (1i64 << (attempts - 1).clamp(0, 5)).min(30)
}

/// Background job: import posts with a YouTube source that have none yet,
/// and refresh old imports, one at a time.
pub async fn sweep(app: AppRef) -> Option<Value> {
    // YouTube changes often; keep yt-dlp current (at most daily).
    static LAST_UPDATE: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let due = LAST_UPDATE.lock().unwrap_or_else(|e| e.into_inner()).is_none_or(|t| t.elapsed() > Duration::from_secs(86_400));
    if due {
        *LAST_UPDATE.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now());
        // The image installs yt-dlp with pip (plugins need it), where -U can't update.
        let mut up = if std::path::Path::new("/opt/ytdlp/bin/pip").exists() {
            let mut c = tokio::process::Command::new("/opt/ytdlp/bin/pip");
            c.args(["install", "--no-cache-dir", "-q", "-U", "yt-dlp[default]", "bgutil-ytdlp-pot-provider"]);
            c
        } else {
            let mut c = tokio::process::Command::new("yt-dlp");
            c.arg("-U");
            c
        };
        let _ = tokio::time::timeout(Duration::from_secs(300), up.stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status()).await;
    }
    let rows = app
        .db
        .all("SELECT id, youtube_video_id FROM media_items WHERE youtube_video_id IS NOT NULL AND deleted_at IS NULL ORDER BY created_at DESC LIMIT 500", &[])
        .await;
    let mut done = 0;
    for r in rows {
        let (Some(id), Some(vid)) = (r.i("id"), r.s("youtube_video_id")) else { continue };
        let fresh = age_seconds(&path(&app, id)).is_some_and(|a| a < REFRESH_SECONDS);
        if fresh && crate::media_files::exists(&about_path(&app, id)) {
            continue;
        }
        // A video that failed waits longer after each failure.
        let last = tokio::fs::read(path(&app, id)).await.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok());
        if last.as_ref().and_then(|d| d["retry_at"].as_i64()).is_some_and(|t| crate::util::now() < t) {
            continue;
        }
        match import(&app, id, &vid).await {
            Ok(n) => {
                done += 1;
                println!("[nyxframe] imported {n} YouTube comments for post {id}");
            }
            Err(e) => {
                println!("[nyxframe] YouTube comments for post {id}: {e}");
                // Don't retry a failing video every round: remember the
                // failure (keeping comments from an earlier good import)
                // and wait 1, 2, 4 ... days, at most 30, before the next try.
                let _ = tokio::fs::create_dir_all(dir(&app)).await;
                let attempts = last.as_ref().and_then(|d| d["attempts"].as_i64()).unwrap_or(0) + 1;
                let mut doc = last.filter(|d| d["comments"].as_array().is_some_and(|c| !c.is_empty())).unwrap_or_else(|| json!({ "source": "youtube", "video_id": vid, "comments": [] }));
                doc["error"] = json!(e);
                doc["attempts"] = json!(attempts);
                doc["retry_at"] = json!(crate::util::now() + retry_delay(attempts));
                let _ = write_atomic(&path(&app, id), &doc).await;
                if !crate::media_files::exists(&about_path(&app, id)) {
                    let _ = write_atomic(&about_path(&app, id), &json!({ "source": "youtube", "video_id": vid, "error": e })).await;
                }
            }
        }
        if done >= 12 {
            break;
        }
        tokio::time::sleep(Duration::from_secs(8)).await;
    }
    (done > 0).then(|| json!({ "imported": done }))
}

#[cfg(test)]
mod tests {
    #[test]
    fn retry_delay_grows_to_30_days() {
        let day = 86_400;
        assert_eq!(super::retry_delay(1), day);
        assert_eq!(super::retry_delay(2), 2 * day);
        assert_eq!(super::retry_delay(4), 8 * day);
        assert_eq!(super::retry_delay(6), 30 * day);
        assert_eq!(super::retry_delay(60), 30 * day);
    }
}
