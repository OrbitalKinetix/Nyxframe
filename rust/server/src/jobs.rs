//! Background loops (one process, so no primary-worker gating): GPU warmer,
//! image rendition warmer, stale-transcode cleanup, HLS idle reaper,
//! deleted-media purge, cache-orphan sweep, expiry sweep, thumbnail and
//! codec backfills, upload recovery, hot-tier mover, weekly digest.

use crate::app::{App, AppRef};
use crate::db::J;
use crate::media_files as mf;
use crate::serve;
use crate::video::{self, HlsOpts};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant, SystemTime};

fn secs(n: u64) -> Duration {
    Duration::from_secs(n)
}

fn load1() -> Option<f64> {
    std::fs::read_to_string("/proc/loadavg").ok()?.split_whitespace().next()?.parse().ok()
}

fn ncpu() -> f64 {
    std::thread::available_parallelism().map(|n| n.get() as f64).unwrap_or(1.0)
}

fn system_busy() -> bool {
    load1().is_some_and(|l| l > ncpu() * 0.7) || io_stalled()
}

/// Linux pressure stall info for disk I/O: share of the last 10 s in which
/// every task waiting on I/O was stalled ("full"), and some task was ("some").
pub fn io_pressure() -> Option<(f64, f64)> {
    let text = std::fs::read_to_string("/proc/pressure/io").ok()?;
    let avg10 = |kind: &str| -> Option<f64> {
        let line = text.lines().find(|l| l.starts_with(kind))?;
        line.split_whitespace().find_map(|w| w.strip_prefix("avg10="))?.parse().ok()
    };
    Some((avg10("some")?, avg10("full")?))
}

/// The disks are stalled: background work that reads or writes the media
/// drive waits so pages and playback get the drive. Threshold:
/// `GALLERY_IO_STALL_FULL_PCT` (default 30, 0 turns the check off).
/// A CPU-heavy sweep waits at most this long in a row for a quiet moment,
/// then runs anyway (imports keep moving on a machine that is never idle).
const MAX_LOAD_DEFER_SECS: u64 = 30 * 60;

/// The host's 1-minute load average per online CPU (a container reads the
/// host's /proc/loadavg; CPUs from sysconf, not the container's CPU quota).
pub(crate) fn load_per_cpu() -> Option<f64> {
    let load: f64 = std::fs::read_to_string("/proc/loadavg").ok()?.split_whitespace().next()?.parse().ok()?;
    let cpus = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
    (cpus > 0).then(|| load / cpus as f64)
}

/// Whether a CPU-heavy sweep should wait: the host is at or over `limit`
/// load per CPU (0 = never wait), unless it already waited the maximum.
fn defer_for_load(load: Option<f64>, limit: f64, deferred_secs: u64) -> bool {
    limit > 0.0 && deferred_secs < MAX_LOAD_DEFER_SECS && load.is_some_and(|l| l >= limit)
}

pub fn io_stalled() -> bool {
    let limit = env_num("GALLERY_IO_STALL_FULL_PCT", 30.0);
    limit > 0.0 && io_pressure().is_some_and(|(_, full)| full >= limit)
}

fn env_num(k: &str, d: f64) -> f64 {
    std::env::var(k).ok().and_then(|v| v.parse().ok()).unwrap_or(d)
}

pub fn age_secs(p: &std::path::Path) -> Option<u64> {
    std::fs::metadata(p).ok()?.modified().ok().and_then(|m| SystemTime::now().duration_since(m).ok()).map(|d| d.as_secs())
}

pub fn dir_size(p: &std::path::Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![p.to_path_buf()];
    while let Some(d) = stack.pop() {
        if let Ok(rd) = std::fs::read_dir(&d) {
            for e in rd.flatten() {
                match e.metadata() {
                    Ok(m) if m.is_dir() => stack.push(e.path()),
                    Ok(m) => total += m.len(),
                    _ => {}
                }
            }
        }
    }
    total
}

/// Run `f` forever with `pause` between runs; telemetry records each run.
fn spawn_loop<F, Fut>(app: &AppRef, name: &'static str, first_delay: u64, pause: u64, f: F)
where
    F: Fn(AppRef) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = Option<Value>> + Send,
{
    let app = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(secs(first_delay)).await;
        // Sweeps that walk or write the media drive wait out disk stalls.
        let disk_heavy = matches!(
            name,
            "stale_transcode_cleanup" | "metadata_strip" | "cache_orphan_sweep" | "deleted_media_purge" | "external_comments" | "playlist_imports" | "storage_doctor" | "palette_backfill" | "storage_rebalance" | "auto_captions" | "clip_embeddings" | "music_migrate" | "source_info_backfill" | "keyframe_backfill" | "audio_scan" | "duration_backfill" | "auto_chapters"
        );
        // Sweeps that start CPU-heavy work (yt-dlp and its JS runtime,
        // Whisper/CLIP, ffmpeg passes) wait while the host is busy.
        let cpu_heavy = matches!(
            name,
            "external_comments" | "playlist_imports" | "palette_backfill" | "auto_captions" | "clip_embeddings" | "music_migrate" | "source_info_backfill" | "keyframe_backfill" | "audio_scan" | "duration_backfill" | "auto_chapters" | "squeeze" | "end_cards" | "autotag_backfill"
        );
        let mut deferred = 0u64;
        loop {
            if disk_heavy && io_stalled() {
                tokio::time::sleep(secs(60)).await;
                continue;
            }
            if cpu_heavy && defer_for_load(load_per_cpu(), env_num("GALLERY_BUSY_LOAD_PER_CPU", 0.85), deferred) {
                tokio::time::sleep(secs(60)).await;
                deferred += 60;
                continue;
            }
            deferred = 0;
            let t0 = Instant::now();
            let summary = f(app.clone()).await;
            app.telemetry.job_result(name, true, t0.elapsed().as_millis() as i64, summary);
            tokio::time::sleep(secs(pause)).await;
        }
    });
}

// ---- image renditions ------------------------------------------------------------------------------
/// Pre-render grid (640), lightbox (1280) and detail preview sizes in one ffmpeg pass.
pub async fn warm_image_renditions(app: &App, item: &Value, nice: i32) -> usize {
    let id = item.i("id").unwrap_or(0);
    let mime = item.s("mime_type").unwrap_or_default().to_lowercase();
    let name = item.s("original_filename").or(item.s("storage_path")).unwrap_or_default().to_lowercase();
    if mime == "image/gif" || name.ends_with(".gif") {
        return 0;
    }
    let (de, dq) = serve::preview_size("detail").unwrap();
    let wanted = [
        (serve::image_thumb_path(app, id, serve::GRID_WIDTH), serve::GRID_WIDTH, 84),
        (serve::image_thumb_path(app, id, serve::LIGHTBOX_WIDTH), serve::LIGHTBOX_WIDTH, 84),
        (video::preview_cache_path(app, id, item, "detail"), de, dq),
    ];
    let missing: Vec<mf::WebpOut> = wanted.into_iter().filter(|(p, _, _)| !mf::exists(p)).map(|(dst, max_edge, quality)| mf::WebpOut { dst, max_edge, quality, compression_level: 4 }).collect();
    if missing.is_empty() {
        return 0;
    }
    let Some(src) = serve::source_path(app, item) else { return 0 };
    for o in &missing {
        if let Some(d) = std::path::Path::new(&o.dst).parent() {
            let _ = tokio::fs::create_dir_all(d).await;
        }
    }
    mf::render_webp_multi(&src, &missing, nice).await.into_iter().filter(|b| *b).count()
}

