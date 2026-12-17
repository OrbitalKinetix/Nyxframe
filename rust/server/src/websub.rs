//! YouTube push notices (WebSub / PubSubHubbub) for followed channels.
//!
//! Every channel a playlist import belongs to (`playlist_imports.channel_id`,
//! from the listing) is subscribed at Google's hub with a 10-day lease,
//! renewed two days before it ends (job `websub_renew`). When the channel
//! posts a video the hub posts an Atom notice to
//! `/api/websub/youtube/{channel_id}`; a signed notice naming a video the
//! channel's imports haven't seen lists those imports right away, so new
//! videos arrive in minutes instead of at the next scheduled check. The
//! hourly listing stays as the fallback.
//!
//! Each channel has its own secret (an HMAC of the session secret and the
//! channel id): nothing to store, and a notice for one channel can't be
//! signed with another's secret. Needs a public https address
//! (GALLERY_CLOUDFLARE_PUBLIC_URL); without one this does nothing.

use crate::app::AppRef;
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use hmac::{Hmac, Mac};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const HUB: &str = "https://pubsubhubbub.appspot.com/subscribe";
const LEASE_SECS: i64 = 864_000;

fn valid_channel(c: &str) -> bool {
    c.len() == 24 && c.starts_with("UC") && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn topic(channel: &str) -> String {
    format!("https://www.youtube.com/xml/feeds/videos.xml?channel_id={channel}")
}

fn secret(app: &crate::app::App, channel: &str) -> String {
    crate::auth::hmac_hex(app.secret(), &format!("websub:{channel}"))[..40].to_string()
}

fn callback_base(app: &crate::app::App) -> Option<String> {
    let o = app.settings.public_origin.trim_end_matches('/');
    (o.starts_with("https://") && !o.contains("localhost") && !o.contains("127.0.0.1")).then(|| o.to_string())
}

/// Subscribe (or renew) channels whose lease is missing or ends within two days.
pub async fn renew(app: AppRef) -> Option<Value> {
    if crate::upgrades::off("websub") || crate::upgrades::not_ready("websub") {
        return None;
    }
    let base = callback_base(&app)?;
    let rows = app
        .db
        .all(
            "SELECT channel_id FROM playlist_imports WHERE enabled AND archived_at IS NULL AND channel_id IS NOT NULL \
             GROUP BY channel_id HAVING MIN(COALESCE(websub_until, '-infinity'::timestamptz)) < now() + interval '2 days' LIMIT 50",
            &[],
        )
        .await;
    let mut asked = 0;
    for r in rows {
        let Some(c) = r.s("channel_id").filter(|c| valid_channel(c)) else { continue };
        let form = [
            ("hub.callback", format!("{base}/api/websub/youtube/{c}")),
            ("hub.topic", topic(&c)),
            ("hub.verify", "async".into()),
            ("hub.mode", "subscribe".into()),
            ("hub.secret", secret(&app, &c)),
            ("hub.lease_seconds", LEASE_SECS.to_string()),
        ];
        match app.http.post(HUB).form(&form).timeout(Duration::from_secs(15)).send().await {
            Ok(r) if r.status().is_success() => asked += 1,
            Ok(r) => println!("[nyxframe] websub subscribe {c}: hub answered {}", r.status()),
            Err(e) => println!("[nyxframe] websub subscribe {c}: {e}"),
        }
    }
    (asked > 0).then(|| json!({ "subscribed": asked }))
}

/// A renew pass shortly after a channel is first followed.
pub fn subscribe_soon(app: &AppRef) {
    let app = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_secs(5)).await;
        let _ = renew(app).await;
    });
}

