//! End cards imported from a post's YouTube source.
//!
//! YouTube's end screen (the video / playlist / channel / link tiles over a
//! video's last seconds) is in the watch page's player response. It's
//! fetched with the site's signed-in YouTube cookies (signed out, both
//! address families get the bot check), parsed by
//! `nyxframe_player::endcards`, and kept as `<id>.endcards.json` beside
//! the imported comments. New YouTube posts get theirs right after upload;
//! the `end_cards` job fills in older posts a few at a time and refreshes
//! them monthly. Served in `playback-extras` as `end_cards`, with cards for
//! videos that are also on this site pointing at those posts.

use crate::app::{App, AppRef};
use crate::db::J;
use nyxframe_player::endcards::{self, EndCard};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, SystemTime};

const REFRESH: Duration = Duration::from_secs(30 * 24 * 3600);
const PER_PASS: usize = 20;

static RUNNING: LazyLock<Mutex<HashSet<i64>>> = LazyLock::new(Default::default);
/// After a bot check, the sweep pauses until then.
static PAUSED_UNTIL: LazyLock<Mutex<Option<std::time::Instant>>> = LazyLock::new(Default::default);

fn path(app: &App, media_id: i64) -> String {
    format!("{}/_external_comments/{media_id}.endcards.json", app.settings.uploads_dir)
}

/// `Cookie:` header for youtube.com from the Netscape cookie jar.
fn cookie_header() -> Option<String> {
    let p = std::env::var("GALLERY_YTDLP_COOKIES").ok().filter(|p| !p.trim().is_empty())?;
    let text = std::fs::read_to_string(p.trim()).ok()?;
    let now = chrono::Utc::now().timestamp();
    let pairs: Vec<String> = text
        .lines()
        .filter_map(|l| {
            let l = l.strip_prefix("#HttpOnly_").unwrap_or(l);
            if l.starts_with('#') || l.trim().is_empty() {
                return None;
            }
            let f: Vec<&str> = l.split('\t').collect();
            if f.len() < 7 || !f[0].trim_start_matches('.').ends_with("youtube.com") {
                return None;
            }
            let exp: i64 = f[4].parse().unwrap_or(0);
            (exp == 0 || exp > now).then(|| format!("{}={}", f[5], f[6].trim_end()))
        })
        .collect();
    (!pairs.is_empty()).then(|| pairs.join("; "))
}

#[derive(Debug)]
enum FetchErr {
    /// Bot check / sign-in wall: stop for a while.
    Walled,
    Other(String),
}

async fn fetch(app: &App, video_id: &str) -> Result<Vec<EndCard>, FetchErr> {
    let mut rq = app
        .http
        .get(format!("https://www.youtube.com/watch?v={video_id}&hl=en&has_verified=1"))
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36")
        .header("Accept-Language", "en-US,en;q=0.8");
    if let Some(c) = cookie_header() {
        rq = rq.header("Cookie", c);
    }
    let html = rq.send().await.map_err(|e| FetchErr::Other(e.to_string()))?.text().await.map_err(|e| FetchErr::Other(e.to_string()))?;
    let pr = endcards::player_response_from_html(&html).ok_or_else(|| FetchErr::Other("no player response".into()))?;
    match pr.pointer("/playabilityStatus/status").and_then(Value::as_str) {
        Some("OK") => Ok(endcards::parse_youtube(&pr)),
        Some("LOGIN_REQUIRED") if html.contains("not a bot") => Err(FetchErr::Walled),
        // Private / removed / age-gated without a session: nothing to show.
        Some(s) => {
            let cards = endcards::parse_youtube(&pr);
            if cards.is_empty() { Err(FetchErr::Other(format!("status {s}"))) } else { Ok(cards) }
        }
        None => Err(FetchErr::Other("no status".into())),
    }
}

async fn save(app: &App, media_id: i64, video_id: &str, cards: &[EndCard], note: Option<&str>) {
    let doc = json!({ "video_id": video_id, "fetched_at": crate::util::iso_now(), "cards": cards, "note": note });
    let p = path(app, media_id);
    if let Some(d) = std::path::Path::new(&p).parent() {
        let _ = tokio::fs::create_dir_all(d).await;
    }
    let tmp = format!("{p}.tmp");
    if tokio::fs::write(&tmp, doc.to_string()).await.is_ok() {
        let _ = tokio::fs::rename(&tmp, &p).await;
    }
}

/// Fetches and keeps one post's end cards. Ok(count).
pub async fn import(app: &App, media_id: i64, video_id: &str) -> Result<usize, String> {
    if !RUNNING.lock().unwrap_or_else(|e| e.into_inner()).insert(media_id) {
        return Err("already importing".into());
    }
    let r = match fetch(app, video_id).await {
        Ok(cards) => {
            save(app, media_id, video_id, &cards, None).await;
            Ok(cards.len())
        }
        Err(FetchErr::Walled) => {
            *PAUSED_UNTIL.lock().unwrap_or_else(|e| e.into_inner()) = Some(std::time::Instant::now() + Duration::from_secs(3 * 3600));
            Err("YouTube asked for a bot check; paused for 3 hours".into())
        }
        Err(FetchErr::Other(e)) => {
            // Kept (empty) so the sweep doesn't retry it until the refresh.
            save(app, media_id, video_id, &[], Some(&e)).await;
            Err(e)
        }
    };
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).remove(&media_id);
    r
}