fn start_image_warmer(app: &AppRef) {
    let app = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(secs(30)).await;
        let cols = "m.id, m.media_kind, m.mime_type, m.original_filename, m.storage_path, m.created_at, m.updated_at";
        let base = "m.media_kind = 'image' AND m.deleted_at IS NULL";
        let (mut cursor, mut total) = (None::<i64>, 0usize);
        // Posts whose renditions all exist: skipped (no file checks on the
        // slow media drive) until the set is rebuilt every few hours.
        let mut done: std::collections::HashSet<(i64, String)> = Default::default();
        let mut done_since = Instant::now();
        let mut pass_recent = true;
        loop {
            if done_since.elapsed() > Duration::from_secs(4 * 3600) {
                done.clear();
                done_since = Instant::now();
            }
            let t0 = Instant::now();
            // New uploads first, once per batch cycle start (not every batch).
            let recent = if std::mem::take(&mut pass_recent) {
                app.db.all(&format!("SELECT {cols} FROM media_items m WHERE {base} AND m.created_at > now() - interval '15 minutes' ORDER BY m.id DESC LIMIT 50"), &[]).await
            } else {
                vec![]
            };
            let rows = match cursor {
                Some(c) => app.db.all(&format!("SELECT {cols} FROM media_items m WHERE {base} AND m.id < $1 ORDER BY m.id DESC LIMIT 200"), &[c.into()]).await,
                None => app.db.all(&format!("SELECT {cols} FROM media_items m WHERE {base} ORDER BY m.id DESC LIMIT 200"), &[]).await,
            };
            for r in recent.iter().chain(rows.iter()) {
                let key = (r.i("id").unwrap_or(0), r.s("updated_at").unwrap_or_default());
                if done.contains(&key) {
                    continue;
                }
                while system_busy() {
                    tokio::time::sleep(secs(20)).await;
                }
                let n = warm_image_renditions(&app, r, 19).await;
                done.insert(key);
                if n > 0 {
                    total += n;
                    tokio::time::sleep(Duration::from_millis(250)).await;
                }
            }
            if rows.is_empty() {
                if total > 0 {
                    println!("[nyxframe] image warmer: pass done, {total} renditions");
                }
                // Only laps that rendered something get a telemetry row.
                app.telemetry.job_result("image_warmer", true, t0.elapsed().as_millis() as i64, (total > 0).then(|| json!({ "event": "pass_done", "rendered": total })));
                // A lap that rendered nothing: everything is warm (uploads
                // warm their own renditions, upload.rs), so the next lap can
                // wait. Each lap is ~17 listing queries; at a minute apart
                // that was 36,000 queries in 41 h for no work.
                let rest = if total == 0 { env_num("GALLERY_IMAGE_WARMER_IDLE_SECS", 900.0).max(60.0) as u64 } else { 60 };
                cursor = None;
                total = 0;
                pass_recent = true;
                tokio::time::sleep(secs(rest)).await;
                continue;
            }
            cursor = rows.last().and_then(|r| r.i("id"));
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });
}

// ---- GPU warmer ---------------------------------------------------------------------------------------
/// The rungs warmed ahead for watched videos: a comma list of known
/// qualities (unknown and retired names dropped), default 360p + 720p.
fn warm_rungs(v: Option<&str>) -> Vec<String> {
    let picked: Vec<String> = v.unwrap_or("").split(',').map(|q| q.trim().to_string()).filter(|q| video::QUALITIES.contains(&q.as_str())).collect();
    if picked.is_empty() { vec!["360p".into(), "720p".into()] } else { picked }
}

fn start_media_warmer(app: &AppRef) {
    let app = app.clone();
    tokio::spawn(async move {
        let max_load = env_num("GALLERY_WARMER_MAX_LOAD", 4.0);
        let watch_idle = env_num("GALLERY_WARMER_WATCH_IDLE_SECONDS", 120.0) as i64;
        let revalidate = env_num("GALLERY_WARMER_REVALIDATE_SECONDS", 1800.0) as u64;
        let recent = env_num("GALLERY_WARM_RECENT_DAYS", 30.0).max(1.0) as i64;
        let warm_rungs = warm_rungs(std::env::var("GALLERY_WARM_RUNGS").ok().as_deref());
        // The warmer's query reads the squeeze table.
        crate::squeeze::ensure_table(&app).await;
        let mut ready: HashSet<String> = HashSet::new();
        let mut ready_since = Instant::now();
        let mut cursor = 0i64;
        loop {
            let t0 = Instant::now();
            if ready_since.elapsed().as_secs() >= revalidate || ready.len() >= 5000 {
                ready.clear();
                ready_since = Instant::now();
            }
            let status: &str = 'pass: {
                if load1().is_some_and(|l| l > max_load) || video::active_slots(&app) > 0 || io_stalled() {
                    break 'pass "busy";
                }
                let rows = app
                    .db
                    .all(
                        // Only videos uploaded or watched lately
                        // (`GALLERY_WARM_RECENT_DAYS`, default 30): warming all
                        // 2,279 videos' five rungs would take the cache to the
                        // trim floor on every drive (2026-12-06: 107 GB and growing).
                        &format!(
                            "SELECT id, user_id, storage_path, mime_type, original_filename, file_size, media_kind, updated_at, created_at, content_sha256, video_codecs, \
                             EXISTS (SELECT 1 FROM media_views v WHERE v.media_id = media_items.id) AS viewed, \
                             (youtube_video_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM media_squeeze s WHERE s.media_id = media_items.id)) AS unsqueezed \
                             FROM media_items WHERE media_kind='video' AND deleted_at IS NULL AND id > $1 \
                             AND (created_at > now() - interval '{recent} days' OR EXISTS (SELECT 1 FROM media_views v WHERE v.media_id = media_items.id AND v.created_at > now() - interval '{recent} days')) \
                             ORDER BY id ASC LIMIT 25"
                        ),
                        &[cursor.into()],
                    )
                    .await;
                if rows.is_empty() {
                    cursor = 0;
                    break 'pass "wrap";
                }
                for item in rows {
                    let id = item.i("id").unwrap_or(0);
                    cursor = id;
                    // An import waiting for its squeeze: warming it now would
                    // be thrown away when the smaller copy replaces the file.
                    if crate::squeeze::enabled() && item["unsqueezed"].as_bool() == Some(true) {
                        continue;
                    }
                    let size = item.i("file_size").unwrap_or(0);
                    let seed = video::digest_seed(id, &item);
                    // "original" only when the file can't play as is: a stream
                    // copy of every direct-play MP4 meant writing every video
                    // again to the media drive, which manages well under
                    // 1MB/s of writes and stalls reads while it writes.
                    // Players use the file itself for full quality.
                    let mut todo: Vec<&str> = vec![];
                    if !crate::media::direct_playable(&item) {
                        todo.push("original");
                    }
                    let info = video::source_info(&app, id, &item).await;
                    if size > 0 && size <= video::transcode_limit(&app) {
                        // Only rungs smaller than the source; the rest are served by "original".
                        // 1440p (4K uploads only) is made when someone asks for it.
                        // Nobody has opened it yet: one light rung so a slow
                        // connection starts at once; the rest are made when
                        // asked for. Every rung of every new video was ~2x the
                        // original's size (2026-12-08: 720p+480p+360p+144p of a
                        // 10-min 1080p import ~340 MB vs a 176 MB original).
                        //
                        // Watched videos: the rungs players start on
                        // (`GALLERY_WARM_RUNGS`, default 480p + 720p). The
                        // others (1080p, 360p, 144p) used to be made too, for
                        // every watched video, and most were never played;
                        // they are still made the moment someone picks them.
                        let rungs: Vec<&str> = if item["viewed"].as_bool() == Some(false) { vec!["360p"] } else { warm_rungs.iter().map(String::as_str).collect() };
                        todo.extend(rungs.into_iter().filter(|q| !info.is_some_and(|i| video::upscale_or_same(q, &i))));
                    }
                    for q in todo {
                        let dir = video::variant_dir(&app, id, q, &seed);
                        if ready.contains(&dir) {
                            continue;
                        }
                        if video::variant_ready(&dir) {
                            ready.insert(dir);
                            continue;
                        }
                        // Trimmed to make room: made again only when watched.
                        if video::evicted(&dir) {
                            ready.insert(dir);
                            continue;
                        }
                        if !warm_room() {
                            break 'pass "busy";
                        }
                        if !video::slot_available(&app) || video::someone_is_watching(&app, watch_idle.max(60)) {
                            break 'pass "busy";
                        }
                        let _ = video::ensure_hls_variant(&app, id, &item, q, HlsOpts { warmer: true, source_path: serve::source_path(&app, &item), start_segment: 0 }).await;
                        break 'pass "launched";
                    }
                }
                "batch_done"
            };
            let summary = (status == "launched").then(|| json!({ "event": "launched", "cursor": cursor }));
            app.telemetry.job_result("media_warmer", true, t0.elapsed().as_millis() as i64, summary);
            let pause = match status {
                "wrap" => 120,
                "busy" => 60,
                "launched" => 15,
                _ => 1,
            };
            tokio::time::sleep(secs(pause)).await;
        }
    });
}

