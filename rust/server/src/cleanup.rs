//! Storage doctor: one pass that checks every file Nyxframe keeps, on
//! every pool root, against the database, fixes what is safe to fix and
//! reports the rest.
//!
//! | check                 | what it finds                                              | fix                       |
//! |-----------------------|------------------------------------------------------------|---------------------------|
//! | `leftovers`           | half-written / abandoned temp files anywhere (`*.tmp.*`,    | delete (after 24 h)       |
//! |                       | `*.moving`, `*.part`, `.ytdl`, `.part-FragN`, `faststart_*`, |                           |
//! |                       | `_playlist_downloads`, `_upload_tmp`, `nyx-*` in /tmp)       |                           |
//! | `orphan_originals`    | `media/` + `custom_thumbs/` files no post points at         | quarantine (after 7 days) |
//! | `quarantine`          | quarantined files: restored if a post points at them again, | restore / delete (30 days)|
//! |                       | else deleted 30 days after they were quarantined            |                           |
//! | `duplicate_originals` | the same original on two drives                             | keep one (big -> large root) |
//! | `missing_originals`   | posts whose original / custom thumbnail is on no drive      | report only               |
//! | `cache_orphans`       | thumb / preview / extras / watermark / comment / avatar     | delete (after 24 h)       |
//! |                       | caches of posts or users that no longer exist               |                           |
//! | `original_cache`      | `_original_cache` copies (made for originals that once      | delete when byte-for-byte |
//! |                       | lived in the database) of originals now on the same drive,  | the same as the original, |
//! |                       | and copies no reader accepts (size differs from the post's) | or never read             |
//! | `dead_renditions`     | HLS renditions never finished and idle for 7 days           | delete                    |
//! | `truncated_renditions`| renditions marked finished that play shorter than the video | rewrite the playlist, or  |
//! |                       | (partial playlist served, missing tail, cut-off segments)   | reopen / remove (remade)  |
//! | `duplicate_renditions`| the same rendition on two drives                            | keep the finished one     |
//! | `stale_slots`         | GPU / remux slot claims nobody has renewed for an hour      | delete                    |
//! | `empty_dirs`          | empty shard folders                                         | delete (after 24 h)       |
//!
//! Originals are never deleted straight away: an unreferenced one is
//! moved to `<root>/_quarantine/<same path>` on its own drive and only
//! deleted 30 days later. If the database read fails or looks wrong
//! (no posts, or "orphans" well beyond what is normal) nothing that
//! touches originals runs and the report says why.
//!
//! Runs every 6 h (jobs.rs `storage_doctor`), from the admin Storage tab
//! (`POST /api/admin/cleanup/run`, optional dry run) and from the CLI:
//! `nyxframe cleanup [--dry-run]`.

use crate::app::App;
use crate::db::J;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

const DAY: u64 = 86_400;
/// Temp files and cache orphans younger than this are left alone.
const LEFTOVER_AGE: u64 = DAY;
/// Unreferenced originals must be at least this old before quarantine
/// (an upload in flight writes the file before its row).
const ORPHAN_AGE: u64 = 7 * DAY;
/// Quarantined originals are deleted after this.
const QUARANTINE_KEEP: u64 = 30 * DAY;
/// Unfinished renditions idle this long are dead.
const DEAD_RENDITION_AGE: u64 = 7 * DAY;
/// A slot claim not renewed for this long is dead (running encodes renew
/// every 5 min, see video::wait_keepalive).
const STALE_SLOT_SECS: i64 = 3600;
/// Most samples kept per check in the report.
const SAMPLES: usize = 20;
/// Originals sanity cap: more "orphans" than this share of referenced
/// files means the database snapshot is suspect, so nothing is moved.
const ORPHAN_SHARE_CAP: f64 = 0.05;
/// Original-bytes cache files younger than this may still be being written.
const ORIGINAL_CACHE_MIN_AGE: u64 = 3600;

static RUNNING: AtomicBool = AtomicBool::new(false);
static LAST: Mutex<Option<Value>> = Mutex::new(None);

// ---- report ----------------------------------------------------------------------------------------
#[derive(Default, Clone)]
struct Check {
    found: u64,
    fixed: u64,
    bytes: u64,
    /// Bytes actually deleted (quarantine moves free nothing yet).
    freed: u64,
    notes: Vec<String>,
    samples: Vec<String>,
}

#[derive(Default)]
pub struct Report {
    checks: Vec<(&'static str, &'static str, Check)>,
}

impl Report {
    fn check(&mut self, key: &'static str, label: &'static str) -> &mut Check {
        if let Some(i) = self.checks.iter().position(|(k, _, _)| *k == key) {
            return &mut self.checks[i].2;
        }
        self.checks.push((key, label, Check::default()));
        &mut self.checks.last_mut().unwrap().2
    }
    fn get(&self, key: &str) -> Option<&Check> {
        self.checks.iter().find(|(k, _, _)| *k == key).map(|(_, _, c)| c)
    }
    fn to_json(&self) -> Vec<Value> {
        self.checks
            .iter()
            .map(|(k, l, c)| json!({ "key": k, "label": l, "found": c.found, "fixed": c.fixed, "bytes": c.bytes, "freed_bytes": c.freed, "notes": c.notes, "samples": c.samples }))
            .collect()
    }
}

impl Check {
    fn hit(&mut self, what: impl Into<String>, bytes: u64) {
        self.found += 1;
        self.bytes += bytes;
        if self.samples.len() < SAMPLES {
            self.samples.push(what.into());
        }
    }
    fn done(&mut self, bytes: u64) {
        self.fixed += 1;
        self.freed += bytes;
    }
}

// ---- database snapshot -----------------------------------------------------------------------------
/// What the file checks need from Postgres, read once per pass.
#[derive(Default)]
pub struct Snapshot {
    /// Every `storage_path` / `custom_thumb_path` of every row (deleted ones
    /// too: deleted_media_purge owns those files until it removes the row).
    referenced: HashSet<String>,
    /// Post ids that still exist (any row) and live ones (not deleted).
    all_ids: HashSet<i64>,
    live_ids: HashSet<i64>,
    user_ids: HashSet<i64>,
    /// (post id, relative path) that should be on disk.
    expected: Vec<(i64, String)>,
    /// Post id -> (relative path of its original, size the row records).
    originals: HashMap<i64, (String, i64)>,
}

