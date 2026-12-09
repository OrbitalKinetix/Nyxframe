//! Admin (/admin, site owner): tabs loaded on first open — overview,
//! users (search, sort, paging, manage drawer: ban / unban / delete),
//! reports, flagged media, background music, storage + the storage doctor,
//! speed (slow requests, heaviest statements), audit log — plus the site settings / incident / music / tag forms.

use crate::dom::*;
use crate::util::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::Element;

struct A {
    loaded: RefCell<Vec<String>>,
    user_offset: Cell<i64>,
    report_status: RefCell<String>,
    timer: Cell<i32>,
}

fn table(cols: &[&str], rows: Vec<String>) -> String {
    let body: String = rows.concat();
    format!(
        r#"<div class="table simple"><div class="tr th">{}</div>{}</div>"#,
        cols.iter().map(|c| format!("<span>{c}</span>")).collect::<String>(),
        if body.is_empty() { r#"<div class="empty small">Nothing here.</div>"#.to_string() } else { body }
    )
}

async fn load_users(a: Rc<A>, reset: bool) -> Result<(), ApiErr> {
    if reset {
        a.user_offset.set(0);
    }
    let qv = q("#admin-user-q").map(|e| value(&e)).unwrap_or_default();
    let sort = q("#admin-user-sort").map(|e| value(&e)).unwrap_or_default();
    let d = get(&format!("/api/admin/users?q={}&sort={sort}&limit=40&offset={}", enc(qv.trim()), a.user_offset.get())).await?;
    let html: String = arr(&d["users"])
        .iter()
        .map(|u| {
            format!(
                r#"<div class="tr urow" data-uid="{}">{}<span><b>{}</b><br><a class="dim" href="/users/{}">@{}</a></span><span>{}{}</span><span class="num">{} posts</span><span class="num">{}</span><span class="dim">{}</span><span class="rowacts"><button class="btn sm" data-user-open="{}">Manage</button></span></div>"#,
                id(u, "id"),
                avatar(u, ""),
                esc(u["display_name"].as_str().filter(|x| !x.is_empty()).or(u["username"].as_str()).unwrap_or("")),
                esc(s(u, "username")),
                esc(s(u, "username")),
                if truthy(&u["banned"]) || !u["banned_at"].is_null() { r#"<span class="pill bad">Banned</span>"# } else { "" },
                if truthy(&u["site_owner"]) { r#"<span class="pill">Owner</span>"# } else { "" },
                id(u, "post_count"),
                bytes(n(u, "storage_bytes")),
                { let a = ago(s(u, "last_seen_at")); if a.is_empty() { "never".to_string() } else { a } },
                id(u, "id")
            )
        })
        .collect();
    let Some(bx) = q("#admin-users") else { return Ok(()) };
    if reset {
        bx.set_inner_html(&format!(r#"<p class="dim">{} users</p><div class="table simple" id="admin-user-rows">{html}</div>"#, id(&d, "total_users")));
    } else if let Some(rows) = q("#admin-user-rows") {
        let _ = rows.insert_adjacent_html("beforeend", &html);
    }
    a.user_offset.set(a.user_offset.get() + 40);
    if let Some(m) = q("#admin-users-more") {
        set_hidden(&m, !truthy(&d["has_more"]));
    }
    Ok(())
}

async fn load_reports(a: Rc<A>) -> Result<(), ApiErr> {
    let st = a.report_status.borrow().clone();
    let d = get(&format!("/api/admin/reports?status={st}&limit=60")).await?;
    let html: String = arr(&d["reports"])
        .iter()
        .map(|r| {
            let rid = id(r, "id");
            format!(
                r#"<div class="report">{}<div><b><a href="/media/{}">{}</a></b><span class="dim"> by @{}</span><p><span class="pill">{}</span> {}</p><span class="dim">Reported by @{} · {}</span></div>{}</div>"#,
                if s(r, "media_thumb_url").is_empty() { String::new() } else { format!(r#"<img src="{}" alt="">"#, esc(s(r, "media_thumb_url"))) },
                id(r, "media_id"),
                esc(r["media_title"].as_str().filter(|x| !x.is_empty()).unwrap_or("Untitled")),
                esc(s(r, "media_owner_username")),
                esc(s(r, "reason")),
                esc(s(r, "details")),
                esc(s(r, "reporter_username")),
                ago(s(r, "created_at")),
                if s(r, "status") == "open" {
                    format!(r#"<div class="acts"><button class="btn sm" data-report-resolve="{rid}" data-status="dismissed">Dismiss</button><button class="btn sm" data-report-resolve="{rid}" data-status="reviewed">Mark reviewed</button><button class="btn sm danger" data-report-resolve="{rid}" data-status="reviewed" data-delete="1">Delete post</button></div>"#)
                } else {
                    String::new()
                }
            )
        })
        .collect();
    if let Some(bx) = q("#admin-reports") {
        bx.set_inner_html(if html.is_empty() { r#"<div class="empty small">No reports.</div>"# } else { &html });
    }
    Ok(())
}

/// Admin > Music: tracks (art, title, artist, stations, on/off, trims,
/// volume, order, stats, preview), stations, uploads and link imports.
async fn load_music() -> Result<(), ApiErr> {
    let d = get("/api/admin/background-music").await?;
    let tracks = arr(&d["tracks"]);
    let stations = arr(&d["stations"]);
    let Some(bx) = q("#admin-music") else { return Ok(()) };
    if !truthy(&d["migrated"]) {
        bx.set_inner_html(r#"<p class="pill bad">Apply scripts/pg_music_overhaul.sql to manage stations, trims and imports.</p>"#);
        return Ok(());
    }
    let listening = &d["listening"];
    let st_rows: String = stations
        .iter()
        .map(|st| {
            let slug = s(st, "slug");
            format!(
                r#"<div class="mstation" data-station="{slug}"><input type="color" value="{}" aria-label="Colour"><input class="mname" value="{}" aria-label="Name"><input class="mdesc" value="{}" placeholder="Description"><label><input type="checkbox" class="men"{}> On</label><span class="dim">{} listening</span><button class="btn sm" data-station-save="{slug}">Save</button></div>"#,
                esc(s(st, "color")),
                esc(s(st, "name")),
                esc(s(st, "description")),
                if truthy(&st["enabled"]) { " checked" } else { "" },
                id(listening, slug)
            )
        })
        .collect();
    let rows: String = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| {
            let tid = id(t, "id");
            let on_st: Vec<String> = arr(&t["stations"]).iter().filter_map(|x| x.as_str().map(str::to_string)).collect();
            let checks: String = stations.iter().map(|st| format!(r#"<label class="mchk"><input type="checkbox" value="{}"{}>{}</label>"#, esc(s(st, "slug")), if on_st.iter().any(|x| x == s(st, "slug")) { " checked" } else { "" }, esc(s(st, "name")))).collect();
            let art = t["art_url"].as_str().map(|u| format!(r#"<img src="{}" alt="">"#, esc(u))).unwrap_or_else(|| crate::notify::track_art(s(t, "title")));
            let dur = n(t, "duration_seconds");
            format!(
                r#"<div class="mtrack{}" data-track="{tid}">
                  <div class="mart">{art}</div>
                  <div class="mmain">
                    <div class="mline"><input class="mtitle" value="{}" aria-label="Title"><input class="martist" value="{}" placeholder="Artist" aria-label="Artist"><label class="mon"><input type="checkbox" class="menabled"{}> Plays</label></div>
                    <div class="mline">{checks}</div>
                    <div class="mline small"><label>Start <input type="number" class="mts" min="0" step="0.5" value="{}"></label><label>End <input type="number" class="mte" min="0" step="0.5" value="{}" title="0 = to the end"></label><label>Volume <input type="number" class="mvol" min="-12" max="6" step="0.5" value="{}"> dB</label>
                      <span class="dim">{} · {} · ▶ {} · skips {}%{}</span></div>
                    <audio controls preload="none" src="{}"></audio>
                  </div>
                  <div class="macts"><button class="btn sm" data-air="play_now" title="Play it now, for everyone">On air</button><button class="btn sm" data-air="play_next" title="Play it after the current track">Next</button><button class="iconbtn" data-move="-1" aria-label="Up"{}>↑</button><button class="iconbtn" data-move="1" aria-label="Down"{}>↓</button><button class="btn sm" data-track-save>Save</button><button class="btn sm" data-reprocess title="Convert again from the upload">Redo</button><button class="iconbtn" data-music-delete="{tid}" aria-label="Delete">✕</button></div>
                </div>"#,
                if truthy(&t["processing"]) { " processing" } else { "" },
                esc(s(t, "title")),
                esc(s(t, "artist")),
                if truthy(&t["enabled"]) { " checked" } else { "" },
                n(t, "trim_start"),
                n(t, "trim_end"),
                n(t, "volume_db"),
                if truthy(&t["processing"]) { "converting…".to_string() } else if dur > 0.0 { format!("{}:{:02}", dur as i64 / 60, dur as i64 % 60) } else { "–".into() },
                t["loudness_lufs"].as_f64().map(|l| format!("{l:.0} LUFS → -16")).unwrap_or_else(|| "not measured".into()),
                compact(n(t, "plays")),
                n(t, "skip_rate"),
                t["source_url"].as_str().map(|u| format!(r#" · <a href="{}" target="_blank" rel="noopener">source</a>"#, esc(u))).unwrap_or_default(),
                esc(s(t, "url")),
                if i == 0 { " disabled" } else { "" },
                if i + 1 == tracks.len() { " disabled" } else { "" },
            )
        })
        .collect();
    // Link imports: what's downloading, converting, done, or why it failed.
    let imports = arr(&d["imports"]);
    let busy = imports.iter().any(|j| matches!(s(j, "state"), "queued" | "listing" | "downloading" | "converting")) || tracks.iter().any(|t| truthy(&t["processing"]));
    let imp_rows: String = imports
        .iter()
        .map(|j| {
            let st = s(j, "state");
            let label = match st {
                "queued" => "Waiting",
                "listing" => "Reading playlist",
                "downloading" => "Downloading",
                "converting" => "Converting",
                "done" => "Added",
                _ => "Failed",
            };
            let name = if s(j, "title").is_empty() { s(j, "url") } else { s(j, "title") };
            let why = if st == "failed" { format!(r#" <span class="dim">— {}</span>"#, esc(s(j, "error"))) } else { String::new() };
            format!(r#"<div class="mimport {}"><span class="pill{}">{label}</span> <a href="{}" target="_blank" rel="noopener">{}</a>{why}</div>"#, esc(st), if st == "failed" { " bad" } else if st == "done" { " good" } else { "" }, esc(s(j, "url")), esc(name))
        })
        .collect();
    let imp_html = if imp_rows.is_empty() { String::new() } else { format!(r#"<h3>Imports</h3><p class="dim">Links up to 4 hours long; long mixes take a few minutes to download and level.</p><div class="mimports">{imp_rows}</div>"#) };
    if busy {
        poll_music();
    }
    let air = get("/api/background-music/now").await.unwrap_or_default();
    let choice = air["station"]["choice"].as_str().unwrap_or("auto").to_string();
    let opts: String = std::iter::once(("auto".to_string(), "Auto (Night from 22:00 to 06:00)".to_string()))
        .chain(std::iter::once(("all".to_string(), "Everything".to_string())))
        .chain(stations.iter().filter(|st| truthy(&st["enabled"])).map(|st| (s(st, "slug").to_string(), s(st, "name").to_string())))
        .map(|(v, l)| format!(r#"<option value="{}"{}>{}</option>"#, esc(&v), if v == choice { " selected" } else { "" }, esc(&l)))
        .collect();
    let on_air = match air["current"].as_object() {
        Some(_) => format!(
            r#"<b>{}</b> <span class="dim">{} · on {} · {} listening</span>"#,
            esc(s(&air["current"], "title")),
            esc(if s(&air["current"], "artist").is_empty() { "Nyxframe Radio" } else { s(&air["current"], "artist") }),
            esc(air["station"]["name"].as_str().unwrap_or("Everything")),
            id(&air, "listening")
        ),
        None => r#"<span class="dim">Off the air (no playable tracks).</span>"#.to_string(),
    };
    let next: Vec<String> = arr(&air["next"]).iter().take(3).map(|t| esc(s(t, "title"))).collect();
    bx.set_inner_html(&format!(
        r#"{imp_html}<h3>On the air</h3><p class="dim">The background music is one site radio: every visitor, on every device, hears the same track at the same moment. Skips and picks here play for everyone.</p>
        <div class="mair"><div>{on_air}</div><div class="dim">Up next: {}</div>
        <div class="row-actions"><button class="btn sm" data-air="skip">Skip for everyone</button><label>Station <select data-air-station>{opts}</select></label></div></div>
        <h3>Stations</h3><p class="dim">The station plays site-wide; "Night" takes over on its own from 22:00 when the radio is on Auto.</p><div class="mstations">{st_rows}</div>
        <h3>Tracks <span class="dim">{} of {}</span></h3><p class="dim">Every track is converted to AAC and levelled to -16 LUFS, so none is louder than the next. Trims and volume apply right away; no re-conversion.</p><div class="mtracks">{}</div>"#,
        if next.is_empty() { "—".to_string() } else { next.join(" · ") },
        tracks.len(),
        id(&d, "max_tracks"),
        if rows.is_empty() { r#"<div class="empty small">No tracks yet.</div>"#.to_string() } else { rows }
    ));
    Ok(())
}

thread_local! {
    static MUSIC_POLL_AT: Cell<f64> = const { Cell::new(0.0) };
}

/// Refreshes Admin > Music every 4 s while imports or conversions run
/// (one timer at a time; page timers stop on navigation).
fn poll_music() {
    let now = js_sys::Date::now();
    if now - MUSIC_POLL_AT.with(Cell::get) < 3500.0 {
        return;
    }
    MUSIC_POLL_AT.with(|c| c.set(now));
    after(4000, || {
        if q("#admin-music").is_some() {
            spawn(async {
                let _ = load_music().await;
            });
        }
    });
}

/// Saves one track row from its inputs.
fn track_payload(row: &Element) -> Value {
    let v = |sel: &str| qin(row, sel).map(|e| value(&e)).unwrap_or_default();
    let num = |sel: &str| v(sel).parse::<f64>().unwrap_or(0.0);
    let stations: Vec<String> = qall_in(row, ".mchk input").iter().filter(|c| checked(c)).map(value).collect();
    json!({
        "title": v(".mtitle"), "artist": v(".martist"), "enabled": qin(row, ".menabled").is_some_and(|c| checked(&c)),
        "stations": stations, "trim_start": num(".mts"), "trim_end": num(".mte"), "volume_db": num(".mvol"),
    })
}

/// Clicks in Admin > Music (delegated from the admin page).
fn music_click(e: &web_sys::Event) -> bool {
    let row = closest(e, "[data-track]");
    let tid = row.as_ref().and_then(|r| data(r, "track")).unwrap_or_default();
    if let Some(b) = closest(e, "[data-air]") {
        let action = data(&b, "air").unwrap_or_default();
        let track: Option<i64> = tid.parse().ok();
        guard(async move {
            post("/api/admin/background-music/air", json!({ "action": action, "track_id": track })).await?;
            toast_kind(match action.as_str() { "skip" => "Skipped for everyone.", "play_now" => "On the air for everyone.", _ => "Plays next." }, "good");
            load_music().await
        });
        return true;
    }
    if let (Some(_), Some(r)) = (closest(e, "[data-track-save]"), row.clone()) {
        let body = track_payload(&r);
        guard(async move {
            patch(&format!("/api/admin/background-music/{tid}"), body).await?;
            toast_kind("Saved.", "good");
            Ok(())
        });
        return true;
    }
    if closest(e, "[data-reprocess]").is_some() {
        guard(async move {
            post(&format!("/api/admin/background-music/{tid}/reprocess"), json!({})).await?;
            toast_kind("Converting again…", "good");
            load_music().await
        });
        return true;
    }
    if let (Some(b), Some(r)) = (closest(e, "[data-move]"), row) {
        let dir: i32 = data(&b, "move").and_then(|d| d.parse().ok()).unwrap_or(0);
        let mut ids: Vec<i64> = qall("[data-track]").iter().filter_map(|x| data(x, "track")?.parse().ok()).collect();
        let me: i64 = data(&r, "track").and_then(|x| x.parse().ok()).unwrap_or(0);
        if let Some(i) = ids.iter().position(|x| *x == me) {
            let j = i as i32 + dir;
            if j >= 0 && (j as usize) < ids.len() {
                ids.swap(i, j as usize);
                guard(async move {
                    post("/api/admin/background-music/reorder", json!({ "ids": ids })).await?;
                    load_music().await
                });
            }
        }
        return true;
    }
    if let Some(b) = closest(e, "[data-station-save]") {
        let slug = data(&b, "station-save").unwrap_or_default();
        let Some(r) = b.closest(".mstation").ok().flatten() else { return true };
        let v = |sel: &str| qin(&r, sel).map(|e| value(&e)).unwrap_or_default();
        let body = json!({ "name": v(".mname"), "description": v(".mdesc"), "color": v("input[type=color]"), "enabled": qin(&r, ".men").is_some_and(|c| checked(&c)) });
        guard(async move {
            patch(&format!("/api/admin/music-stations/{slug}"), body).await?;
            toast_kind("Station saved.", "good");
            Ok(())
        });
        return true;
    }
    false
}

fn render_doctor(doc_el: &Element, r: &Value, running: bool) {
    let head = format!(
        r#"<h3>Storage doctor</h3><p class="dim">Checks every file on both drives against the database every 6 hours: temp leftovers, unreferenced originals (quarantined 30 days, never deleted outright), copies on two drives, missing files, caches of deleted posts, dead renditions, stuck encode slots, empty folders.</p><div class="row"><button class="btn sm" id="doctor-dry">Check only</button><button class="btn sm" id="doctor-run">Clean up now</button>{}</div>"#,
        if running { r#"<span class="dim">A pass is running…</span>"# } else { "" }
    );
    if r.is_null() {
        doc_el.set_inner_html(&format!(r#"{head}<div class="empty small">No pass has run yet.</div>"#));
        return;
    }
    let when: String = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(n(r, "ran_at") * 1000.0)).to_iso_string().into();
    let when_ago = ago(&when);
    let kp = format!(
        r#"<div class="kpis"><div class="kpi"><span>{}</span><b>{}</b></div><div class="kpi"><span>Found</span><b>{}</b></div><div class="kpi"><span>Fixed</span><b>{}</b></div><div class="kpi"><span>Freed</span><b>{}</b></div><div class="kpi"><span>Missing files</span><b>{}</b></div></div>"#,
        if truthy(&r["dry_run"]) { "Dry run" } else { "Last pass" },
        if when_ago.is_empty() { "just now".into() } else { when_ago },
        compact(n(r, "found")),
        compact(n(r, "fixed")),
        bytes(n(r, "freed_bytes")),
        compact(n(r, "missing"))
    );
    let err = if s(r, "db_error").is_empty() { String::new() } else { format!(r#"<p class="pill bad">Database: {}</p>"#, esc(s(r, "db_error"))) };
    let rows: Vec<String> = arr(&r["checks"])
        .iter()
        .map(|c| {
            let more: Vec<String> = arr(&c["notes"]).iter().chain(arr(&c["samples"]).iter()).filter_map(|x| x.as_str().map(str::to_string)).collect();
            format!(
                r#"<div class="tr"><span>{}{}</span><span class="num">{}</span><span class="num">{}</span><span class="num">{}</span></div>"#,
                esc(s(c, "label")),
                if more.is_empty() { String::new() } else { format!(r#"<details><summary class="dim">details</summary><pre class="small">{}</pre></details>"#, esc(&more.join("\n"))) },
                id(c, "found"),
                id(c, "fixed"),
                bytes(n(c, "bytes"))
            )
        })
        .collect();
    doc_el.set_inner_html(&format!("{head}{kp}{err}{}", table(&["Check", "Found", "Fixed", "Size"], rows)));
}

fn wire_doctor(doc_el: Element) {
    for (sel, dry) in [("#doctor-dry", true), ("#doctor-run", false)] {
        let Some(b) = q(sel) else { continue };
        let d2 = doc_el.clone();
        on(&b, "click", move |_| {
            if !dry && !confirm("Clean up now? Unreferenced originals are quarantined, not deleted.") {
                return;
            }
            for b in qall_in(&d2, "button") {
                set_disabled(&b, true);
            }
            let d3 = d2.clone();
            guard(async move {
                let r = post("/api/admin/cleanup/run", json!({ "dry_run": dry })).await?;
                render_doctor(&d3, &r["report"], false);
                wire_doctor(d3.clone());
                let rep = &r["report"];
                toast_kind(&if dry { format!("Found {} item(s).", id(rep, "found")) } else { format!("Fixed {}, freed {}.", id(rep, "fixed"), bytes(n(rep, "freed_bytes"))) }, "good");
                Ok(())
            });
        });
    }
}

async fn load_storage() -> Result<(), ApiErr> {
    let d = get("/api/admin/storage").await?;
    let Some(bx) = q("#admin-storage") else { return Ok(()) };
    // Quota per account (server upload.rs): used share, "none" = no limit.
    let users: Vec<String> = arr(&d["by_user"])
        .iter()
        .map(|u| {
            let quota = if u["quota_bytes"].is_null() {
                r#"<span class="dim">none</span>"#.to_string()
            } else {
                let pct = if n(u, "quota_bytes") > 0.0 { n(u, "total_bytes") / n(u, "quota_bytes") * 100.0 } else { 0.0 };
                format!(r#"<span class="{}">{:.0}% of {}</span>"#, if pct >= 90.0 { "bad" } else { "dim" }, pct, bytes(n(u, "quota_bytes")))
            };
            format!(r#"<div class="tr"><a href="/users/{}">{}</a><span class="num">{}</span><span class="num">{}</span><span class="num">{quota}</span></div>"#, esc(s(u, "username")), esc(s(u, "display_name")), id(u, "item_count"), bytes(n(u, "total_bytes")))
        })
        .collect();
    let limits = format!(
        r#"<p class="{}">{}Uploads keep {} free on the drive they land on. Account quota: {}.</p>"#,
        if truthy(&d["uploads_paused"]) { "bad" } else { "dim" },
        if truthy(&d["uploads_paused"]) { "Uploads are paused: no drive has room. " } else { "" },
        bytes(n(&d, "upload_reserve_bytes")),
        if n(&d, "user_quota_bytes") > 0.0 { bytes(n(&d, "user_quota_bytes")) } else { "none (GALLERY_USER_QUOTA_GB)".to_string() }
    );
    bx.set_inner_html(&format!(
        r#"<div class="kpis"><div class="kpi"><span>Originals</span><b>{}</b></div><div class="kpi"><span>Posts</span><b>{}</b></div><div class="kpi"><span>Caches</span><b>{}</b></div><div class="kpi"><span>Orphaned</span><b>{}</b></div></div>{}<h3>Largest accounts</h3>{limits}{}"#,
        bytes(n(&d, "total_bytes")),
        compact(n(&d, "total_items")),
        bytes(n(&d, "cache_total_bytes")),
        bytes(n(&d, "orphan_bytes")),
        if id(&d, "orphan_count") > 0 { format!(r#"<button class="btn" id="purge-orphans">Delete {} orphaned files</button>"#, id(&d, "orphan_count")) } else { String::new() },
        table(&["Account", "Posts", "Size", "Quota"], users)
    ));
    if let Some(p) = q("#purge-orphans") {
        on(&p, "click", |_| {
            if !confirm("Delete orphaned cache files?") {
                return;
            }
            guard(async {
                let r = post("/api/admin/storage/purge-orphans", json!({})).await?;
                toast_kind(&format!("Freed {}.", bytes(n(&r, "freed_bytes"))), "good");
                load_storage().await
            });
        });
    }
    // Drives, HLS cache, quarantine.
    let drives: String = arr(&d["drives"])
        .iter()
        .map(|dr| {
            let (avail, total) = (n(dr, "available"), n(dr, "total"));
            let used_pct = if total > 0.0 { (100.0 - avail / total * 100.0).clamp(0.0, 100.0) } else { 0.0 };
            let tags = format!("{}{}", if truthy(&dr["primary"]) { r#" <span class="pill">uploads</span>"# } else { "" }, if truthy(&dr["large"]) { r#" <span class="pill">big files</span>"# } else { "" });
            format!(
                r#"<div class="drive"><div class="row"><code>{}</code>{tags}<span class="grow"></span><span class="{}">{} free of {}</span></div><div class="meter"><i style="width:{used_pct:.1}%"></i></div></div>"#,
                esc(s(dr, "root")),
                if used_pct >= 92.0 { "bad" } else { "dim" },
                bytes(avail),
                bytes(total)
            )
        })
        .collect();
    let hls = &d["hls"];
    let hls_line = if hls.is_null() {
        r#"<p class="dim">HLS cache: measured on the next trim pass (every 30 minutes).</p>"#.to_string()
    } else {
        let per: Vec<String> = arr(&hls["roots"]).iter().map(|r| format!("{} on <code>{}</code>", bytes(n(r, "hls_bytes")), esc(s(r, "root")))).collect();
        format!(
            r#"<p class="dim">HLS cache: {} ({}). Floor {}% free per drive{}; last pass trimmed {} rendition(s), {}.</p>"#,
            bytes(n(hls, "hls_total_bytes")),
            per.join(", "),
            n(hls, "floor_pct"),
            if n(hls, "cap_bytes") > 0.0 { format!(", cap {}", bytes(n(hls, "cap_bytes"))) } else { String::new() },
            id(hls, "trimmed"),
            bytes(n(hls, "freed_bytes"))
        )
    };
    let q_rows: Vec<String> = arr(&d["quarantine"])
        .iter()
        .map(|f| {
            format!(
                r#"<div class="tr"><span><code>{}</code><br><span class="dim small">{}</span></span><span class="num">{}</span><span class="num">{} days</span><span class="row"><button class="btn sm" data-q-restore="{}" data-q-root="{}">Restore</button><button class="btn sm danger" data-q-delete="{}" data-q-root="{}">Delete</button></span></div>"#,
                esc(s(f, "path")),
                esc(s(f, "drive")),
                bytes(n(f, "bytes")),
                id(f, "days_left"),
                esc(s(f, "path")),
                id(f, "root"),
                esc(s(f, "path")),
                id(f, "root")
            )
        })
        .collect();
    let extra = make("div", "");
    extra.set_inner_html(&format!(
        r#"<h3>Drives</h3>{drives}{hls_line}<h3>Quarantine</h3><p class="dim">{} file(s), {}. Files no post pointed at; the storage doctor deletes each 30 days after it was quarantined.</p>{}"#,
        arr(&d["quarantine"]).len(),
        bytes(n(&d, "quarantine_bytes")),
        table(&["File", "Size", "Left", ""], q_rows)
    ));
    let _ = bx.prepend_with_node_1(&extra);
    for b in qall_in(&extra, "[data-q-restore], [data-q-delete]") {
        let b2 = b.clone();
        on(&b, "click", move |_| {
            let restore = b2.has_attribute("data-q-restore");
            let path = data(&b2, if restore { "q-restore" } else { "q-delete" }).unwrap_or_default();
            let root: i64 = data(&b2, "q-root").and_then(|r| r.parse().ok()).unwrap_or(-1);
            if !restore && !confirm(&format!("Delete {path} now? This can't be undone.")) {
                return;
            }
            set_disabled(&b2, true);
            guard(async move {
                let url = if restore { "/api/admin/quarantine/restore" } else { "/api/admin/quarantine/delete" };
                post(url, json!({ "root": root, "path": path })).await?;
                toast_kind(if restore { "Restored." } else { "Deleted." }, "good");
                load_storage().await
            });
        });
    }
    let doc_el = make("div", "");
    doc_el.set_id("storage-doctor");
    let _ = bx.prepend_with_node_1(&doc_el);
    let dr = get("/api/admin/cleanup").await?;
    render_doctor(&doc_el, &dr["report"], truthy(&dr["running"]));
    wire_doctor(doc_el);
    Ok(())
}

async fn load_speed() -> Result<(), ApiErr> {
    let d = get("/api/admin/speed").await?;
    let Some(bx) = q("#admin-speed") else { return Ok(()) };
    let ms = |v: f64| if v >= 100.0 { format!("{:.0} ms", v) } else { format!("{:.1} ms", v) };
    let queries: Vec<String> = arr(&d["queries"])
        .iter()
        .map(|x| format!(r#"<div class="tr"><code class="sql">{}</code><span class="num">{}</span><span class="num">{}</span><span class="num">{}</span><span class="num">{}</span></div>"#, esc(s(x, "sql")), compact(n(x, "calls")), ms(n(x, "total_ms")), ms(n(x, "mean_ms")), ms(n(x, "max_ms"))))
        .collect();
    let slow: Vec<String> = arr(&d["slow_requests"])
        .iter()
        .map(|x| format!(r#"<div class="tr"><span class="dim">{}</span><code>{} {}</code><span class="num">{}</span><span class="num">{}</span><span class="num">{}</span><span class="num">{}</span></div>"#, esc(s(x, "at")), esc(s(x, "method")), esc(s(x, "path")), id(x, "status"), ms(n(x, "ms")), ms(n(x, "db_ms")), id(x, "queries")))
        .collect();
    let pg = if truthy(&d["pg_stat_statements_available"]) {
        let rows: Vec<String> = arr(&d["pg_stat_statements"])
            .iter()
            .map(|x| format!(r#"<div class="tr"><code class="sql">{}</code><span class="num">{}</span><span class="num">{}</span><span class="num">{}</span><span class="num">{}</span></div>"#, esc(s(x, "sql")), compact(n(x, "calls")), ms(n(x, "total_ms")), ms(n(x, "mean_ms")), compact(n(x, "disk_blocks"))))
            .collect();
        format!("<h3>Postgres (pg_stat_statements)</h3>{}", table(&["Statement", "Calls", "Total", "Mean", "Disk reads"], rows))
    } else {
        r#"<h3>Postgres</h3><p class="dim">pg_stat_statements isn't installed in this database yet (run scripts/pg_add_speed.sql).</p>"#.to_string()
    };
    let up = n(&d, "uptime_seconds");
    let g = &d["gpu"];
    let gpu = {
        let state = s(g, "state");
        let what = match state {
            "ok" => "Healthy".to_string(),
            "paused" => format!("Paused: {}", s(g, "reason")),
            "wedged" => format!("Stuck: {}. Restart the computer to clear it; the site keeps running.", s(g, "reason")),
            "broken" => format!("Test encode failing: {}", s(g, "reason")),
            "unreachable" => "The GPU worker (nyxframe-gpu) isn't answering".to_string(),
            "" => "Unknown".to_string(),
            _ => "Starting".to_string(),
        };
        let counts = if g["done"].is_number() { format!(" · {} running · {} done · {} stopped · {} faults", n(g, "jobs"), compact(n(g, "done")), n(g, "killed"), n(g, "faults")) } else { String::new() };
        format!(r#"<h3>GPU encoder</h3><p class="{}">{}<span class="dim"> ({}){}</span></p>"#, if state == "ok" { "" } else { "warn" }, esc(&what), esc(s(g, "mode")), counts)
    };
    bx.set_inner_html(&format!(
        r#"<div class="row"><span class="dim">Counting for {}</span><span class="grow"></span><button class="btn sm" id="speed-refresh">Refresh</button><button class="btn sm" id="speed-reset">Reset</button></div>{gpu}<h3>Slow requests (over 250 ms)</h3>{}<h3>Heaviest statements</h3>{}{pg}"#,
        if up >= 3600.0 { format!("{:.1} h", up / 3600.0) } else { format!("{:.0} min", up / 60.0) },
        table(&["When", "Request", "Status", "Time", "Database", "Queries"], slow),
        table(&["Statement", "Calls", "Total", "Mean", "Max"], queries)
    ));
    if let Some(b) = q("#speed-refresh") {
        on(&b, "click", |_| guard(load_speed()));
    }
    if let Some(b) = q("#speed-reset") {
        on(&b, "click", |_| {
            if !confirm("Reset the speed counters?") {
                return;
            }
            guard(async {
                post("/api/admin/speed/reset", json!({})).await?;
                load_speed().await
            });
        });
    }
    Ok(())
}

fn load_tab(a: &Rc<A>, tab: &str) {
    let a = a.clone();
    let tab = tab.to_string();
    spawn(async move {
        let r = match tab.as_str() {
            "overview" => {
                let rows: Vec<String> = arr(&boot()["request_stats"])
                    .iter()
                    .take(15)
                    .map(|v| format!(r#"<div class="tr"><code>{}</code><span class="num">{}</span><span class="num">{} ms</span><span class="num">{} ms</span><span class="num">{}</span></div>"#, esc(s(v, "route")), compact(n(v, "count")), n(v, "avg_ms"), n(v, "p95_ms"), id(v, "error_count")))
                    .collect();
                if let Some(t) = q("#endpoint-table") {
                    t.set_inner_html(&table(&["Endpoint", "Requests", "Avg", "p95", "Errors"], rows));
                }
                Ok(())
            }
            "users" => load_users(a, true).await,
            "reports" => load_reports(a).await,
            "flagged" => async {
                let d = get("/api/admin/flagged-media").await?;
                let media = arr(&d["media"]);
                if let Some(bx) = q("#admin-flagged") {
                    bx.set_inner_html(&if media.is_empty() {
                        r#"<div class="empty small">Nothing flagged.</div>"#.to_string()
                    } else {
                        format!(
                            r#"<div class="grid">{}</div>"#,
                            media.iter().map(|m| format!(r#"<div class="removable">{}<div class="acts"><button class="btn sm" data-flag="{}" data-decision="clear">Fine</button><button class="btn sm danger" data-flag="{}" data-decision="adult">Mark 18+</button></div></div>"#, card(m), id(m, "id"), id(m, "id"))).collect::<String>()
                        )
                    });
                }
                Ok(())
            }
            .await,
            "music" => load_music().await,
            "youtube" => load_youtube().await,
            "storage" => load_storage().await,
            "speed" => load_speed().await,
            "audit" => async {
                let d = get("/api/admin/audit-log?limit=100").await?;
                let rows: Vec<String> = arr(&d["entries"])
                    .iter()
                    .map(|e| {
                        let detail = e["detail"].as_str().map(str::to_string).unwrap_or_else(|| if e["detail"].is_null() { String::new() } else { e["detail"].to_string() });
                        format!(
                            r#"<div class="tr"><span class="dim">{}</span><span>{}</span><code>{}</code><span>{} {}</span><span class="dim">{}</span></div>"#,
                            ago(s(e, "created_at")),
                            esc(e["actor_username"].as_str().unwrap_or("system")),
                            esc(s(e, "action")),
                            esc(s(e, "target_type")),
                            if e["target_id"].is_null() { String::new() } else { e["target_id"].to_string().trim_matches('"').to_string() },
                            esc(&detail.chars().take(120).collect::<String>())
                        )
                    })
                    .collect();
                if let Some(bx) = q("#admin-audit") {
                    bx.set_inner_html(&table(&["When", "Who", "Action", "Target", "Detail"], rows));
                }
                Ok(())
            }
            .await,
            _ => Ok(()),
        };
        if let Err(e) = r {
            toast_kind(&e.msg, "bad");
        }
    });
}

// ---- YouTube: cookies + yt-dlp nightly ----------------------------------------------------------------
fn when(secs: &Value) -> String {
    let Some(t) = secs.as_i64().filter(|t| *t > 0) else { return "never".into() };
    let d = (js_sys::Date::now() / 1000.0) as i64 - t;
    match d {
        d if d < 0 => {
            let a = -d;
            if a < 86_400 { format!("in {} h", a / 3600) } else { format!("in {} days", a / 86_400) }
        }
        d if d < 90 => "just now".into(),
        d if d < 5400 => format!("{} min ago", d / 60),
        d if d < 172_800 => format!("{} h ago", d / 3600),
        d => format!("{} days ago", d / 86_400),
    }
}

fn render_youtube(d: &Value) {
    let Some(bx) = q("#admin-youtube") else { return };
    let c = &d["cookies"];
    let y = &d["ytdlp"];
    let check = &c["check"];
    let (pill, label) = match check["state"].as_str().unwrap_or("") {
        "ok" => ("success", "Working"),
        "invalid" => ("critical", "Invalid — replace them"),
        "suspect" => ("warning", "Maybe invalid"),
        "missing" => ("warning", "None saved"),
        "untested" => ("info", "Not tested yet"),
        _ => ("info", "Not checked yet"),
    };
    let source = match s(c, "source") {
        "site" => "The site's own cookies",
        "shared" => "Shared with the music bots (read-only fallback)",
        _ => "None",
    };
    let sm = &c["summary"];
    let auth: Vec<String> = arr(&sm["auth"]).iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
    let expired: Vec<String> = arr(&sm["expired"]).iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
    let newer = !y["latest"].is_null() && s(y, "latest") != s(y, "installed") && !s(y, "installed").is_empty();
    let html = format!(
        r#"<div class="kpis">
             <div class="kpi"><span>Cookies</span><b><span class="pill {pill}">{label}</span></b></div>
             <div class="kpi"><span>In use</span><b class="small">{source}</b></div>
             <div class="kpi"><span>Sign-in cookies</span><b class="small">{auth}</b></div>
             <div class="kpi"><span>Expire</span><b class="small">{exp}</b></div>
           </div>
           <p class="dim">{msg} <span class="dim">· checked {checked} · file saved {saved} · {yt} YouTube cookies of {total}</span>{expired}</p>
           <div class="row-actions"><button class="btn sm" data-yt="test">Test now</button>{remove}</div>
           <h3>yt-dlp</h3>
           <div class="kpis">
             <div class="kpi"><span>Installed</span><b class="small"><code>{inst}</code></b></div>
             <div class="kpi"><span>Newest nightly</span><b class="small"><code>{latest}</code></b></div>
             <div class="kpi"><span>Last check</span><b class="small">{ychk}</b></div>
             <div class="kpi"><span>Last update</span><b class="small">{yup}</b></div>
           </div>
           <p class="dim">Nightly channel, checked every {every} minutes and installed as soon as a new build is out.{yerr}</p>
           <div class="row-actions"><button class="btn sm" data-yt="update">{ubtn}</button></div>"#,
        auth = if auth.is_empty() { "—".into() } else { esc(&auth.join(", ")) },
        exp = when(&sm["expires"]),
        msg = esc(check["message"].as_str().unwrap_or("")),
        checked = when(&check["at"]),
        saved = when(&c["updated_at"]),
        yt = sm["youtube"].as_i64().unwrap_or(0),
        total = sm["total"].as_i64().unwrap_or(0),
        expired = if expired.is_empty() { String::new() } else { format!(r#"<br><span class="err">Expired: {}</span>"#, esc(&expired.join(", "))) },
        remove = if truthy(&c["has_own"]) && truthy(&c["has_shared"]) { r#"<button class="btn sm danger" data-yt="remove">Use the shared cookies instead</button>"# } else { "" },
        inst = esc(y["installed"].as_str().unwrap_or("unknown")),
        latest = esc(y["latest"].as_str().unwrap_or("—")),
        ychk = when(&y["checked_at"]),
        yup = when(&y["updated_at"]),
        every = d["check_every_minutes"].as_i64().unwrap_or(20),
        yerr = y["last_error"].as_str().map(|e| format!(r#"<br><span class="err">{}</span>"#, esc(e))).unwrap_or_default(),
        ubtn = if newer { "Update now" } else { "Check now" },
    );
    bx.set_inner_html(&html);
}

async fn load_youtube() -> Result<(), ApiErr> {
    let d = get("/api/admin/youtube").await?;
    render_youtube(&d);
    Ok(())
}

/// Admin > Music: the site radio's station (for everyone).
fn wire_air() {
    let Some(bx) = q("#admin-music") else { return };
    on(&bx, "change", move |e| {
        let Some(sel) = e.target().and_then(|t| t.dyn_into::<Element>().ok()).filter(|t| t.has_attribute("data-air-station")) else { return };
        let station = value(&sel);
        guard(async move {
            post("/api/admin/background-music/air", json!({ "action": "station", "station": station })).await?;
            toast_kind("Station changed for everyone (from the next track).", "good");
            load_music().await
        });
    });
}

fn wire_youtube() {
    if let Some(bx) = q("#admin-youtube") {
        on(&bx, "click", move |e| {
            let Some(b) = closest(&e, "[data-yt]") else { return };
            let what = data(&b, "yt").unwrap_or_default();
            if what == "remove" && !confirm("Stop using the site's own cookies and go back to the shared ones?") {
                return;
            }
            let b2 = b.clone();
            guard(async move {
                set_disabled(&b2, true);
                text(&b2, if what == "update" { "Checking…" } else if what == "test" { "Testing…" } else { "Removing…" });
                let r = match what.as_str() {
                    "test" => post("/api/admin/youtube/cookies/test", json!({})).await,
                    "update" => post("/api/admin/youtube/update", json!({})).await,
                    _ => delete("/api/admin/youtube/cookies").await,
                };
                let out = load_youtube().await;
                let d = r?;
                if what == "test" {
                    toast_kind(d["message"].as_str().unwrap_or("Tested."), if truthy(&d["ok"]) { "good" } else { "bad" });
                } else if what == "update" {
                    toast_kind(&format!("yt-dlp {}", d["ytdlp"]["installed"].as_str().unwrap_or("checked")), "good");
                }
                out
            });
        });
    }
    if let Some(f) = q("#yt-cookie-file").and_then(|f| f.dyn_into::<web_sys::HtmlInputElement>().ok()) {
        let f2 = f.clone();
        on(&f, "change", move |_| {
            let Some(file) = f2.files().and_then(|l| l.get(0)) else { return };
            let f3 = f2.clone();
            spawn(async move {
                let t = wasm_bindgen_futures::JsFuture::from(file.text()).await.ok().and_then(|v| v.as_string()).unwrap_or_default();
                if let Some(ta) = q("[data-form=yt-cookies] textarea[name=text]") {
                    set_value(&ta, &t);
                }
                f3.set_value("");
                toast_kind(&format!("Loaded {} — press Replace cookies to save.", file.name()), "good");
            });
        });
    }
    if let Some(form) = q("[data-form=yt-cookies]") {
        let f2 = form.clone();
        on(&form, "submit", move |e| {
            e.prevent_default();
            let f3 = f2.clone();
            guard(async move {
                let ta = qin(&f3, "textarea[name=text]");
                let txt = ta.as_ref().map(value).unwrap_or_default();
                let test = qin(&f3, "input[name=test]").and_then(|i| i.dyn_into::<web_sys::HtmlInputElement>().ok()).is_some_and(|i| i.checked());
                let err = qin(&f3, ".err");
                if let Some(e) = &err {
                    text(e, if test { "Testing with YouTube…" } else { "" });
                }
                let btn = qin(&f3, "button.primary");
                if let Some(b) = &btn {
                    set_disabled(b, true);
                }
                let r = post("/api/admin/youtube/cookies", json!({ "text": txt, "test": test })).await;
                if let Some(b) = &btn {
                    set_disabled(b, false);
                }
                match r {
                    Ok(d) => {
                        if let Some(e) = &err {
                            text(e, "");
                        }
                        if let Some(t) = &ta {
                            set_value(t, "");
                        }
                        toast_kind(d["message"].as_str().unwrap_or("Cookies replaced."), "good");
                        load_youtube().await
                    }
                    Err(x) => {
                        if let Some(e) = &err {
                            text(e, &x.msg);
                        }
                        Ok(())
                    }
                }
            });
        });
    }
}

fn show(a: &Rc<A>, tab: &str) {
    for b in qall("[data-tab]") {
        class(&b, "on", data(&b, "tab").as_deref() == Some(tab));
    }
    for p in qall("[data-panel]") {
        set_hidden(&p, data(&p, "panel").as_deref() != Some(tab));
    }
    if !a.loaded.borrow().iter().any(|t| t == tab) {
        a.loaded.borrow_mut().push(tab.to_string());
        load_tab(a, tab);
    }
    replace_url(&format!("#{tab}"));
}

fn user_drawer(a: Rc<A>, uid: String) {
    guard(async move {
        let d = get(&format!("/api/admin/users/{uid}")).await?;
        let (u, c) = (d["user"].clone(), d["counts"].clone());
        let room = storage_block(&d["storage"]);
        let banned = truthy(&u["banned"]) || !u["banned_at"].is_null();
        let kpis: String = c
            .as_object()
            .map(|o| o.iter().take(8).map(|(k, v)| format!(r#"<div class="kpi"><span>{}</span><b>{}</b></div>"#, esc(&k.replace('_', " ")), v.as_f64().map(compact).unwrap_or_else(|| esc(&v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()))))).collect())
            .unwrap_or_default();
        let dlg = make("dialog", "drawer");
        dlg.set_inner_html(&format!(
            r#"<form method="dialog"><div class="drawer-head"><h2>{}</h2><button class="iconbtn" value="close">✕</button></div><p class="dim">@{} · {} · joined {}</p><div class="kpis">{kpis}</div>{room}{}<hr><div class="field"><label>Type the username to delete this account and everything it posted</label><input name="confirm"></div><button class="btn danger" type="button" data-act="delete">Delete account</button></form>"#,
            esc(u["display_name"].as_str().filter(|x| !x.is_empty()).or(u["username"].as_str()).unwrap_or("")),
            esc(s(&u, "username")),
            esc(u["email"].as_str().filter(|x| !x.is_empty()).unwrap_or("no email")),
            ago(s(&u, "created_at")),
            if banned {
                format!(r#"<p class="bad">Banned{}</p><button class="btn" type="button" data-act="unban">Unban</button>"#, if s(&u, "ban_reason").is_empty() { String::new() } else { format!(": {}", esc(s(&u, "ban_reason"))) })
            } else {
                r#"<div class="field"><label>Ban reason</label><input name="reason"></div><div class="field"><label>Until (blank = forever)</label><input type="date" name="until"></div><button class="btn" type="button" data-act="ban">Ban</button>"#.to_string()
            }
        ));
        if let Some(b) = doc().body() {
            let _ = b.append_child(&dlg);
        }
        let d2 = dlg.clone();
        on(&dlg, "close", move |_| d2.remove());
        let (d2, u2) = (dlg.clone(), u.clone());
        on(&dlg, "click", move |e| {
            let Some(act) = closest(&e, "[data-act]").and_then(|b| data(&b, "act")) else { return };
            let Some(f) = qin(&d2, "form") else { return };
            let uid = id(&u2, "id");
            let uname = s(&u2, "username").to_string();
            if act == "delete" && !confirm(&format!("Permanently delete @{uname}?")) {
                return;
            }
            let (d3, a2) = (d2.clone(), a.clone());
            guard(async move {
                match act.as_str() {
                    "ban" => {
                        post(&format!("/api/admin/users/{uid}/ban"), json!({ "reason": Some(fval(&f, "reason")).filter(|x| !x.is_empty()), "until": Some(fval(&f, "until")).filter(|x| !x.is_empty()) })).await?;
                    }
                    "unban" => {
                        post(&format!("/api/admin/users/{uid}/unban"), json!({})).await?;
                    }
                    "delete" => {
                        post(&format!("/api/admin/users/{uid}/delete"), json!({ "confirm_username": fval(&f, "confirm") })).await?;
                    }
                    "quota" | "quota-default" => {
                        let raw = fval(&f, "quota_gb");
                        let gb = if act == "quota-default" || raw.trim().is_empty() { Value::Null } else { json!(raw.trim()) };
                        let r = post(&format!("/api/admin/users/{uid}/quota"), json!({ "gb": gb })).await?;
                        if let Some(bx) = qin(&d3, "#user-room") {
                            bx.set_outer_html(&storage_block(&r["storage"]));
                        }
                        toast_kind("Storage limit saved.", "good");
                        return Ok(());
                    }
                    _ => return Ok(()),
                }
                toast_kind("Done.", "good");
                dialog_close(&d3);
                load_users(a2, true).await
            });
        });
        dialog_open(&dlg);
        Ok(())
    });
}

/// The account's storage in the user drawer: used, limit in force and the
/// field to set its own limit (blank = the site default, 0 = none).
fn storage_block(st: &Value) -> String {
    if st.is_null() {
        return String::new();
    }
    let used = bytes(n(st, "used_bytes"));
    if truthy(&st["site_owner"]) {
        return format!(r#"<div id="user-room"><h3>Storage</h3><p class="dim">Using {used}. Site owners have no limit.</p></div>"#);
    }
    let default = n(st, "default_quota_bytes");
    let default_label = if default > 0.0 { bytes(default) } else { "no limit".to_string() };
    let in_force = if st["quota_bytes"].is_null() {
        "no limit".to_string()
    } else {
        let q = n(st, "quota_bytes");
        format!("{:.0}% of {}", if q > 0.0 { n(st, "used_bytes") / q * 100.0 } else { 0.0 }, bytes(q))
    };
    let own = &st["own_quota_bytes"];
    let follows = own.is_null();
    let value = if follows { String::new() } else { format!("{}", (own.as_f64().unwrap_or(0.0) / 1_073_741_824.0 * 100.0).round() / 100.0) };
    format!(
        r#"<div id="user-room"><h3>Storage</h3><p class="dim">Using {used} · {in_force}{}</p><div class="field"><label>Limit in GB (blank = site default, {default_label}; 0 = no limit)</label><input name="quota_gb" inputmode="decimal" value="{}"></div><button class="btn" type="button" data-act="quota">Save limit</button>{}</div>"#,
        if follows { " (site default)".to_string() } else { " (set for this account)".to_string() },
        esc(&value),
        if follows { String::new() } else { r#" <button class="btn ghost" type="button" data-act="quota-default">Use site default</button>"#.to_string() }
    )
}

pub fn start() {
    let a = Rc::new(A { loaded: RefCell::new(Vec::new()), user_offset: Cell::new(0), report_status: RefCell::new("open".into()), timer: Cell::new(0) });
    wire_youtube();
    wire_air();
    for b in qall("[data-tab]") {
        let (a2, b2) = (a.clone(), b.clone());
        on(&b, "click", move |_| show(&a2, &data(&b2, "tab").unwrap_or_default()));
    }
    if let Some(i) = q("#admin-user-q") {
        let a2 = a.clone();
        on(&i, "input", move |_| {
            cancel(a2.timer.get());
            let a3 = a2.clone();
            a2.timer.set(after(250, move || {
                spawn(async move {
                    let _ = load_users(a3, true).await;
                });
            }));
        });
    }
    if let Some(sel) = q("#admin-user-sort") {
        let a2 = a.clone();
        on(&sel, "change", move |_| guard(load_users(a2.clone(), true)));
    }
    if let Some(m) = q("#admin-users-more") {
        let a2 = a.clone();
        on(&m, "click", move |_| guard(load_users(a2.clone(), false)));
    }
    for b in qall("[data-report-status]") {
        let (a2, b2) = (a.clone(), b.clone());
        on(&b, "click", move |_| {
            *a2.report_status.borrow_mut() = data(&b2, "report-status").unwrap_or_default();
            for x in qall("[data-report-status]") {
                class(&x, "on", x == b2);
            }
            guard(load_reports(a2.clone()));
        });
    }
    {
        let a2 = a.clone();
        on(&doc(), "click", move |e| {
            if let Some(rr) = closest(&e, "[data-report-resolve]") {
                let a3 = a2.clone();
                guard(async move {
                    post(&format!("/api/admin/reports/{}/resolve", data(&rr, "report-resolve").unwrap_or_default()), json!({ "status": data(&rr, "status"), "delete_media": rr.has_attribute("data-delete") })).await?;
                    toast_kind("Done.", "good");
                    load_reports(a3).await
                });
                return;
            }
            if let Some(fl) = closest(&e, "[data-flag]") {
                e.prevent_default();
                guard(async move {
                    post(&format!("/api/admin/flagged-media/{}/resolve", data(&fl, "flag").unwrap_or_default()), json!({ "decision": data(&fl, "decision") })).await?;
                    if let Some(r) = fl.closest(".removable").ok().flatten() {
                        r.remove();
                    }
                    Ok(())
                });
                return;
            }
            if music_click(&e) {
                return;
            }
            if let Some(md) = closest(&e, "[data-music-delete]") {
                if !confirm("Remove this track?") {
                    return;
                }
                guard(async move {
                    delete(&format!("/api/admin/background-music/{}", data(&md, "music-delete").unwrap_or_default())).await?;
                    load_music().await
                });
                return;
            }
            if let Some(ri) = closest(&e, "[data-resolve-incident]") {
                guard(async move {
                    post(&format!("/api/admin/incidents/{}/resolve", data(&ri, "resolve-incident").unwrap_or_default()), json!({})).await?;
                    reload();
                    Ok(())
                });
                return;
            }
            if let Some(uo) = closest(&e, "[data-user-open]") {
                user_drawer(a2.clone(), data(&uo, "user-open").unwrap_or_default());
            }
        });
    }
    for form in qall("form[data-form]:not([data-form=yt-cookies])") {
        let f2 = form.clone();
        on(&form, "submit", move |e| {
            e.prevent_default();
            let f = f2.clone();
            if let Some(err) = qin(&f, ".err") {
                text(&err, "");
            }
            let kind = data(&f, "form").unwrap_or_default();
            spawn(async move {
                let r: Result<(), ApiErr> = async {
                    match kind.as_str() {
                        "site" => {
                            patch(
                                "/api/admin/site-settings",
                                json!({ "announcement_message": fval(&f, "announcement_message"), "announcement_level": fval(&f, "announcement_level"), "announcement_active": fchecked(&f, "announcement_active"), "maintenance_message": fval(&f, "maintenance_message"), "maintenance_mode": fchecked(&f, "maintenance_mode") }),
                            )
                            .await?;
                        }
                        "incident" => {
                            post("/api/admin/incidents", json!({ "title": fval(&f, "title"), "severity": fval(&f, "severity"), "description": fval(&f, "description") })).await?;
                            reload();
                        }
                        "music-import" => {
                            let d = post("/api/admin/background-music/import", json!({ "url": fval(&f, "url"), "mode": fval(&f, "mode"), "count": fval(&f, "count").parse::<i64>().unwrap_or(10) })).await?;
                            toast_kind(&format!("Importing {} track(s); they appear as they finish.", id(&d, "requested")), "good");
                            load_music().await?;
                        }
                        "tag-rename" => {
                            let d = post("/api/admin/tags/rename", json!({ "from": fval(&f, "from"), "to": fval(&f, "to") })).await?;
                            toast_kind(&format!("Updated {} posts.", id(&d, "affected")), "good");
                        }
                        _ => {}
                    }
                    Ok(())
                }
                .await;
                match r {
                    Ok(()) => toast_kind("Saved.", "good"),
                    Err(x) => match qin(&f, ".err") {
                        Some(e) => text(&e, &x.msg),
                        None => toast_kind(&x.msg, "bad"),
                    },
                }
            });
        });
    }
    if let Some(from) = q("form[data-form=tag-rename] [name=from]") {
        let f2 = from.clone();
        on(&from, "change", move |_| {
            let t = value(&f2).trim().to_string();
            if t.is_empty() {
                return;
            }
            guard(async move {
                let d = get(&format!("/api/admin/tags/{}/usage", enc(&t))).await?;
                if let Some(u) = q("#tag-usage") {
                    text(&u, &format!("{} posts use #{t}", id(&d, "count")));
                }
                Ok(())
            });
        });
    }
    if let Some(mf) = q("#music-file").and_then(|m| m.dyn_into::<web_sys::HtmlInputElement>().ok()) {
        let m2 = mf.clone();
        on(&mf, "change", move |_| {
            let Some(file) = m2.files().and_then(|l| l.get(0)) else { return };
            guard(async move {
                toast_kind(&format!("Uploading {}…", file.name()), "");
                let fd = web_sys::FormData::new().map_err(|_| ApiErr::from("form"))?;
                let _ = fd.append_with_blob("file", &file);
                let name = file.name();
                let title = name.rsplit_once('.').map(|(a, _)| a.to_string()).unwrap_or(name);
                let _ = fd.append_with_str("title", &title);
                post_form("/api/admin/background-music", fd).await?;
                toast_kind("Track added; converting it now.", "good");
                load_music().await
            });
        });
    }
    let hash = win().location().hash().unwrap_or_default();
    let tab = hash.trim_start_matches('#');
    show(&a, if tab.is_empty() { "overview" } else { tab });
}