/// GET /api/websub/youtube/{channel_id}: the hub checking a (un)subscribe.
pub async fn verify(req: Req) -> R<Reply> {
    let c = req.p("channel_id");
    if crate::upgrades::off("websub") {
        return Err(Reply::text(404, "unknown subscription", "text/plain"));
    }
    let nf = || Reply::text(404, "unknown subscription", "text/plain");
    if !valid_channel(&c) || req.q("hub.topic").as_deref() != Some(topic(&c).as_str()) {
        return Err(nf());
    }
    let challenge = req.q("hub.challenge").filter(|ch| ch.len() <= 200).ok_or_else(nf)?;
    let following = req.app.db.opt("SELECT 1 AS x FROM playlist_imports WHERE channel_id=$1 AND enabled AND archived_at IS NULL LIMIT 1", &[c.as_str().into()]).await.is_some();
    match req.q("hub.mode").as_deref() {
        Some("subscribe") if following => {
            let lease = req.q("hub.lease_seconds").and_then(|l| l.parse::<i64>().ok()).unwrap_or(LEASE_SECS).clamp(3600, 30 * 86400);
            let _ = req.app.db.exec("UPDATE playlist_imports SET websub_until = now() + make_interval(secs => $2) WHERE channel_id=$1", &[c.as_str().into(), P::Float(lease as f64)]).await;
            Ok(Reply::text(200, challenge, "text/plain"))
        }
        Some("unsubscribe") if !following => Ok(Reply::text(200, challenge, "text/plain")),
        _ => Err(nf()),
    }
}

/// When each channel last set off a listing (one per minute at most).
static LAST: std::sync::LazyLock<std::sync::Mutex<HashMap<String, Instant>>> = std::sync::LazyLock::new(Default::default);

/// POST /api/websub/youtube/{channel_id}: a notice from the hub.
pub async fn notice(req: Req) -> R<Reply> {
    let c = req.p("channel_id");
    // A notice is a few KB of Atom; anything big isn't one.
    if crate::upgrades::off("websub") || !crate::upgrades::ready() || req.raw_body.len() > 256 * 1024 {
        return Ok(Reply::text(202, "", "text/plain"));
    }
    if !valid_channel(&c) {
        return Err(Reply::text(404, "unknown subscription", "text/plain"));
    }
    // X-Hub-Signature: sha1=<hex HMAC of the body with this channel's secret>.
    let given = req.header("x-hub-signature").and_then(|h| h.strip_prefix("sha1=")).and_then(|h| hex::decode(h.trim()).ok()).unwrap_or_default();
    let mut m = Hmac::<sha1::Sha1>::new_from_slice(secret(&req.app, &c).as_bytes()).map_err(|_| Reply::text(500, "", "text/plain"))?;
    m.update(&req.raw_body);
    if m.verify_slice(&given).is_err() {
        // The spec: answer 2xx anyway so a forger learns nothing; just ignore it.
        return Ok(Reply::text(202, "", "text/plain"));
    }
    let ids = crate::playlists::feed_ids(&String::from_utf8_lossy(&req.raw_body));
    if ids.is_empty() {
        return Ok(Reply::text(204, "", "text/plain"));
    }
    {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if last.get(&c).is_some_and(|t| t.elapsed() < Duration::from_secs(60)) {
            return Ok(Reply::text(204, "", "text/plain"));
        }
        if last.len() > 2000 {
            last.clear();
        }
        last.insert(c.clone(), Instant::now());
    }
    // Imports of this channel that haven't seen one of these videos: due now.
    let n = req
        .app
        .db
        .exec(
            "UPDATE playlist_imports p SET last_checked_at = now() - interval '2 days' WHERE p.channel_id=$1 AND p.enabled AND p.archived_at IS NULL AND p.last_checked_at IS NOT NULL \
             AND EXISTS (SELECT 1 FROM unnest($2::text[]) v(id) WHERE NOT EXISTS (SELECT 1 FROM playlist_import_items i WHERE i.import_id=p.id AND i.video_id=v.id))",
            &[c.as_str().into(), P::TextArray(ids)],
        )
        .await
        .unwrap_or(0);
    if n > 0 {
        crate::playlists::kick(&req.app);
    }
    Ok(Reply::text(204, "", "text/plain"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn channel_ids() {
        assert!(super::valid_channel("UCabcdefghijklmnopqrstuv"));
        assert!(!super::valid_channel("UCabc"));
        assert!(!super::valid_channel("UCabcdefghijklmnopqrst/v"));
    }
}