async fn snapshot(app: &App) -> Result<Snapshot, String> {
    let rows = app.db.query("SELECT id, storage_path, custom_thumb_path, file_size, deleted_at IS NOT NULL AS deleted FROM media_items", &[]).await?;
    let users = app.db.query("SELECT id FROM users", &[]).await?;
    let mut s = Snapshot::default();
    for r in &rows {
        let Some(id) = r.i("id") else { continue };
        s.all_ids.insert(id);
        let deleted = r["deleted"].as_bool().unwrap_or(false);
        if !deleted {
            s.live_ids.insert(id);
        }
        for k in ["storage_path", "custom_thumb_path"] {
            let Some(p) = r.s(k).map(|p| p.replace('\\', "/").trim_start_matches('/').to_string()).filter(|p| !p.is_empty()) else { continue };
            if p.contains("://") || p.contains("..") {
                continue;
            }
            if !deleted {
                s.expected.push((id, p.clone()));
            }
            if k == "storage_path" {
                s.originals.insert(id, (p.clone(), r.i("file_size").unwrap_or(0)));
            }
            s.referenced.insert(p);
        }
    }
    s.user_ids = users.iter().filter_map(|r| r.i("id")).collect();
    Ok(s)
}

// ---- helpers ---------------------------------------------------------------------------------------
fn age(m: &std::fs::Metadata, now: SystemTime) -> u64 {
    m.modified().ok().and_then(|t| now.duration_since(t).ok()).map_or(0, |d| d.as_secs())
}

fn size_of(p: &Path, m: &std::fs::Metadata) -> u64 {
    if m.is_dir() { crate::jobs::dir_size(p) } else { m.len() }
}

fn remove(p: &Path, is_dir: bool) -> bool {
    if is_dir { std::fs::remove_dir_all(p).is_ok() } else { std::fs::remove_file(p).is_ok() }
}

/// Temp / partial file names any part of Nyxframe (or yt-dlp / ffmpeg
/// under it) leaves when a write is interrupted.
pub fn is_leftover(name: &str) -> bool {
    name.contains(".tmp.")
        || name.ends_with(".tmp")
        || name.ends_with(".moving")
        || name.ends_with(".part")
        || name.ends_with(".ytdl")
        || name.contains(".part-Frag")
        || name.ends_with(".temp.mp4")
        || name.starts_with("faststart_")
        || name.starts_with("_thumb_stage_")
        || (name.contains(".src.") && name.ends_with(".bin"))
}

/// Leading post / user id of a cache file name ("4496_640.webp" -> 4496).
fn leading_id(name: &str) -> Option<i64> {
    let d: String = name.chars().take_while(char::is_ascii_digit).collect();
    let rest = &name[d.len()..];
    (!d.is_empty() && (rest.is_empty() || rest.starts_with('_') || rest.starts_with('.'))).then(|| d.parse().ok()).flatten()
}

/// Files directly in `dir` and one shard level below (`<dir>/<hh>/x`),
/// by name only (no stat: the caller stats the few it acts on).
fn shallow_files(dir: &Path) -> Vec<(PathBuf, String)> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else { return out };
    for e in rd.flatten() {
        let Ok(ft) = e.file_type() else { continue };
        let name = e.file_name().to_string_lossy().to_string();
        if ft.is_dir() {
            if name.len() == 2 && name.chars().all(|c| c.is_ascii_hexdigit()) {
                if let Ok(sub) = std::fs::read_dir(e.path()) {
                    for f in sub.flatten() {
                        if f.file_type().is_ok_and(|t| !t.is_dir()) {
                            out.push((f.path(), f.file_name().to_string_lossy().to_string()));
                        }
                    }
                }
            }
        } else {
            out.push((e.path(), name));
        }
    }
    out
}

// ---- the pass --------------------------------------------------------------------------------------
pub struct Opts {
    pub dry: bool,
    pub roots: Vec<String>,
    /// Extra folders for `leftovers` only (the process temp dir).
    pub temp_dirs: Vec<String>,
    pub large: (u64, Option<String>),
    pub now: SystemTime,
    /// Most original-cache bytes compared against their originals in one
    /// pass (`GALLERY_ORIGINAL_CACHE_COMPARE_GB`, default 4): each byte
    /// compared is read twice from the drive.
    pub compare_budget: u64,
    /// Stop comparing while the disks are stalled (off in tests).
    pub yield_to_io: bool,
}

/// Every file check, on a blocking thread. `snap` is None when the
/// database could not be read: then only checks that do not need it run.
pub fn scan(snap: Option<&Snapshot>, o: &Opts) -> Report {
    let mut r = Report::default();
    leftovers(&mut r, o);
    match snap {
        Some(s) if !s.all_ids.is_empty() => {
            originals(&mut r, s, o);
            cache_orphans(&mut r, s, o);
            original_cache(&mut r, s, o);
        }
        Some(_) => r.check("orphan_originals", "Unreferenced originals").notes.push("Database returned no posts; original and cache checks skipped.".into()),
        None => r.check("orphan_originals", "Unreferenced originals").notes.push("Database unavailable; original and cache checks skipped.".into()),
    }
    renditions(&mut r, o);
    stale_slots(&mut r, o);
    empty_dirs(&mut r, o);
    r
}

/// Half-written files: walk every root (HLS renditions only at the top:
/// their segments belong to ffmpeg) plus the temp dirs. Each drive is
/// walked on its own thread, and only names that look like leftovers (or
/// sit in a scratch folder) are stat'ed: the walk over the thumbnail and
/// preview caches used to stat ~every file and took most of a 90 s pass.
fn leftovers(r: &mut Report, o: &Opts) {
    let c = r.check("leftovers", "Temp and partial files");
    let skip_top = ["_vapid", "_project_downloads", "_quarantine", "_external_comments", "_external_comments_agegate_backup"];
    // One start list per drive (+ one for the temp dirs).
    let mut starts: Vec<Vec<(PathBuf, bool)>> = Vec::new();
    for root in &o.roots {
        let Ok(rd) = std::fs::read_dir(root) else { continue };
        let mut v = Vec::new();
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if skip_top.contains(&name.as_str()) {
                continue;
            }
            v.push((e.path(), name == "_hls_cache"));
        }
        starts.push(v);
    }
    let mut temp = Vec::new();
    for t in &o.temp_dirs {
        if let Ok(rd) = std::fs::read_dir(t) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if name.starts_with("nyx-") {
                    temp.push((e.path(), false));
                }
            }
        }
    }
    starts.push(temp);
    let now = o.now;
    let found: Vec<(PathBuf, std::fs::Metadata)> = std::thread::scope(|sc| {
        let handles: Vec<_> = starts.into_iter().map(|st| sc.spawn(move || leftover_walk(st, now))).collect();
        handles.into_iter().flat_map(|h| h.join().unwrap_or_default()).collect()
    });
    for (p, m) in found {
        let bytes = size_of(&p, &m);
        c.hit(p.display().to_string(), bytes);
        if !o.dry && remove(&p, m.is_dir()) {
            c.done(bytes);
        }
    }
}

