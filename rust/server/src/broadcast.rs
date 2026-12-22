//! Site radio (2026-12-08): the background music is ONE broadcast. The
//! server decides what is on the air and when it started
//! (`nyxframe_player::music::OnAir`); the website, the iPhone app and the
//! Apple TV all play that track at that moment, so every visitor on every
//! device hears the same song. Listeners keep only their own volume, mute,
//! crossfade and sleep timer.
//!
//! * The schedule advances lazily when someone asks (no background task):
//!   a track holds the air for `air_slot` seconds, then the next one in the
//!   queue starts exactly at its end. Nobody listening costs nothing.
//! * Station: the admin's choice for the whole site ("auto" = Night from
//!   22:00 to 06:00 site time when the Night station has tracks).
//! * Admin (Admin > Music): skip, play a track now, play it next, station.
//! * `GET /api/background-music/now` (and the `listen` heartbeat, every 30 s
//!   from each listener) answer with the current track, its start time, the
//!   server clock, what's next and what just played. Served from memory: the
//!   catalog is cached for 30 s and dropped on every admin change.
//! * The schedule survives restarts: `<music>/_on_air.json`.

use crate::app::uid;
use crate::db::J;
use crate::http::{R, Reply, Req};
use crate::routes::admin::audit;
use nyxframe_player::music::{self as m, OnAir, Track};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

const CATALOG_TTL: Duration = Duration::from_secs(30);

struct Catalog {
    rows: Vec<Value>,
    tracks: HashMap<i64, Track>,
    /// Station slug -> name.
    stations: HashMap<String, String>,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Saved {
    air: OnAir,
    /// The admin's station choice ("auto", "all" or a slug).
    station: String,
    /// The station resolved last time (a change reshuffles).
    resolved: String,
}

static CATALOG: LazyLock<Mutex<Option<(Instant, Arc<Catalog>)>>> = LazyLock::new(|| Mutex::new(None));
static AIR: LazyLock<Mutex<Option<Saved>>> = LazyLock::new(|| Mutex::new(None));

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0)
}

/// Drop the cached catalog (an admin changed a track or station).
pub fn invalidate() {
    *CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn save_file() -> String {
    format!("{}/_on_air.json", crate::music::music_root())
}

fn track_of(r: &Value) -> Track {
    Track {
        id: r.i("id").unwrap_or(0),
        duration: r.f("duration_seconds").unwrap_or(0.0),
        trim_start: r.f("trim_start").unwrap_or(0.0),
        trim_end: r.f("trim_end").unwrap_or(0.0),
        volume_db: r.f("volume_db").unwrap_or(0.0),
        stations: r["stations"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(str::to_string)).collect()).unwrap_or_default(),
    }
}

async fn catalog(app: &crate::app::App) -> Arc<Catalog> {
    if let Some((t, c)) = CATALOG.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
        if t.elapsed() < CATALOG_TTL {
            return c.clone();
        }
    }
    let rows = if app.db.table_exists("music_stations").await {
        app.db.all(&format!("SELECT {} FROM background_music WHERE enabled AND storage_path IS NOT NULL ORDER BY sort_order ASC, id ASC", crate::music::TRACK_COLS), &[]).await
    } else {
        Vec::new()
    };
    let stations = if rows.is_empty() { HashMap::new() } else { app.db.all("SELECT slug, name FROM music_stations WHERE enabled", &[]).await.into_iter().filter_map(|r| Some((r.s("slug")?, r.s("name").unwrap_or_default()))).collect() };
    let tracks = rows.iter().map(|r| (r.i("id").unwrap_or(0), track_of(r))).collect();
    let c = Arc::new(Catalog { rows, tracks, stations });
    *CATALOG.lock().unwrap_or_else(|e| e.into_inner()) = Some((Instant::now(), c.clone()));
    c
}

/// The site's local hour (the container's TZ).
fn local_hour() -> u32 {
    use chrono::Timelike;
    chrono::Local::now().hour()
}

fn resolve_station(cat: &Catalog, choice: &str) -> String {
    let has_night = cat.tracks.values().any(|t| t.stations.iter().any(|s| s == "night"));
    m::station_for(choice, local_hour(), has_night)
}

fn allowed(cat: &Catalog, station: &str) -> Vec<i64> {
    let list: Vec<Track> = cat.rows.iter().filter_map(|r| cat.tracks.get(&r.i("id").unwrap_or(0)).cloned()).collect();
    m::playable(&list, station, &[]).into_iter().map(|i| list[i].id).collect()
}

