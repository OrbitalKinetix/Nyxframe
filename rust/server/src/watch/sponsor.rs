//! SponsorBlock for imported YouTube videos (https://sponsor.ajay.app):
//! the crowd-marked sponsor reads, self-promotion, "like and subscribe",
//! intros and outros. The player skips (or offers to skip) the categories
//! the viewer picked in Settings → Playback.
//!
//! Lookups are privacy-preserving (only 4 hex characters of the video id's
//! SHA-256 leave the server) and cached in `media_sponsor` (3 days for a
//! hit, 1 day for "nothing marked"). The first viewer waits at most 1.5 s
//! for a lookup (the extras load after playback starts); later ones read
//! the cache, and a stale entry refreshes in the background. One lookup
//! runs at a time.

use crate::app::App;
use crate::db::{J, P};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use std::time::Duration;

const API: &str = "https://sponsor.ajay.app/api/skipSegments";
pub const CATEGORIES: &[&str] = &["sponsor", "selfpromo", "interaction", "intro", "outro", "preview", "filler", "music_offtopic"];
/// What's skipped when a viewer never chose.
pub const DEFAULT_CATEGORIES: &[&str] = &["sponsor", "selfpromo", "interaction"];
const DURATION_SLACK: f64 = 3.0;
const MIN_SEGMENT: f64 = 0.8;

static ONE_AT_A_TIME: LazyLock<tokio::sync::Mutex<()>> = LazyLock::new(|| tokio::sync::Mutex::new(()));

pub fn valid_video_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn hash_prefix(id: &str) -> String {
    hex::encode(Sha256::digest(id.as_bytes()))[..4].to_string()
}

/// This video's skip segments in a hash-prefix answer, every category.
pub fn from_answer(answer: &Value, id: &str) -> Vec<Value> {
    let Some(video) = answer.as_array().and_then(|a| a.iter().find(|v| v["videoID"].as_str() == Some(id))) else { return Vec::new() };
    video["segments"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter(|s| s["actionType"].as_str().unwrap_or("skip") == "skip")
        .filter_map(|s| {
            let r = s["segment"].as_array()?;
            let cat = s["category"].as_str().filter(|c| CATEGORIES.contains(c))?;
            Some(json!({ "start": r.first()?.as_f64()?.max(0.0), "end": r.get(1)?.as_f64()?, "category": cat, "video_duration": s["videoDuration"].as_f64().unwrap_or(0.0) }))
        })
        .take(60)
        .collect()
}

/// Segments that fit our copy of the video (same length within 3 s when
/// both are known), clipped to it, sorted, overlaps of one category merged.
pub fn fit(raw: &[Value], duration: Option<f64>) -> Vec<Value> {
    let ours = duration.filter(|d| *d > 0.0);
    let mut segs: Vec<(f64, f64, String)> = raw
        .iter()
        .filter_map(|s| {
            let (start, end, cat, vd) = (s.f("start")?, s.f("end")?, s.s("category")?, s.f("video_duration").unwrap_or(0.0));
            if matches!(ours, Some(d) if vd > 0.0 && (vd - d).abs() > DURATION_SLACK) {
                return None;
            }
            let end = ours.map_or(end, |d| end.min(d));
            (end - start >= MIN_SEGMENT).then_some((start, end, cat))
        })
        .collect();
    segs.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64, String)> = Vec::new();
    for s in segs {
        match out.last_mut() {
            Some(l) if l.2 == s.2 && s.0 <= l.1 + 0.2 => l.1 = l.1.max(s.1),
            _ => out.push(s),
        }
    }
    out.into_iter().map(|(s, e, c)| json!({ "start": (s * 100.0).round() / 100.0, "end": (e * 100.0).round() / 100.0, "category": c })).collect()
}

