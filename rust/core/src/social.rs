//! Social, part 2 for the apps (2026-12-18, plan section 2): reposts,
//! community posts with polls, the creator's comment tools and the social
//! settings. The server holds every rule; these are thin, typed calls.

use crate::{CoreError, NyxCore, on_rt};
use serde_json::{Value, json};

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct PollChoice {
    pub text: String,
    /// None until you voted, the poll closed, or it's yours.
    pub votes: Option<i64>,
    pub mine: bool,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct CommunityPost {
    pub id: i64,
    pub body: String,
    pub media_id: Option<i64>,
    pub created_at: String,
    /// public, followers, friends or close.
    pub visibility: String,
    pub poll: Vec<PollChoice>,
    pub poll_closed: bool,
    pub poll_total: i64,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq, Default)]
pub struct SocialSettings {
    pub comments_followers_only: bool,
    pub comments_slow_secs: i64,
    pub held_words: Vec<String>,
    pub dm_muted_words: Vec<String>,
    pub read_receipts: bool,
    pub presence: bool,
    pub notify_off: Vec<String>,
    pub quiet_from: i64,
    pub quiet_to: i64,
    pub push_mode: String,
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|x| x.as_str().map(str::to_string)).collect()
}

pub(crate) fn parse_post(p: &Value) -> CommunityPost {
    let poll = &p["poll"];
    let mine = poll["my_choice"].as_i64();
    CommunityPost {
        id: p["id"].as_i64().unwrap_or(0),
        body: p["body"].as_str().unwrap_or("").into(),
        media_id: p["media_id"].as_i64(),
        created_at: p["created_at"].as_str().unwrap_or("").into(),
        visibility: p["vis"].as_str().unwrap_or("public").into(),
        poll: poll["choices"]
            .as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, c)| PollChoice { text: c.as_str().unwrap_or("").into(), votes: poll["votes"].get(i).and_then(Value::as_i64), mine: mine == Some(i as i64) })
            .collect(),
        poll_closed: poll["closed"].as_bool().unwrap_or(false),
        poll_total: poll["total"].as_i64().unwrap_or(0),
    }
}

pub(crate) fn parse_settings(v: &Value) -> SocialSettings {
    let s = &v["social"];
    SocialSettings {
        comments_followers_only: s["comments_followers_only"].as_bool().unwrap_or(false),
        comments_slow_secs: s["comments_slow_secs"].as_i64().unwrap_or(0),
        held_words: strings(&s["held_words"]),
        dm_muted_words: strings(&s["dm_muted_words"]),
        read_receipts: s["read_receipts"].as_bool().unwrap_or(false),
        presence: s["presence"].as_bool().unwrap_or(false),
        notify_off: strings(&s["notify_off"]),
        quiet_from: s["quiet_from"].as_i64().unwrap_or(0),
        quiet_to: s["quiet_to"].as_i64().unwrap_or(0),
        push_mode: s["push_mode"].as_str().unwrap_or("instant").into(),
    }
}

#[uniffi::export]
impl NyxCore {
    /// Repost someone's public post to your channel (`note` may be empty); again updates the note.
    pub async fn repost(&self, media_id: i64, note: String) -> Result<i64, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::POST, &format!("/api/media/{media_id}/repost"), Some(json!({ "note": note }))).await?;
            Ok(v["count"].as_i64().unwrap_or(0))
        })
        .await
    }

    pub async fn unrepost(&self, media_id: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.send(reqwest::Method::DELETE, &format!("/api/media/{media_id}/repost"), None).await.map(|_| ()) }).await
    }

    /// The creator's heart on a comment (toggle). True when it's on now.
    pub async fn heart_comment(&self, comment_id: i64) -> Result<bool, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(i.send(reqwest::Method::POST, &format!("/api/comments/{comment_id}/heart"), Some(json!({}))).await?["hearted"].as_bool().unwrap_or(false)) }).await
    }

    /// Pin a comment to the top of your post (toggle).
    pub async fn pin_comment(&self, comment_id: i64) -> Result<bool, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(i.send(reqwest::Method::POST, &format!("/api/comments/{comment_id}/pin"), Some(json!({}))).await?["pinned"].as_bool().unwrap_or(false)) }).await
    }

    pub async fn community_posts(&self, username: String) -> Result<Vec<CommunityPost>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::GET, &format!("/api/users/{}/community", urlencoding::encode(&username)), None).await?;
            Ok(v["posts"].as_array().into_iter().flatten().map(parse_post).collect())
        })
        .await
    }

    /// `poll`: 0 or 2-4 choices; `visibility`: public, followers, friends or close.
    pub async fn post_to_community(&self, body: String, poll: Vec<String>, poll_days: i64, visibility: String) -> Result<i64, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.send(reqwest::Method::POST, "/api/community", Some(json!({ "body": body, "poll": { "choices": poll, "days": poll_days }, "vis": visibility }))).await?;
            Ok(v["id"].as_i64().unwrap_or(0))
        })
        .await
    }

    pub async fn vote(&self, post_id: i64, choice: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.send(reqwest::Method::POST, &format!("/api/community/{post_id}/vote"), Some(json!({ "choice": choice }))).await.map(|_| ()) }).await
    }

    pub async fn social_settings(&self) -> Result<SocialSettings, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(parse_settings(&i.send(reqwest::Method::GET, "/api/me/social", None).await?)) }).await
    }

    /// `tz_offset_min`: minutes east of UTC on this device (for quiet hours and the 18:00 summary).
    pub async fn save_social_settings(&self, settings: SocialSettings, tz_offset_min: i64) -> Result<SocialSettings, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let s = &settings;
            let body = json!({
                "comments_followers_only": s.comments_followers_only, "comments_slow_secs": s.comments_slow_secs, "held_words": s.held_words,
                "dm_muted_words": s.dm_muted_words, "read_receipts": s.read_receipts, "presence": s.presence, "notify_off": s.notify_off,
                "quiet_from": s.quiet_from, "quiet_to": s.quiet_to, "push_mode": s.push_mode,
                "tz_offset_min": tz_offset_min,
            });
            Ok(parse_settings(&i.send(reqwest::Method::PUT, "/api/me/social", Some(body)).await?))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn parses_posts_and_settings() {
        let p = super::parse_post(&json!({ "id": 4, "body": "hi", "vis": "close", "poll": { "choices": ["a", "b"], "votes": [3, 1], "my_choice": 0, "closed": false, "total": 4 } }));
        assert_eq!(p.poll.len(), 2);
        assert_eq!(p.poll[0].votes, Some(3));
        assert!(p.poll[0].mine);
        assert_eq!(p.visibility, "close");
        let hidden = super::parse_post(&json!({ "id": 5, "poll": { "choices": ["a", "b"], "votes": null } }));
        assert_eq!(hidden.poll[1].votes, None);
        let s = super::parse_settings(&json!({ "social": { "presence": true, "held_words": ["x"], "push_mode": "digest" } }));
        assert!(s.presence);
        assert_eq!(s.held_words, vec!["x"]);
        assert_eq!(s.push_mode, "digest");
    }
}

/// What a notification says in the inbox lists: the same wording as web push and the
/// website (`nyxframe_forms::notice`), so no app shows a stale or made-up line.
#[uniffi::export]
pub fn notification_text(kind: String, actor: Option<String>, media_title: Option<String>, preview: Option<String>) -> String {
    nyxframe_forms::notice::notice(&kind, actor.as_deref(), media_title.as_deref(), preview.as_deref()).1
}