/// Walks one start list; returns stale leftovers (path + metadata).
fn leftover_walk(stack: Vec<(PathBuf, bool)>, now: SystemTime) -> Vec<(PathBuf, std::fs::Metadata)> {
    let mut out = Vec::new();
    // (path, is_dir from d_type, hls top folder)
    let mut work: Vec<(PathBuf, Option<bool>, bool)> = stack.into_iter().map(|(p, h)| (p, None, h)).collect();
    while let Some((p, is_dir, hls_top)) = work.pop() {
        let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let parent = p.parent().and_then(|x| x.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        // Anything in these folders is scratch: done or abandoned after a day.
        let scratch = matches!(parent.as_str(), "_playlist_downloads" | "_upload_tmp") || name.starts_with("nyx-");
        let is_dir = match is_dir {
            Some(d) => d,
            None => std::fs::symlink_metadata(&p).is_ok_and(|m| m.is_dir()),
        };
        if is_dir && !name.ends_with(".moving") && !name.starts_with("nyx-") {
            let Ok(rd) = std::fs::read_dir(&p) else { continue };
            for e in rd.flatten() {
                let ft = e.file_type().ok();
                if hls_top {
                    // Only the rendition folders themselves (and .moving copies).
                    if e.file_name().to_string_lossy().ends_with(".moving") {
                        work.push((e.path(), ft.map(|t| t.is_dir()), false));
                    }
                } else {
                    // Symlinks count as files (never followed).
                    work.push((e.path(), ft.map(|t| t.is_dir() && !t.is_symlink()), false));
                }
            }
            continue;
        }
        if !(scratch || is_leftover(&name)) {
            continue;
        }
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if age(&m, now) > LEFTOVER_AGE {
            out.push((p, m));
        }
    }
    out
}

/// Originals + custom thumbnails: orphans, quarantine, duplicates, missing.
fn originals(r: &mut Report, s: &Snapshot, o: &Opts) {
    // rel -> [(root, size, age)]
    let mut seen: HashMap<String, Vec<(String, u64, u64)>> = HashMap::new();
    for root in &o.roots {
        for top in ["media", "custom_thumbs"] {
            let base = Path::new(root).join(top);
            let Ok(shards) = std::fs::read_dir(&base) else { continue };
            for sh in shards.flatten() {
                let Ok(sm) = sh.metadata() else { continue };
                let shard = sh.file_name().to_string_lossy().to_string();
                let mut add = |rel: String, m: &std::fs::Metadata| {
                    seen.entry(rel).or_default().push((root.clone(), m.len(), age(m, o.now)));
                };
                if sm.is_file() {
                    if !is_leftover(&shard) {
                        add(format!("{top}/{shard}"), &sm);
                    }
                    continue;
                }
                let Ok(files) = std::fs::read_dir(sh.path()) else { continue };
                for f in files.flatten() {
                    let name = f.file_name().to_string_lossy().to_string();
                    let Ok(fm) = f.metadata() else { continue };
                    if fm.is_file() && !is_leftover(&name) {
                        add(format!("{top}/{shard}/{name}"), &fm);
                    }
                }
            }
        }
    }

    // Missing: expected by a live post, on no root.
    {
        let c = r.check("missing_originals", "Posts with missing files");
        for (id, rel) in &s.expected {
            if !seen.contains_key(rel) && crate::storage::find(rel).is_none() && crate::media_files::hot_root().is_none_or(|h| !Path::new(&format!("{h}/{rel}")).exists()) {
                c.hit(format!("post {id}: {rel}"), 0);
            }
        }
        if c.found > 0 {
            c.notes.push("Report only: restore these files from a backup or delete the posts.".into());
        }
    }

    // Duplicates: same original on more than one root.
    {
        let c = r.check("duplicate_originals", "Originals stored twice");
        let (threshold, large) = (&o.large.0, &o.large.1);
        for (rel, copies) in seen.iter_mut().filter(|(_, v)| v.len() > 1) {
            if copies.iter().any(|x| x.1 != copies[0].1) {
                c.found += 1;
                c.notes.push(format!("{rel}: copies differ in size, left alone"));
                continue;
            }
            let size = copies[0].1;
            let keep = match large {
                Some(l) if size > *threshold && copies.iter().any(|x| &x.0 == l) => l.clone(),
                _ => o.roots.iter().find(|root| copies.iter().any(|x| &x.0 == *root)).cloned().unwrap_or_else(|| copies[0].0.clone()),
            };
            for (root, sz, _) in copies.iter().filter(|x| x.0 != keep) {
                let p = format!("{root}/{rel}");
                c.hit(format!("{p} (kept {keep})"), *sz);
                if !o.dry && std::fs::remove_file(&p).is_ok() {
                    c.done(*sz);
                }
            }
        }
    }

    // Orphans -> quarantine.
    let orphans: Vec<(String, String, u64)> = seen
        .iter()
        .filter(|(rel, _)| !s.referenced.contains(*rel))
        .flat_map(|(rel, v)| v.iter().filter(|x| x.2 > ORPHAN_AGE).map(move |x| (x.0.clone(), rel.clone(), x.1)))
        .collect();
    {
        let c = r.check("orphan_originals", "Unreferenced originals");
        let cap = ((s.referenced.len() as f64) * ORPHAN_SHARE_CAP).max(20.0) as usize;
        if orphans.len() > cap {
            c.found = orphans.len() as u64;
            c.bytes = orphans.iter().map(|x| x.2).sum();
            c.samples = orphans.iter().take(SAMPLES).map(|x| format!("{}/{}", x.0, x.1)).collect();
            c.notes.push(format!("{} unreferenced originals is more than expected (cap {cap}); nothing moved. Check the database before running again.", orphans.len()));
        } else {
            for (root, rel, size) in &orphans {
                c.hit(format!("{root}/{rel}"), *size);
                if !o.dry && quarantine(root, rel, o.now).is_ok() {
                    c.fixed += 1;
                }
            }
            if c.found > 0 {
                c.notes.push(format!("Moved to <drive>/_quarantine/; deleted after {} days unless a post points at them again.", QUARANTINE_KEEP / DAY));
            }
        }
    }

    // Quarantine: restore if referenced again, delete when expired.
    let c = r.check("quarantine", "Quarantine");
    for root in &o.roots {
        let q = Path::new(root).join("_quarantine");
        let mut stack = vec![q.clone()];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let Ok(m) = e.metadata() else { continue };
                let p = e.path();
                if m.is_dir() {
                    stack.push(p);
                    continue;
                }
                let rel = p.strip_prefix(&q).map(|x| x.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                if s.referenced.contains(&rel) {
                    let dst = Path::new(root).join(&rel);
                    c.notes.push(format!("restored {rel} (a post points at it)"));
                    if !o.dry && !dst.exists() {
                        let _ = std::fs::create_dir_all(dst.parent().unwrap_or(Path::new(root)));
                        if std::fs::rename(&p, &dst).is_ok() {
                            c.fixed += 1;
                        }
                    }
                    continue;
                }
                if age(&m, o.now) > QUARANTINE_KEEP {
                    c.hit(p.display().to_string(), m.len());
                    if !o.dry && std::fs::remove_file(&p).is_ok() {
                        c.done(m.len());
                    }
                }
            }
        }
    }
}