// ---- cleanup / reaper ---------------------------------------------------------------------------------
async fn stale_cleanup(app: AppRef) -> Option<Value> {
    let primary = app.settings.uploads_dir.clone();
    let res = tokio::task::spawn_blocking(move || {
        let (mut removed, mut freed) = (0u64, 0u64);
        let sweep = |dir: String, pred: &dyn Fn(&str) -> bool| -> (u64, u64) {
            let (mut removed, mut freed) = (0u64, 0u64);
            if let Ok(rd) = std::fs::read_dir(&dir) {
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().to_string();
                    let p = e.path();
                    if p.is_file() && pred(&n) && age_secs(&p).is_some_and(|a| a > 3600) {
                        let s = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
                        if std::fs::remove_file(&p).is_ok() {
                            removed += 1;
                            freed += s;
                        }
                    }
                }
            }
            (removed, freed)
        };
        let (r, f) = sweep(format!("{primary}/_upload_tmp"), &|n| n.ends_with(".src") || n.ends_with(".out"));
        (removed, freed) = (removed + r, freed + f);
        for up in crate::storage::roots() {
        let (r, f) = sweep(format!("{up}/_video_cache"), &|n| n.ends_with(".pending") || (n.contains(".src.") && n.ends_with(".bin")) || (n.contains(".tmp.") && n.ends_with(".mp4")));
        (removed, freed) = (removed + r, freed + f);
        // Half-finished rebalance copies.
        if let Ok(rd) = std::fs::read_dir(format!("{up}/_hls_cache")) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().ends_with(".moving") && age_secs(&e.path()).is_some_and(|a| a > 3600) {
                    freed += dir_size(&e.path());
                    let _ = std::fs::remove_dir_all(e.path());
                    removed += 1;
                }
            }
        }
        if let Ok(rd) = std::fs::read_dir(format!("{up}/_hls_cache")) {
            for e in rd.flatten() {
                let n = e.file_name().to_string_lossy().to_string();
                let Some(variant) = n.strip_suffix(".pending") else { continue };
                let vdir = format!("{up}/_hls_cache/{variant}");
                if !age_secs(&e.path()).is_some_and(|a| a > 3600) {
                    continue;
                }
                if !video::variant_ready(&vdir) {
                    freed += dir_size(std::path::Path::new(&vdir));
                    let _ = std::fs::remove_dir_all(&vdir);
                    let _ = std::fs::remove_file(e.path());
                    removed += 1;
                } else if std::fs::remove_file(e.path()).is_ok() {
                    // A finished rendition's marker a restart left behind
                    // (running encodes re-stamp theirs every few minutes).
                    removed += 1;
                }
            }
        }
        }
        (removed, freed)
    })
    .await
    .unwrap_or((0, 0));
    (res.0 > 0).then(|| {
        println!("[nyxframe] stale transcode cleanup: removed {} item(s), freed {} bytes", res.0, res.1);
        json!({ "removed": res.0, "freed_bytes": res.1 })
    })
}

async fn reap_idle(app: AppRef) -> Option<Value> {
    // Every 5 minutes: viewing times to disk (video::flush_watch_marks).
    static LAST_FLUSH: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);
    let t = crate::util::now();
    if t - LAST_FLUSH.load(std::sync::atomic::Ordering::Relaxed) >= 300 {
        LAST_FLUSH.store(t, std::sync::atomic::Ordering::Relaxed);
        crate::util::blocking(video::flush_watch_marks);
    }
    // An upload was refused for room: trim now, not at the next half hour.
    if crate::storage::TRIM_WANTED.swap(false, std::sync::atomic::Ordering::Relaxed) {
        tokio::spawn(hls_trim(app.clone()));
    }
    let hls_roots = crate::storage::dirs("_hls_cache");
    let now = crate::util::now();
    let mut reaped = 0;
    let mut viewers: Option<bool> = None;
    let dirs: Vec<String> = crate::util::blocking(|| {
        let mut out = Vec::new();
        for root in &hls_roots {
            let Ok(rd) = std::fs::read_dir(root) else { continue };
            out.extend(rd.flatten().filter(|e| e.path().join(".pid").exists()).map(|e| e.path().to_string_lossy().to_string()));
        }
        Some(out)
    })?;
    let read_num = |p: String| crate::util::blocking(|| std::fs::read_to_string(p)).ok().and_then(|s| s.trim().chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect::<String>().parse::<f64>().ok());
    for dir in dirs {
        tokio::task::yield_now().await;
        let Some(pid) = read_num(format!("{dir}/.pid")).map(|p| p as i64) else { continue };
        if !video::ffmpeg_running(pid) || video::variant_ready(&dir) {
            continue;
        }
        // "original" is a stream copy: no GPU slot to free, and it is what
        // every player falls back to. Let it finish.
        if dir.contains("_original_") {
            continue;
        }
        let beat = video::heartbeat(&dir);
        let last = beat.map(|b| b.0);
        let warm = crate::util::blocking(|| std::path::Path::new(&format!("{dir}/.warm")).exists());
        let kill = if last.is_none() && warm {
            *viewers.get_or_insert_with(|| video::someone_is_watching(&app, 120))
        } else if let Some(l) = last {
            let just_launched = read_num(format!("{dir}.pending")).is_some_and(|t| now - (t as i64) < 90);
            let nearly_done = match (read_num(format!("{dir}/.expected_duration")), crate::util::blocking(|| std::fs::read_to_string(format!("{dir}/playlist.m3u8")))) {
                (Some(e), Ok(t)) if e > 0.0 => video::playlist_duration(&t) >= e * 0.8,
                _ => false,
            };
            // A hover preview or a quick look gets stopped fast to free the
            // GPU; someone who was really watching (paused, phone locked)
            // gets ten minutes before their rendition is stopped.
            let idle_limit = if beat.is_some_and(|b| b.1) { 600 } else { 25 };
            now - l > idle_limit && !just_launched && !nearly_done
        } else {
            false
        };
        if kill && video::ffmpeg_running(pid) {
            // SIGKILL, not SIGTERM: a terminated ffmpeg closes the segment it
            // was writing as a stub (video::kill_encoder).
            crate::util::blocking(|| video::kill_encoder(pid));
            reaped += 1;
        }
    }
    (reaped > 0).then(|| {
        println!("[nyxframe] hls idle reaper: stopped {reaped} abandoned transcode(s)");
        json!({ "reaped": reaped })
    })
}

// ---- storage sweeps -----------------------------------------------------------------------------------
async fn deleted_purge(app: AppRef) -> Option<Value> {
    let days = app.settings.deleted_media_retention_days.max(1);
    let rows = app.db.all("SELECT id, storage_path FROM media_items WHERE deleted_at IS NOT NULL AND deleted_at < now() - ($1 || ' days')::interval", &[days.to_string().into()]).await;
    let (mut rows_n, mut files, mut freed) = (0u64, 0u64, 0u64);
    let mut roots: Vec<String> = crate::storage::roots();
    roots.extend(mf::hot_root());
    for r in rows {
        let id = r.i("id").unwrap_or(0);
        if app.db.exec("DELETE FROM media_items WHERE id=$1 AND deleted_at IS NOT NULL", &[id.into()]).await.unwrap_or(0) == 0 {
            continue;
        }
        rows_n += 1;
        let Some(sp) = r.s("storage_path") else { continue };
        if app.db.opt("SELECT id FROM media_items WHERE storage_path=$1 LIMIT 1", &[sp.as_str().into()]).await.is_some() || sp.contains("..") {
            continue;
        }
        for root in &roots {
            let p = format!("{root}/{sp}");
            let s = mf::file_size(&p);
            if std::fs::remove_file(&p).is_ok() {
                files += 1;
                freed += s;
            }
        }
    }
    if rows_n == 0 {
        return None;
    }
    println!("[nyxframe] deleted-media purge: permanently removed {rows_n} post(s), {files} file(s), freed {freed} bytes");
    crate::routes::admin::audit(&app, None, "deleted_media_purge", "storage", None, Some(format!("removed={rows_n} files={files} bytes={freed}"))).await;
    Some(json!({ "removed_rows": rows_n, "removed_files": files, "freed_bytes": freed }))
}

async fn orphan_sweep(app: AppRef) -> Option<Value> {
    let rows = app.db.all("SELECT id, content_sha256, updated_at, created_at FROM media_items WHERE deleted_at IS NULL", &[]).await;
    let mut tkeys: HashMap<String, String> = HashMap::new();
    let mut okeys: HashMap<String, String> = HashMap::new();
    for r in &rows {
        let id = r.i("id").unwrap_or(0);
        tkeys.insert(id.to_string(), crate::auth::sha256_hex(&video::digest_seed(id, r))[..16].to_string());
        let oseed = r.s("updated_at").or(r.s("created_at")).unwrap_or_else(|| id.to_string());
        okeys.insert(id.to_string(), crate::auth::sha256_hex(&oseed)[..16].to_string());
    }
    let up = app.settings.uploads_dir.clone();
    let (removed, freed) = tokio::task::spawn_blocking(move || {
        let (mut removed, mut freed) = (0u64, 0u64);
        // "<id>_<quality>_<key>[.ext]" or "<id>_<key>[.ext]"
        let parse = |name: &str, quality_style: bool| -> Option<(String, String)> {
            let stem = name.rsplit_once('.').map(|(s, _)| s).unwrap_or(name);
            let parts: Vec<&str> = stem.split('_').collect();
            let (id, key) = if quality_style && parts.len() == 3 { (parts[0], parts[2]) } else if !quality_style && parts.len() == 2 { (parts[0], parts[1]) } else { return None };
            (id.chars().all(|c| c.is_ascii_digit()) && !id.is_empty() && key.chars().all(|c| c.is_ascii_hexdigit()) && !key.is_empty()).then(|| (id.to_string(), key.to_string()))
        };
        let mut sweep = |dir: &str, keys: &HashMap<String, String>, quality_style: bool, dirs: bool| {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() != dirs {
                    continue;
                }
                let name = e.file_name().to_string_lossy().to_string();
                let Some((id, key)) = parse(&name, quality_style) else { continue };
                if !age_secs(&p).is_some_and(|a| a > 86400) {
                    continue;
                }
                let purge = match keys.get(&id) {
                    None => true,
                    Some(k) => *k != key,
                };
                if purge {
                    let s = if dirs { dir_size(&p) } else { std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0) };
                    let ok = if dirs { std::fs::remove_dir_all(&p).is_ok() } else { std::fs::remove_file(&p).is_ok() };
                    if ok {
                        removed += 1;
                        freed += s;
                    }
                }
            }
        };
        let _ = &up;
        for root in crate::storage::roots() {
            sweep(&format!("{root}/_video_cache"), &tkeys, true, false);
            sweep(&format!("{root}/_hls_cache"), &tkeys, true, true);
            if let Ok(rd) = std::fs::read_dir(format!("{root}/_original_cache")) {
                for e in rd.flatten().filter(|e| e.path().is_dir()) {
                    sweep(&e.path().to_string_lossy(), &okeys, false, false);
                }
            }
        }
        (removed, freed)
    })
    .await
    .unwrap_or((0, 0));
    if removed == 0 {
        return None;
    }
    println!("[nyxframe] cache orphan sweep: removed {removed} item(s), freed {freed} bytes");
    crate::routes::admin::audit(&app, None, "cache_orphan_sweep", "storage", None, Some(format!("removed={removed} bytes={freed}"))).await;
    Some(json!({ "removed": removed, "freed_bytes": freed }))
}

