//! Background music for the iPhone and Apple TV apps: the whole brain in
//! Rust, shared with the website through `nyxframe_player::music`.
//!
//! Since 2026-12-08 the music is ONE site radio: the server decides what is
//! on the air (`/api/background-music/now`) and every device plays that
//! track at that moment. The engine follows it: it measures the server's
//! clock, hands over to the next track at the server's time (crossfaded),
//! pulls a drifting player back in step and checks in every 30 s (the
//! `listen` heartbeat answers with the broadcast). Listeners keep their own
//! volume, mute, crossfade and sleep timer; the site owner can skip, play a
//! track and change the station for everyone. Station / radio / hide /
//! previous calls from older app screens are no-ops for everyone else.
//!
//! The engine decides; Swift plays. Swift owns two AVPlayers and does what
//! [`MusicCommand`]s say (load + fade in on the idle player, fade the other
//! out, set a volume, pause), reports position twice a second
//! ([`MusicEngine::tick`]) and passes on events (track ended / failed,
//! video started / finished, app active, audio interruption). Everything
//! else is here: catalog (+ refresh every 30 min), stations with Night
//! after dark, shuffled queue without repeats, radio mode (same schedule as
//! the site), crossfade timing and trims, ducking (iPhone) or silence
//! (Apple TV) under videos, a stall watchdog with backoff, a sleep timer,
//! "never play this for me", recently played, settings that follow the
//! account (`/api/me/music`) or stay on the device, play / skip / complete
//! counts and the "listening now" heartbeat.

