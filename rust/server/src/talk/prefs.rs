//! Per-person social settings (`users.social`), validated here and cached
//! in memory (60 s, 5,000 people at most) because notifications and comments
//! read them on every write.

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const SLOW_STEPS: &[i64] = &[0, 30, 60, 300, 900];
/// Kinds that can be switched off (the rest are about your account itself).
pub const OPTIONAL_KINDS: &[&str] = &[
    "follow", "friend_request", "friend_accept", "comment", "message", "mention", "reply", "reaction", "saved_search", "comment_reaction", "new_upload", "playlist_import", "premiere", "repost", "community", "party_invite", "collection_invite",
];
/// Kinds a digest holds back from instant pushes.
pub const QUIET_KINDS: &[&str] = &["reaction", "comment_reaction", "new_upload", "follow", "repost", "community", "saved_search"];

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Social {
    pub comments_followers_only: bool,
    pub comments_slow_secs: i64,
    pub held_words: Vec<String>,
    pub dm_muted_words: Vec<String>,
    pub read_receipts: bool,
    pub presence: bool,
    pub notify_off: Vec<String>,
    /// Local hours 0-23; equal = no quiet hours.
    pub quiet_from: i64,
    pub quiet_to: i64,
    /// Minutes east of UTC (the browser's offset when saved).
    pub tz_offset_min: i64,
    /// "instant" or "digest" (a daily summary push for the quiet kinds).
    pub push_mode: String,
}

impl Default for Social {
    fn default() -> Self {
        Social {
            comments_followers_only: false,
            comments_slow_secs: 0,
            held_words: vec![],
            dm_muted_words: vec![],
            read_receipts: false,
            presence: false,
            notify_off: vec![],
            quiet_from: 0,
            quiet_to: 0,
            tz_offset_min: 0,
            push_mode: "instant".into(),
        }
    }
}

fn words(v: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let items: Vec<String> = match v {
        Some(Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect(),
        Some(Value::String(s)) => s.split([',', '\n']).map(str::to_string).collect(),
        _ => vec![],
    };
    for w in items {
        let w = crate::util::cut(w.trim(), 30).to_lowercase();
        if !w.is_empty() && !out.contains(&w) && out.len() < 50 {
            out.push(w);
        }
    }
    out
}

impl Social {
    pub fn from_value(v: Option<&Value>) -> Social {
        let v = match v {
            Some(Value::String(s)) => serde_json::from_str(s).unwrap_or(Value::Null),
            Some(v) => v.clone(),
            None => Value::Null,
        };
        serde_json::from_value(v).unwrap_or_default()
    }

    /// Validated copy of what the settings form sent, on top of `old`.
    pub fn merged(old: &Social, p: &Value) -> Social {
        let mut s = old.clone();
        let b = |k: &str, cur: bool| p.get(k).and_then(Value::as_bool).unwrap_or(cur);
        s.comments_followers_only = b("comments_followers_only", s.comments_followers_only);
        s.read_receipts = b("read_receipts", s.read_receipts);
        s.presence = b("presence", s.presence);
        if let Some(n) = p.get("comments_slow_secs").and_then(Value::as_i64) {
            s.comments_slow_secs = *SLOW_STEPS.iter().min_by_key(|x| (*x - n).abs()).unwrap_or(&0);
        }
        if p.get("held_words").is_some() {
            s.held_words = words(p.get("held_words"));
        }
        if p.get("dm_muted_words").is_some() {
            s.dm_muted_words = words(p.get("dm_muted_words"));
        }
        // The settings form sends the kinds that stay on.
        if let Some(on) = p.get("notify_on").and_then(Value::as_array) {
            let on: Vec<&str> = on.iter().filter_map(Value::as_str).collect();
            s.notify_off = OPTIONAL_KINDS.iter().filter(|k| !on.contains(k)).map(|k| k.to_string()).collect();
        }
        if let Some(a) = p.get("notify_off").and_then(Value::as_array) {
            s.notify_off = a.iter().filter_map(Value::as_str).filter(|k| OPTIONAL_KINDS.contains(k)).map(str::to_string).collect();
            s.notify_off.dedup();
        }
        let hour = |k: &str, cur: i64| p.get(k).and_then(Value::as_i64).map(|h| h.clamp(0, 23)).unwrap_or(cur);
        s.quiet_from = hour("quiet_from", s.quiet_from);
        s.quiet_to = hour("quiet_to", s.quiet_to);
        if let Some(t) = p.get("tz_offset_min").and_then(Value::as_i64) {
            s.tz_offset_min = t.clamp(-14 * 60, 14 * 60);
        }
        if let Some(m) = p.get("push_mode").and_then(Value::as_str).filter(|m| matches!(*m, "instant" | "digest")) {
            s.push_mode = m.into();
        }
        s
    }

    /// Inside quiet hours at `now` (unix seconds)?
    pub fn quiet_at(&self, now: i64) -> bool {
        if self.quiet_from == self.quiet_to {
            return false;
        }
        let h = ((now + self.tz_offset_min * 60).rem_euclid(86_400)) / 3600;
        if self.quiet_from < self.quiet_to { h >= self.quiet_from && h < self.quiet_to } else { h >= self.quiet_from || h < self.quiet_to }
    }

    /// The first held word in `text`, if any.
    pub fn held_word(&self, text: &str) -> Option<&str> {
        contains_word(&self.held_words, text)
    }
}

pub fn contains_word<'a>(list: &'a [String], text: &str) -> Option<&'a str> {
    if list.is_empty() {
        return None;
    }
    let low = text.to_lowercase();
    list.iter().find(|w| low.match_indices(w.as_str()).any(|(i, _)| {
        let before = low[..i].chars().next_back();
        let after = low[i + w.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })).map(String::as_str)
}