/// Originals over the large-file size that live on another root move to
/// the large root (at most `budget` bytes a pass, keeping the large root
/// over the pool floor). Runs on a blocking thread with idle IO priority.
fn move_large_originals(space: &[(String, u64, u64)], budget: u64) -> (u64, u64) {
    let (threshold, Some(large)) = crate::storage::large() else { return (0, 0) };
    let Some(mut room) = space.iter().find(|(r, _, _)| *r == large).map(|(_, a, _)| a.saturating_sub(10 * 1024 * 1024 * 1024)) else { return (0, 0) };
    let (mut moved, mut bytes) = (0u64, 0u64);
    for (root, _, _) in space.iter().filter(|(r, _, _)| *r != large) {
        let Ok(shards) = std::fs::read_dir(format!("{root}/media")) else { continue };
        for shard in shards.flatten().filter(|e| e.path().is_dir()) {
            let Ok(files) = std::fs::read_dir(shard.path()) else { continue };
            for f in files.flatten() {
                let name = f.file_name().to_string_lossy().to_string();
                if name.contains(".tmp.") || name.ends_with(".moving") {
                    continue;
                }
                let Ok(meta) = f.metadata() else { continue };
                let size = meta.len();
                if !meta.is_file() || size <= threshold {
                    continue;
                }
                if bytes + size > budget || size > room {
                    return (moved, bytes);
                }
                let rel = format!("media/{}/{name}", shard.file_name().to_string_lossy());
                let dst = format!("{large}/{rel}");
                let src = f.path().to_string_lossy().to_string();
                if std::path::Path::new(&dst).exists() {
                    // Same content already there (files are named by sha256).
                    let _ = std::fs::remove_file(&src);
                    continue;
                }
                match crate::storage::move_file(&src, &dst) {
                    Ok(b) => {
                        println!("[nyxframe] storage: moved large original {rel} ({b} bytes) to {large}");
                        moved += 1;
                        bytes += b;
                        room = room.saturating_sub(b);
                    }
                    Err(e) => {
                        eprintln!("[nyxframe] storage: moving large original {rel}: {e}");
                        return (moved, bytes);
                    }
                }
            }
        }
    }
    (moved, bytes)
}

/// Storage pool balance (storage.rs): when a drive drops under LOW free,
/// move its least-recently-watched finished HLS renditions to the drive
/// with the most room until it is back over HIGH (max 30 GB per pass).
/// Renditions being written (.pid / .pending) or watched in the last
/// 10 minutes stay put. Originals over the large-file size that sit on
/// another drive move to the large root (storage::large); no other
/// originals move.
async fn rebalance(app: AppRef) -> Option<Value> {
    const LOW: f64 = 0.15;
    const HIGH: f64 = 0.20;
    const MAX_PASS: u64 = 30 * 1024 * 1024 * 1024;
    let _ = &app;
    let res = tokio::task::spawn_blocking(move || {
        crate::storage::invalidate();
        let space = crate::storage::space();
        if space.len() < 2 {
            return None;
        }
        crate::storage::idle_io(true);
        struct Restore;
        impl Drop for Restore {
            fn drop(&mut self) {
                crate::storage::idle_io(false);
            }
        }
        let _restore = Restore;
        let (mut moved, mut bytes) = (0u64, 0u64);
        let (big_moved, big_bytes) = move_large_originals(&space, MAX_PASS);
        for (src_root, avail, total) in &space {
            if *total == 0 || (*avail as f64) / (*total as f64) >= LOW {
                continue;
            }
            let need = ((*total as f64) * HIGH) as u64 - avail;
            let Some((dst_root, dst_avail, dst_total)) = space.iter().filter(|(r, _, _)| r != src_root).max_by_key(|(_, a, _)| *a).cloned() else { continue };
            // The destination must still be over HIGH after the move.
            // Moving onto a drive that ends up under LOW made the next pass
            // move everything back (30 GB each way, every 30 minutes, while
            // viewers waited on the same disks). When every drive is low
            // the HLS trim frees space instead.
            let budget = need.min(MAX_PASS).min(dst_avail.saturating_sub(((dst_total as f64) * HIGH) as u64));
            if budget < 1024 * 1024 * 1024 {
                continue;
            }
            let hls = format!("{src_root}/_hls_cache");
            let now = crate::util::now();
            let Ok(rd) = std::fs::read_dir(&hls) else { continue };
            let mut cands: Vec<(i64, String, String)> = rd
                .flatten()
                .filter(|e| e.path().is_dir())
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().to_string();
                    let p = e.path();
                    if name.ends_with(".moving") || p.join(".pid").exists() || std::path::Path::new(&format!("{}.pending", p.display())).exists() {
                        return None;
                    }
                    if !video::variant_ready(&p.to_string_lossy()) {
                        return None;
                    }
                    let watched = std::fs::read_to_string(p.join(".last_watched"))
                        .ok()
                        .and_then(|t| t.trim().chars().take_while(|c| c.is_ascii_digit()).take(10).collect::<String>().parse::<i64>().ok())
                        .or_else(|| std::fs::metadata(&p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64))
                        .unwrap_or(0);
                    (now - watched > 600).then(|| (watched, name, p.to_string_lossy().to_string()))
                })
                .collect();
            cands.sort();
            let mut done = 0u64;
            for (_, name, path) in cands {
                if done >= budget {
                    break;
                }
                // Viewers first: stop the pass while the disks are stalled
                // or someone is streaming; the next pass picks it up.
                if io_stalled() || video::watched_within(120) {
                    break;
                }
                let dst = format!("{dst_root}/_hls_cache/{name}");
                if std::path::Path::new(&dst).exists() {
                    // Already copied earlier: just drop this copy.
                    let s = dir_size(std::path::Path::new(&path));
                    if std::fs::remove_dir_all(&path).is_ok() {
                        done += s;
                    }
                    continue;
                }
                match crate::storage::move_dir(&path, &dst) {
                    Ok(b) => {
                        done += b;
                        moved += 1;
                    }
                    Err(e) => {
                        eprintln!("[nyxframe] storage rebalance: {name}: {e}");
                        break;
                    }
                }
            }
            bytes += done;
        }
        (moved > 0 || big_moved > 0).then_some((moved, bytes, big_moved, big_bytes))
    })
    .await
    .ok()
    .flatten()?;
    println!("[nyxframe] storage rebalance: moved {} rendition(s), {} bytes; {} large original(s), {} bytes", res.0, res.1, res.2, res.3);
    Some(json!({ "moved": res.0, "bytes": res.1, "large_originals": res.2, "large_original_bytes": res.3 }))
}

