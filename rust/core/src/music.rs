//! Background music for the iPhone and Apple TV apps: the whole brain in
//! Rust, shared with the website through `nyxframe_player::music`.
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
    heartbeat_at: f64,
    listening: u32,
    local_hour: u32,
    problem: Option<String>,
    save_gen: u64,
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

impl MusicEngine {
    fn send(&self, c: MusicCommand) {
        if let Some(h) = self.host.read().unwrap().clone() {
            h.command(c);
        }
    }

    fn notify(&self) {
        let snap = self.snapshot();
        if let Some(h) = self.host.read().unwrap().clone() {
            h.changed(snap);
        }
    }

    fn station(st: &State) -> String {
        let has_night = st.tracks.iter().any(|t| t.stations.iter().any(|s| s == "night"));
        m::station_for(&st.prefs.station, st.local_hour, has_night)
    }

    fn allowed(st: &State) -> Vec<usize> {
        m::playable(&st.tracks, &Self::station(st), &st.hidden)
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
        let st = self.st.lock().unwrap();
        let station = Self::station(&st);
        let name = st.stations.iter().find(|s| s.slug == station).map(|s| s.name.clone()).unwrap_or_else(|| "Everything".into());
        let cur = st.current;
        MusicNowPlaying {
            track: cur.and_then(|i| st.meta.get(i).cloned()),
            station,
            station_name: name,
            playing: st.playing && !st.prefs.muted,
            radio: st.prefs.radio,
            listening: st.listening,
            position: cur.map(|i| (st.position - st.tracks[i].start()).max(0.0)).unwrap_or(0.0),
            length: cur.map(|i| st.tracks[i].length()).unwrap_or(0.0),
            sleep_left_seconds: if st.sleep_at > 0.0 { (st.sleep_at - now()).max(0.0) } else { 0.0 },
            silenced_for_video: self.tv && st.video,
            recent: st.history.iter().rev().skip(1).take(8).filter_map(|i| st.meta.get(*i).cloned()).collect(),
            track_count: st.meta.len() as u32,
            problem: st.problem.clone(),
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
            let mut st = self.st.lock().unwrap();
            self.save_local(&st);
            st.save_gen += 1;
            (st.save_gen, st.prefs.clone())
        };
        if self.core.token.read().unwrap().is_none() {
            return;
        }
        let me = self.clone();
        RT.spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(900)).await;
            if me.st.lock().unwrap().save_gen != generation {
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
        self.post_event(st.tracks[i].id, "play");
        MusicCommand::Play { track: st.meta[i].clone(), start_at: st.tracks[i].start() + at.max(0.0), volume: self.volume(st, Some(i)), fade_seconds: fade }
    }

    fn pick_next(st: &mut State) -> Option<usize> {
        let allowed = Self::allowed(st);
        if st.prefs.radio {
            let station = Self::station(st);
            if let Some((i, _)) = m::radio_position(&st.tracks, &allowed, &station, now() + m::CROSSFADE_SECONDS + 1.0) {
                if Some(i) != st.current {
                    return Some(i);
                }
            }
        }
        let q = st.queue.as_mut()?;
        q.restrict(allowed);
        q.next()
    }

    /// Plays whatever should play now (start, station change, radio on).
    fn retune(&self, st: &mut State) -> Option<MusicCommand> {
        if st.meta.is_empty() || st.prefs.muted || (self.tv && st.video) {
            return None;
        }
        let allowed = Self::allowed(st);
        if let Some(q) = st.queue.as_mut() {
            q.restrict(allowed.clone());
        }
        if st.prefs.radio {
            let station = Self::station(st);
            if let Some((i, at)) = m::radio_position(&st.tracks, &allowed, &station, now()) {
                return Some(self.start_track(st, i, at, 1.5));
            }
        }
        let i = Self::pick_next(st)?;
        Some(self.start_track(st, i, 0.0, 1.5))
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
        let mut st = self.st.lock().unwrap();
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
        *self.host.write().unwrap() = host;
    }