async fn lookup(yt: &str) -> Option<Vec<Value>> {
    let _g = ONE_AT_A_TIME.lock().await;
    let client = reqwest::Client::builder().timeout(Duration::from_secs(6)).user_agent("nyxframe/1.0").build().ok()?;
    let all = serde_json::to_string(CATEGORIES).unwrap_or_default();
    let r = client.get(format!("{API}/{}", hash_prefix(yt))).query(&[("categories", all.as_str()), ("actionTypes", "[\"skip\"]")]).send().await.ok()?;
    match r.status().as_u16() {
        404 => Some(Vec::new()),
        200 => Some(from_answer(&r.json::<Value>().await.ok()?, yt)),
        _ => None,
    }
}

pub(crate) async fn refresh(db: &crate::db::Db, media: i64, yt: &str) -> Option<Vec<Value>> {
    let segs = lookup(yt).await?;
    let _ = db
        .exec(
            "INSERT INTO media_sponsor (media_id, segments, fetched_at) VALUES ($1, $2, now()) ON CONFLICT (media_id) DO UPDATE SET segments=EXCLUDED.segments, fetched_at=now()",
            &[media.into(), P::Json(Value::Array(segs.clone()))],
        )
        .await;
    Some(segs)
}

/// Playback extras: this video's segments (every category; the player
/// applies the viewer's choice), or null when it has no YouTube source.
pub async fn load(app: &App, media: i64) -> Value {
    let Some(row) = app
        .db
        .opt(
            "SELECT m.youtube_video_id, m.duration_seconds, s.segments, (s.fetched_at < now() - CASE WHEN jsonb_array_length(s.segments) > 0 THEN interval '3 days' ELSE interval '1 day' END) AS stale, \
             s.media_id IS NOT NULL AS cached FROM media_items m LEFT JOIN media_sponsor s ON s.media_id=m.id WHERE m.id=$1",
            &[media.into()],
        )
        .await
    else {
        return Value::Null;
    };
    let Some(yt) = row.s("youtube_video_id").filter(|y| valid_video_id(y)) else { return Value::Null };
    let duration = row.f("duration_seconds");
    let raw: Vec<Value> = if row.b("cached") {
        if row.b("stale") {
            let (db, yt2) = (app.db.clone(), yt.clone());
            tokio::spawn(async move {
                refresh(&db, media, &yt2).await;
            });
        }
        row["segments"].as_array().cloned().unwrap_or_default()
    } else {
        match tokio::time::timeout(Duration::from_millis(1500), refresh(&app.db, media, &yt)).await {
            Ok(Some(s)) => s,
            _ => Vec::new(),
        }
    };
    json!({ "segments": fit(&raw, duration), "defaults": DEFAULT_CATEGORIES })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn answer_is_filtered_and_fitted() {
        let answer = json!([
            {"videoID": "zzzzzzzzzzz", "segments": [{"category": "sponsor", "actionType": "skip", "segment": [0.0, 30.0]}]},
            {"videoID": "abcdefghijk", "segments": [
                {"category": "sponsor", "actionType": "skip", "segment": [10.0, 20.0], "videoDuration": 240.0},
                {"category": "sponsor", "actionType": "skip", "segment": [19.9, 25.0], "videoDuration": 240.0},
                {"category": "selfpromo", "actionType": "mute", "segment": [100.0, 110.0]},
                {"category": "outro", "actionType": "skip", "segment": [230.0, 260.0]},
                {"category": "sponsor", "actionType": "skip", "segment": [60.0, 70.0], "videoDuration": 300.0},
                {"category": "poi_highlight", "actionType": "skip", "segment": [5.0, 5.0]}
            ]}
        ]);
        let raw = from_answer(&answer, "abcdefghijk");
        assert_eq!(raw.len(), 4);
        let f = fit(&raw, Some(240.0));
        assert_eq!(f.len(), 2);
        assert_eq!(f[0]["start"], json!(10.0));
        assert_eq!(f[0]["end"], json!(25.0));
        assert_eq!(f[1]["end"], json!(240.0));
        assert!(valid_video_id("dQw4w9WgXcQ"));
        assert!(!valid_video_id("../etc/pass"));
    }
}