// ---- HEVC warmer -----------------------------------------------------------------------------------
/// Makes the HEVC rungs (video::HEVC_RUNGS) of the week's most watched
/// videos (3+ viewers in 7 days), one encode at a time, only while the GPU
/// is idle, nobody is watching, the drives have room and HEVC works here.
/// Apple players then stream those videos at ~60% of the bits.
fn start_hevc_warmer(app: &AppRef) {
    let app = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(secs(900)).await;
        let max_load = env_num("GALLERY_WARMER_MAX_LOAD", 4.0);
        loop {
            let launched = 'pass: {
                if !serve::hevc_enabled() || video::hevc_broken() || !video::vaapi_available(&app) {
                    break 'pass false;
                }
                if load1().is_some_and(|l| l > max_load) || video::active_slots(&app) > 0 || io_stalled() || !warm_room() || video::someone_is_watching(&app, 120) {
                    break 'pass false;
                }
                let rows = app
                    .db
                    .all(
                        "SELECT m.id, m.user_id, m.storage_path, m.mime_type, m.original_filename, m.file_size, m.media_kind, m.updated_at, m.created_at, m.content_sha256, m.video_codecs \
                         FROM media_items m JOIN (SELECT media_id, COUNT(*) AS n FROM media_views WHERE created_at > now() - interval '7 days' GROUP BY media_id HAVING COUNT(*) >= 3) v ON v.media_id = m.id \
                         WHERE m.media_kind='video' AND m.deleted_at IS NULL ORDER BY v.n DESC, m.id DESC LIMIT 40",
                        &[],
                    )
                    .await;
                for item in rows {
                    let id = item.i("id").unwrap_or(0);
                    let size = item.i("file_size").unwrap_or(0);
                    if size <= 0 || size > video::transcode_limit(&app) {
                        continue;
                    }
                    let info = video::source_info(&app, id, &item).await;
                    let seed = video::digest_seed(id, &item);
                    for base in video::HEVC_RUNGS {
                        if !info.is_some_and(|i| !video::upscale_or_same(base, &i) && video::hevc_dims_ok(base, &i)) {
                            continue;
                        }
                        let q = format!("{base}-hevc");
                        let dir = video::variant_dir(&app, id, &q, &seed);
                        if video::variant_ready(&dir) || video::evicted(&dir) {
                            continue;
                        }
                        let _ = video::ensure_hls_variant(&app, id, &item, &q, HlsOpts { warmer: true, source_path: serve::source_path(&app, &item), start_segment: 0 }).await;
                        break 'pass true;
                    }
                }
                false
            };
            tokio::time::sleep(secs(if launched { 120 } else { 600 })).await;
        }
    });
}

// ---- HLS cache trim --------------------------------------------------------------------------------
/// Room to encode ahead of viewers: the drive a new rendition lands on
/// (storage::pick_root, the most free bytes) keeps
/// `GALLERY_WARM_MIN_FREE_PCT` (default 14 = the trim floor + 6 points)
/// free. Before 2026-12-06 the warmer only stopped once *every* drive was
/// under the floor, while new renditions kept landing on the terabyte
/// store at 7% free: warmed renditions there only waited to be trimmed.
fn warm_room() -> bool {
    let min = env_num("GALLERY_WARM_MIN_FREE_PCT", 14.0) / 100.0;
    let root = crate::storage::pick_root();
    warm_room_in(&crate::storage::space(), &root, min)
}

fn warm_room_in(space: &[(String, u64, u64)], root: &str, min: f64) -> bool {
    space.iter().find(|(r, _, _)| r == root).is_some_and(|(_, a, t)| *t > 0 && (*a as f64) >= (*t as f64) * min)
}

/// Rebalancing (see [`rebalance`]) only moves onto a drive that stays over this.
const REBALANCE_HIGH: f64 = 0.20;

/// Bytes each drive must shed. A drive under `floor` free sheds down to
/// floor + 4 points when rebalancing can't relieve it (no other drive
/// could take that much and stay over `high`). Before 2026-12-06 this only
/// happened when *every* drive was low: the terabyte store sat at 7% free
/// (floor 8%) with nothing freeing it, because the other drive had room
/// in percent but not enough to take anything.
pub fn trim_needs(space: &[(String, u64, u64)], floor: f64, high: f64) -> HashMap<String, u64> {
    let mut need = HashMap::new();
    for (root, avail, total) in space {
        if *total == 0 || (*avail as f64) >= (*total as f64) * floor {
            continue;
        }
        let want = (((*total as f64) * (floor + 0.04)) as u64).saturating_sub(*avail);
        let movable = space.iter().filter(|(r, _, _)| r != root).any(|(_, a2, t2)| *t2 > 0 && (*a2 as f64) - (want as f64) >= (*t2 as f64) * high);
        if !movable {
            need.insert(root.clone(), want);
        }
    }
    need
}

/// Last trim pass: per-root HLS cache size and what was trimmed (Admin > Storage).
static HLS_USAGE: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);

pub fn hls_usage() -> Value {
    HLS_USAGE.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or(Value::Null)
}

/// Keeps the HLS cache inside its limits, least-recently-watched first:
/// * a drive under `GALLERY_HLS_MIN_FREE_PCT` free (default 8%) that
///   rebalancing can't relieve (every drive is low) sheds renditions until
///   it is back over the floor + 4 points;
/// * `GALLERY_HLS_CACHE_MAX_GB` (default 0 = no cap) caps the cache across
///   all drives (trimmed to 90% of it).
///
/// * a finished transcoded rung that is nearly as big as its whole source
///   (`GALLERY_HLS_FAT_RATIO`, default 0.9 of the source's bytes, 0 = off)
///   goes once it hasn't been watched for a day: it has fewer pixels than
///   the source at the same bitrate or more, so it costs the disk space of
///   the original and looks worse. These were encoded before rungs were
///   capped at the source's bitrate (`video::encode_rates`); made again on
///   demand, they come out at well under the source's size. Measured
///   2026-12-06: 104 such rungs, 11.8 GB (55 bigger than the source).
///
/// Renditions watched in the last 24 h, being written (a running ffmpeg's
/// .pid, a .pending under an hour old) or mid-move stay. A .pid whose ffmpeg
/// is gone (a restart killed it) no longer pins a rendition forever (two
/// stream copies from 2026-11-22 sat there 13 days). Trimmed ones are
/// remembered (video::mark_evicted) so the warmer doesn't re-encode them;
/// a viewer makes them again on demand.
async fn hls_trim(app: AppRef) -> Option<Value> {
    let fat_ratio = env_num("GALLERY_HLS_FAT_RATIO", 0.9);
    // Source sizes for the fat-rung check (only finished rungs use them).
    let sources: HashMap<i64, u64> = if fat_ratio > 0.0 {
        app.db
            .all("SELECT id, file_size FROM media_items WHERE media_kind='video' AND deleted_at IS NULL AND file_size > 0", &[])
            .await
            .iter()
            .filter_map(|r| Some((r.i("id")?, r.i("file_size")? as u64)))
            .collect()
    } else {
        HashMap::new()
    };
    let res = tokio::task::spawn_blocking(move || {
        let floor = env_num("GALLERY_HLS_MIN_FREE_PCT", 8.0) / 100.0;
        let cap = (env_num("GALLERY_HLS_CACHE_MAX_GB", 0.0) * 1024.0 * 1024.0 * 1024.0) as u64;
        let keep_recent = env_num("GALLERY_HLS_KEEP_WATCHED_HOURS", 24.0) as i64 * 3600;
        // Stream copies ("original") are byte-for-byte the source in TS
        // segments: remaking one is pure disk IO at ~50x playback speed, and
        // its plan is instant (`keyframe_backfill`). So they don't wait for
        // the disk to fill: gone a few hours after the last view, leaving
        // the room to transcoded rungs, which cost real encoder time.
        let keep_copies = env_num("GALLERY_HLS_KEEP_COPY_HOURS", 6.0) as i64 * 3600;
        crate::storage::invalidate();
        let space = crate::storage::space();
        let now = crate::util::now();
        // (last watched, root, name, path, size)
        let mut all: Vec<(i64, String, String, String, u64)> = Vec::new();
        let mut per_root: HashMap<String, u64> = HashMap::new();
        let (mut copies, mut copies_freed) = (Vec::<String>::new(), 0u64);
        let mut fat = 0usize;
        for (root, _, _) in &space {
            let Ok(rd) = std::fs::read_dir(format!("{root}/_hls_cache")) else { continue };
            for e in rd.flatten() {
                if !e.file_type().is_ok_and(|t| t.is_dir()) {
                    continue;
                }
                let name = e.file_name().to_string_lossy().to_string();
                let p = e.path();
                let size = dir_size(&p);
                *per_root.entry(root.clone()).or_default() += size;
                if name.ends_with(".moving") || rendition_busy(&p, now) {
                    continue;
                }
                let watched = std::fs::read_to_string(p.join(".last_watched"))
                    .ok()
                    .and_then(|t| t.trim().chars().take_while(|c| c.is_ascii_digit()).take(10).collect::<String>().parse::<i64>().ok())
                    .or_else(|| std::fs::metadata(&p).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64))
                    .unwrap_or(0);
                let copy = name.split('_').nth(1) == Some("original");
                if copy && now - watched >= keep_copies {
                    if std::fs::remove_dir_all(&p).is_ok() {
                        if let Some(v) = per_root.get_mut(root) {
                            *v = v.saturating_sub(size);
                        }
                        copies_freed += size;
                        copies.push(name);
                    }
                    continue;
                }
                if now - watched < keep_recent {
                    continue;
                }
                if fat_rung(&name, size, &sources, fat_ratio) && video::variant_ready(&p.to_string_lossy()) && std::fs::remove_dir_all(&p).is_ok() {
                    if let Some(v) = per_root.get_mut(root) {
                        *v = v.saturating_sub(size);
                    }
                    copies_freed += size;
                    copies.push(name);
                    fat += 1;
                    continue;
                }
                all.push((watched, root.clone(), name, p.to_string_lossy().to_string(), size));
            }
        }
        all.sort_by_key(|c| c.0);
        let total: u64 = per_root.values().sum();
        // Free space as it is after the copies went.
        let space = if copies_freed > 0 {
            crate::storage::invalidate();
            crate::storage::space()
        } else {
            space
        };
        // Bytes each root must free.
        let mut need = trim_needs(&space, floor, REBALANCE_HIGH);
        let mut over_cap = if cap > 0 && total > cap { total - cap * 9 / 10 } else { 0 };
        // The copies already went: they count towards what each root needed.
        let (mut trimmed, mut freed) = (copies, copies_freed);
        for (_, root, name, path, size) in all {
            let root_need = need.get(&root).copied().unwrap_or(0);
            if root_need == 0 && over_cap == 0 {
                if need.values().all(|n| *n == 0) {
                    break;
                }
                continue;
            }
            if std::fs::remove_dir_all(&path).is_err() {
                continue;
            }
            if let Some(n) = need.get_mut(&root) {
                *n = n.saturating_sub(size);
            }
            over_cap = over_cap.saturating_sub(size);
            freed += size;
            if let Some(v) = per_root.get_mut(&root) {
                *v = v.saturating_sub(size);
            }
            trimmed.push(name);
        }
        video::mark_evicted(&trimmed);
        crate::storage::invalidate();
        let roots: Vec<Value> = crate::storage::space().into_iter().map(|(r, a, t)| json!({ "root": r, "available": a, "total": t, "hls_bytes": per_root.get(&r).copied().unwrap_or(0) })).collect();
        let usage = json!({ "measured_at": now, "roots": roots, "hls_total_bytes": per_root.values().sum::<u64>(), "trimmed": trimmed.len(), "fat_trimmed": fat, "freed_bytes": freed, "cap_bytes": cap, "floor_pct": floor * 100.0 });
        *HLS_USAGE.lock().unwrap_or_else(|e| e.into_inner()) = Some(usage);
        (!trimmed.is_empty()).then_some((trimmed.len(), freed))
    })
    .await
    .ok()
    .flatten()?;
    println!("[nyxframe] hls cache trim: removed {} rendition(s), {} bytes", res.0, res.1);
    Some(json!({ "trimmed": res.0, "freed_bytes": res.1 }))
}