    /// Loads the catalog and starts playing (unless muted). Retries with
    /// backoff from `tick` when the server is unreachable.
    pub async fn start(self: Arc<Self>) -> Result<u32, CoreError> {
        let me = self.clone();
        crate::on_rt(async move {
            let r = me.fetch().await;
            let cmd = {
                let mut st = me.st.lock().unwrap();
                match &r {
                    Ok(()) => {
                        st.failures = 0;
                        if st.current.is_none() { me.retune(&mut st) } else { None }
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
            r.map(|_| me.st.lock().unwrap().meta.len() as u32)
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
            let mut st = self.st.lock().unwrap();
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
                // Watchdog: a player that should move but doesn't.
                if (position - st.last_position).abs() < 0.05 && t > st.crossfading_until {
                    st.stalled_for += 0.5;
                } else {
                    st.stalled_for = 0.0;
                }
                st.last_position = position;
                if st.stalled_for >= STALL_LIMIT {
                    st.stalled_for = 0.0;
                    let at = (position - st.tracks[i].start()).max(0.0);
                    cmds.push(self.start_track(&mut st, i, at, 0.5));
                } else {
                    // Next track at the crossfade point / the end.
                    let track = st.tracks[i].clone();
                    let mut track = track;
                    if track.duration <= 0.0 && duration.is_finite() && duration > 0.0 {
                        track.duration = duration;
                        st.tracks[i].duration = duration;
                    }
                    let end_at = m::next_at(&track, st.prefs.crossfade).unwrap_or(f64::MAX);
                    let file_end = if duration.is_finite() && duration > 0.0 { duration - 0.3 } else { f64::MAX };
                    if t > st.crossfading_until && position >= end_at.min(file_end) {
                        self.post_event(track.id, "complete");
                        if let Some(n) = Self::pick_next(&mut st) {
                            let fade = if st.prefs.crossfade { m::CROSSFADE_SECONDS } else { 0.0 };
                            cmds.push(self.start_track(&mut st, n, 0.0, fade));
                        }
                    }
                }
                if playing && t >= st.heartbeat_at {
                    st.heartbeat_at = t + 60.0;
                    beat = true;
                }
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
            let me = self.clone();
            RT.spawn(async move {
                let station = Self::station(&me.st.lock().unwrap());
                let body = serde_json::to_vec(&json!({ "client": me.client, "station": station })).ok();
                if let Ok(b) = me.core.exchange_json("POST", "/api/background-music/listen", &HashMap::new(), body).await {
                    let v: Value = serde_json::from_slice(&b).unwrap_or_default();
                    me.st.lock().unwrap().listening = v["listening"].as_u64().unwrap_or(0) as u32;
                }
                me.notify();
            });
        }
        self.notify();
    }

    /// The player reached the end of the file (no crossfade point known).
    pub fn track_ended(&self) {
        let cmd = {
            let mut st = self.st.lock().unwrap();
            if now() < st.crossfading_until {
                return;
            }
            if let Some(i) = st.current {
                self.post_event(st.tracks[i].id, "complete");
            }
            Self::pick_next(&mut st).map(|n| {
                let fade = if st.prefs.crossfade { 1.0 } else { 0.0 };
                self.start_track(&mut st, n, 0.0, fade)
            })
        };
        if let Some(c) = cmd {
            self.send(c);
        }
        self.notify();
    }

    /// The track wouldn't load / stopped with an error: skip it.
    pub fn track_failed(&self) {
        let cmd = {
            let mut st = self.st.lock().unwrap();
            st.failures += 1;
            if st.failures > 8 {
                st.problem = Some("The music can't be reached right now.".into());
                st.playing = false;
                st.retry_at = now() + 60.0;
                st.meta.clear();
                None
            } else {
                Self::pick_next(&mut st).map(|n| self.start_track(&mut st, n, 0.0, 0.0))
            }
        };
        if let Some(c) = cmd {
            self.send(c);
        }
        self.notify();
    }

    /// A video started / stopped playing with sound. iPhone: duck. Apple TV:
    /// fade out, and back in when the video is closed or reaches its end.
    pub fn video_changed(&self, playing: bool, closed: bool) {
        let cmd = {
            let mut st = self.st.lock().unwrap();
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
            let mut st = self.st.lock().unwrap();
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
        let muted = self.st.lock().unwrap().prefs.muted;
        self.set_muted(!muted);
    }

    pub fn skip(&self) {
        let cmd = {
            let mut st = self.st.lock().unwrap();
            if let Some(i) = st.current {
                let len = st.tracks[i].length();
                let played = st.position - st.tracks[i].start();
                if len <= 0.0 || played < len * 0.8 {
                    self.post_event(st.tracks[i].id, "skip");
                }
            }
            let allowed = Self::allowed(&st);
            let n = st.queue.as_mut().and_then(|q| {
                q.restrict(allowed);
                q.next()
            });
            n.map(|n| self.start_track(&mut st, n, 0.0, 1.0))
        };
        if let Some(c) = cmd {
            self.send(c);
        }
        self.notify();
    }

    /// Back to the start of the track (more than 4 s in), else the one before.
    pub fn previous(&self) {
        let cmd = {
            let mut st = self.st.lock().unwrap();
            match st.current {
                Some(i) if st.position - st.tracks[i].start() > 4.0 => Some(self.start_track(&mut st, i, 0.0, 0.3)),
                _ => {
                    st.history.pop();
                    st.history.pop().map(|p| self.start_track(&mut st, p, 0.0, 1.0))
                }
            }
        };
        if let Some(c) = cmd {
            self.send(c);
        }
        self.notify();
    }

    /// Plays a track from Recently played.
    pub fn play_track(&self, track_id: i64) {
        let cmd = {
            let mut st = self.st.lock().unwrap();
            st.tracks.iter().position(|t| t.id == track_id).map(|i| self.start_track(&mut st, i, 0.0, 1.0))
        };
        if let Some(c) = cmd {
            self.send(c);
        }
        self.notify();
    }

    pub fn set_volume(self: Arc<Self>, volume: f64) {
        let cmd = {
            let mut st = self.st.lock().unwrap();
            st.prefs.volume = volume.clamp(0.0, 1.0);
            let v = self.volume(&st, st.current);
            MusicCommand::Volume { volume: v, seconds: 0.2 }
        };
        self.send(cmd);
        self.save_prefs();
        self.notify();
    }

    pub fn set_station(self: Arc<Self>, station: String) {
        let cmd = {
            let mut st = self.st.lock().unwrap();
            st.prefs.station = if station.is_empty() { "auto".into() } else { station };
            let cur_ok = st.current.is_some_and(|c| Self::allowed(&st).contains(&c));
            if cur_ok && !st.prefs.radio { None } else { self.retune(&mut st) }
        };
        if let Some(c) = cmd {
            self.send(c);
        }
        self.save_prefs();
        self.notify();
    }

    pub fn set_crossfade(self: Arc<Self>, on: bool) {
        self.st.lock().unwrap().prefs.crossfade = on;
        self.save_prefs();
        self.notify();
    }

    pub fn set_radio(self: Arc<Self>, on: bool) {
        let cmd = {
            let mut st = self.st.lock().unwrap();
            st.prefs.radio = on;
            st.heartbeat_at = 0.0;
            if on { self.retune(&mut st) } else { None }
        };
        if let Some(c) = cmd {
            self.send(c);
        }
        self.save_prefs();
        self.notify();
    }

    /// "Never play this for me": hides the current track and skips it.
    pub fn hide_current(self: Arc<Self>) {
        let id = {
            let mut st = self.st.lock().unwrap();
            let Some(i) = st.current else { return };
            let id = st.tracks[i].id;
            if !st.hidden.contains(&id) {
                st.hidden.push(id);
            }
            self.save_local(&st);
            id
        };
        if self.core.token.read().unwrap().is_some() {
            let core = self.core.clone();
            RT.spawn(async move {
                let _ = core.exchange_json("POST", "/api/me/music/hidden", &HashMap::new(), serde_json::to_vec(&json!({ "track_id": id, "hidden": true })).ok()).await;
            });
        }
        self.skip();
    }

    /// Stops the music after `minutes` (fading over the last minute); 0 = off.
    pub fn set_sleep_minutes(&self, minutes: u32) {
        let cmd = {
            let mut st = self.st.lock().unwrap();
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
            let st = self.st.lock().unwrap();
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
        self.st.lock().unwrap().prefs.clone()
    }

    pub fn stations(&self) -> Vec<MusicStationInfo> {
        self.st.lock().unwrap().stations.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoStore;
    impl crate::PlatformStore for NoStore {
        fn load_token(&self) -> Option<String> {
            None
        }
        fn save_token(&self, _token: Option<String>) {}
    }

    struct Rec(Mutex<Vec<MusicCommand>>);
    impl MusicHost for Rec {
        fn command(&self, c: MusicCommand) {
            self.0.lock().unwrap().push(c);
        }
        fn changed(&self, _now: MusicNowPlaying) {}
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
            let mut st = e.st.lock().unwrap();
            e.apply_catalog(&mut st, &cat);
            st.prefs = MusicPrefs::default();
            st.hidden.clear();
            let c = e.retune(&mut st);
            drop(st);
            if let Some(c) = c {
                e.send(c);
            }
        }
        (e, rec)
    }

    #[test]
    fn starts_crossfades_and_ducks() {
        let (e, rec) = engine(false);
        assert!(matches!(rec.0.lock().unwrap().first(), Some(MusicCommand::Play { .. })));
        let cur = e.st.lock().unwrap().current.unwrap();
        let dur = e.st.lock().unwrap().tracks[cur].duration;
        e.st.lock().unwrap().crossfading_until = 0.0;
        e.clone().tick(dur - 5.0, dur, true, 12, true);
        let plays = rec.0.lock().unwrap().iter().filter(|c| matches!(c, MusicCommand::Play { .. })).count();
        assert_eq!(plays, 2, "crossfade into the next track");
        e.video_changed(true, false);
        assert!(matches!(rec.0.lock().unwrap().last(), Some(MusicCommand::Volume { volume, .. }) if *volume < 0.07));
    }

    #[test]
    fn tv_silences_for_video_and_comes_back() {
        let (e, rec) = engine(true);
        e.video_changed(true, false);
        assert!(matches!(rec.0.lock().unwrap().last(), Some(MusicCommand::Pause { .. })));
        e.video_changed(false, true);
        assert!(matches!(rec.0.lock().unwrap().last(), Some(MusicCommand::Resume { .. })));
    }

    #[test]
    fn hidden_track_never_comes_back_and_night_station() {
        let (e, _rec) = engine(false);
        {
            let mut st = e.st.lock().unwrap();
            st.hidden = vec![2, 3];
            st.local_hour = 12;
        }
        for _ in 0..10 {
            e.skip();
            let st = e.st.lock().unwrap();
            assert_eq!(st.tracks[st.current.unwrap()].id, 1);
        }
        let mut st = e.st.lock().unwrap();
        st.hidden.clear();
        st.local_hour = 23;
        assert_eq!(MusicEngine::station(&st), "night");
    }
}