/// Move `<root>/<rel>` to `<root>/_quarantine/<rel>` (same drive: a rename)
/// and stamp it, so the 30 days count from now.
fn quarantine(root: &str, rel: &str, now: SystemTime) -> std::io::Result<()> {
    let dst = Path::new(root).join("_quarantine").join(rel);
    std::fs::create_dir_all(dst.parent().unwrap_or(Path::new(root)))?;
    std::fs::rename(Path::new(root).join(rel), &dst)?;
    std::fs::File::options().write(true).open(&dst)?.set_modified(now)
}

/// Caches keyed by post / user id whose post / user is gone.
fn cache_orphans(r: &mut Report, s: &Snapshot, o: &Opts) {
    let c = r.check("cache_orphans", "Caches of deleted posts");
    for root in &o.roots {
        let root = Path::new(root);
        let mut consider = |p: PathBuf, m: std::fs::Metadata, gone: bool| {
            if gone && age(&m, o.now) > LEFTOVER_AGE {
                let bytes = size_of(&p, &m);
                c.hit(p.display().to_string(), bytes);
                if !o.dry && remove(&p, m.is_dir()) {
                    c.done(bytes);
                }
            }
        };
        // Rendered images: regenerable, so soft-deleted posts' go too.
        // Imported comments only once the post row itself is gone (a
        // restored post keeps them).
        for (d, ids) in [("_thumb_cache", &s.live_ids), ("_preview_cache", &s.live_ids), ("_watermark_cache", &s.live_ids), ("_external_comments", &s.all_ids), ("_external_comments_agegate_backup", &s.all_ids)] {
            for (p, name) in shallow_files(&root.join(d)) {
                if leading_id(&name).is_some_and(|x| !ids.contains(&x)) {
                    if let Ok(m) = std::fs::symlink_metadata(&p) {
                        consider(p, m, true);
                    }
                }
            }
        }
        // Extras: one folder per post.
        if let Ok(rd) = std::fs::read_dir(root.join("_extras_cache")) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if leading_id(&name).is_some_and(|x| !s.live_ids.contains(&x)) {
                    if let Ok(m) = e.metadata() {
                        consider(e.path(), m, true);
                    }
                }
            }
        }
        // Avatars: "<user>_<file>_<sha>.webp".
        if let Ok(rd) = std::fs::read_dir(root.join("_preview_cache/avatars")) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if leading_id(&name).is_some_and(|x| !s.user_ids.contains(&x)) {
                    if let Ok(m) = e.metadata() {
                        consider(e.path(), m, true);
                    }
                }
            }
        }
    }
}

/// `_original_cache/<shard>/<id>_<key>.bin`: a copy of a post's original
/// made back when originals lived in the database (`serve::db_blob_to_cache`).
/// Every post's original is a file now, so where the copy sits on the same
/// drive as its original it only doubles the space (2026-12-06: 1,362
/// copies, 8.96 GB on the uploads SSD, all of them). A copy goes when:
/// * it is byte-for-byte the original (compared, not assumed), or
/// * the post records a size and the copy has another one: no reader takes
///   it (`serve::cached_original_ok`), so it is dead weight.
///
/// Readers fall back to the original (`serve::source_path`). Left alone: a
/// copy on another drive than its original (it may be the faster copy), an
/// original that doesn't match its own row (the copy may be the good one),
/// copies younger than an hour (maybe being written).
fn original_cache(r: &mut Report, s: &Snapshot, o: &Opts) {
    use std::os::unix::fs::MetadataExt;
    let c = r.check("original_cache", "Original copies already on disk");
    let mut budget = o.compare_budget;
    'roots: for root in &o.roots {
        for (p, name) in shallow_files(&Path::new(root).join("_original_cache")) {
            if is_leftover(&name) || name.contains(".part") || !name.ends_with(".bin") {
                continue;
            }
            let Some((rel, row_size)) = leading_id(&name).and_then(|id| s.originals.get(&id)) else { continue };
            let Ok(cm) = std::fs::symlink_metadata(&p) else { continue };
            if !cm.is_file() || age(&cm, o.now) < ORIGINAL_CACHE_MIN_AGE {
                continue;
            }
            let Some((orig, om)) = o.roots.iter().map(|other| Path::new(other).join(rel)).find_map(|q| std::fs::metadata(&q).ok().filter(|m| m.is_file()).map(|m| (q, m))) else { continue };
            // Another drive, the same file (a hard link frees nothing), or
            // an original that isn't what its row says.
            if om.dev() != cm.dev() || om.ino() == cm.ino() || om.len() == 0 || (*row_size > 0 && om.len() != *row_size as u64) {
                continue;
            }
            let never_read = *row_size > 0 && cm.len() != *row_size as u64;
            if !never_read {
                if o.yield_to_io && crate::jobs::io_stalled() {
                    c.notes.push("Disks busy: the rest is compared on the next pass.".into());
                    break 'roots;
                }
                if cm.len() > budget {
                    c.notes.push("Compare budget for this pass used up: the rest is compared on the next pass.".into());
                    break 'roots;
                }
                budget -= cm.len();
                if !same_bytes(&p, &orig) {
                    c.notes.push(format!("{} differs from its original; left alone", p.display()));
                    continue;
                }
            }
            c.hit(p.display().to_string(), cm.len());
            if !o.dry && std::fs::remove_file(&p).is_ok() {
                crate::ramcache::forget(&p.to_string_lossy());
                c.done(cm.len());
            }
        }
    }
}