/// A rendition something is still writing: its ffmpeg is running, or it was
/// started (`.pending`) less than an hour ago. Markers left by a run a
/// restart cut off don't count.
fn rendition_busy(dir: &std::path::Path, now: i64) -> bool {
    let pid = std::fs::read_to_string(dir.join(".pid")).ok().and_then(|t| t.trim().parse::<i64>().ok());
    if pid.is_some_and(video::ffmpeg_running) {
        return true;
    }
    let pending = std::path::PathBuf::from(format!("{}.pending", dir.display()));
    std::fs::metadata(&pending).ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).is_some_and(|t| now - (t.as_secs() as i64) < 3600)
}

/// A transcoded rung (`<id>_<quality>_<seed>`, not the stream copy) whose
/// bytes are at least `ratio` of its source's.
fn fat_rung(name: &str, bytes: u64, sources: &HashMap<i64, u64>, ratio: f64) -> bool {
    let mut parts = name.split('_');
    let (Some(id), Some(quality)) = (parts.next().and_then(|i| i.parse::<i64>().ok()), parts.next()) else { return false };
    if ratio <= 0.0 || quality == "original" || parts.next().is_none() {
        return false;
    }
    sources.get(&id).is_some_and(|src| *src > 0 && bytes as f64 >= *src as f64 * ratio)
}

/// Batch / collection zips a crash or dropped request left behind.
async fn zip_sweep(_app: AppRef) -> Option<Value> {
    let n = crate::util::blocking(crate::serve::sweep_stale_zips);
    (n > 0).then(|| json!({ "removed": n }))
}

async fn expiry_sweep(app: AppRef) -> Option<Value> {
    let rows = app.db.all("UPDATE media_items SET deleted_at=now(), visibility='private' WHERE expires_at IS NOT NULL AND expires_at <= now() AND deleted_at IS NULL RETURNING id", &[]).await;
    (!rows.is_empty()).then(|| {
        println!("[nyxframe] media expiry sweep: expired {} post(s)", rows.len());
        json!({ "expired": rows.len() })
    })
}

// ---- one-shot backfills ----------------------------------------------------------------------------
fn start_thumb_backfill(app: &AppRef) {
    let app = app.clone();
    tokio::spawn(async move {
        let rows = app.db.all("SELECT id, updated_at, created_at, mime_type, original_filename, storage_path, youtube_video_id FROM media_items WHERE media_kind = 'video' AND deleted_at IS NULL ORDER BY id", &[]).await;
        let (mut queued, mut skipped) = (0, 0);
        for r in &rows {
            let id = r.i("id").unwrap_or(0);
            let cached = mf::exists(&format!("{}/_thumb_cache/{}/{id}_520.webp", app.settings.uploads_dir, video::shard(id)));
            if cached || serve::video_master(&app, id).is_some() {
                skipped += 1;
                continue;
            }
            serve::prewarm_video_thumb(&app, id, r).await;
            queued += 1;
            tokio::time::sleep(secs(4)).await;
        }
        println!("[nyxframe] thumb_backfill_sweep: done -- queued {queued}, already cached {skipped}, total {}", rows.len());
    });
}

fn start_codec_backfill(app: &AppRef) {
    let app = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(secs(60)).await;
        let rows = app.db.all("SELECT id, storage_path FROM media_items WHERE media_kind='video' AND video_codecs IS NULL AND deleted_at IS NULL ORDER BY id DESC LIMIT 500", &[]).await;
        let n = rows.len();
        for r in rows {
            let path = r.s("storage_path").and_then(|sp| mf::legacy_upload_path(&app.settings.uploads_dir, &sp));
            let codecs = match path {
                Some(p) => video::probe_codecs(&p).await,
                None => None,
            };
            let _ = app.db.exec("UPDATE media_items SET video_codecs=$1 WHERE id=$2", &[codecs.unwrap_or_else(|| "unknown".into()).into(), r.i("id").unwrap_or(0).into()]).await;
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        if n > 0 {
            println!("[nyxframe] video codec backfill: probed {n} videos");
        }
    });
}

/// A video's first view waits on an ffprobe of its source (the HLS master's
/// ladder and labels), which on the USB disks can take many seconds. This
/// probes the rest ahead of time, most viewed first, a few per pass while
/// nobody is streaming and the disks are calm.
async fn source_info_backfill(app: AppRef) -> Option<Value> {
    const PER_PASS: usize = 20;
    let rows = app
        .db
        .all(
            "SELECT id, user_id, media_kind, mime_type, original_filename, storage_path, file_size, created_at, updated_at, visibility, is_adult, deleted_at, content_sha256 \
             FROM media_items WHERE media_kind='video' AND deleted_at IS NULL ORDER BY views DESC NULLS LAST, id DESC",
            &[],
        )
        .await;
    let mut probed = 0;
    for r in rows {
        let id = r.i("id").unwrap_or(0);
        let known = video::source_info_known(&app, id, &r).await;
        if known && video::source_info(&app, id, &r).await.is_some_and(|i| i.fps != 0.0 && i.avc != 0) {
            continue;
        }
        if probed >= PER_PASS || io_stalled() || video::watched_within(120) {
            break;
        }
        if known {
            // Older files: the frame rate and/or the codecs (the master's
            // CODECS for the stream copy, 2026-12-06) are missing.
            if !video::ensure_source_fps(&app, id, &r).await {
                continue;
            }
        } else {
            video::source_info(&app, id, &r).await;
        }
        probed += 1;
        tokio::time::sleep(secs(2)).await;
    }
    (probed > 0).then(|| json!({ "probed": probed }))
}

/// Apple TV showed long or old videos as "live": their stream copy needs a
/// keyframe scan of the whole source before its full VOD playlist exists,
/// and until then players got the growing one. This scans every video once
/// ahead of time (newest and most viewed first), a few per pass, only while
/// nobody is streaming and the disks are calm (ffprobe at idle IO priority).
async fn keyframe_backfill(app: AppRef) -> Option<Value> {
    const PER_PASS: usize = 6;
    let rows = app
        .db
        .all(
            "SELECT id, user_id, media_kind, mime_type, original_filename, storage_path, file_size, created_at, updated_at, visibility, is_adult, deleted_at, content_sha256 \
             FROM media_items WHERE media_kind='video' AND deleted_at IS NULL ORDER BY views DESC NULLS LAST, id DESC",
            &[],
        )
        .await;
    // The sync-sample check (mp4sync) reads only the moov and one small
    // piece of each keyframe, so many more of those fit in a pass.
    const SYNC_PER_PASS: usize = 60;
    let (mut scanned, mut synced) = (0, 0);
    for r in rows {
        let id = r.i("id").unwrap_or(0);
        let sync_known = video::sync_known(&app, id, &r);
        if sync_known && video::source_cuts_known(&app, id, &r) {
            continue;
        }
        if io_stalled() || video::watched_within(120) {
            break;
        }
        if !sync_known {
            if synced >= SYNC_PER_PASS {
                break;
            }
            if video::ensure_sync(&app, id, &r).await {
                synced += 1;
            }
        }
        if video::source_cuts_known(&app, id, &r) || scanned >= PER_PASS {
            continue;
        }
        if video::ensure_source_cuts(&app, id, &r).await {
            scanned += 1;
            tokio::time::sleep(secs(3)).await;
        }
    }
    (scanned + synced > 0).then(|| json!({ "scanned": scanned, "sync_checked": synced }))
}

