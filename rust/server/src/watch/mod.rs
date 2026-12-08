//! Watching and browsing features (2026-12-07), each in its own module.
//!
//! | Module | What it adds |
//! | --- | --- |
//! | [`profiles`] | Several profiles per account (kids profile without 18+), the active one per request |
//! | [`queue`] | Play queue / "Play next", shared by every device of a profile |
//! | [`progress`] | Watched marks, batch progress for cards, finished = 95% |
//! | [`notes`] | Private timestamp notes on the seek bar, Library → Notes |
//! | [`hide`] | "Not interested", muted tags and creators (feeds skip them) |
//! | [`prefs`] | Speed / quality / captions remembered per creator |
//! | [`audio`] | One audio decode per video: loudness, silences, fingerprint |
//! | [`skips`] | Intro / recap / credits found by matching fingerprints |
//! | [`sponsor`] | SponsorBlock segments for imported YouTube videos |
//! | [`chapters`] | Auto chapters from scene cuts + transcript topic shifts |
//! | [`transcript`] | Interactive transcript, translated captions on request |
//! | [`series`] | Series & episodes (from the order keeper's detection) |
//! | [`premieres`] | Scheduled premieres: countdown, reminders, a shared room |
//! | [`channels`] | Nyx Channels: always-on schedules per category |
//! | [`search`] | Instant, typo-tolerant suggestions and related tags |
//! | [`pages`] | Premiere countdown, series, channels, profiles, notes, hidden pages |
//!
//! Budget (the machine is shared): background work is one niced job doing
//! one video per pass that waits on load and disk stalls; nothing here
//! encodes video; every list endpoint is one SQL round trip.

pub mod audio;
pub mod channels;
pub mod chapters;
pub mod hide;
pub mod notes;
pub mod pages;
pub mod premieres;
pub mod prefs;
pub mod profiles;
pub mod progress;
pub mod queue;
pub mod search;
pub mod series;
pub mod skips;
pub mod sponsor;
pub mod transcript;

use crate::http::{R, Reply, Req};
use serde_json::Value;

tokio::task_local! {
    /// The profile id the request asked for (`X-Nyx-Profile` header from the
    /// apps, `nyx_profile` cookie on the site); checked against the account
    /// by [`profiles::active`]. 0 = the main profile.
    pub static PROFILE_HINT: i64;
}

/// The profile id a request asked for (unchecked).
pub fn profile_hint() -> i64 {
    PROFILE_HINT.try_with(|p| *p).unwrap_or(0)
}

/// Reads the hint from the request headers (middleware).
pub fn hint_from(headers: &axum::http::HeaderMap) -> i64 {
    let header = headers.get("x-nyx-profile").and_then(|v| v.to_str().ok()).and_then(|v| v.trim().parse::<i64>().ok());
    header
        .or_else(|| {
            let c = headers.get(axum::http::header::COOKIE)?.to_str().ok()?;
            c.split(';').filter_map(|p| p.trim().split_once('=')).find(|(k, _)| *k == profiles::COOKIE).and_then(|(_, v)| v.trim().parse().ok())
        })
        .filter(|p| *p > 0)
        .unwrap_or(0)
}

/// The signed-in account and its active profile, or 401.
pub async fn who(req: &Req) -> R<(Value, i64, profiles::Profile)> {
    let user = req.current_user().await?;
    let id = crate::app::uid(&user);
    let p = profiles::active(&req.app, Some(id)).await;
    Ok((user, id, p))
}

/// GET /api/media/{media_id}/mine -> the viewer's own state for a video:
/// `{ profile, resume, watched, notes, prefs, queued }` (private; the
/// playback extras stay shareable).
pub async fn mine(req: Req) -> R<Reply> {
    let (_, user, profile) = who(&req).await?;
    let id = media_id(&req)?;
    let creator = req.app.db.opt("SELECT user_id FROM media_items WHERE id=$1 AND deleted_at IS NULL", &[id.into()]).await.and_then(|r| crate::db::J::i(&r, "user_id")).unwrap_or(0);
    let qp = [user.into(), profile.id.into(), id.into()];
    let ((resume, watched), notes, prefs, queued) = tokio::join!(
        progress::resume(&req.app, user, profile.id, id),
        notes::for_media(&req.app, user, profile.id, id),
        prefs::load(&req.app, user, profile.id, creator),
        req.app.db.opt("SELECT 1 AS x FROM play_queue WHERE user_id=$1 AND profile_id=$2 AND media_id=$3", &qp)
    );
    Ok(Reply::ok(serde_json::json!({
        "profile": { "id": profile.id, "kids": profile.kids }, "resume": resume, "watched": watched, "notes": notes, "prefs": prefs, "queued": queued.is_some(),
    }))
    .header("Cache-Control", "private, no-store"))
}

/// Media id from the `{media_id}` path part.
pub fn media_id(req: &Req) -> R<i64> {
    req.pi("media_id").ok_or_else(|| Reply::err(404, "Media not found."))
}

/// `ids=1,2,3` (at most `max`, positive, unique).
pub fn ids_param(raw: &str, max: usize) -> Vec<i64> {
    let mut out: Vec<i64> = Vec::new();
    for x in raw.split(',') {
        if let Ok(i) = x.trim().parse::<i64>() {
            if i > 0 && !out.contains(&i) {
                out.push(i);
                if out.len() >= max {
                    break;
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_are_bounded_and_unique() {
        assert_eq!(super::ids_param("3,1,3,-2,x,7", 10), vec![3, 1, 7]);
        assert_eq!(super::ids_param("1,2,3,4", 2), vec![1, 2]);
        assert!(super::ids_param("", 5).is_empty());
    }

    #[test]
    fn profile_hint_from_cookie_or_header() {
        let mut h = axum::http::HeaderMap::new();
        h.insert(axum::http::header::COOKIE, "a=1; nyx_profile=12".parse().unwrap());
        assert_eq!(super::hint_from(&h), 12);
        h.insert("x-nyx-profile", "7".parse().unwrap());
        assert_eq!(super::hint_from(&h), 7);
        let mut h = axum::http::HeaderMap::new();
        h.insert(axum::http::header::COOKIE, "nyx_profile=-4".parse().unwrap());
        assert_eq!(super::hint_from(&h), 0);
    }
}