/// After an upload with a YouTube source.
pub fn queue(app: &AppRef, media_id: i64, video_id: Option<String>) {
    let Some(vid) = video_id.filter(|v| !v.is_empty()) else { return };
    let app = app.clone();
    tokio::spawn(async move {
        // After the comments import (same page, a moment later).
        tokio::time::sleep(Duration::from_secs(20)).await;
        match import(&app, media_id, &vid).await {
            Ok(n) => println!("[nyxframe] end cards: post {media_id}: {n}"),
            Err(e) => println!("[nyxframe] end cards: post {media_id}: {e}"),
        }
    });
}

fn stale(p: &str) -> bool {
    std::fs::metadata(p).ok().and_then(|m| m.modified().ok()).and_then(|m| SystemTime::now().duration_since(m).ok()).is_none_or(|age| age > REFRESH)
}

/// Job: posts with a YouTube source and no (or month-old) end cards, newest
/// first, `PER_PASS` per pass, 8 s apart.
pub async fn sweep(app: AppRef) -> Option<Value> {
    if PAUSED_UNTIL.lock().unwrap_or_else(|e| e.into_inner()).is_some_and(|t| std::time::Instant::now() < t) {
        return None;
    }
    let rows = app.db.all("SELECT id, youtube_video_id FROM media_items WHERE media_kind='video' AND deleted_at IS NULL AND youtube_video_id IS NOT NULL AND youtube_video_id <> '' ORDER BY id DESC", &[]).await;
    let todo: Vec<(i64, String)> = crate::util::blocking({
        let app = app.clone();
        move || rows.iter().filter_map(|r| Some((r.i("id")?, r.s("youtube_video_id")?))).filter(|(id, _)| stale(&path(&app, *id))).take(PER_PASS).collect()
    });
    let (mut ok, mut cards) = (0, 0);
    for (id, vid) in todo {
        match import(&app, id, &vid).await {
            Ok(n) => {
                ok += 1;
                cards += n;
            }
            Err(e) if e.contains("bot check") => {
                println!("[nyxframe] end cards: {e}");
                break;
            }
            Err(_) => {}
        }
        tokio::time::sleep(Duration::from_secs(8)).await;
    }
    (ok > 0).then(|| json!({ "posts": ok, "cards": cards }))
}

/// A post's cards for players: videos on this site point at their posts
/// (and use their thumbnails). Empty when there are none.
pub async fn load(app: &App, media_id: i64) -> Value {
    let Ok(text) = tokio::fs::read(path(app, media_id)).await else { return json!([]) };
    let doc: Value = serde_json::from_slice(&text).unwrap_or_default();
    let mut cards = endcards::from_api(&doc["cards"]);
    if cards.is_empty() {
        return json!([]);
    }
    let ids: Vec<String> = cards.iter().filter_map(|c| c.video_id.clone()).collect();
    if !ids.is_empty() {
        let rows = app
            .db
            .all(
                "SELECT DISTINCT ON (youtube_video_id) id, youtube_video_id FROM media_items WHERE youtube_video_id = ANY(string_to_array($1, ',')) AND deleted_at IS NULL AND visibility = 'public' ORDER BY youtube_video_id, id DESC",
                &[ids.join(",").into()],
            )
            .await;
        for c in cards.iter_mut() {
            if let Some(r) = rows.iter().find(|r| r.s("youtube_video_id").as_deref() == c.video_id.as_deref()) {
                let pid = r.i("id");
                c.post_id = pid;
                if let Some(p) = pid {
                    c.image = format!("/api/media/{p}/thumb");
                }
            }
        }
    }
    serde_json::to_value(&cards).unwrap_or(json!([]))
}

#[cfg(test)]
mod tests {
    #[test]
    fn cookie_lines() {
        let dir = std::env::temp_dir().join(format!("nyx-ec-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = dir.join("c.txt");
        std::fs::write(&f, "# Netscape\n.youtube.com\tTRUE\t/\tTRUE\t0\tSID\tabc\n#HttpOnly_.youtube.com\tTRUE\t/\tTRUE\t0\tHSID\tdef\n.google.com\tTRUE\t/\tTRUE\t0\tX\ty\n.youtube.com\tTRUE\t/\tTRUE\t1\tOLD\tz\n").unwrap();
        // SAFETY: tests in this module don't run other code reading the env var.
        unsafe { std::env::set_var("GALLERY_YTDLP_COOKIES", &f) };
        assert_eq!(super::cookie_header().as_deref(), Some("SID=abc; HSID=def"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