/// Posts with no tags at all get the automatic ones (autotag.rs) from their
/// title, description, file name, categories and subcategories. Posts that
/// have any tag are never touched; one with nothing to find stays empty.
async fn autotag_backfill(app: AppRef) -> Option<Value> {
    let rows = app
        .db
        .all(
            "SELECT m.id, m.title, COALESCE(m.description, '') AS description, COALESCE(m.original_filename, '') AS fname, \
               COALESCE((SELECT string_agg(c.name, E'\\x1f' ORDER BY (c.id = m.category_id) DESC, c.name) FROM categories c \
                 WHERE c.id = m.category_id OR c.id IN (SELECT category_id FROM media_item_categories WHERE media_id = m.id)), '') AS cats, \
               COALESCE((SELECT string_agg(s.name, E'\\x1f' ORDER BY (s.id = m.subcategory_id) DESC, s.name) FROM subcategories s \
                 WHERE s.id = m.subcategory_id OR s.id IN (SELECT subcategory_id FROM media_item_subcategories WHERE media_id = m.id)), '') AS subs \
             FROM media_items m WHERE m.deleted_at IS NULL AND (m.tags IS NULL OR m.tags IN ('', '[]')) ORDER BY m.id DESC LIMIT 2000",
            &[],
        )
        .await;
    if rows.is_empty() {
        return None;
    }
    let learned = crate::autotag::learned(&app).await;
    let max = app.settings.max_tags_per_upload.max(1) as usize;
    let split = |v: Option<String>| -> Vec<String> { v.unwrap_or_default().split('\u{1f}').filter(|s| !s.is_empty()).map(str::to_string).collect() };
    let (mut tagged, mut nothing) = (0, 0);
    for r in &rows {
        let (cats, subs) = (split(r.s("cats")), split(r.s("subs")));
        let (title, desc, fname) = (r.s("title").unwrap_or_default(), r.s("description").unwrap_or_default(), r.s("fname").unwrap_or_default());
        let auto = crate::autotag::generate(&crate::autotag::Input { title: &title, description: &desc, filename: &fname, categories: &cats, subcategories: &subs, ..Default::default() }, &learned, max);
        let tags = crate::autotag::merge(&[], &auto, &[], max, app.settings.max_tag_length);
        if tags.is_empty() {
            nothing += 1;
            continue;
        }
        let id = r.i("id").unwrap_or(0);
        if app.db.exec("UPDATE media_items SET tags=$2 WHERE id=$1 AND (tags IS NULL OR tags IN ('', '[]'))", &[id.into(), json!(tags).to_string().into()]).await.is_ok() {
            tagged += 1;
        }
    }
    if tagged > 0 {
        println!("[nyxframe] autotag backfill: tagged {tagged} post(s), {nothing} with nothing to tag");
    }
    Some(json!({ "tagged": tagged, "nothing_found": nothing }))
}

// ---- weekly digest ----------------------------------------------------------------------------------
async fn digest(app: AppRef) -> Option<Value> {
    use chrono::Datelike;
    let now = chrono::Utc::now();
    let wday = now.weekday().number_from_sunday() as i64;
    if wday != app.settings.digest_send_weekday || (now.format("%H").to_string().parse::<i64>().unwrap_or(0)) < app.settings.digest_send_hour {
        return None;
    }
    let monday = now.date_naive() - chrono::Duration::days(now.weekday().num_days_from_monday() as i64);
    let week = monday.format("%Y-%m-%d").to_string();
    let rows = app.db.all("SELECT id, user_settings FROM users WHERE user_settings::jsonb->>'discord_webhook_url' IS NOT NULL AND user_settings::jsonb->>'discord_webhook_url' != ''", &[]).await;
    let mut sent = 0;
    for r in rows {
        let settings = crate::util::json_obj(r.get("user_settings"));
        let Some(url) = settings["discord_webhook_url"].as_str().filter(|u| crate::discord::webhook_valid(u)).map(str::to_string) else { continue };
        let uid = r.i("id").unwrap_or(0);
        if app.db.opt("INSERT INTO digest_sends (user_id, week_start) VALUES ($1, $2::text::date) ON CONFLICT DO NOTHING RETURNING user_id", &[uid.into(), week.as_str().into()]).await.is_none() {
            continue;
        }
        let Ok(stats) = crate::routes::browse::creator_stats_for(&app, uid, &app.settings.public_origin).await else { continue };
        let tv = stats["totals"]["total_views"].as_i64().unwrap_or(0);
        let top = stats["top_posts"].as_array().cloned().unwrap_or_default();
        if tv == 0 && top.is_empty() {
            continue;
        }
        let fields: Vec<Value> = top
            .iter()
            .take(3)
            .map(|p| json!({ "name": p.s("title").filter(|t| !t.is_empty()).unwrap_or_else(|| "Untitled".into()), "value": format!("{} views · {} likes", p.i("views").unwrap_or(0), p.i("like_count").unwrap_or(0)) }))
            .collect();
        let t = &stats["totals"];
        crate::discord::webhook_send(
            &app,
            &url,
            json!([{ "title": "Your weekly gallery stats", "description": format!("Total views: {}\nTotal likes: {}\nTotal saves: {}", tv, t["total_likes"], t["total_saves"]), "fields": fields, "color": 0x37c9a7 }]),
        );
        sent += 1;
    }
    (sent > 0).then(|| json!({ "sent": sent }))
}