/// Byte-for-byte equal files (1 MB reads; the pages are dropped afterwards
/// so a pass over gigabytes doesn't push hot thumbnails out of the page
/// cache).
pub fn same_bytes(a: &Path, b: &Path) -> bool {
    use std::io::Read;
    fn fill(f: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
        let mut n = 0;
        while n < buf.len() {
            match f.read(&mut buf[n..])? {
                0 => break,
                k => n += k,
            }
        }
        Ok(n)
    }
    fn drop_pages(f: &std::fs::File) {
        use std::os::fd::AsRawFd;
        // SAFETY: f's descriptor is open for the call's duration.
        unsafe { libc::posix_fadvise(f.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
    }
    let (Ok(mut x), Ok(mut y)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    if x.metadata().map(|m| m.len()).ok() != y.metadata().map(|m| m.len()).ok() {
        return false;
    }
    let (mut bx, mut by) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    let same = loop {
        match (fill(&mut x, &mut bx), fill(&mut y, &mut by)) {
            (Ok(n), Ok(m)) if n == m && bx[..n] == by[..m] => {
                if n == 0 {
                    break true;
                }
            }
            _ => break false,
        }
    };
    drop_pages(&x);
    drop_pages(&y);
    same
}

/// Finished? A dry run only looks (variant_ready marks what it checks).
fn rendition_ready(p: &Path, dry: bool) -> bool {
    let ps = p.to_string_lossy();
    if dry {
        p.join(crate::video::COMPLETE).exists() || crate::video::ready_playlist(&ps).is_some()
    } else {
        crate::video::variant_ready(&ps)
    }
}

/// HLS renditions: dead partials and copies on two drives.
fn renditions(r: &mut Report, o: &Opts) {
    let busy = |dir: &Path| -> bool {
        let pending = format!("{}.pending", dir.display());
        let pid = std::fs::read_to_string(dir.join(".pid")).ok().and_then(|t| t.trim().parse::<i64>().ok());
        Path::new(&pending).exists() || pid.is_some_and(crate::video::ffmpeg_running)
    };
    let mut by_name: HashMap<String, Vec<PathBuf>> = HashMap::new();
    // (folder, what the truncation check did, bytes freed)
    let mut truncated: Vec<(String, crate::video::Repair, u64)> = Vec::new();
    {
        let c = r.check("dead_renditions", "Unfinished renditions");
        for root in &o.roots {
            let Ok(rd) = std::fs::read_dir(Path::new(root).join("_hls_cache")) else { continue };
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                let Ok(m) = e.metadata() else { continue };
                if !m.is_dir() || name.ends_with(".moving") {
                    continue;
                }
                let p = e.path();
                // Renditions that counted as finished but play shorter than
                // their video (video::repair): fixed before anything else
                // looks at them.
                let ps = p.to_string_lossy().to_string();
                let fix = if busy(&p) { crate::video::Repair::Unfinished } else { crate::video::repair(&ps, o.dry) };
                match fix {
                    crate::video::Repair::Fine | crate::video::Repair::Unfinished => {}
                    crate::video::Repair::Remove { bytes } => {
                        truncated.push((ps.clone(), crate::video::Repair::Remove { bytes }, bytes));
                        if !o.dry {
                            continue;
                        }
                    }
                    other => truncated.push((ps.clone(), other, 0)),
                }
                let ready = rendition_ready(&p, o.dry);
                if !ready && !busy(&p) && age(&m, o.now) > DEAD_RENDITION_AGE {
                    let bytes = crate::jobs::dir_size(&p);
                    c.hit(p.display().to_string(), bytes);
                    if !o.dry && std::fs::remove_dir_all(&p).is_ok() {
                        c.done(bytes);
                        continue;
                    }
                }
                by_name.entry(name).or_default().push(p);
            }
        }
    }
    {
        let c = r.check("truncated_renditions", "Renditions shorter than their video");
        let (mut fixed_lists, mut reopened, mut removed, mut stubbed) = (0u64, 0u64, 0u64, 0u64);
        for (dir, fix, bytes) in truncated {
            let what = match &fix {
                crate::video::Repair::PlaylistFixed => {
                    fixed_lists += 1;
                    "playlist now covers the whole video".to_string()
                }
                crate::video::Repair::Reopened { missing, stubs } => {
                    reopened += 1;
                    format!("{missing} missing + {stubs} cut-off segment(s); made on the next play")
                }
                crate::video::Repair::StubsDropped { stubs } => {
                    stubbed += 1;
                    format!("unfinished; {stubs} cut-off segment(s) removed so players never get them")
                }
                crate::video::Repair::Remove { .. } => {
                    removed += 1;
                    "can't be pieced together; removed (made again on the next play)".to_string()
                }
                _ => continue,
            };
            c.hit(format!("{dir}: {what}"), bytes);
            if !o.dry {
                c.done(bytes);
            }
        }
        if c.found > 0 {
            c.notes.push(format!("{fixed_lists} playlist(s) rewritten, {reopened} reopened, {removed} removed, {stubbed} unfinished one(s) cleaned. Originals are never touched."));
        }
    }
    let c = r.check("duplicate_renditions", "Renditions stored twice");
    for (_, copies) in by_name.into_iter().filter(|(_, v)| v.len() > 1) {
        if copies.iter().any(|p| busy(p)) {
            continue;
        }
        let ready: Vec<&PathBuf> = copies.iter().filter(|p| rendition_ready(p, o.dry)).collect();
        // Keep the finished copy (the first by root order if both are).
        let keep = ready.first().copied().unwrap_or(&copies[0]).clone();
        for p in copies.iter().filter(|p| **p != keep) {
            let bytes = crate::jobs::dir_size(p);
            c.hit(format!("{} (kept {})", p.display(), keep.display()), bytes);
            if !o.dry && std::fs::remove_dir_all(p).is_ok() {
                c.done(bytes);
            }
        }
    }
}

/// Slot claims (`_transcode_slots/*`) nobody has renewed in an hour.
fn stale_slots(r: &mut Report, o: &Opts) {
    let c = r.check("stale_slots", "Stuck encode slots");
    let now = o.now.duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    for root in &o.roots {
        let Ok(rd) = std::fs::read_dir(Path::new(root).join("_transcode_slots")) else { continue };
        for e in rd.flatten() {
            let claimed = std::fs::read_to_string(e.path()).ok().and_then(|t| t.split_whitespace().next().and_then(|x| x.parse::<i64>().ok()));
            if claimed.is_some_and(|t| now - t > STALE_SLOT_SECS) {
                c.hit(e.path().display().to_string(), 0);
                if !o.dry && std::fs::remove_file(e.path()).is_ok() {
                    c.fixed += 1;
                }
            }
        }
    }
}

/// Empty shard folders (they are made again when needed).
fn empty_dirs(r: &mut Report, o: &Opts) {
    let c = r.check("empty_dirs", "Empty folders");
    for root in &o.roots {
        for top in ["media", "custom_thumbs", "_preview_cache", "_thumb_cache", "_original_cache", "_quarantine"] {
            // Deepest first, so a folder emptied by its children goes too.
            let mut dirs = Vec::new();
            let mut stack = vec![Path::new(root).join(top)];
            while let Some(d) = stack.pop() {
                let Ok(rd) = std::fs::read_dir(&d) else { continue };
                for e in rd.flatten() {
                    if e.file_type().is_ok_and(|t| t.is_dir()) {
                        stack.push(e.path());
                        dirs.push(e.path());
                    }
                }
            }
            dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
            for d in dirs {
                let empty = std::fs::read_dir(&d).is_ok_and(|mut x| x.next().is_none());
                let old = std::fs::metadata(&d).is_ok_and(|m| age(&m, o.now) > LEFTOVER_AGE);
                if empty && old {
                    c.hit(d.display().to_string(), 0);
                    if !o.dry && std::fs::remove_dir(&d).is_ok() {
                        c.fixed += 1;
                    }
                }
            }
        }
    }
}

// ---- quarantine (Admin > Storage) ---------------------------------------------------------------
/// Every quarantined file: drive, path under it, size, when it was
/// quarantined and when the doctor will delete it.
pub fn quarantine_list() -> Vec<Value> {
    let now = SystemTime::now();
    let mut out = Vec::new();
    for (ri, root) in crate::storage::roots().iter().enumerate() {
        let q = Path::new(root).join("_quarantine");
        let mut stack = vec![q.clone()];
        while let Some(d) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&d) else { continue };
            for e in rd.flatten() {
                let Ok(m) = e.metadata() else { continue };
                if m.is_dir() {
                    stack.push(e.path());
                    continue;
                }
                let rel = e.path().strip_prefix(&q).map(|x| x.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                let age_s = age(&m, now);
                let at = m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
                out.push(json!({
                    "root": ri, "drive": root, "path": rel, "bytes": m.len(),
                    "quarantined_at": at, "deletes_at": at + QUARANTINE_KEEP, "days_left": QUARANTINE_KEEP.saturating_sub(age_s) / DAY,
                }));
            }
        }
    }
    out.sort_by(|a, b| b["quarantined_at"].as_u64().cmp(&a["quarantined_at"].as_u64()));
    out
}

/// `<drive>/_quarantine/<rel>` for an admin request, refusing anything that
/// could step outside the quarantine folder.
fn quarantined(root: usize, rel: &str) -> Result<(String, PathBuf, PathBuf), String> {
    let roots = crate::storage::roots();
    let Some(r) = roots.get(root) else { return Err("Unknown drive.".into()) };
    let rel = rel.trim_start_matches('/');
    if rel.is_empty() || rel.split('/').any(|c| c.is_empty() || c == "." || c == ".." || c.contains('\\')) {
        return Err("Bad path.".into());
    }
    let src = Path::new(r).join("_quarantine").join(rel);
    if !src.is_file() {
        return Err("That file is no longer in quarantine.".into());
    }
    Ok((r.clone(), src, Path::new(r).join(rel)))
}

/// Puts a quarantined file back where it was (same drive: a rename).
pub fn quarantine_restore(root: usize, rel: &str) -> Result<u64, String> {
    let (_, src, dst) = quarantined(root, rel)?;
    if dst.exists() {
        return Err("A file already exists at the original path.".into());
    }
    let size = std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
    std::fs::create_dir_all(dst.parent().ok_or("Bad path.")?).map_err(|e| e.to_string())?;
    std::fs::rename(&src, &dst).map_err(|e| e.to_string())?;
    Ok(size)
}

/// Deletes a quarantined file now instead of when its 30 days are up.
pub fn quarantine_delete(root: usize, rel: &str) -> Result<u64, String> {
    let (_, src, _) = quarantined(root, rel)?;
    let size = std::fs::metadata(&src).map(|m| m.len()).unwrap_or(0);
    std::fs::remove_file(&src).map_err(|e| e.to_string())?;
    crate::storage::invalidate();
    Ok(size)
}

// ---- entry points ----------------------------------------------------------------------------------
fn report_path(app: &App) -> String {
    format!("{}/_cleanup_report.json", app.settings.uploads_dir)
}

/// One full pass. None when a pass is already running.
pub async fn run(app: &App, dry: bool) -> Option<Value> {
    if RUNNING.swap(true, Ordering::SeqCst) {
        return None;
    }
    struct Done;
    impl Drop for Done {
        fn drop(&mut self) {
            RUNNING.store(false, Ordering::SeqCst);
        }
    }
    let _done = Done;
    let t0 = std::time::Instant::now();
    let snap = snapshot(app).await;
    let db_error = snap.as_ref().err().cloned();
    let compare_gb = std::env::var("GALLERY_ORIGINAL_CACHE_COMPARE_GB").ok().and_then(|v| v.trim().parse::<f64>().ok()).unwrap_or(4.0).max(0.0);
    let opts = Opts {
        dry,
        roots: crate::storage::roots(),
        temp_dirs: vec![std::env::temp_dir().to_string_lossy().into_owned()],
        large: crate::storage::large(),
        now: SystemTime::now(),
        compare_budget: (compare_gb * 1024.0 * 1024.0 * 1024.0) as u64,
        yield_to_io: true,
    };
    let report = tokio::task::spawn_blocking(move || {
        crate::storage::idle_io(true);
        let r = scan(snap.as_ref().ok(), &opts);
        crate::storage::idle_io(false);
        crate::storage::invalidate();
        r
    })
    .await
    .ok()?;
    let (found, fixed, bytes): (u64, u64, u64) = report.checks.iter().fold((0, 0, 0), |a, (_, _, c)| (a.0 + c.found, a.1 + c.fixed, a.2 + c.bytes));
    let freed: u64 = report.checks.iter().map(|(_, _, c)| c.freed).sum();
    let out = json!({
        "ran_at": crate::util::now(),
        "dry_run": dry,
        "duration_ms": t0.elapsed().as_millis() as u64,
        "found": found,
        "fixed": fixed,
        "bytes": bytes,
        "freed_bytes": freed,
        "missing": report.get("missing_originals").map_or(0, |c| c.found),
        "db_error": db_error,
        "checks": report.to_json(),
    });
    if !dry {
        let _ = tokio::fs::write(report_path(app), serde_json::to_vec_pretty(&out).unwrap_or_default()).await;
        if fixed > 0 {
            println!("[nyxframe] storage doctor: fixed {fixed} of {found} finding(s), freed {freed} bytes");
            crate::routes::admin::audit(app, None, "storage_doctor", "storage", None, Some(format!("found={found} fixed={fixed} freed={freed}"))).await;
        }
    }
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(out.clone());
    Some(out)
}

/// The last report (this process, else the saved one).
pub async fn last(app: &App) -> Option<Value> {
    if let Some(v) = LAST.lock().unwrap_or_else(|e| e.into_inner()).clone() {
        return Some(v);
    }
    let raw = tokio::fs::read(report_path(app)).await.ok()?;
    serde_json::from_slice(&raw).ok()
}

/// jobs.rs loop: a short summary for telemetry.
pub async fn scheduled(app: crate::app::AppRef) -> Option<Value> {
    let r = run(&app, false).await?;
    (r["found"].as_u64().unwrap_or(0) > 0).then(|| json!({ "found": r["found"], "fixed": r["fixed"], "freed_bytes": r["freed_bytes"], "missing": r["missing"] }))
}

pub fn is_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn write(p: &Path, body: &str, age_days: u64, now: SystemTime) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, body).unwrap();
        std::fs::File::options().write(true).open(p).unwrap().set_modified(now - Duration::from_secs(age_days * DAY + 60)).unwrap();
    }

    #[test]
    fn names() {
        for n in ["a.mp4.tmp.123", "x.moving", "pl1_v.mp4.part", "pl1_v.mp4.ytdl", "pl1_v.mp4.part-Frag3", "pl1_v.temp.mp4", "faststart_9.mp4", "_thumb_stage_ab", "1_480p.src.9.bin", "a.tmp"] {
            assert!(is_leftover(n), "{n}");
        }
        for n in ["0f85.mp4", "4496_640.webp", "seg_00001.ts", "playlist.m3u8"] {
            assert!(!is_leftover(n), "{n}");
        }
        assert_eq!(leading_id("4496_640.webp"), Some(4496));
        assert_eq!(leading_id("4400.about.json"), Some(4400));
        assert_eq!(leading_id("8_10_40b9.webp"), Some(8));
        assert_eq!(leading_id("de47ef_1280.png"), None);
        assert_eq!(leading_id("12abc"), None);
    }

    #[test]
    fn same_bytes_compares_everything() {
        let base = std::env::temp_dir().join(format!("nyx-samebytes-{}", std::process::id()));
        std::fs::create_dir_all(&base).unwrap();
        let big: Vec<u8> = (0..(3 << 20) + 17).map(|i| (i % 251) as u8).collect();
        let mut other = big.clone();
        *other.last_mut().unwrap() ^= 1;
        let (x, y, z, short) = (base.join("x"), base.join("y"), base.join("z"), base.join("s"));
        std::fs::write(&x, &big).unwrap();
        std::fs::write(&y, &big).unwrap();
        std::fs::write(&z, &other).unwrap();
        std::fs::write(&short, &big[..big.len() - 1]).unwrap();
        assert!(same_bytes(&x, &y));
        assert!(!same_bytes(&x, &z), "last byte differs");
        assert!(!same_bytes(&x, &short), "length differs");
        assert!(!same_bytes(&x, &base.join("missing")));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn full_pass() {
        let now = SystemTime::now();
        let base = std::env::temp_dir().join(format!("nyx-doctor-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (a, b) = (base.join("a"), base.join("b"));
        // Live post 1 (on a), deleted-but-kept post 2, gone post 3.
        write(&a.join("media/aa/keep.mp4"), "k", 30, now);
        write(&b.join("media/bb/big.mp4"), "bigfile", 30, now); // post 4, on the large root
        write(&a.join("media/bb/big.mp4"), "bigfile", 30, now); // duplicate on a
        write(&a.join("media/cc/deleted.mp4"), "d", 30, now);
        write(&a.join("media/dd/orphan.mp4"), "o", 30, now);
        write(&a.join("media/dd/new-orphan.mp4"), "n", 1, now); // too young
        write(&a.join("media/ee/x.mp4.tmp.42"), "t", 3, now);
        write(&a.join("media/ee/y.mp4.tmp.43"), "t", 0, now); // too young
        write(&a.join("custom_thumbs/01/1_abc.jpg"), "c", 30, now);
        write(&a.join("custom_thumbs/02/9_old.jpg"), "c", 30, now);
        write(&a.join("_playlist_downloads/pl1_v.f299.mp4"), "p", 2, now);
        write(&a.join("_thumb_cache/1_640.webp"), "t", 2, now);
        write(&a.join("_thumb_cache/3_640.webp"), "t", 2, now);
        write(&a.join("_thumb_cache/03/3_master.webp"), "t", 2, now);
        write(&a.join("_preview_cache/03/3_detail_abc.webp"), "t", 2, now);
        write(&a.join("_preview_cache/avatars/77_1_ab.webp"), "t", 2, now);
        write(&a.join("_preview_cache/avatars/8_1_ab.webp"), "t", 2, now);
        write(&a.join("_extras_cache/3_key/sprite.vtt"), "t", 2, now);
        write(&a.join("_external_comments/3.json"), "t", 2, now);
        write(&a.join("_hls_cache/3_480p_k/seg_00000.ts"), "s", 10, now); // dead partial
        write(&a.join("_hls_cache/1_720p_k/playlist.m3u8"), "#EXTM3U\n#EXT-X-ENDLIST\n", 2, now);
        write(&b.join("_hls_cache/1_720p_k/seg_00000.ts"), "s", 2, now); // unfinished twin
        write(&a.join("_transcode_slots/slot_1"), "100", 0, now);
        // Marked finished but served from segment 1 (a run restarted there),
        // and a stream copy marked finished with its tail missing.
        for k in 0..3 {
            write(&a.join(format!("_hls_cache/1_480p_k/seg_{k:05}.ts")), "s", 2, now);
        }
        write(&a.join("_hls_cache/1_480p_k/.plan"), "6\n6\n3\n", 2, now);
        write(&a.join("_hls_cache/1_480p_k/playlist.m3u8"), "#EXTM3U\n#EXT-X-MEDIA-SEQUENCE:1\n#EXTINF:6.0,\nseg_00001.ts\n#EXTINF:3.0,\nseg_00002.ts\n#EXT-X-ENDLIST\n", 2, now);
        write(&a.join("_hls_cache/1_480p_k/.verified"), "1", 2, now);
        write(&a.join("_hls_cache/4_original_k/seg_00000.ts"), "s", 2, now);
        write(&a.join("_hls_cache/4_original_k/.plan"), "6\n6\n", 2, now);
        write(&a.join("_hls_cache/4_original_k/playlist.m3u8"), "#EXTM3U\n#EXTINF:6.0,\nseg_00000.ts\n#EXT-X-ENDLIST\n", 2, now);
        write(&a.join("_hls_cache/4_original_k/.verified"), "1", 2, now);
        write(&a.join("_quarantine/media/ff/expired.mp4"), "q", 40, now);
        write(&a.join("_quarantine/media/aa/back.mp4"), "q", 40, now);
        // Original-bytes cache: a copy of post 1's original (same bytes), a
        // copy of post 4's whose size isn't the post's (never read), a copy
        // that differs from post 2's original, a fresh one.
        write(&a.join("_original_cache/01/1_abc.bin"), "k", 2, now);
        write(&a.join("_original_cache/04/4_old.bin"), "bigfil", 2, now);
        write(&a.join("_original_cache/02/2_x.bin"), "X", 2, now);
        write(&a.join("_original_cache/01/1_new.bin"), "k", 0, now);
        std::fs::create_dir_all(a.join("media/99")).unwrap();
        // Directory mtimes: make the dead rendition and the empty shard old.
        for d in [a.join("_hls_cache/3_480p_k"), a.join("media/99"), a.join("_extras_cache/3_key")] {
            let _ = std::process::Command::new("touch").args(["-d", "10 days ago"]).arg(&d).status();
        }

        let mut s = Snapshot::default();
        s.all_ids.extend([1, 2, 4]);
        s.live_ids.extend([1, 4]);
        s.user_ids.insert(8);
        for p in ["media/aa/keep.mp4", "media/bb/big.mp4", "media/cc/deleted.mp4", "custom_thumbs/01/1_abc.jpg", "media/aa/back.mp4", "media/zz/lost.mp4"] {
            s.referenced.insert(p.into());
        }
        s.expected = vec![(1, "media/aa/keep.mp4".into()), (4, "media/bb/big.mp4".into()), (5, "media/zz/lost.mp4".into())];
        s.originals.insert(1, ("media/aa/keep.mp4".into(), 1));
        s.originals.insert(2, ("media/cc/deleted.mp4".into(), 1));
        s.originals.insert(4, ("media/bb/big.mp4".into(), 7));
        let roots = vec![a.to_string_lossy().into_owned(), b.to_string_lossy().into_owned()];
        let opts = |dry| Opts { dry, roots: roots.clone(), temp_dirs: vec![], large: (3, Some(roots[1].clone())), now, compare_budget: 1 << 30, yield_to_io: false };

        // Dry run: finds, changes nothing.
        let r = scan(Some(&s), &opts(true));
        let n = |r: &Report, k: &str| r.get(k).map_or(0, |c| c.found);
        assert_eq!(n(&r, "leftovers"), 2, "{:?}", r.get("leftovers").unwrap().samples);
        assert_eq!(n(&r, "orphan_originals"), 2); // orphan.mp4 + 9_old.jpg
        assert_eq!(n(&r, "duplicate_originals"), 1);
        assert_eq!(n(&r, "missing_originals"), 1);
        assert_eq!(n(&r, "quarantine"), 1);
        assert_eq!(n(&r, "cache_orphans"), 6, "{:?}", r.get("cache_orphans").unwrap().samples);
        assert_eq!(n(&r, "dead_renditions"), 1);
        assert_eq!(n(&r, "duplicate_renditions"), 1);
        assert_eq!(n(&r, "truncated_renditions"), 2, "{:?}", r.get("truncated_renditions").unwrap().samples);
        assert!(!a.join("_hls_cache/1_480p_k/.complete").exists() && a.join("_hls_cache/4_original_k").exists());
        assert_eq!(n(&r, "stale_slots"), 1);
        assert_eq!(n(&r, "original_cache"), 2, "{:?}", r.get("original_cache").unwrap().samples);
        assert!(a.join("_original_cache/01/1_abc.bin").exists() && a.join("_original_cache/04/4_old.bin").exists());
        assert!(a.join("media/dd/orphan.mp4").exists() && a.join("media/ee/x.mp4.tmp.42").exists());

        // Real run.
        let r = scan(Some(&s), &opts(false));
        assert_eq!(r.get("leftovers").unwrap().fixed, 2);
        assert!(!a.join("media/ee/x.mp4.tmp.42").exists() && a.join("media/ee/y.mp4.tmp.43").exists());
        assert!(!a.join("_playlist_downloads/pl1_v.f299.mp4").exists());
        // Orphans quarantined on their own drive, young ones kept.
        assert!(a.join("_quarantine/media/dd/orphan.mp4").exists() && !a.join("media/dd/orphan.mp4").exists());
        assert!(a.join("_quarantine/custom_thumbs/02/9_old.jpg").exists());
        assert!(a.join("media/dd/new-orphan.mp4").exists());
        assert!(a.join("media/cc/deleted.mp4").exists() && a.join("media/aa/keep.mp4").exists() && a.join("custom_thumbs/01/1_abc.jpg").exists());
        // Big duplicate kept on the large root only.
        assert!(b.join("media/bb/big.mp4").exists() && !a.join("media/bb/big.mp4").exists());
        // Quarantine: expired deleted, referenced restored.
        assert!(!a.join("_quarantine/media/ff/expired.mp4").exists());
        assert!(a.join("media/aa/back.mp4").exists());
        // Caches of gone posts / users go, live ones stay.
        assert!(a.join("_thumb_cache/1_640.webp").exists() && !a.join("_thumb_cache/3_640.webp").exists() && !a.join("_thumb_cache/03/3_master.webp").exists());
        assert!(!a.join("_preview_cache/avatars/77_1_ab.webp").exists() && a.join("_preview_cache/avatars/8_1_ab.webp").exists());
        assert!(!a.join("_extras_cache/3_key").exists() && !a.join("_external_comments/3.json").exists());
        // Renditions: dead partial gone, finished copy kept over its twin.
        assert!(!a.join("_hls_cache/3_480p_k").exists());
        assert!(a.join("_hls_cache/1_720p_k").exists() && !b.join("_hls_cache/1_720p_k").exists());
        assert!(!a.join("_transcode_slots/slot_1").exists());
        // Truncated: the whole-video playlist written back, the copy gone.
        let pl = std::fs::read_to_string(a.join("_hls_cache/1_480p_k/playlist.m3u8")).unwrap();
        assert!(pl.contains("seg_00000.ts") && pl.contains("#EXT-X-ENDLIST"), "{pl}");
        assert!(a.join("_hls_cache/1_480p_k/.complete").exists() && !a.join("_hls_cache/1_480p_k/.verified").exists());
        assert!(!a.join("_hls_cache/4_original_k").exists());
        assert!(!a.join("media/99").exists());
        // Original copies: duplicate + never-read ones gone, the differing
        // and the fresh one kept, originals untouched.
        assert!(!a.join("_original_cache/01/1_abc.bin").exists() && !a.join("_original_cache/04/4_old.bin").exists());
        assert!(a.join("_original_cache/02/2_x.bin").exists() && a.join("_original_cache/01/1_new.bin").exists());
        assert!(a.join("media/aa/keep.mp4").exists() && b.join("media/bb/big.mp4").exists() && a.join("media/cc/deleted.mp4").exists());
        assert_eq!(std::fs::read(a.join("media/aa/keep.mp4")).unwrap(), b"k");
        // A budget too small for the next copy: nothing compared, nothing removed.
        write(&a.join("_original_cache/01/1_abc.bin"), "k", 2, now);
        let r = scan(Some(&s), &Opts { compare_budget: 0, ..opts(false) });
        assert_eq!(r.get("original_cache").unwrap().fixed, 0);
        assert!(a.join("_original_cache/01/1_abc.bin").exists());

        // A database that "lost" its posts: originals untouched.
        let r = scan(Some(&Snapshot::default()), &opts(false));
        assert!(r.get("orphan_originals").unwrap().notes[0].contains("no posts"));
        assert!(a.join("media/aa/keep.mp4").exists());
        // Too many orphans for the snapshot: nothing moved.
        let mut thin = Snapshot::default();
        thin.all_ids.insert(1);
        for i in 0..25 {
            write(&a.join(format!("media/ab/o{i}.mp4")), "o", 30, now);
        }
        let r = scan(Some(&thin), &opts(false));
        let c = r.get("orphan_originals").unwrap();
        assert_eq!(c.fixed, 0);
        assert!(c.notes[0].contains("more than expected"));
        assert!(a.join("media/ab/o0.mp4").exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