static CACHE: LazyLock<Mutex<HashMap<i64, (Instant, Arc<Social>)>>> = LazyLock::new(Default::default);
const TTL: Duration = Duration::from_secs(60);

pub async fn of(app: &crate::app::App, user: i64) -> Arc<Social> {
    if !super::ready() {
        return Arc::new(Social::default());
    }
    if let Some((t, s)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&user) {
        if t.elapsed() < TTL {
            return s.clone();
        }
    }
    let s = Arc::new(Social::from_value(app.db.opt("SELECT social FROM users WHERE id=$1", &[user.into()]).await.as_ref().and_then(|r| r.get("social"))));
    let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if c.len() >= 5000 {
        c.retain(|_, (t, _)| t.elapsed() < TTL);
        if c.len() >= 5000 {
            c.clear();
        }
    }
    c.insert(user, (Instant::now(), s.clone()));
    s
}

fn forget(user: i64) {
    CACHE.lock().unwrap_or_else(|e| e.into_inner()).remove(&user);
}

/// GET /api/me/social
pub async fn get_mine(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let s = of(&req.app, uid(&user)).await;
    Ok(Reply::ok(json!({ "social": *s, "kinds": OPTIONAL_KINDS, "slow_steps": SLOW_STEPS })).header("Cache-Control", "private, no-store"))
}

/// PUT /api/me/social
pub async fn put_mine(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = uid(&user);
    if super::off("social_prefs") {
        return Err(Reply::err(503, "These settings are switched off right now."));
    }
    req.app.rate_check(&format!("social-prefs:{id}"), 60, 3600).await?;
    let old = of(&req.app, id).await;
    let s = Social::merged(&old, &req.json);
    req.app.db.exec("UPDATE users SET social=$2 WHERE id=$1", &[id.into(), crate::db::P::Json(json!(s))]).await.map_err(|e| Reply::err(500, e))?;
    forget(id);
    Ok(Reply::ok(json!({ "social": s })))
}

/// Job: one summary push a day (at 18:00 local) for people on "digest",
/// counting what arrived since the last one while unread.
pub async fn digest_sweep(app: crate::app::AppRef) -> Option<Value> {
    if super::off("push_digest") {
        return None;
    }
    let rows = app.db.all("SELECT id, social FROM users WHERE social->>'push_mode' = 'digest' LIMIT 5000", &[]).await;
    let now = crate::util::now();
    let mut sent = 0;
    for r in rows {
        let Some(id) = r.i("id") else { continue };
        let s = Social::from_value(r.get("social"));
        let local = now + s.tz_offset_min * 60;
        if (local.rem_euclid(86_400)) / 3600 != 18 {
            continue;
        }
        let day = chrono::DateTime::from_timestamp(local, 0).map(|d| d.format("%Y-%m-%d").to_string()).unwrap_or_default();
        let fresh = app.db.opt("INSERT INTO push_digests (user_id, day) VALUES ($1, $2::text::date) ON CONFLICT DO NOTHING RETURNING user_id", &[id.into(), day.into()]).await.is_some();
        if !fresh {
            continue;
        }
        let n = app.db.opt("SELECT COUNT(*) AS n FROM notifications WHERE recipient_id=$1 AND read_at IS NULL AND created_at > now() - interval '1 day'", &[id.into()]).await.and_then(|r| r.i("n")).unwrap_or(0);
        if n > 0 {
            let text = format!("{n} new notification{} today.", if n == 1 { "" } else { "s" });
            crate::routes::notify::push_notify(&app, id, None, "digest", None, Some(&text)).await;
            sent += 1;
        }
    }
    let _ = app.db.exec("DELETE FROM push_digests WHERE day < CURRENT_DATE - 3", &[]).await;
    (sent > 0).then(|| json!({ "sent": sent }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merges_and_validates() {
        let s = Social::merged(&Social::default(), &json!({ "comments_slow_secs": 50, "held_words": "Spoiler, spam ,spam", "notify_off": ["reaction", "new_sign_in", "x"], "quiet_from": 30, "push_mode": "nope" }));
        assert_eq!(s.comments_slow_secs, 60);
        assert_eq!(s.held_words, vec!["spoiler", "spam"]);
        assert_eq!(s.notify_off, vec!["reaction"]);
        assert_eq!(s.quiet_from, 23);
        assert_eq!(s.push_mode, "instant");
    }

    #[test]
    fn quiet_hours_wrap_midnight() {
        let s = Social { quiet_from: 22, quiet_to: 7, ..Default::default() };
        assert!(s.quiet_at(23 * 3600));
        assert!(s.quiet_at(3 * 3600));
        assert!(!s.quiet_at(12 * 3600));
        let tz = Social { quiet_from: 22, quiet_to: 7, tz_offset_min: -360, ..Default::default() };
        assert!(tz.quiet_at(4 * 3600)); // 22:00 at UTC-6
    }

    #[test]
    fn held_words_match_whole_words() {
        let s = Social { held_words: vec!["spoiler".into()], ..Default::default() };
        assert_eq!(s.held_word("Big SPOILER ahead"), Some("spoiler"));
        assert_eq!(s.held_word("spoilers"), None);
    }
}