/// Runs `f` on the schedule after bringing it up to now; saves it when it changed.
fn with_air<T>(cat: &Catalog, f: impl FnOnce(&mut Saved, &dyn Fn(i64) -> f64, &[i64]) -> T) -> (T, Value) {
    let mut guard = AIR.lock().unwrap_or_else(|e| e.into_inner());
    let saved = guard.get_or_insert_with(|| {
        let mut s: Saved = std::fs::read(save_file()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if s.station.is_empty() {
            s.station = "auto".into();
        }
        if s.air.seed == 0 {
            s.air.seed = now_ms() as u64 | 1;
        }
        s
    });
    let slot = |id: i64| cat.tracks.get(&id).map(m::air_slot).unwrap_or(0.0);
    let resolved = resolve_station(cat, &saved.station);
    if resolved != saved.resolved {
        saved.resolved = resolved.clone();
        saved.air.reshuffle();
    }
    let ids = allowed(cat, &resolved);
    let before = serde_json::to_vec(&saved.air).unwrap_or_default();
    saved.air.advance(&slot, &ids, now_ms());
    let out = f(saved, &slot, &ids);
    saved.air.advance(&slot, &ids, now_ms());
    let after = serde_json::to_vec(&saved.air).unwrap_or_default();
    if before != after {
        if let Ok(b) = serde_json::to_vec(&*saved) {
            let path = save_file();
            let tmp = format!("{path}.tmp");
            if std::fs::write(&tmp, b).is_ok() {
                let _ = std::fs::rename(&tmp, &path);
            }
        }
    }
    let snapshot = json!({ "air": saved.air, "station": saved.station, "resolved": saved.resolved });
    (out, snapshot)
}

fn track_json(origin: &str, cat: &Catalog, id: i64) -> Option<Value> {
    let r = cat.rows.iter().find(|r| r.i("id") == Some(id))?;
    let mut t = crate::music::public_track(origin, r);
    t["slot"] = json!(cat.tracks.get(&id).map(m::air_slot).unwrap_or(0.0));
    Some(t)
}

/// What every listener needs to play the broadcast in step.
pub async fn now_json(app: &crate::app::App, origin: &str) -> Value {
    let cat = catalog(app).await;
    let ((), snap) = with_air(&cat, |_, _, _| ());
    let air: OnAir = serde_json::from_value(snap["air"].clone()).unwrap_or_default();
    let slot = |id: i64| cat.tracks.get(&id).map(m::air_slot).unwrap_or(0.0);
    let resolved = snap["resolved"].as_str().unwrap_or("all").to_string();
    let current = air.current.and_then(|id| track_json(origin, &cat, id)).map(|mut t| {
        t["started_ms"] = json!(air.started_ms);
        t["ends_ms"] = json!(air.ends_ms(&slot));
        t
    });
    json!({
        "live": true,
        "server_ms": now_ms(),
        "station": {
            "choice": snap["station"],
            "slug": resolved,
            "name": cat.stations.get(&resolved).cloned().unwrap_or_else(|| if resolved == "all" { "Everything".into() } else { resolved.clone() }),
        },
        "current": current,
        "next": air.upcoming.iter().take(4).filter_map(|id| track_json(origin, &cat, *id)).collect::<Vec<_>>(),
        "recent": air.recent.iter().rev().take(8).filter_map(|id| track_json(origin, &cat, *id)).collect::<Vec<_>>(),
        "track_count": cat.rows.len(),
        "listening": crate::music::listening_total(),
    })
}

/// Whether this request's user may run the broadcast. Always set (false for guests), so a
/// client never keeps an answer from before a sign-out.
pub async fn set_can_control(req: &Req, v: &mut Value) {
    let owner = match req.session_id() {
        Some(id) => req.app.get_user(id).await.is_some_and(|u| crate::app::is_site_owner(&u)),
        None => false,
    };
    v["can_control"] = json!(owner);
}

/// GET /api/background-music/now
pub async fn now(req: Req) -> R<Reply> {
    let mut v = now_json(&req.app, &req.origin()).await;
    set_can_control(&req, &mut v).await;
    Ok(Reply::ok(v).header("Cache-Control", "no-store"))
}

/// POST /api/admin/background-music/air `{action: skip|play_now|play_next|station, track_id?, station?}`
pub async fn admin_air(req: Req) -> R<Reply> {
    let owner = req.require_site_owner().await?;
    let action = req.js("action").unwrap_or_default();
    let track = req.ji("track_id");
    let cat = catalog(&req.app).await;
    if matches!(action.as_str(), "play_now" | "play_next") && !track.is_some_and(|t| cat.tracks.contains_key(&t)) {
        return Err(Reply::err(400, "That track can't play (disabled, or still processing)."));
    }
    let station = req.js("station").map(|s| crate::util::cut(s.trim(), 32)).filter(|s| !s.is_empty());
    if action == "station" && !station.as_deref().is_some_and(|s| s == "auto" || s == "all" || cat.stations.contains_key(s)) {
        return Err(Reply::err(400, "Unknown station."));
    }
    let ok = with_air(&cat, |saved, slot, ids| {
        let t = now_ms();
        match action.as_str() {
            "skip" => saved.air.skip(slot, ids, t),
            "play_now" => saved.air.play_now(track.unwrap_or(0), t),
            "play_next" => saved.air.play_next(track.unwrap_or(0)),
            "station" => {
                saved.station = station.clone().unwrap_or_else(|| "auto".into());
                saved.resolved.clear();
            }
            _ => return false,
        }
        true
    })
    .0;
    if !ok {
        return Err(Reply::err(400, "action must be skip, play_now, play_next or station"));
    }
    audit(&req.app, Some(uid(&owner)), "radio", "background_music", track, Some(format!("{action}{}", station.map(|s| format!(" {s}")).unwrap_or_default()))).await;
    let mut v = now_json(&req.app, &req.origin()).await;
    v["can_control"] = json!(true);
    Ok(Reply::ok(v))
}