use crate::{CoreError, Inner, NyxCore, RT};
use nyxframe_player::music::{self as m, MusicQueue, Track};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MusicTrackInfo {
    pub id: i64,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub url: String,
    pub art_url: Option<String>,
    pub duration: f64,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MusicStationInfo {
    pub slug: String,
    pub name: String,
    pub description: String,
    pub color: String,
    pub track_count: u32,
    pub listening: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct MusicPrefs {
    pub volume: f64,
    pub station: String,
    pub muted: bool,
    pub crossfade: bool,
    pub radio: bool,
}

impl Default for MusicPrefs {
    fn default() -> Self {
        Self { volume: 1.0, station: "auto".into(), muted: false, crossfade: true, radio: false }
    }
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct MusicNowPlaying {
    pub track: Option<MusicTrackInfo>,
    /// The station playing (auto resolved: "night" or "all").
    pub station: String,
    pub station_name: String,
    pub playing: bool,
    pub radio: bool,
    pub listening: u32,
    /// Seconds into the track's playing part / its playing length.
    pub position: f64,
    pub length: f64,
    pub sleep_left_seconds: f64,
    pub silenced_for_video: bool,
    pub recent: Vec<MusicTrackInfo>,
    pub track_count: u32,
    pub problem: Option<String>,
    /// Always true: one broadcast for every listener.
    pub live: bool,
    /// The site owner: Skip / play / station change for everyone.
    pub can_skip: bool,
    pub up_next: Vec<MusicTrackInfo>,
}

/// What Swift should do with its two players.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum MusicCommand {
    /// Load `track` on the idle player, start at `start_at` seconds into the
    /// file, fade it in to `volume` over `fade_seconds` while the current
    /// player fades out (and then pauses). 0 s = hard switch.
    Play { track: MusicTrackInfo, start_at: f64, volume: f64, fade_seconds: f64 },
    /// Fade the current player to `volume`.
    Volume { volume: f64, seconds: f64 },
    /// Fade out, then pause (mute, sleep timer, video on Apple TV).
    Pause { fade_seconds: f64 },
    /// Resume the current player, fading in.
    Resume { volume: f64, fade_seconds: f64 },
}

#[uniffi::export(with_foreign)]
pub trait MusicHost: Send + Sync {
    fn command(&self, command: MusicCommand);
    fn changed(&self, now: MusicNowPlaying);
}

#[derive(Default, Serialize, Deserialize)]
struct Saved {
    prefs: MusicPrefs,
    hidden: Vec<i64>,
}

#[derive(Default)]
struct State {
    meta: Vec<MusicTrackInfo>,
    tracks: Vec<Track>,
    stations: Vec<MusicStationInfo>,
    prefs: MusicPrefs,
    hidden: Vec<i64>,
    queue: Option<MusicQueue>,
    current: Option<usize>,
    history: Vec<usize>,
    playing: bool,
    ducked: bool,
    video: bool,
    background_since: Option<f64>,
    paused_background: bool,
    sleep_at: f64,
    position: f64,
    last_position: f64,
    stalled_for: f64,
    crossfading_until: f64,
    loaded_at: f64,
    failures: u32,
    retry_at: f64,
    listening: u32,
    local_hour: u32,
    problem: Option<String>,
    save_gen: u64,
    /// The broadcast: what's on the air and when it started (server secs).
    air: Option<(i64, f64)>,
    air_next: Vec<Value>,
    air_recent: Vec<MusicTrackInfo>,
    air_station: String,
    can_control: bool,
    /// Bumped when the account changes; `rights_read` is the generation the last `/now`
    /// answer was asked for. While they differ, check-ins ask `/now` (owner rights).
    rights_gen: u64,
    rights_read: u64,
    /// Server clock minus this device's (seconds).
    skew: f64,
    sync_at: f64,
    syncing: bool,
    /// The last "play" reported to the server: (track id, when).
    last_play_event: (i64, f64),
    /// When the player last said a track ended (re-check at most every 2 s).
    last_ended: f64,
}

/// Whether a track start counts as a new "play" (not the same track again
/// within 30 s).
fn play_counts(last: (i64, f64), id: i64, t: f64) -> bool {
    last.0 != id || t - last.1 >= 30.0
}

/// Whether `live` seconds into a track's air slot of `slot` seconds is
/// already past it (unknown lengths never are).
fn past_air_end(live: f64, slot: f64) -> bool {
    slot > 0.0 && live >= slot - 0.25
}

#[derive(uniffi::Object)]
pub struct MusicEngine {
    core: Arc<Inner>,
    /// "tv": silence for videos and resume after; else duck.
    tv: bool,
    file: PathBuf,
    client: String,
    st: Mutex<State>,
    host: RwLock<Option<Arc<dyn MusicHost>>>,
}

fn now() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

const REFRESH_SECONDS: f64 = 1800.0;
const STALL_LIMIT: f64 = 20.0;
/// Check in with the broadcast this often while playing.
const SYNC_SECONDS: f64 = 30.0;

fn info_of(t: &Value) -> MusicTrackInfo {
    MusicTrackInfo {
        id: t["id"].as_i64().unwrap_or(0),
        title: t["title"].as_str().unwrap_or("").to_string(),
        artist: t["artist"].as_str().unwrap_or("").to_string(),
        album: t["album"].as_str().unwrap_or("").to_string(),
        url: t["url"].as_str().unwrap_or("").to_string(),
        art_url: t["art_url"].as_str().map(str::to_string),
        duration: t["duration"].as_f64().unwrap_or(0.0),
    }
}

fn track_of(t: &Value) -> Track {
    Track {
        id: t["id"].as_i64().unwrap_or(0),
        duration: t["duration"].as_f64().unwrap_or(0.0),
        trim_start: t["trim_start"].as_f64().unwrap_or(0.0),
        trim_end: t["trim_end"].as_f64().unwrap_or(0.0),
        volume_db: t["volume_db"].as_f64().unwrap_or(0.0),
        stations: t["stations"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default(),
    }
}

impl MusicEngine {
    fn send(&self, c: MusicCommand) {
        if let Some(h) = self.host.read().unwrap_or_else(|e| e.into_inner()).clone() {
            h.command(c);
        }
    }

    fn notify(&self) {
        let snap = self.snapshot();
        if let Some(h) = self.host.read().unwrap_or_else(|e| e.into_inner()).clone() {
            h.changed(snap);
        }
    }

    fn station(st: &State) -> String {
        if st.air_station.is_empty() { "all".into() } else { st.air_station.clone() }
    }

    fn server_now(st: &State) -> f64 {
        now() + st.skew
    }

    fn index_of(st: &State, id: i64) -> Option<usize> {
        st.tracks.iter().position(|t| t.id == id)
    }

    /// When the track on the air hands over (server secs).
    fn air_ends(st: &State) -> Option<f64> {
        let (id, started) = st.air?;
        let i = Self::index_of(st, id)?;
        Some(started + m::air_slot(&st.tracks[i]))
    }

    fn volume(&self, st: &State, i: Option<usize>) -> f64 {
        let base = if st.ducked { m::DUCK_VOLUME } else { m::NORMAL_VOLUME };
        // The apps' "normal" is a little louder than the site's (TV speakers).
        let base = if self.tv && !st.ducked { 0.45 } else { base };
        let mut v = m::track_volume(base, st.prefs.volume, i.and_then(|i| st.tracks.get(i)).map(|t| t.volume_db).unwrap_or(0.0));
        if st.sleep_at > 0.0 {
            v *= m::sleep_factor(st.sleep_at - now());
        }
        v
    }

    fn snapshot(&self) -> MusicNowPlaying {
        let st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        let station = Self::station(&st);
        let name = st.stations.iter().find(|s| s.slug == station).map(|s| s.name.clone()).unwrap_or_else(|| "Everything".into());
        let cur = st.current;
        let up_next: Vec<MusicTrackInfo> = st.air_next.iter().take(3).map(info_of).collect();
        MusicNowPlaying {
            track: cur.and_then(|i| st.meta.get(i).cloned()),
            station,
            station_name: name,
            playing: st.playing && !st.prefs.muted,
            radio: true,
            listening: st.listening,
            position: cur.map(|i| (st.position - st.tracks[i].start()).max(0.0)).unwrap_or(0.0),
            length: cur.map(|i| st.tracks[i].length()).unwrap_or(0.0),
            sleep_left_seconds: if st.sleep_at > 0.0 { (st.sleep_at - now()).max(0.0) } else { 0.0 },
            silenced_for_video: self.tv && st.video,
            recent: st.air_recent.iter().take(8).cloned().collect(),
            track_count: st.meta.len() as u32,
            problem: st.problem.clone(),
            live: true,
            can_skip: st.can_control,
            up_next,
        }
    }

    fn save_local(&self, st: &State) {
        let saved = Saved { prefs: st.prefs.clone(), hidden: st.hidden.clone() };
        if let Ok(b) = serde_json::to_vec(&saved) {
            let _ = std::fs::write(&self.file, b);
        }
    }

    /// Saves settings on the device and (signed in, debounced) the account.
    fn save_prefs(self: &Arc<Self>) {
        let (generation, prefs) = {
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            self.save_local(&st);
            st.save_gen += 1;
            (st.save_gen, st.prefs.clone())
        };
        if self.core.token.read().unwrap_or_else(|e| e.into_inner()).is_none() {
            return;
        }
        let me = self.clone();
        RT.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(900)).await;
            if me.st.lock().unwrap_or_else(|e| e.into_inner()).save_gen != generation {
                return;
            }
            let body = serde_json::to_vec(&json!(prefs)).ok();
            let _ = me.core.exchange_json("PUT", "/api/me/music", &HashMap::new(), body).await;
        });
    }

    fn post_event(&self, id: i64, kind: &'static str) {
        let core = self.core.clone();
        RT.spawn(async move {
            let _ = core.exchange_json("POST", &format!("/api/background-music/{id}/event"), &HashMap::new(), serde_json::to_vec(&json!({ "kind": kind })).ok()).await;
        });
    }

    /// Starts track `i` at `at` seconds into its playing part.
    fn start_track(&self, st: &mut State, i: usize, at: f64, fade: f64) -> MusicCommand {
        if st.current != Some(i) {
            st.history.push(i);
            if st.history.len() > 50 {
                st.history.remove(0);
            }
        }
        st.current = Some(i);
        st.playing = true;
        st.position = st.tracks[i].start() + at.max(0.0);
        st.last_position = st.position;
        st.stalled_for = 0.0;
        st.crossfading_until = now() + fade;
        // One "play" per track start: a player that restarts (seeks, the
        // watchdog, a station with one track) doesn't count it again.
        let id = st.tracks[i].id;
        if play_counts(st.last_play_event, id, now()) {
            st.last_play_event = (id, now());
            self.post_event(id, "play");
        }
        MusicCommand::Play { track: st.meta[i].clone(), start_at: st.tracks[i].start() + at.max(0.0), volume: self.volume(st, Some(i)), fade_seconds: fade }
    }

    /// Plays what's on the air, at the live position (start, unmute,
    /// out of step). None when muted, silenced or not known yet.
    fn retune(&self, st: &mut State) -> Option<MusicCommand> {
        if st.meta.is_empty() || st.prefs.muted || (self.tv && st.video) {
            return None;
        }
        let (id, started) = st.air?;
        let i = Self::index_of(st, id)?;
        let at = (Self::server_now(st) - started).max(0.0);
        Some(self.start_track(st, i, at, 1.5))
    }

    /// Takes a `/now` (or `listen`) answer; `rtt`: the request's round trip.
    fn apply_air(&self, st: &mut State, v: &Value, rtt: f64) -> Option<MusicCommand> {
        if let Some(ms) = v["server_ms"].as_f64() {
            st.skew = ms / 1000.0 + rtt / 2.0 - now();
        }
        // Owner rights come with every answer from the server; one without the field (an
        // older server's `listen`) leaves them as they were instead of hiding the controls.
        if let Some(owner) = v["can_control"].as_bool() {
            st.can_control = owner;
        }
        if let Some(l) = v["listening"].as_u64() {
            st.listening = l as u32;
        }
        st.air_station = v["station"]["slug"].as_str().unwrap_or("all").to_string();
        st.air_next = v["next"].as_array().cloned().unwrap_or_default();
        st.air_recent = v["recent"].as_array().map(|a| a.iter().map(info_of).collect()).unwrap_or_default();
        // Tracks the catalog doesn't know yet (just added): add them.
        let mut known: Vec<&Value> = vec![];
        if v["current"].is_object() {
            known.push(&v["current"]);
        }
        known.extend(v["next"].as_array().into_iter().flatten());
        for t in known {
            let id = t["id"].as_i64().unwrap_or(0);
            if id != 0 && Self::index_of(st, id).is_none() {
                st.meta.push(info_of(t));
                st.tracks.push(track_of(t));
            }
        }
        let air = v["current"]["id"].as_i64().map(|id| (id, v["current"]["started_ms"].as_f64().unwrap_or(0.0) / 1000.0));
        let changed = air.map(|a| (a.0, a.1 as i64)) != st.air.map(|a| (a.0, a.1 as i64));
        st.air = air;
        let should_play = !st.prefs.muted && !st.paused_background && !(self.tv && st.video) && !st.meta.is_empty();
        if !should_play {
            return None;
        }
        let (id, started) = air?;
        let i = Self::index_of(st, id)?;
        let on_player = st.current.map(|c| st.tracks[c].id);
        let live = (Self::server_now(st) - started).max(0.0);
        // Its time on the air is over (the server hasn't moved on yet): starting
        // at `live` would seek past the end of the file, end at once and ask
        // again in a loop. Wait for the hand-over instead.
        if past_air_end(live, m::air_slot(&st.tracks[i])) {
            st.sync_at = st.sync_at.min(now() + 2.0);
            return None;
        }
        if changed && on_player == Some(id) && now() < st.crossfading_until {
            return None; // already crossfading into it
        }
        if on_player != Some(id) || !st.playing {
            return Some(self.start_track(st, i, live, 1.0));
        }
        // Same track: pull a drifting player back in step.
        let here = st.position - st.tracks[i].start();
        if now() > st.crossfading_until && (here - live).abs() > m::AIR_DRIFT_SECONDS {
            return Some(self.start_track(st, i, live, 0.4));
        }
        None
    }

    /// Checks in with the broadcast (counted as listening while playing).
    fn sync(self: &Arc<Self>) {
        self.sync_with(true);
    }

    /// `listen`: the heartbeat while playing (counts this listener); false always asks
    /// `/now`, whose answer carries owner rights on every server version.
    fn sync_with(self: &Arc<Self>, listen: bool) {
        {
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            if st.syncing {
                return;
            }
            st.syncing = true;
            st.sync_at = now() + SYNC_SECONDS;
        }
        let me = self.clone();
        RT.spawn(async move {
            let t0 = now();
            let (playing, asked) = {
                let st = me.st.lock().unwrap_or_else(|e| e.into_inner());
                (listen && st.playing && !st.prefs.muted && st.rights_read == st.rights_gen, st.rights_gen)
            };
            let r = if playing {
                let body = serde_json::to_vec(&json!({ "client": me.client })).ok();
                me.core.exchange_json("POST", "/api/background-music/listen", &HashMap::new(), body).await
            } else {
                me.core.exchange_json("GET", "/api/background-music/now", &HashMap::new(), None).await
            };
            let cmd = {
                let mut st = me.st.lock().unwrap_or_else(|e| e.into_inner());
                st.syncing = false;
                match r.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
                    Some(v) => {
                        if !playing {
                            st.rights_read = st.rights_read.max(asked);
                        }
                        me.apply_air(&mut st, &v, now() - t0)
                    }
                    None => {
                        st.sync_at = now() + 10.0;
                        None
                    }
                }
            };
            if let Some(c) = cmd {
                me.send(c);
            }
            me.notify();
        });
    }

    /// Site owner: an action on the broadcast for everyone.
    fn control(self: &Arc<Self>, body: Value) {
        if !self.st.lock().unwrap_or_else(|e| e.into_inner()).can_control {
            return;
        }
        let me = self.clone();
        RT.spawn(async move {
            let t0 = now();
            let r = me.core.exchange_json("POST", "/api/admin/background-music/air", &HashMap::new(), serde_json::to_vec(&body).ok()).await;
            let cmd = {
                let mut st = me.st.lock().unwrap_or_else(|e| e.into_inner());
                match r.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
                    Some(v) => me.apply_air(&mut st, &v, now() - t0),
                    None => None,
                }
            };
            if let Some(c) = cmd {
                me.send(c);
            }
            me.notify();
        });
    }

    fn apply_catalog(&self, st: &mut State, v: &Value) {
        let arr = |k: &str| v[k].as_array().cloned().unwrap_or_default();
        let old_id = st.current.and_then(|i| st.tracks.get(i)).map(|t| t.id);
        st.meta = arr("tracks")
            .iter()
            .map(|t| MusicTrackInfo {
                id: t["id"].as_i64().unwrap_or(0),
                title: t["title"].as_str().unwrap_or("").to_string(),
                artist: t["artist"].as_str().unwrap_or("").to_string(),
                album: t["album"].as_str().unwrap_or("").to_string(),
                url: t["url"].as_str().unwrap_or("").to_string(),
                art_url: t["art_url"].as_str().map(str::to_string),
                duration: t["duration"].as_f64().unwrap_or(0.0),
            })
            .collect();
        st.tracks = arr("tracks")
            .iter()
            .map(|t| Track {
                id: t["id"].as_i64().unwrap_or(0),
                duration: t["duration"].as_f64().unwrap_or(0.0),
                trim_start: t["trim_start"].as_f64().unwrap_or(0.0),
                trim_end: t["trim_end"].as_f64().unwrap_or(0.0),
                volume_db: t["volume_db"].as_f64().unwrap_or(0.0),
                stations: t["stations"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default(),
            })
            .collect();
        st.stations = arr("stations")
            .iter()
            .map(|s| MusicStationInfo {
                slug: s["slug"].as_str().unwrap_or("").to_string(),
                name: s["name"].as_str().unwrap_or("").to_string(),
                description: s["description"].as_str().unwrap_or("").to_string(),
                color: s["color"].as_str().unwrap_or("#8b5cff").to_string(),
                track_count: s["count"].as_u64().unwrap_or(0) as u32,
                listening: s["listening"].as_u64().unwrap_or(0) as u32,
            })
            .collect();
        if v["prefs"].is_object() {
            if let Ok(p) = serde_json::from_value::<MusicPrefs>(v["prefs"].clone()) {
                st.prefs = p;
            }
            st.hidden = v["hidden"].as_array().map(|a| a.iter().filter_map(Value::as_i64).collect()).unwrap_or_default();
        }
        let n = st.meta.len();
        st.queue = Some(MusicQueue::new(n, (now() * 1000.0) as u64));
        // Keep the playing track's index valid after a refresh.
        st.current = old_id.and_then(|id| st.tracks.iter().position(|t| t.id == id));
        st.history.retain(|i| *i < n);
        st.loaded_at = now();
        st.problem = None;
    }

    async fn fetch(self: &Arc<Self>) -> Result<(), CoreError> {
        let b = self.core.exchange_json("GET", "/api/background-music", &HashMap::new(), None).await?;
        let v: Value = serde_json::from_slice(&b).map_err(|e| CoreError::Decoding { message: e.to_string() })?;
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        self.apply_catalog(&mut st, &v);
        Ok(())
    }
}