pub fn start(app: &AppRef) {
    let s = app.settings.clone();
    app.telemetry.start_pruner(s.telemetry_retention_days);
    spawn_loop(app, "weekly_digest", 30, 21600, digest);
    spawn_loop(app, "external_comments", 90, 900, crate::external_comments::sweep);
    // yt-dlp on the newest nightly; the YouTube cookies tested every 6 h.
    crate::ytdlp::init(&s.uploads_dir);
    // A JS runtime yt-dlp accepts, found (or fetched) right away: playlist
    // downloads wait for it instead of failing (jsruntime.rs).
    {
        let app = app.clone();
        tokio::spawn(async move {
            crate::jsruntime::ensure(&app).await;
        });
    }
    spawn_loop(app, "ytdlp_update", 45, crate::ytdlp::CHECK_EVERY_SECS, crate::ytdlp::sweep);
    spawn_loop(app, "youtube_cookie_check", 900, 21600, crate::ytdlp::cookie_check);
    // The private downloader: finished downloads from before a restart,
    // then hourly removal of files older than a day.
    crate::downloader::init();
    spawn_loop(app, "downloader_cleanup", 600, 3600, crate::downloader::sweep);
    spawn_loop(app, "end_cards", 300, 600, crate::endcards::sweep);
    spawn_loop(app, "playlist_imports", 120, 120, crate::playlists::sweep);
    spawn_loop(app, "playlist_digest", 900, 21600, crate::playlists::digest_sweep);
    spawn_loop(app, "presence_prune", 300, 300, crate::upload_more::presence_prune);
    spawn_loop(app, "rates_upgrade", 900, 1800, crate::video::rates_upgrade);
    // YouTube push notices (WebSub) for followed channels, renewed before they lapse.
    spawn_loop(app, "websub_renew", 180, 21600, crate::websub::renew);
    // Imported videos re-encoded to ~2/3 of their size when they look the same (2026-12-08).
    spawn_loop(app, "squeeze", 600, 600, crate::squeeze::sweep);
    // Older pictures lose their GPS/camera metadata (metastrip.rs), 200 a pass.
    spawn_loop(app, "metadata_strip", 420, 300, crate::metastrip::sweep);
    // Puts series (playlist imports, "Part 1/2/3" posts) back in order.
    spawn_loop(app, "order_keeper", 45, 600, crate::tidy::sweep);
    // Nocturne: colour palettes from cached thumbnails; old clip files.
    spawn_loop(app, "palette_backfill", 240, 900, crate::nocturne::palette::sweep);
    spawn_loop(app, "clip_cleanup", 600, 1800, crate::nocturne::clips::sweep);
    if s.media_warmer_enabled {
        start_media_warmer(app);
        start_hevc_warmer(app);
    }
    if s.transcode_cleanup_enabled {
        spawn_loop(app, "stale_transcode_cleanup", 60, 1800, stale_cleanup);
    }
    if std::env::var("GALLERY_ENABLE_HLS_IDLE_REAPER").map(|v| matches!(v.to_lowercase().as_str(), "true" | "1" | "yes")).unwrap_or(true) {
        spawn_loop(app, "hls_idle_reaper", 10, 10, reap_idle);
    }
    if s.deleted_media_purge_enabled {
        spawn_loop(app, "deleted_media_purge", 300, 21600, deleted_purge);
    }
    if s.cache_orphan_sweep_enabled {
        spawn_loop(app, "cache_orphan_sweep", 600, 21600, orphan_sweep);
    }
    if !s.extra_roots.is_empty() {
        spawn_loop(app, "storage_rebalance", 300, 1800, rebalance);
    }
    // Background music: tracks still in the database move out to files.
    spawn_loop(app, "music_migrate", 40, 1800, crate::music::migrate);
    // Local AI (localai.rs): captions + transcripts, CLIP embeddings.
    spawn_loop(app, "auto_captions", 1200, 120, crate::localai::captions_sweep);
    spawn_loop(app, "clip_embeddings", 300, 900, crate::localai::embed_sweep);
    // Watching (watch/): one niced audio decode per video feeds loudness,
    // silences (smart speed) and the fingerprint (skip intro/credits);
    // lengths for the Browse filter; auto chapters; premieres opening.
    spawn_loop(app, "audio_scan", 300, 15, crate::watch::audio::sweep);
    spawn_loop(app, "duration_backfill", 240, 300, crate::watch::audio::duration_backfill);
    spawn_loop(app, "auto_chapters", 900, 90, crate::watch::chapters::sweep);
    spawn_loop(app, "premieres", 20, 20, crate::watch::premieres::sweep);
    // After the first rebalance: keeps the HLS cache under its floor / cap.
    spawn_loop(app, "hls_cache_trim", 420, 1800, hls_trim);
    spawn_loop(app, "zip_sweep", 60, 1800, zip_sweep);
    // Channel stats and upload calendars (channel/stats.rs), for channels that show them.
    if !crate::upgrades::off("channel_stats") {
        spawn_loop(app, "channel_stats", 900, 3600, crate::channel::stats::sweep);
    }
    // Daily notification summaries for people on "digest" (talk/prefs.rs).
    spawn_loop(app, "push_digest", 600, 900, crate::talk::prefs::digest_sweep);
    // Checks every file on every drive against the database (cleanup.rs).
    if std::env::var("GALLERY_STORAGE_DOCTOR").map(|v| !matches!(v.to_lowercase().as_str(), "false" | "0" | "no")).unwrap_or(true) {
        spawn_loop(app, "storage_doctor", 1800, 21600, crate::cleanup::scheduled);
    }
    if s.media_expiry_sweep_enabled {
        spawn_loop(app, "media_expiry_sweep", 20, 300, expiry_sweep);
    }
    if s.thumb_backfill_sweep_enabled {
        start_thumb_backfill(app);
    }
    if std::env::var("GALLERY_ENABLE_IMAGE_WARMER").map(|v| matches!(v.to_lowercase().as_str(), "true" | "1" | "yes")).unwrap_or(true) {
        start_image_warmer(app);
    }
    start_codec_backfill(app);
    spawn_loop(app, "source_info_backfill", 600, 600, source_info_backfill);
    spawn_loop(app, "keyframe_backfill", 900, 300, keyframe_backfill);
    spawn_loop(app, "autotag_backfill", 120, 6 * 3600, autotag_backfill);
    // Upload job recovery, staging prune and the hot-tier mover.
    let a = app.clone();
    tokio::spawn(async move {
        tokio::time::sleep(secs(5)).await;
        loop {
            crate::upload::recover_jobs(&a).await;
            crate::upload::prune(&a).await;
            tokio::time::sleep(secs(60)).await;
        }
    });
    if !s.hot_dir.is_empty() {
        let a = app.clone();
        tokio::spawn(async move {
            tokio::time::sleep(secs(120)).await;
            loop {
                let n = crate::upload::hot_tier_pass(&a).await;
                if n > 0 {
                    println!("[nyxframe] hot tier: moved {n} originals to the uploads drive");
                }
                tokio::time::sleep(secs(600)).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heavy_sweeps_wait_for_a_quiet_host_but_not_forever() {
        assert!(!super::defer_for_load(Some(0.5), 0.85, 0));
        assert!(super::defer_for_load(Some(0.9), 0.85, 0));
        assert!(super::defer_for_load(Some(2.0), 0.85, super::MAX_LOAD_DEFER_SECS - 60));
        assert!(!super::defer_for_load(Some(2.0), 0.85, super::MAX_LOAD_DEFER_SECS));
        assert!(!super::defer_for_load(None, 0.85, 0));
        assert!(!super::defer_for_load(Some(5.0), 0.0, 0));
        assert!(super::load_per_cpu().is_some_and(|l| l >= 0.0));
    }

    #[test]
    fn warm_rungs_default_and_override() {
        assert_eq!(warm_rungs(None), vec!["360p", "720p"]);
        assert_eq!(warm_rungs(Some("")), vec!["360p", "720p"]);
        // Retired rungs (1080p) are dropped like unknown ones.
        assert_eq!(warm_rungs(Some("1080p, 720p,bogus, 144p")), vec!["720p", "144p"]);
        assert_eq!(warm_rungs(Some("bogus")), vec!["360p", "720p"]);
    }

    #[test]
    fn low_drives_shed_when_nothing_can_take_it() {
        const G: u64 = 1 << 30;
        // 2026-12-06: the terabyte store under the 8% floor, the SSD at 17%:
        // the SSD can't take 32 GB and stay over 20%, so the store sheds.
        let sp = vec![("/fast".to_string(), 39 * G, 234 * G), ("/tera".to_string(), 50 * G, 688 * G)];
        let n = trim_needs(&sp, 0.08, 0.20);
        assert_eq!(n.len(), 1);
        let want = n["/tera"];
        assert!(want > 32 * G && want < 33 * G, "{want}");
        // A roomy other drive: rebalancing moves things there instead.
        let sp = vec![("/fast".to_string(), 150 * G, 234 * G), ("/tera".to_string(), 50 * G, 688 * G)];
        assert!(trim_needs(&sp, 0.08, 0.20).is_empty());
        // One drive alone sheds; drives over the floor never do.
        assert!(trim_needs(&[("/a".into(), 5 * G, 100 * G)], 0.08, 0.20)["/a"].abs_diff(7 * G) < 1024);
        assert!(trim_needs(&[("/a".into(), 9 * G, 100 * G)], 0.08, 0.20).is_empty());
    }

    #[test]
    fn warming_needs_room_where_renditions_land() {
        const G: u64 = 1 << 30;
        let sp = vec![("/fast".to_string(), 39 * G, 234 * G), ("/tera".to_string(), 50 * G, 688 * G)];
        assert!(!warm_room_in(&sp, "/tera", 0.14));
        assert!(warm_room_in(&sp, "/fast", 0.14));
        assert!(!warm_room_in(&sp, "/gone", 0.14));
    }

    #[test]
    fn fat_rungs() {
        let src: HashMap<i64, u64> = [(10, 1000), (11, 0)].into_iter().collect();
        assert!(fat_rung("10_720p_abc", 950, &src, 0.9));
        assert!(fat_rung("10_480p-hevc_abc", 1200, &src, 0.9));
        assert!(!fat_rung("10_720p_abc", 899, &src, 0.9), "under the ratio");
        assert!(!fat_rung("10_original_abc", 5000, &src, 0.9), "stream copies have their own rule");
        assert!(!fat_rung("10_720p_abc", 5000, &src, 0.0), "0 turns it off");
        assert!(!fat_rung("11_720p_abc", 5000, &src, 0.9), "unknown source size");
        assert!(!fat_rung("12_720p_abc", 5000, &src, 0.9), "no such post");
        assert!(!fat_rung("10_720p", 5000, &src, 0.9), "not a rendition name");
        assert!(!fat_rung("x_720p_abc", 5000, &src, 0.9));
    }

    #[test]
    fn stale_markers_dont_pin() {
        let base = std::env::temp_dir().join(format!("nyx-busy-{}", std::process::id()));
        let dir = base.join("5_720p_k");
        std::fs::create_dir_all(&dir).unwrap();
        let now = crate::util::now();
        assert!(!rendition_busy(&dir, now));
        // A .pid of a process that isn't ffmpeg (this test) or is gone.
        std::fs::write(dir.join(".pid"), std::process::id().to_string()).unwrap();
        assert!(!rendition_busy(&dir, now));
        std::fs::write(dir.join(".pid"), "999999999").unwrap();
        assert!(!rendition_busy(&dir, now));
        // A fresh .pending counts, an old one doesn't.
        let pending = base.join("5_720p_k.pending");
        std::fs::write(&pending, now.to_string()).unwrap();
        assert!(rendition_busy(&dir, now));
        assert!(!rendition_busy(&dir, now + 2 * 3600));
        let _ = std::fs::remove_dir_all(&base);
    }
}
