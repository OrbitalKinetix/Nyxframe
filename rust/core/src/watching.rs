//! Watching & browsing for the apps (2026-12-07): profiles, play queue,
//! skip intro / credits / sponsor, even volume, smart speed, notes,
//! transcript + find-in-video, series, premieres, channels, hide & mute,
//! instant search and the data saver. The decisions live here (tested);
//! Swift only shows the buttons and applies the seeks and rates it is told.

use crate::{CoreError, FeedItem, NyxCore, on_rt};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Mutex;

fn get_f(v: &Value, k: &str) -> f64 {
    v[k].as_f64().unwrap_or(0.0)
}

fn get_s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

fn access(q: &str) -> HashMap<String, String> {
    let mut m = HashMap::new();
    if let Some(a) = q.strip_prefix("access=") {
        m.insert("access".into(), a.into());
    }
    m
}

// ---- skips + smart speed ------------------------------------------------------------------------

/// A part of a video the viewer can skip: `intro`, `recap`, `credits`
/// (matched across a series) or a SponsorBlock category.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct WatchSegment {
    pub kind: String,
    pub start: f64,
    pub end: f64,
    /// Skipped by itself (a SponsorBlock category the viewer has on).
    pub auto_skip: bool,
}

/// What the player should do at this moment.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct WatchAction {
    /// The label of the skip button to show ("Skip intro", "Next episode"), else none.
    pub skip_label: Option<String>,
    /// Seek here now (an automatic SponsorBlock skip).
    pub seek_to: Option<f64>,
    /// After an automatic skip: where "Undo" goes back to, and the toast text.
    pub undo_to: Option<f64>,
    pub toast: Option<String>,
    /// Multiply the viewer's speed by this (2.5 inside a silence with smart speed on, else 1).
    pub rate_factor: f64,
    /// Go to the next episode now (binge: the credits started).
    pub play_next: bool,
}

/// A note the viewer left at a moment.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct WatchNote {
    pub id: i64,
    pub at: f64,
    pub label: String,
}

/// The series a video belongs to.
#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct SeriesInfo {
    pub id: i64,
    pub title: String,
    pub episode: u32,
    pub count: u32,
    pub previous_id: Option<i64>,
    pub next_id: Option<i64>,
}

/// The viewer's remembered settings for this video's creator.
#[derive(uniffi::Record, Clone, Debug, Default, PartialEq)]
pub struct CreatorPrefs {
    pub speed: Option<f64>,
    pub quality: Option<String>,
    pub captions: Option<bool>,
}

fn label(kind: &str) -> String {
    match kind {
        "intro" | "intro_sb" => "Skip intro",
        "recap" => "Skip recap",
        "credits" | "outro" => "Skip credits",
        "sponsor" => "Skip sponsor",
        "selfpromo" => "Skip self-promotion",
        "interaction" => "Skip reminder",
        "preview" => "Skip preview",
        "filler" => "Skip tangent",
        "music_offtopic" => "Skip non-music",
        _ => "Skip",
    }
    .to_string()
}

#[derive(Default)]
struct SessionState {
    done: Vec<usize>,
    last_t: f64,
    boost_from: Option<f64>,
    saved: f64,
    binge_fired: bool,
}

/// One video's watching state: everything the player asks while it plays.
#[derive(uniffi::Object)]
pub struct WatchSession {
    pub segments: Vec<WatchSegment>,
    silences: Vec<(f64, f64)>,
    gain_db: Option<f64>,
    series: Option<SeriesInfo>,
    smart_speed: bool,
    binge: bool,
    state: Mutex<SessionState>,
    // From /mine (the viewer's own state).
    notes: Mutex<Vec<WatchNote>>,
    resume: f64,
    watched: bool,
    queued: bool,
    prefs: CreatorPrefs,
    kids: bool,
    transcript_url: Option<String>,
    translation_status: String,
    translated_vtt_url: Option<String>,
    audio_only_url: Option<String>,
    auto_chapters: bool,
}