#[uniffi::export]
impl MusicEngine {
    /// `platform`: "tv" (silence under videos) or "ios" (duck).
    /// `directory`: where settings are kept on the device.
    #[uniffi::constructor]
    pub fn new(core: Arc<NyxCore>, platform: String, directory: String) -> Arc<Self> {
        let dir = PathBuf::from(directory);
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join("music.json");
        let saved: Saved = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let client_file = dir.join("music-client");
        let client = std::fs::read_to_string(&client_file).ok().filter(|c| c.len() >= 8).unwrap_or_else(|| {
            let c = format!("{:016x}", (now() * 1e6) as u64 ^ 0x9E37_79B9_7F4A_7C15);
            let _ = std::fs::write(&client_file, &c);
            c
        });
        let st = State { prefs: saved.prefs, hidden: saved.hidden, local_hour: 12, ..Default::default() };
        Arc::new(Self { core: core.inner.clone(), tv: platform == "tv", file, client, st: Mutex::new(st), host: RwLock::new(None) })
    }

    pub fn set_host(&self, host: Option<Arc<dyn MusicHost>>) {
        *self.host.write().unwrap_or_else(|e| e.into_inner()) = host;
    }

    /// Loads the catalog and starts playing (unless muted). Retries with
    /// backoff from `tick` when the server is unreachable.
    pub async fn start(self: Arc<Self>) -> Result<u32, CoreError> {
        let me = self.clone();
        crate::on_rt(async move {
            let r = me.fetch().await;
            let t0 = now();
            let air = if r.is_ok() { me.core.exchange_json("GET", "/api/background-music/now", &HashMap::new(), None).await.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) } else { None };
            let cmd = {
                let mut st = me.st.lock().unwrap_or_else(|e| e.into_inner());
                match &r {
                    Ok(()) => {
                        st.failures = 0;
                        st.sync_at = now() + SYNC_SECONDS;
                        match &air {
                            Some(v) => me.apply_air(&mut st, v, now() - t0),
                            None => None,
                        }
                    }
                    Err(e) => {
                        st.failures += 1;
                        st.retry_at = now() + (5.0 * 2f64.powi(st.failures.min(6) as i32)).min(300.0);
                        st.problem = Some(e.to_string());
                        None
                    }
                }
            };
            if let Some(c) = cmd {
                me.send(c);
            }
            me.notify();
            r.map(|_| me.st.lock().unwrap_or_else(|e| e.into_inner()).meta.len() as u32)
        })
        .await
    }

    /// Twice a second from Swift: where the current player is. Drives
    /// crossfade points, the stall watchdog, the sleep timer, the
    /// background pause, catalog refresh and the radio heartbeat.
    pub fn tick(self: Arc<Self>, position: f64, duration: f64, playing: bool, local_hour: u32, app_active: bool) {
        let t = now();
        let mut cmds = Vec::new();
        let mut refresh = false;
        let mut beat = false;
        {
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            st.local_hour = local_hour.min(23);
            st.position = position;
            // Background: pause after 5 minutes away (resumes on return).
            if !app_active && !self.tv {
                let since = *st.background_since.get_or_insert(t);
                if st.playing && !st.prefs.muted && !st.paused_background && t - since > m::HIDDEN_PAUSE_SECONDS {
                    st.paused_background = true;
                    cmds.push(MusicCommand::Pause { fade_seconds: 2.0 });
                }
            } else {
                st.background_since = None;
                if st.paused_background {
                    st.paused_background = false;
                    let v = self.volume(&st, st.current);
                    cmds.push(MusicCommand::Resume { volume: v, fade_seconds: 2.0 });
                }
            }
            // Sleep timer.
            if st.sleep_at > 0.0 {
                if t >= st.sleep_at {
                    st.sleep_at = 0.0;
                    st.prefs.muted = true;
                    st.playing = false;
                    cmds.push(MusicCommand::Pause { fade_seconds: 1.0 });
                } else {
                    let v = self.volume(&st, st.current);
                    cmds.push(MusicCommand::Volume { volume: v, seconds: 0.4 });
                }
            }
            let should_play = st.playing && !st.prefs.muted && !st.paused_background && !(self.tv && st.video);
            if let (Some(i), true) = (st.current, should_play) {
                // A length the catalog didn't know: the player's.
                if st.tracks[i].duration <= 0.0 && duration.is_finite() && duration > 0.0 {
                    st.tracks[i].duration = duration;
                }
                // Watchdog: a player that should move but doesn't.
                if (position - st.last_position).abs() < 0.05 && t > st.crossfading_until {
                    st.stalled_for += 0.5;
                } else {
                    st.stalled_for = 0.0;
                }
                st.last_position = position;
                if st.stalled_for >= STALL_LIMIT {
                    st.stalled_for = 0.0;
                    let here = (position - st.tracks[i].start()).max(0.0);
                    let at = st.air.filter(|a| a.0 == st.tracks[i].id).map(|a| (Self::server_now(&st) - a.1).max(0.0)).unwrap_or(here);
                    cmds.push(self.start_track(&mut st, i, at, 0.5));
                }
                if playing && t >= st.sync_at {
                    beat = true;
                }
            }
            // The hand-over at the server's time: the next track, on every device at once.
            if let Some(ends) = Self::air_ends(&st) {
                if Self::server_now(&st) >= ends && t > st.crossfading_until {
                    let prev = st.air.map(|a| a.0);
                    if let Some(nx) = (!st.air_next.is_empty()).then(|| st.air_next.remove(0)) {
                        let id = nx["id"].as_i64().unwrap_or(0);
                        if Self::index_of(&st, id).is_none() {
                            st.meta.push(info_of(&nx));
                            st.tracks.push(track_of(&nx));
                        }
                        st.air = Some((id, ends));
                        if let Some(p) = prev.and_then(|p| Self::index_of(&st, p)) {
                            let info = st.meta[p].clone();
                            st.air_recent.insert(0, info);
                            st.air_recent.truncate(8);
                        }
                        if should_play {
                            if let (Some(p), Some(i)) = (prev, Self::index_of(&st, id)) {
                                self.post_event(p, "complete");
                                let fade = if st.prefs.crossfade { m::CROSSFADE_SECONDS } else { 0.0 };
                                let at = (Self::server_now(&st) - ends).max(0.0);
                                cmds.push(self.start_track(&mut st, i, at, fade));
                            }
                        }
                        // The new "up next" comes from the server in a moment.
                        st.sync_at = st.sync_at.min(t + 2.5);
                    } else if st.sync_at > t + 5.0 {
                        st.sync_at = t + 5.0;
                    }
                }
            }
            if !st.syncing && t >= st.sync_at && (should_play || st.air.is_none()) {
                beat = true;
            }
            if st.meta.is_empty() && st.retry_at > 0.0 && t >= st.retry_at {
                st.retry_at = 0.0;
                refresh = true;
            } else if !st.meta.is_empty() && t - st.loaded_at > REFRESH_SECONDS {
                st.loaded_at = t;
                refresh = true;
            }
        }
        for c in cmds {
            self.send(c);
        }
        if refresh {
            let me = self.clone();
            RT.spawn(async move {
                let _ = me.start().await;
            });
        }
        if beat {
            self.sync();
        }
        self.notify();
    }

    /// The file ended before the hand-over (no crossfade point known):
    /// the next track comes at the server's time; check in now.
    pub fn track_ended(self: Arc<Self>) {
        let soon = {
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            let t = now();
            // A file that ends again right away (seeked past its end) must not
            // turn into a request loop: check in at most every 2 seconds.
            let quick = t - st.last_ended < 2.0;
            st.last_ended = t;
            st.sync_at = st.sync_at.min(t + if quick { 2.0 } else { 1.0 });
            !quick && t >= st.crossfading_until
        };
        if soon {
            self.sync();
        }
        self.notify();
    }

    /// The track wouldn't load / stopped with an error: everyone hears the
    /// same track, so try it again from the live position (after a pause),
    /// and give up for a while after many failures.
    pub fn track_failed(self: Arc<Self>) {
        let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
        st.failures += 1;
        if st.failures > 8 {
            st.problem = Some("The music can't be reached right now.".into());
            st.playing = false;
            st.retry_at = now() + 60.0;
            st.meta.clear();
            st.tracks.clear();
            st.current = None;
        } else {
            // Not playing: the next check-in (in 3 s) starts it at the live position.
            st.playing = false;
            st.current = None;
            st.sync_at = now() + 3.0;
        }
        drop(st);
        self.notify();
    }

    /// A video started / stopped playing with sound. iPhone: duck. Apple TV:
    /// fade out, and back in when the video is closed or reaches its end.
    pub fn video_changed(&self, playing: bool, closed: bool) {
        let cmd = {
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            if self.tv {
                if playing && !st.video {
                    st.video = true;
                    Some(MusicCommand::Pause { fade_seconds: 1.2 })
                } else if !playing && closed && st.video {
                    st.video = false;
                    if st.prefs.muted || st.meta.is_empty() {
                        None
                    } else if st.current.is_some() {
                        let v = self.volume(&st, st.current);
                        Some(MusicCommand::Resume { volume: v, fade_seconds: 2.5 })
                    } else {
                        self.retune(&mut st)
                    }
                } else {
                    None
                }
            } else if playing != st.ducked {
                st.ducked = playing;
                let v = self.volume(&st, st.current);
                Some(MusicCommand::Volume { volume: v, seconds: if playing { 0.4 } else { 1.2 } })
            } else {
                None
            }
        };
        if let Some(c) = cmd {
            self.send(c);
        }
        self.notify();
    }

    pub fn set_muted(self: Arc<Self>, muted: bool) {
        let cmd = {
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            st.prefs.muted = muted;
            if muted {
                st.playing = false;
                Some(MusicCommand::Pause { fade_seconds: 0.6 })
            } else if st.current.is_some() && !(self.tv && st.video) {
                st.playing = true;
                let v = self.volume(&st, st.current);
                Some(MusicCommand::Resume { volume: v, fade_seconds: 1.0 })
            } else {
                self.retune(&mut st)
            }
        };
        if let Some(c) = cmd {
            self.send(c);
        }
        self.save_prefs();
        self.notify();
    }

    pub fn toggle(self: Arc<Self>) {
        let muted = self.st.lock().unwrap_or_else(|e| e.into_inner()).prefs.muted;
        self.set_muted(!muted);
    }

    /// Site owner: the next track for everyone (others: nothing).
    pub fn skip(self: Arc<Self>) {
        if let Some(id) = { self.st.lock().unwrap_or_else(|e| e.into_inner()).air.map(|a| a.0) } {
            self.post_event(id, "skip");
        }
        self.control(json!({ "action": "skip" }));
    }

    /// The radio can't go back: a no-op kept for older screens.
    pub fn previous(&self) {}

    /// The signed-in account changed (sign in, sign out, another account): checks in with
    /// the broadcast now, so owner-only controls (stations, skip) follow straight away
    /// instead of at the next 30-second sync.
    pub fn account_changed(self: Arc<Self>) {
        {
            // If a check-in is already on its way (sent before the change), the next one
            // still asks /now, and comes soon.
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            st.rights_gen += 1;
            st.sync_at = st.sync_at.min(now() + 2.0);
        }
        self.sync_with(false);
    }

    /// Site owner: play `track_id` now, for everyone.
    pub fn play_track(self: Arc<Self>, track_id: i64) {
        self.control(json!({ "action": "play_now", "track_id": track_id }));
    }

    pub fn set_volume(self: Arc<Self>, volume: f64) {
        let cmd = {
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            st.prefs.volume = volume.clamp(0.0, 1.0);
            let v = self.volume(&st, st.current);
            MusicCommand::Volume { volume: v, seconds: 0.2 }
        };
        self.send(cmd);
        self.save_prefs();
        self.notify();
    }

    /// Site owner: the station for the whole site ("auto", "all" or a slug).
    pub fn set_station(self: Arc<Self>, station: String) {
        let station = if station.is_empty() { "auto".to_string() } else { station };
        self.control(json!({ "action": "station", "station": station }));
    }

    pub fn set_crossfade(self: Arc<Self>, on: bool) {
        self.st.lock().unwrap_or_else(|e| e.into_inner()).prefs.crossfade = on;
        self.save_prefs();
        self.notify();
    }

    /// Always the site radio now: a no-op kept for older screens.
    pub fn set_radio(self: Arc<Self>, on: bool) {
        let _ = on;
    }

    /// Everyone hears the same broadcast, so nothing can be hidden for one
    /// listener: a no-op kept for older screens.
    pub fn hide_current(self: Arc<Self>) {}

    /// Stops the music after `minutes` (fading over the last minute); 0 = off.
    pub fn set_sleep_minutes(&self, minutes: u32) {
        let cmd = {
            let mut st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            st.sleep_at = if minutes > 0 { now() + minutes as f64 * 60.0 } else { 0.0 };
            let v = self.volume(&st, st.current);
            MusicCommand::Volume { volume: v, seconds: 0.5 }
        };
        self.send(cmd);
        self.notify();
    }

    /// An audio interruption (call, Siri) ended: carry on if we should play.
    pub fn interruption_ended(&self) {
        let cmd = {
            let st = self.st.lock().unwrap_or_else(|e| e.into_inner());
            (st.playing && !st.prefs.muted && !(self.tv && st.video) && st.current.is_some()).then(|| MusicCommand::Resume { volume: self.volume(&st, st.current), fade_seconds: 1.5 })
        };
        if let Some(c) = cmd {
            self.send(c);
        }
    }

    pub fn now_playing(&self) -> MusicNowPlaying {
        self.snapshot()
    }

    pub fn prefs(&self) -> MusicPrefs {
        self.st.lock().unwrap_or_else(|e| e.into_inner()).prefs.clone()
    }

    pub fn stations(&self) -> Vec<MusicStationInfo> {
        self.st.lock().unwrap_or_else(|e| e.into_inner()).stations.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loops_dont_count_or_spin() {
        // The same track again within 30 s is not another play.
        assert!(play_counts((0, 0.0), 35, 100.0));
        assert!(!play_counts((35, 100.0), 35, 110.0));
        assert!(play_counts((35, 100.0), 35, 131.0));
        assert!(play_counts((35, 100.0), 36, 101.0));
        // Past the air slot: wait for the hand-over rather than seek past the end.
        assert!(past_air_end(236.0, 235.6));
        assert!(!past_air_end(100.0, 235.6));
        assert!(!past_air_end(9999.0, 0.0));
    }

    struct NoStore;
    impl crate::PlatformStore for NoStore {
        fn load_token(&self) -> Option<String> {
            None
        }
        fn save_token(&self, _token: Option<String>) {}
        fn load_value(&self, _: String) -> Option<String> {
            None
        }
        fn save_value(&self, _: String, _: Option<String>) {}
    }

    struct Rec(Mutex<Vec<MusicCommand>>);
    impl MusicHost for Rec {
        fn command(&self, c: MusicCommand) {
            self.0.lock().unwrap_or_else(|e| e.into_inner()).push(c);
        }
        fn changed(&self, _now: MusicNowPlaying) {}
    }

    fn air(started_s: f64) -> Value {
        json!({
            "server_ms": now() * 1000.0,
            "station": { "slug": "all", "name": "Everything" },
            "current": { "id": 2, "title": "B", "url": "u2", "duration": 100.0, "started_ms": started_s * 1000.0 },
            "next": [{ "id": 3, "title": "C", "url": "u3", "duration": 90.0 }, { "id": 1, "title": "A", "url": "u1", "duration": 120.0 }],
            "recent": [],
            "listening": 4,
        })
    }

    fn engine(tv: bool) -> (Arc<MusicEngine>, Arc<Rec>) {
        let dir = std::env::temp_dir().join(format!("nyx-music-{}-{tv}", std::process::id()));
        let e = MusicEngine::new(NyxCore::new(String::new(), Arc::new(NoStore)), if tv { "tv".into() } else { "ios".into() }, dir.to_string_lossy().into_owned());
        let rec = Arc::new(Rec(Mutex::new(Vec::new())));
        e.set_host(Some(rec.clone() as Arc<dyn MusicHost>));
        let cat = json!({ "tracks": [
            { "id": 1, "title": "A", "url": "u1", "duration": 120.0, "stations": ["night"] },
            { "id": 2, "title": "B", "url": "u2", "duration": 100.0, "stations": [] },
            { "id": 3, "title": "C", "url": "u3", "duration": 90.0, "stations": [] }
        ], "stations": [{ "slug": "night", "name": "Night", "count": 1 }] });
        {
            let mut st = e.st.lock().unwrap_or_else(|e| e.into_inner());
            e.apply_catalog(&mut st, &cat);
            st.prefs = MusicPrefs::default();
            st.sync_at = now() + 1000.0;
            let c = e.apply_air(&mut st, &air(now() - 30.0), 0.0);
            drop(st);
            if let Some(c) = c {
                e.send(c);
            }
        }
        (e, rec)
    }

    #[test]
    fn owner_rights_survive_answers_without_them() {
        let (e, _rec) = engine(false);
        let mut st = e.st.lock().unwrap_or_else(|e| e.into_inner());
        let mut owner = air(now() - 30.0);
        owner["can_control"] = json!(true);
        e.apply_air(&mut st, &owner, 0.0);
        assert!(st.can_control);
        // An older server's `listen` answer has no can_control: still the owner.
        let mut listen = air(now() - 30.0);
        listen.as_object_mut().map(|o| o.remove("can_control"));
        e.apply_air(&mut st, &listen, 0.0);
        assert!(st.can_control, "a listen answer without the field hid the owner's controls");
        // Signed out (or not the owner): the server says so explicitly.
        let mut guest = air(now() - 30.0);
        guest["can_control"] = json!(false);
        e.apply_air(&mut st, &guest, 0.0);
        assert!(!st.can_control);
    }

    #[test]
    fn joins_the_broadcast_live_and_ducks() {
        let (e, rec) = engine(false);
        match rec.0.lock().unwrap_or_else(|e| e.into_inner()).first() {
            Some(MusicCommand::Play { track, start_at, .. }) => {
                assert_eq!(track.id, 2);
                assert!((*start_at - 30.0).abs() < 1.0, "joined at the live position, got {start_at}");
            }
            other => panic!("expected Play, got {other:?}"),
        }
        let snap = e.now_playing();
        assert!(snap.live && snap.radio && !snap.can_skip);
        assert_eq!(snap.listening, 4);
        assert_eq!(snap.up_next.first().map(|t| t.id), Some(3));
        e.video_changed(true, false);
        assert!(matches!(rec.0.lock().unwrap_or_else(|e| e.into_inner()).last(), Some(MusicCommand::Volume { volume, .. }) if *volume < 0.07));
    }

    #[test]
    fn hands_over_at_the_servers_time() {
        let (e, rec) = engine(false);
        // Put the current track at the end of its air slot.
        {
            let mut st = e.st.lock().unwrap_or_else(|e| e.into_inner());
            st.air = Some((2, now() - 95.0));
            st.crossfading_until = 0.0;
        }
        e.clone().tick(99.0, 100.0, true, 12, true);
        let plays: Vec<i64> = rec.0.lock().unwrap_or_else(|e| e.into_inner()).iter().filter_map(|c| if let MusicCommand::Play { track, .. } = c { Some(track.id) } else { None }).collect();
        assert_eq!(plays, vec![2, 3], "crossfaded into the broadcast's next track");
        let st = e.st.lock().unwrap_or_else(|e| e.into_inner());
        assert_eq!(st.air.map(|a| a.0), Some(3));
        assert_eq!(st.air_recent.first().map(|t| t.id), Some(2));
    }

    #[test]
    fn drift_is_pulled_back_and_listeners_cant_skip() {
        let (e, rec) = engine(false);
        {
            let mut st = e.st.lock().unwrap_or_else(|e| e.into_inner());
            st.crossfading_until = 0.0;
            // The player says 5 s; the broadcast is at 30 s.
            st.position = 5.0;
            let c = e.apply_air(&mut st, &air(now() - 30.0), 0.0);
            assert!(matches!(c, Some(MusicCommand::Play { start_at, .. }) if (start_at - 30.0).abs() < 1.0));
        }
        let before = rec.0.lock().unwrap_or_else(|e| e.into_inner()).len();
        e.clone().skip();
        e.previous();
        e.clone().hide_current();
        assert_eq!(rec.0.lock().unwrap_or_else(|e| e.into_inner()).len(), before, "a listener's skip changes nothing");
    }

    #[test]
    fn tv_silences_for_video_and_comes_back() {
        let (e, rec) = engine(true);
        e.video_changed(true, false);
        assert!(matches!(rec.0.lock().unwrap_or_else(|e| e.into_inner()).last(), Some(MusicCommand::Pause { .. })));
        e.video_changed(false, true);
        assert!(matches!(rec.0.lock().unwrap_or_else(|e| e.into_inner()).last(), Some(MusicCommand::Resume { .. })));
    }
}
