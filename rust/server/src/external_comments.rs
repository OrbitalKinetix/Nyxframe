//! Comments imported from a post's original source. For a post whose
//! source link is a YouTube video, the video's top comments (and a few
//! replies each) are fetched with yt-dlp and kept as a JSON file next to the
//! other per-post caches. Pages and the API show them after the post's own
//! comments, credited to the YouTube author. They're refreshed every few
//! days; nothing is written to the comments table, so they never count
//! towards notifications or trending.

use crate::app::{App, AppRef};
use crate::db::J;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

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

fn age_seconds(p: &str) -> Option<u64> {
    std::fs::metadata(p).ok()?.modified().ok()?.elapsed().ok().map(|d| d.as_secs())
}

/// Runs yt-dlp for one video and returns its comments, oldest threads
/// first by like count (top comments first).
async fn fetch_youtube(video_id: &str) -> Result<Vec<Value>, String> {
    let url = format!("https://www.youtube.com/watch?v={video_id}");
    let child = tokio::process::Command::new("yt-dlp")
        .args(["--skip-download", "--no-warnings", "--no-playlist", "--write-comments", "--dump-single-json", "--extractor-args", YT_ARGS, &url])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("yt-dlp could not start: {e}"))?;
    let out = tokio::time::timeout(Duration::from_secs(240), child.wait_with_output()).await.map_err(|_| "yt-dlp timed out".to_string())?.map_err(|e| e.to_string())?;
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
    Ok(comments)
}

/// Import (or refresh) the comments for one post. Returns how many.
pub async fn import(app: &App, media_id: i64, video_id: &str) -> Result<usize, String> {
    {
        let mut running = RUNNING.lock().unwrap();
        if !running.insert(media_id) {
            return Err("already importing".into());
        }
    }
    let result = async {
        let comments = fetch_youtube(video_id).await?;
        let _ = tokio::fs::create_dir_all(dir(app)).await;
        let doc = json!({ "source": "youtube", "video_id": video_id, "fetched_at": crate::util::iso_now(), "comments": comments });
        let p = path(app, media_id);
        let tmp = format!("{p}.tmp");
        tokio::fs::write(&tmp, doc.to_string()).await.map_err(|e| e.to_string())?;
        tokio::fs::rename(&tmp, &p).await.map_err(|e| e.to_string())?;
        Ok(comments.len())
    }
    .await;
    RUNNING.lock().unwrap().remove(&media_id);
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
    let Ok(text) = tokio::fs::read_to_string(path(app, media_id)).await else { return json!({ "source": null, "comments": [] }) };
    let doc: Value = serde_json::from_str(&text).unwrap_or_default();
    let all = doc["comments"].as_array().cloned().unwrap_or_default();
    let to_comment = |c: &Value| {
        let created = c.i("timestamp").and_then(|t| chrono::DateTime::from_timestamp(t, 0)).map(|d| d.format("%Y-%m-%dT%H:%M:%S").to_string());
        json!({
            "id": format!("yt:{}", c.s("id").unwrap_or_default()),
            "body": c["body"], "author": c["author"], "avatar_url": c["avatar"], "likes": c["likes"],
            "created_at": created, "uploader": c["uploader"], "pinned": c["pinned"],
        })
    };
    let mut threads: Vec<Value> = all.iter().filter(|c| c["parent"].is_null()).take(MAX_COMMENTS).map(|c| {
        let mut t = to_comment(c);
        let id = c.s("id").unwrap_or_default();
        t["replies"] = Value::Array(all.iter().filter(|r| r.s("parent").as_deref() == Some(id.as_str())).map(to_comment).collect());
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

/// Background job: import posts with a YouTube source that have none yet,
/// and refresh old imports, one at a time.
pub async fn sweep(app: AppRef) -> Option<Value> {
    // YouTube changes often; keep yt-dlp current (at most daily).
    static LAST_UPDATE: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let due = LAST_UPDATE.lock().unwrap().is_none_or(|t| t.elapsed() > Duration::from_secs(86_400));
    if due {
        *LAST_UPDATE.lock().unwrap() = Some(std::time::Instant::now());
        let _ = tokio::time::timeout(Duration::from_secs(120), tokio::process::Command::new("yt-dlp").arg("-U").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status()).await;
    }
    let rows = app
        .db
        .all("SELECT id, youtube_video_id FROM media_items WHERE youtube_video_id IS NOT NULL AND deleted_at IS NULL ORDER BY created_at DESC LIMIT 500", &[])
        .await;
    let mut done = 0;
    for r in rows {
        let (Some(id), Some(vid)) = (r.i("id"), r.s("youtube_video_id")) else { continue };
        if age_seconds(&path(&app, id)).is_some_and(|a| a < REFRESH_SECONDS) {
            continue;
        }
        match import(&app, id, &vid).await {
            Ok(n) => {
                done += 1;
                println!("[nyxframe] imported {n} YouTube comments for post {id}");
            }
            Err(e) => {
                println!("[nyxframe] YouTube comments for post {id}: {e}");
                // Don't retry a failing video every round: mark it fetched.
                let _ = tokio::fs::create_dir_all(dir(&app)).await;
                if !std::path::Path::new(&path(&app, id)).exists() {
                    let _ = tokio::fs::write(path(&app, id), json!({ "source": "youtube", "video_id": vid, "error": e, "comments": [] }).to_string()).await;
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