impl WatchSession {
    fn build(extras: &Value, mine: &Value, sponsor_auto: bool, smart_speed: bool, binge: bool, base: &str) -> Self {
        let mut segments: Vec<WatchSegment> = extras["skips"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|k| WatchSegment { kind: k["kind"].as_str().unwrap_or("intro").into(), start: get_f(k, "start"), end: get_f(k, "end"), auto_skip: false })
            .collect();
        let defaults: Vec<&str> = extras["sponsor"]["defaults"].as_array().into_iter().flatten().filter_map(Value::as_str).collect();
        for g in extras["sponsor"]["segments"].as_array().into_iter().flatten() {
            let cat = g["category"].as_str().unwrap_or("sponsor");
            let kind = if cat == "intro" { "intro_sb" } else { cat };
            segments.push(WatchSegment { kind: kind.into(), start: get_f(g, "start"), end: get_f(g, "end"), auto_skip: sponsor_auto && defaults.contains(&cat) });
        }
        segments.retain(|g| g.end - g.start >= 1.0);
        segments.sort_by(|a, b| a.start.total_cmp(&b.start));
        let abs = |p: &str| if p.starts_with('/') { format!("{}{p}", base.trim_end_matches('/')) } else { p.to_string() };
        let s = &extras["series"];
        let series = s["id"].as_i64().map(|id| SeriesInfo {
            id,
            title: get_s(s, "title"),
            episode: s["episode"].as_u64().unwrap_or(1) as u32,
            count: s["count"].as_u64().unwrap_or(1) as u32,
            previous_id: s["prev"].as_i64(),
            next_id: s["next"].as_i64(),
        });
        let p = &mine["prefs"];
        Self {
            segments,
            silences: extras["audio"]["silences"].as_array().into_iter().flatten().filter_map(|p| Some((p.get(0)?.as_f64()?, p.get(1)?.as_f64()?))).collect(),
            gain_db: extras["audio"]["gain_db"].as_f64(),
            series,
            smart_speed,
            binge,
            state: Mutex::new(SessionState::default()),
            notes: Mutex::new(parse_notes(&mine["notes"])),
            resume: get_f(mine, "resume"),
            watched: mine["watched"].as_bool().unwrap_or(false),
            queued: mine["queued"].as_bool().unwrap_or(false),
            prefs: CreatorPrefs { speed: p["speed"].as_f64(), quality: p["quality"].as_str().map(str::to_string), captions: p["captions"].as_bool() },
            kids: mine["profile"]["kids"].as_bool().unwrap_or(false),
            transcript_url: extras["transcript_url"].as_str().map(abs),
            translation_status: extras["translation"]["status"].as_str().unwrap_or("none").to_string(),
            translated_vtt_url: extras["translation"]["vtt_url"].as_str().map(abs),
            audio_only_url: extras["audio_only_url"].as_str().map(abs),
            auto_chapters: extras["chapters_auto"].as_bool().unwrap_or(false),
        }
    }

    fn active(&self, t: f64) -> Option<(usize, &WatchSegment)> {
        self.segments.iter().enumerate().find(|(_, g)| t >= g.start && t < g.end - 0.8)
    }

    fn in_silence(&self, t: f64) -> bool {
        let k = self.silences.partition_point(|x| x.0 <= t);
        k.checked_sub(1).map(|k| self.silences[k]).is_some_and(|x| t < x.1 - 0.25)
    }
}

fn parse_notes(v: &Value) -> Vec<WatchNote> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| Some(WatchNote { id: n["id"].as_i64()?, at: n["at_seconds"].as_f64()?, label: get_s(n, "label") }))
        .collect()
}

#[uniffi::export]
impl WatchSession {
    /// Call about four times a second while playing (`next_is_episode`: the
    /// player's Up Next is this series' next episode).
    pub fn tick(&self, t: f64, next_is_episode: bool) -> WatchAction {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let jumped = (t - st.last_t).abs() > 2.0;
        st.last_t = t;
        let mut a = WatchAction { rate_factor: 1.0, ..Default::default() };
        // Smart speed: through silences at 2.5x.
        if self.smart_speed && self.in_silence(t) {
            a.rate_factor = 2.5;
            st.boost_from.get_or_insert(t);
        } else if let Some(from) = st.boost_from.take() {
            st.saved += (t - from).max(0.0) * (1.0 - 1.0 / 2.5);
        }
        if let Some((k, g)) = self.active(t) {
            let done = st.done.contains(&k);
            if g.auto_skip && !done {
                st.done.push(k);
                if !jumped {
                    a.seek_to = Some(g.end);
                    a.undo_to = Some(g.start);
                    a.toast = Some(capitalize(&format!("{} skipped", label(&g.kind).replacen("Skip ", "", 1))));
                    return a;
                }
            }
            if g.kind == "credits" && self.binge && next_is_episode && !st.binge_fired {
                st.binge_fired = true;
                a.play_next = true;
                return a;
            }
            a.skip_label = Some(if g.kind == "credits" && next_is_episode { "Next episode".into() } else { label(&g.kind) });
        }
        a
    }

    /// The skip button was pressed at `t`: where to seek (none for credits
    /// with an Up Next, which plays it instead: `true` in the second field).
    pub fn skip_now(&self, t: f64, has_next: bool) -> WatchSkip {
        let mut st = self.state.lock().unwrap_or_else(|e| e.into_inner());
        let Some((k, g)) = self.active(t) else { return WatchSkip { seek_to: None, play_next: false } };
        st.done.push(k);
        if g.kind == "credits" && has_next {
            return WatchSkip { seek_to: None, play_next: true };
        }
        WatchSkip { seek_to: Some(g.end), play_next: false }
    }

    /// Seconds smart speed has saved so far.
    pub fn saved_seconds(&self) -> f64 {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).saved
    }

    /// Player volume (0...1) for even volume: loud videos are turned down
    /// toward the site's level (the system player can't boost past 1).
    pub fn volume(&self, even: bool) -> f32 {
        match self.gain_db.filter(|_| even) {
            Some(db) => 10f64.powf(db.min(0.0) / 20.0).clamp(0.05, 1.0) as f32,
            None => 1.0,
        }
    }

    /// Fractions (0...1) of the bar where skippable parts sit, as (start, end, kind).
    pub fn segments(&self) -> Vec<WatchSegment> {
        self.segments.clone()
    }

    pub fn notes(&self) -> Vec<WatchNote> {
        self.notes.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn series(&self) -> Option<SeriesInfo> {
        self.series.clone()
    }

    /// Where to start (the profile's resume point; 0 once watched).
    pub fn resume_at(&self) -> f64 {
        if self.watched { 0.0 } else { self.resume }
    }

    pub fn watched(&self) -> bool {
        self.watched
    }

    pub fn queued(&self) -> bool {
        self.queued
    }

    pub fn kids(&self) -> bool {
        self.kids
    }

    pub fn creator_prefs(&self) -> CreatorPrefs {
        self.prefs.clone()
    }

    pub fn has_transcript(&self) -> bool {
        self.transcript_url.is_some()
    }

    /// "none", "queued", "working", "ready", "failed" or "same" (already English).
    pub fn translation_status(&self) -> String {
        self.translation_status.clone()
    }

    pub fn translated_vtt_url(&self) -> Option<String> {
        self.translated_vtt_url.clone()
    }

    /// Audio-only stream (a small HLS playlist: no picture is downloaded).
    pub fn audio_only_url(&self) -> Option<String> {
        self.audio_only_url.clone()
    }

    /// The chapters were made automatically (from the transcript).
    pub fn auto_chapters(&self) -> bool {
        self.auto_chapters
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct WatchSkip {
    pub seek_to: Option<f64>,
    pub play_next: bool,
}

// ---- transcript ---------------------------------------------------------------------------------

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct TranscriptLine {
    pub start: f64,
    pub end: f64,
    pub text: String,
}

/// Index of the line playing at `t`.
#[uniffi::export]
pub fn transcript_line_at(lines: Vec<TranscriptLine>, t: f64) -> Option<u32> {
    let k = lines.partition_point(|l| l.start <= t);
    k.checked_sub(1).filter(|k| t < lines[*k].end + 1.5).map(|k| k as u32)
}

/// Find in video: the start of every line that has all the words of `query`.
#[uniffi::export]
pub fn transcript_find(lines: Vec<TranscriptLine>, query: String) -> Vec<f64> {
    let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
    if words.is_empty() {
        return vec![];
    }
    lines.iter().filter(|l| { let t = l.text.to_lowercase(); words.iter().all(|w| t.contains(w.as_str())) }).map(|l| l.start).collect()
}

// ---- browse models ------------------------------------------------------------------------------

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ViewerProfile {
    pub id: i64,
    pub name: String,
    pub color: String,
    /// No 18+ (Kids and Teen ratings).
    pub kids: bool,
    pub has_pin: bool,
    pub current: bool,
    /// "kids" (no 18+, no comments or messages), "teen" (no 18+) or "adult".
    pub rating: String,
    /// An emoji shown instead of the initial ("" = the initial).
    pub avatar: String,
}

/// What a channel shows besides uploads (GET /api/users/:name/channel).
#[derive(uniffi::Record, Clone, Debug, PartialEq, Default)]
pub struct ChannelExtras {
    pub trailer: Option<i64>,
    pub start_post: Option<i64>,
    pub start_series: Option<i64>,
    pub status: Option<String>,
    pub verified_links: Vec<String>,
    pub shelves: Vec<ChannelShelf>,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ChannelShelf {
    /// uploads, videos, pictures, collection, series or likes.
    pub kind: String,
    /// The collection or series id (others: 0).
    pub reference: i64,
    pub title: String,
}

pub(crate) fn parse_channel(v: &Value) -> ChannelExtras {
    ChannelExtras {
        trailer: v["trailer"].as_i64(),
        start_post: v["start_post"].as_i64(),
        start_series: v["start_series"].as_i64(),
        status: v["status"]["text"].as_str().filter(|t| !t.is_empty()).map(str::to_string),
        verified_links: v["verified"].as_array().into_iter().flatten().filter_map(|x| x["url"].as_str().map(str::to_string)).collect(),
        shelves: v["shelves"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|x| ChannelShelf { kind: get_s(x, "kind"), reference: x["ref"].as_i64().unwrap_or(0), title: get_s(x, "title") })
            .collect(),
    }
}

fn parse_profile(p: &Value) -> ViewerProfile {
    let kids = p["kids"].as_bool().unwrap_or(false);
    ViewerProfile {
        id: p["id"].as_i64().unwrap_or(0),
        name: get_s(p, "name"),
        color: get_s(p, "color"),
        kids,
        has_pin: p["has_pin"].as_bool().unwrap_or(false),
        current: p["current"].as_bool().unwrap_or(false),
        rating: p["rating"].as_str().map(str::to_string).unwrap_or_else(|| if kids { "kids".into() } else { "adult".into() }),
        avatar: get_s(p, "avatar"),
    }
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ProfileList {
    pub profiles: Vec<ViewerProfile>,
    pub current: i64,
    pub can_manage: bool,
}

#[derive(uniffi::Enum, Clone, Debug, PartialEq)]
pub enum ProfileSwitch {
    Switched { kids: bool },
    NeedsPin,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct CardProgress {
    pub id: i64,
    /// 0...1 watched so far; 1 = watched.
    pub fraction: f64,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct Premiere {
    pub id: i64,
    pub title: String,
    /// Unix seconds.
    pub at: f64,
    pub creator: String,
    pub thumb_url: String,
    pub reminders: i64,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct PremiereState {
    pub at: f64,
    /// Seconds until it starts (negative: started).
    pub starts_in: f64,
    pub live: bool,
    /// Watch-party room to join while it's live.
    pub party: Option<String>,
    pub reminded: bool,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ChannelSlot {
    pub id: i64,
    pub title: String,
    pub creator: String,
    pub thumb_url: String,
    pub duration: f64,
    /// Where the channel is in this video now (current slot only).
    pub offset: f64,
    /// Seconds until it comes on (upcoming slots only).
    pub starts_in: f64,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct ChannelNow {
    pub slug: String,
    pub title: String,
    pub current: ChannelSlot,
    pub next: Vec<ChannelSlot>,
    pub videos: u32,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct SearchSuggestions {
    pub titles: Vec<SuggestTitle>,
    pub tags: Vec<String>,
    pub people: Vec<String>,
}

#[derive(uniffi::Record, Clone, Debug, PartialEq)]
pub struct SuggestTitle {
    pub id: i64,
    pub title: String,
    pub thumb_url: String,
}

/// Browse filters (Explore): video length and hiding what was watched.
#[derive(uniffi::Enum, Clone, Copy, Debug, PartialEq)]
pub enum LengthFilter {
    Any,
    /// Under a minute.
    Short,
    /// 1-5 minutes.
    Medium,
    /// 5-20 minutes.
    Long,
    /// Over 20 minutes.
    Feature,
}

fn length_key(l: LengthFilter) -> Option<&'static str> {
    match l {
        LengthFilter::Any => None,
        LengthFilter::Short => Some("short"),
        LengthFilter::Medium => Some("medium"),
        LengthFilter::Long => Some("long"),
        LengthFilter::Feature => Some("xl"),
    }
}

/// Data saver: the quality to use on a metered connection (the smallest at
/// or above 360p, else the smallest). `names` are rendition keys such as "720p".
#[uniffi::export]
pub fn data_saver_quality(names: Vec<String>) -> Option<String> {
    let h = |n: &str| n.trim_end_matches('p').parse::<u32>().ok();
    let mut sized: Vec<(u32, &String)> = names.iter().filter_map(|n| Some((h(n)?, n))).collect();
    sized.sort();
    sized.iter().find(|(p, _)| *p >= 360).or(sized.first()).map(|(_, n)| (*n).clone())
}

fn slot(v: &Value, base: &str) -> ChannelSlot {
    ChannelSlot {
        id: v["id"].as_i64().unwrap_or(0),
        title: v["title"].as_str().unwrap_or("Untitled").into(),
        creator: get_s(v, "username"),
        thumb_url: format!("{}{}", base.trim_end_matches('/'), v["thumb_url"].as_str().unwrap_or("")),
        duration: get_f(v, "duration"),
        offset: get_f(v, "offset"),
        starts_in: get_f(v, "starts_in"),
    }
}

fn channel(v: &Value, base: &str) -> ChannelNow {
    ChannelNow {
        slug: get_s(v, "slug"),
        title: get_s(v, "title"),
        current: slot(&v["current"], base),
        next: v["next"].as_array().into_iter().flatten().map(|n| slot(n, base)).collect(),
        videos: v["videos"].as_u64().unwrap_or(0) as u32,
    }
}

// ---- calls --------------------------------------------------------------------------------------

impl crate::Inner {
    async fn get_json(&self, path: &str, q: &HashMap<String, String>) -> Result<Value, CoreError> {
        Ok(serde_json::from_slice(&self.exchange_json("GET", path, q, None).await?).unwrap_or_default())
    }

    async fn post_json(&self, path: &str, body: Value) -> Result<Value, CoreError> {
        Ok(serde_json::from_slice(&self.exchange_json("POST", path, &HashMap::new(), Some(body.to_string().into_bytes())).await?).unwrap_or_default())
    }

    fn base_url(&self) -> String {
        self.base.read().unwrap_or_else(|e| e.into_inner()).clone()
    }
}

#[uniffi::export]
impl NyxCore {
    /// The viewer profile the app sends (as `X-Nyx-Profile`); none = the account's main profile.
    pub fn set_profile(&self, profile_id: Option<i64>) {
        *self.inner.profile.write().unwrap_or_else(|e| e.into_inner()) = profile_id.filter(|p| *p > 0).map(|p| p.to_string());
        self.inner.cache.clear("");
    }

    pub fn profile(&self) -> Option<i64> {
        self.inner.profile.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|p| p.parse().ok())
    }

    /// Everything the player needs for one video: skips, loudness, silences,
    /// series, notes, resume point and remembered creator settings.
    pub async fn watch_session(&self, media_id: i64, access_query: String, sponsor_auto: bool, smart_speed: bool, binge: bool) -> std::sync::Arc<WatchSession> {
        let i = self.inner.clone();
        let signed = self.is_signed_in();
        on_rt(async move {
            let q = access(&access_query);
            let none = HashMap::new();
            let (xp, mp) = (format!("/api/media/{media_id}/playback-extras"), format!("/api/media/{media_id}/mine"));
            let (extras, mine) = tokio::join!(i.get_json(&xp, &q), async {
                if signed { i.get_json(&mp, &none).await } else { Ok(Value::Null) }
            });
            std::sync::Arc::new(WatchSession::build(&extras.unwrap_or_default(), &mine.unwrap_or_default(), sponsor_auto, smart_speed, binge, &i.base_url()))
        })
        .await
    }

    pub async fn transcript(&self, media_id: i64, access_query: String) -> Result<Vec<TranscriptLine>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.get_json(&format!("/api/media/{media_id}/transcript"), &access(&access_query)).await?;
            Ok(v["segments"].as_array().into_iter().flatten().filter_map(|s| Some(TranscriptLine { start: s["start"].as_f64()?, end: s["end"].as_f64()?, text: s["text"].as_str()?.trim().to_string() })).collect())
        })
        .await
    }

    /// Ask for English captions translated from the video's language; returns the status.
    pub async fn request_translation(&self, media_id: i64) -> Result<String, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(get_s(&i.post_json(&format!("/api/media/{media_id}/captions/translate"), json!({})).await?, "status")) }).await
    }

    // queue
    pub async fn queue(&self) -> Result<Vec<FeedItem>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.media("/api/me/queue").await }).await
    }

    pub async fn queue_add(&self, media_id: i64, play_next: bool) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.post_json("/api/me/queue", json!({ "media_id": media_id, "next": play_next })).await.map(|_| ()) }).await
    }

    pub async fn queue_remove(&self, media_id: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.exchange_json("DELETE", &format!("/api/me/queue/{media_id}"), &HashMap::new(), None).await.map(|_| ()) }).await
    }

    pub async fn queue_clear(&self) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.post_json("/api/me/queue/clear", json!({})).await.map(|_| ()) }).await
    }

    // notes
    pub async fn add_note(&self, media_id: i64, at: f64, label: String) -> Result<WatchNote, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.post_json(&format!("/api/media/{media_id}/notes"), json!({ "at": at, "label": label })).await?;
            parse_notes(&json!([v["note"]])).pop().ok_or(CoreError::Decoding { message: "note".into() })
        })
        .await
    }

    pub async fn delete_note(&self, note_id: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.exchange_json("DELETE", &format!("/api/notes/{note_id}"), &HashMap::new(), None).await.map(|_| ()) }).await
    }

    // watched / hide / mute
    pub async fn set_watched(&self, media_id: i64, watched: bool) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.post_json(&format!("/api/media/{media_id}/watched"), json!({ "undo": !watched })).await.map(|_| ()) }).await
    }

    /// "Not interested": hides the post everywhere for this profile (`undo` brings it back).
    pub async fn hide_post(&self, media_id: i64, undo: bool) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.post_json(&format!("/api/media/{media_id}/hide"), json!({ "undo": undo })).await.map(|_| ()) }).await
    }

    pub async fn mute_tag(&self, tag: String, undo: bool) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.post_json("/api/me/muted-tags", json!({ "tag": tag, "undo": undo })).await.map(|_| ()) }).await
    }

    pub async fn mute_creator(&self, creator_id: i64, undo: bool) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.post_json("/api/me/muted-creators", json!({ "creator_id": creator_id, "undo": undo })).await.map(|_| ()) }).await
    }

    /// Remember speed / quality / captions for a creator (none = unchanged).
    pub async fn save_creator_prefs(&self, creator_id: i64, prefs: CreatorPrefs) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let mut b = serde_json::Map::new();
            if let Some(s) = prefs.speed { b.insert("speed".into(), json!(s)); }
            if let Some(q) = prefs.quality { b.insert("quality".into(), json!(q)); }
            if let Some(c) = prefs.captions { b.insert("captions".into(), json!(c)); }
            if b.is_empty() { return Ok(()); }
            i.post_json(&format!("/api/me/creator-prefs/{creator_id}"), Value::Object(b)).await.map(|_| ())
        })
        .await
    }

    /// Watched fraction for a page of cards (one request).
    pub async fn card_progress(&self, ids: Vec<i64>) -> Vec<CardProgress> {
        let i = self.inner.clone();
        if ids.is_empty() || !self.is_signed_in() {
            return vec![];
        }
        on_rt(async move {
            let list: Vec<String> = ids.iter().take(100).map(i64::to_string).collect();
            let mut q = HashMap::new();
            q.insert("ids".to_string(), list.join(","));
            let v = i.get_json("/api/me/progress", &q).await.unwrap_or_default();
            v.as_object().into_iter().flatten().filter_map(|(k, f)| Some(CardProgress { id: k.parse().ok()?, fraction: f.as_f64()?.clamp(0.0, 1.0) })).collect()
        })
        .await
    }

    // profiles
    pub async fn profiles(&self) -> Result<ProfileList, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.get_json("/api/me/profiles", &HashMap::new()).await?;
            Ok(ProfileList {
                profiles: v["profiles"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(parse_profile)
                    .collect(),
                current: v["current"].as_i64().unwrap_or(0),
                can_manage: v["can_manage"].as_bool().unwrap_or(false),
            })
        })
        .await
    }

    /// Adds a household profile. `rating`: kids, teen or adult; `avatar`: one emoji or "".
    pub async fn create_profile(&self, name: String, rating: String, avatar: String) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.post_json("/api/me/profiles", json!({ "name": name, "kids": rating != "adult", "rating": rating, "avatar": avatar })).await.map(|_| ()) }).await
    }

    /// Changes a profile; None leaves that part as it is.
    pub async fn update_profile(&self, profile_id: i64, name: Option<String>, rating: Option<String>, avatar: Option<String>) -> Result<(), CoreError> {
        let i = self.inner.clone();
        let mut body = serde_json::Map::new();
        if let Some(n) = name {
            body.insert("name".into(), json!(n));
        }
        if let Some(r) = rating {
            body.insert("rating".into(), json!(r));
        }
        if let Some(a) = avatar {
            body.insert("avatar".into(), json!(a));
        }
        on_rt(async move { i.exchange_json("PATCH", &format!("/api/me/profiles/{profile_id}"), &HashMap::new(), Some(serde_json::to_vec(&Value::Object(body)).unwrap_or_default())).await.map(|_| ()) }).await
    }

    pub async fn delete_profile(&self, profile_id: i64) -> Result<(), CoreError> {
        let i = self.inner.clone();
        on_rt(async move { i.exchange_json("DELETE", &format!("/api/me/profiles/{profile_id}"), &HashMap::new(), None).await.map(|_| ()) }).await
    }

    /// A channel's trailer, start-here picks, shelves, status and verified links.
    pub async fn channel_extras(&self, username: String) -> Result<ChannelExtras, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.get_json(&format!("/api/users/{}/channel", urlencoding::encode(&username)), &HashMap::new()).await?;
            Ok(parse_channel(&v))
        })
        .await
    }

    /// Switch to a profile (checks its PIN on the server); on success the core sends it from now on.
    pub async fn switch_profile(&self, profile_id: i64, pin: Option<String>) -> Result<ProfileSwitch, CoreError> {
        let i = self.inner.clone();
        let r = on_rt(async move { i.post_json(&format!("/api/me/profiles/{profile_id}/switch"), json!({ "pin": pin })).await }).await;
        match r {
            Ok(v) => {
                self.set_profile(Some(profile_id));
                Ok(ProfileSwitch::Switched { kids: v["kids"].as_bool().unwrap_or(false) })
            }
            Err(CoreError::Server { status_code: 409, .. }) => Ok(ProfileSwitch::NeedsPin),
            Err(e) => Err(e),
        }
    }

    // premieres
    pub async fn premieres(&self) -> Result<Vec<Premiere>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let base = i.base_url();
            let v = i.get_json("/api/premieres", &HashMap::new()).await?;
            Ok(v["premieres"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|p| Premiere {
                    id: p["id"].as_i64().unwrap_or(0),
                    title: get_s(p, "title"),
                    at: get_f(p, "at"),
                    creator: p["display_name"].as_str().or(p["username"].as_str()).unwrap_or("").into(),
                    thumb_url: format!("{}{}", base.trim_end_matches('/'), get_s(p, "thumb_url")),
                    reminders: p["reminders"].as_i64().unwrap_or(0),
                })
                .collect())
        })
        .await
    }

    pub async fn premiere_state(&self, media_id: i64) -> Result<Option<PremiereState>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let v = i.get_json(&format!("/api/media/{media_id}/premiere"), &HashMap::new()).await?;
            let Some(at) = v["at"].as_f64() else { return Ok(None) };
            Ok(Some(PremiereState { at, starts_in: at - get_f(&v, "server_now"), live: v["live"].as_bool().unwrap_or(false), party: v["party"].as_str().map(str::to_string), reminded: v["reminded"].as_bool().unwrap_or(false) }))
        })
        .await
    }

    pub async fn premiere_remind(&self, media_id: i64, undo: bool) -> Result<bool, CoreError> {
        let i = self.inner.clone();
        on_rt(async move { Ok(i.post_json(&format!("/api/media/{media_id}/premiere/remind"), json!({ "undo": undo })).await?["reminded"].as_bool().unwrap_or(!undo)) }).await
    }

    // channels
    pub async fn channels(&self) -> Result<Vec<ChannelNow>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let base = i.base_url();
            let v = i.get_json("/api/channels", &HashMap::new()).await?;
            Ok(v["channels"].as_array().into_iter().flatten().map(|c| channel(c, &base)).collect())
        })
        .await
    }

    /// What a channel is playing right now (tune in at `current.offset`).
    pub async fn channel_now(&self, slug: String) -> Result<ChannelNow, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let base = i.base_url();
            let v = i.get_json(&format!("/api/channels/{}", urlencoding::encode(&slug)), &HashMap::new()).await?;
            Ok(channel(&v, &base))
        })
        .await
    }

    // search + browse
    pub async fn search_suggest(&self, query: String) -> SearchSuggestions {
        let i = self.inner.clone();
        on_rt(async move {
            let base = i.base_url();
            let mut q = HashMap::new();
            q.insert("q".to_string(), query);
            let v = i.get_json("/api/search/suggest", &q).await.unwrap_or_default();
            SearchSuggestions {
                titles: v["titles"].as_array().into_iter().flatten().map(|t| SuggestTitle { id: t["id"].as_i64().unwrap_or(0), title: get_s(t, "title"), thumb_url: format!("{}{}", base.trim_end_matches('/'), get_s(t, "thumb_url")) }).collect(),
                tags: v["tags"].as_array().into_iter().flatten().filter_map(|t| t["tag"].as_str().map(str::to_string)).collect(),
                people: v["people"].as_array().into_iter().flatten().filter_map(|p| p["username"].as_str().map(str::to_string)).collect(),
            }
        })
        .await
    }

    /// Explore with the length filter and "hide watched".
    pub async fn explore_filtered(&self, query: String, sort: String, length: LengthFilter, hide_watched: bool, offset: u32, limit: u32) -> Result<Vec<FeedItem>, CoreError> {
        let i = self.inner.clone();
        on_rt(async move {
            let mut path = format!("/api/media?q={}&sort={}&limit={limit}&offset={offset}", urlencoding::encode(query.trim()), urlencoding::encode(&sort));
            if let Some(l) = length_key(length) {
                path.push_str(&format!("&media_kind=video&length={l}"));
            }
            if hide_watched {
                path.push_str("&unwatched=1");
            }
            i.media(&path).await
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(smart: bool, binge: bool) -> WatchSession {
        let extras = json!({
            "skips": [{ "kind": "intro", "start": 5.0, "end": 35.0 }, { "kind": "credits", "start": 580.0, "end": 600.0 }],
            "sponsor": { "defaults": ["sponsor"], "segments": [{ "category": "sponsor", "start": 100.0, "end": 130.0 }, { "category": "filler", "start": 200.0, "end": 220.0 }] },
            "audio": { "gain_db": -6.0, "silences": [[300.0, 304.0]] },
            "series": { "id": 3, "title": "S", "episode": 2, "count": 5, "prev": 10, "next": 12 },
            "transcript_url": "/api/media/1/transcript", "audio_only_url": "/api/media/1/hls/audio/playlist.m3u8",
        });
        let mine = json!({ "resume": 42.0, "watched": false, "notes": [{ "id": 1, "at_seconds": 50.0, "label": "x" }], "prefs": { "speed": 1.5 }, "profile": { "kids": true } });
        WatchSession::build(&extras, &mine, true, smart, binge, "https://g")
    }

    #[test]
    fn skip_button_and_auto_sponsor() {
        let s = session(false, false);
        assert_eq!(s.tick(10.0, false).skip_label.as_deref(), Some("Skip intro"));
        // Playing into the sponsor: skipped once, with undo.
        s.tick(99.0, false);
        let a = s.tick(100.2, false);
        assert_eq!(a.seek_to, Some(130.0));
        assert_eq!(a.undo_to, Some(100.0));
        assert_eq!(a.toast.as_deref(), Some("Sponsor skipped"));
        // Back after Undo: not skipped again, button stays.
        assert_eq!(s.tick(101.0, false).seek_to, None);
        // Filler isn't on by default: a button only.
        assert_eq!(s.tick(205.0, false).skip_label.as_deref(), Some("Skip tangent"));
        assert_eq!(s.skip_now(205.0, false).seek_to, Some(220.0));
    }

    #[test]
    fn seeking_into_a_sponsor_leaves_it() {
        let s = session(false, false);
        s.tick(20.0, false);
        assert_eq!(s.tick(110.0, false).seek_to, None);
    }

    #[test]
    fn credits_binge_and_smart_speed() {
        let s = session(true, true);
        assert_eq!(s.tick(301.0, true).rate_factor, 2.5);
        assert_eq!(s.tick(305.0, true).rate_factor, 1.0);
        assert!((s.saved_seconds() - 4.0 * 0.6).abs() < 1e-9);
        s.tick(579.0, true);
        assert!(s.tick(581.0, true).play_next);
        assert!(!s.tick(582.0, true).play_next);
        assert_eq!(s.tick(583.0, true).skip_label.as_deref(), Some("Next episode"));
        assert!(s.skip_now(583.0, true).play_next);
    }

    #[test]
    fn mine_and_volume() {
        let s = session(false, false);
        assert_eq!(s.resume_at(), 42.0);
        assert!(s.kids());
        let p = parse_profile(&json!({ "id": 3, "name": "Ava", "kids": true, "rating": "teen", "avatar": "🦊" }));
        assert_eq!((p.rating.as_str(), p.avatar.as_str(), p.kids), ("teen", "🦊", true));
        assert_eq!(parse_profile(&json!({ "id": 1, "kids": true })).rating, "kids");
        let c = parse_channel(&json!({ "trailer": 9, "status": { "text": "Away", "until": 0 }, "verified": [{ "url": "https://a.example/" }], "shelves": [{ "kind": "series", "ref": 4, "title": "" }] }));
        assert_eq!(c.trailer, Some(9));
        assert_eq!(c.status.as_deref(), Some("Away"));
        assert_eq!(c.shelves[0].reference, 4);
        assert_eq!(s.notes().len(), 1);
        assert_eq!(s.creator_prefs().speed, Some(1.5));
        assert!((s.volume(true) - 0.501).abs() < 0.01);
        assert_eq!(s.volume(false), 1.0);
        assert_eq!(s.series().unwrap().next_id, Some(12));
        assert_eq!(s.audio_only_url().as_deref(), Some("https://g/api/media/1/hls/audio/playlist.m3u8"));
    }

    #[test]
    fn transcript_helpers() {
        let l = vec![
            TranscriptLine { start: 0.0, end: 3.0, text: "Hello there".into() },
            TranscriptLine { start: 4.0, end: 8.0, text: "General Kenobi, hello".into() },
        ];
        assert_eq!(transcript_line_at(l.clone(), 5.0), Some(1));
        assert_eq!(transcript_line_at(l.clone(), 3.5), Some(0));
        assert_eq!(transcript_find(l.clone(), "HELLO".into()), vec![0.0, 4.0]);
        assert_eq!(transcript_find(l, "kenobi hello".into()), vec![4.0]);
    }

    #[test]
    fn saver_picks_360() {
        assert_eq!(data_saver_quality(vec!["1080p".into(), "360p".into(), "144p".into(), "auto".into()]).as_deref(), Some("360p"));
        assert_eq!(data_saver_quality(vec!["144p".into()]).as_deref(), Some("144p"));
        assert_eq!(data_saver_quality(vec![]), None);
    }
}
