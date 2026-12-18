//! Playlist imports (/upload/playlists): the add / edit form (placement
//! rules from `nyxframe_forms`, the same code the server checks with), the
//! list of playlists with counts and per-video actions, saved (removed)
//! playlists, and a refresh while something is importing.

use crate::dom::*;
use crate::util::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::Element;

const ORD: [&str; 6] = ["Second", "Third", "Fourth", "Fifth", "Sixth", "Seventh"];

struct P {
    form: Element,
    list: Element,
    maxc: usize,
    maxs: usize,
    editing: RefCell<Option<Value>>,
    playlists: RefCell<Vec<Value>>,
    open: RefCell<Vec<i64>>,
    timer: Cell<i32>,
}

fn cat_inputs(p: &P) -> Vec<Element> {
    let mut v: Vec<Element> = field(&p.form, "category").into_iter().collect();
    v.extend(qall("input[data-pl-extra]"));
    v
}

fn sub_inputs() -> Vec<Element> {
    qall("input[data-pl-sub]")
}

fn check(p: &P) -> String {
    let cs: Vec<String> = cat_inputs(p).iter().map(value).collect();
    let ss: Vec<String> = sub_inputs().iter().map(value).collect();
    let mut msg = nyxframe_forms::placement_error(&cs, &ss).unwrap_or_default();
    if msg.is_empty() && cs.first().is_some_and(|c| c.trim().is_empty()) && cs.iter().skip(1).any(|v| !v.trim().is_empty()) {
        msg = "Pick the main category first.".into();
    }
    let rep = repeated(&cs, &ss);
    for (i, el) in cat_inputs(p).iter().enumerate() {
        class(el, "bad", rep.contains(&i));
    }
    for (i, el) in sub_inputs().iter().enumerate() {
        class(el, "bad", rep.contains(&(cs.len() + i)));
    }
    if let Some(bx) = q("#pl-err") {
        text(&bx, &msg);
        set_hidden(&bx, msg.is_empty());
    }
    msg
}

fn render_subs(p: &Rc<P>, vals: Option<Vec<String>>) {
    let mut cur = vals.unwrap_or_else(|| sub_inputs().iter().map(value).collect());
    while cur.last().is_some_and(|v| v.trim().is_empty()) {
        cur.pop();
    }
    let n = (cur.len() + 1).max(3).min(p.maxs);
    let Some(bx) = q("#pl-subs") else { return };
    bx.set_inner_html(
        &(0..n)
            .map(|i| format!(r#"<div class="field"><label>Subcategory {}</label><input data-pl-sub="{i}" autocomplete="off" value="{}" placeholder="Optional"></div>"#, i + 1, esc(cur.get(i).map(String::as_str).unwrap_or(""))))
            .collect::<String>(),
    );
    for inp in sub_inputs() {
        let p2 = p.clone();
        on(&inp, "input", move |_| {
            check(&p2);
        });
        let p2 = p.clone();
        on(&inp, "change", move |_| {
            let focused = doc().active_element().and_then(|f| data(&f, "pl-sub"));
            render_subs(&p2, None);
            check(&p2);
            if let Some(i) = focused.and_then(|k| q(&format!("input[data-pl-sub=\"{k}\"]"))) {
                focus(&i);
            }
        });
    }
}

fn words(v: &Value) -> String {
    arr(v).iter().filter_map(|x| x.as_str().map(str::to_string)).collect::<Vec<_>>().join(", ")
}

fn fill(p: &Rc<P>, pl: Option<&Value>) {
    let f = &p.form;
    let cats: Vec<String> = pl.map(|x| arr(&x["category_names"]).iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default();
    let set = |name: &str, v: &str| {
        if let Some(e) = field(f, name) {
            set_value(&e, v);
        }
    };
    let tick = |name: &str, on_: bool| {
        if let Some(e) = field(f, name) {
            set_checked(&e, on_);
        }
    };
    set("url", pl.map(|x| s(x, "url")).unwrap_or(""));
    set("category", cats.first().map(String::as_str).unwrap_or(""));
    for (i, inp) in qall("input[data-pl-extra]").iter().enumerate() {
        set_value(inp, cats.get(i + 1).map(String::as_str).unwrap_or(""));
    }
    render_subs(p, Some(pl.map(|x| arr(&x["subcategory_names"]).iter().filter_map(|c| c.as_str().map(str::to_string)).collect()).unwrap_or_default()));
    set("tags", pl.map(|x| s(x, "tags")).unwrap_or(""));
    set("visibility", pl.map(|x| s(x, "visibility")).filter(|v| !v.is_empty()).unwrap_or("public"));
    tick("import_existing", pl.is_none_or(|x| x["import_existing"] != json!(false)));
    tick("is_adult", pl.is_some_and(|x| truthy(&x["is_adult"])));
    tick("comments_enabled", pl.is_none_or(|x| x["comments_enabled"] != json!(false)));
    tick("downloads_enabled", pl.is_none_or(|x| x["downloads_enabled"] != json!(false)));
    set("check_every_minutes", &pl.map(|x| id(x, "check_every_minutes")).filter(|v| *v > 0).unwrap_or(60).to_string());
    tick("skip_shorts", pl.is_some_and(|x| truthy(&x["skip_shorts"])));
    set("min_minutes", &pl.map(|x| n(x, "min_seconds")).filter(|v| *v > 0.0).map(|v| (v / 60.0).round().to_string()).unwrap_or_default());
    set("max_minutes", &pl.map(|x| n(x, "max_seconds")).filter(|v| *v > 0.0).map(|v| (v / 60.0).round().to_string()).unwrap_or_default());
    set("include_words", &pl.map(|x| words(&x["include_words"])).unwrap_or_default());
    set("exclude_words", &pl.map(|x| words(&x["exclude_words"])).unwrap_or_default());
    set("title_remove", &pl.map(|x| words(&x["title_remove"])).unwrap_or_default());
    tick("add_to_collection", pl.is_some_and(|x| truthy(&x["add_to_collection"])));
    tick("notify_owner", pl.is_none_or(|x| x["notify_owner"] != json!(false)));
    tick("digest", pl.is_some_and(|x| truthy(&x["digest"])));
    tick("skip_reuploads", pl.is_none_or(|x| x["skip_reuploads"] != json!(false)));
    tick("squeeze", pl.is_none_or(|x| x["squeeze"] != json!(false)));
    set("min_views", &pl.map(|x| n(x, "min_views")).filter(|v| *v > 0.0).map(|v| v.to_string()).unwrap_or_default());
    set("published_after", pl.map(|x| s(x, "published_after")).unwrap_or(""));
    set("quality", pl.map(|x| s(x, "quality")).filter(|v| !v.is_empty()).unwrap_or("1080"));
    set("on_removed", pl.map(|x| s(x, "on_removed")).filter(|v| !v.is_empty()).unwrap_or("keep"));
    if let Some(pv) = q("#pl-preview") {
        set_hidden(&pv, true);
    }
    check(p);
}

fn set_editing(p: &Rc<P>, pl: Option<Value>) {
    *p.editing.borrow_mut() = pl.clone();
    fill(p, pl.as_ref());
    if let Some(u) = field(&p.form, "url") {
        set_disabled(&u, pl.is_some());
    }
    if let Some(t) = field(&p.form, "import_existing").and_then(|e| e.closest(".toggle").ok().flatten()) {
        set_hidden(&t, pl.is_some());
    }
    if let Some(t) = q("#pl-form-title") {
        text(&t, &match &pl {
            Some(x) => format!("Edit “{}”", x["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("playlist")),
            None => "Add a playlist".into(),
        });
    }
    if let Some(b) = q("#pl-preview-go") {
        let f = p.form.clone();
        on(&b, "click", move |_| guard(preview(f.clone())));
    }
    if let Some(g) = q("#pl-go") {
        g.set_inner_html(&if pl.is_some() { format!("{} Save", small_icon("check")) } else { format!("{} Start importing", small_icon("plus")) });
    }
    if let Some(c) = q("#pl-cancel") {
        set_hidden(&c, pl.is_none());
    }
    if let Some(e) = qin(&p.form, ".err") {
        text(&e, "");
    }
    if pl.is_some() {
        scroll_into_view_smooth(&p.form);
    }
}

fn counts(pl: &Value) -> String {
    [("done", "posted"), ("pending", "waiting"), ("failed", "failed"), ("skipped", "skipped")]
        .iter()
        .filter_map(|(k, l)| {
            let c = n(pl, &format!("{k}_count")) as i64;
            (c > 0).then(|| format!(r#"<span class="pl-n pl-{k}">{c} {l}</span>"#))
        })
        .collect()
}

fn every_label(m: i64) -> &'static str {
    match m {
        15 => "every 15 min",
        30 => "every 30 min",
        180 => "every 3 h",
        360 => "every 6 h",
        720 => "every 12 h",
        1440 => "daily",
        _ => "hourly",
    }
}

fn filter_line(pl: &Value) -> String {
    let mut parts: Vec<String> = Vec::new();
    if truthy(&pl["skip_shorts"]) {
        parts.push("no Shorts".into());
    }
    if n(pl, "min_seconds") > 0.0 {
        parts.push(format!("≥ {} min", (n(pl, "min_seconds") / 60.0).round()));
    }
    if n(pl, "max_seconds") > 0.0 {
        parts.push(format!("≤ {} min", (n(pl, "max_seconds") / 60.0).round()));
    }
    let inc: Vec<String> = arr(&pl["include_words"]).iter().filter_map(|x| x.as_str().map(esc)).collect();
    if !inc.is_empty() {
        parts.push(format!("must have: {}", inc.join(", ")));
    }
    let exc: Vec<String> = arr(&pl["exclude_words"]).iter().filter_map(|x| x.as_str().map(esc)).collect();
    if !exc.is_empty() {
        parts.push(format!("skips: {}", exc.join(", ")));
    }
    if n(pl, "min_views") > 0.0 {
        parts.push(format!("≥ {} views", compact(n(pl, "min_views"))));
    }
    if !s(pl, "published_after").is_empty() {
        parts.push(format!("from {}", esc(s(pl, "published_after"))));
    }
    if !matches!(s(pl, "quality"), "" | "1080") {
        parts.push(format!("{}p", esc(s(pl, "quality"))));
    }
    if !arr(&pl["title_remove"]).is_empty() {
        parts.push("title cleanup".into());
    }
    if truthy(&pl["add_to_collection"]) {
        parts.push(if id(pl, "collection_id") > 0 { format!(r#"<a href="/collections/{}">collection</a>"#, id(pl, "collection_id")) } else { "collection".into() });
    }
    parts.join(" · ")
}

fn card(p: &P, pl: &Value) -> String {
    let cats = arr(&pl["category_names"]).iter().filter_map(|c| c.as_str().map(esc)).collect::<Vec<_>>().join(", ");
    let subs = arr(&pl["subcategory_names"]).iter().filter_map(|c| c.as_str().map(esc)).collect::<Vec<_>>().join(" › ");
    let kind = if s(pl, "source_kind") == "channel" { "Channel" } else { "Playlist" };
    let pid = id(pl, "id");
    let title = esc(pl["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("YouTube playlist"));
    if !s(pl, "archived_at").is_empty() {
        return format!(
            r#"<article class="pl-card saved" data-id="{pid}"><div class="pl-top"><div class="grow"><h4><a href="{}" target="_blank" rel="noopener">{title}</a></h4><p class="dim small">{kind} · {cats} · removed {} · {} posted</p></div></div><div class="row-actions"><button class="btn sm" data-pl="restore">Restore</button><button class="btn sm danger" data-pl="forget">Delete for good</button></div></article>"#,
            esc(s(pl, "url")),
            ago(s(pl, "archived_at")),
            n(pl, "done_count") as i64
        );
    }
    let enabled = truthy(&pl["enabled"]);
    let state = if !enabled {
        r#"<span class="pl-state off">Paused</span>"#
    } else if n(pl, "pending_count") > 0.0 {
        r#"<span class="pl-state on">Importing</span>"#
    } else {
        r#"<span class="pl-state">Watching</span>"#
    };
    let fl = filter_line(pl);
    let is_open = p.open.borrow().contains(&pid);
    let c = counts(pl);
    format!(
        r#"<article class="pl-card" data-id="{pid}"><div class="pl-top"><div class="grow"><h4><a href="{}" target="_blank" rel="noopener">{title}</a></h4><p class="dim small">{kind} · {cats}{} · {}</p>{}</div>{state}</div><div class="pl-counts">{}</div><p class="dim small">Checked {}{}{}{}</p><div class="row-actions"><button class="btn sm" data-pl="videos">{}</button><button class="btn sm" data-pl="check">Check now</button>{}<button class="btn sm" data-pl="edit">Edit</button><button class="btn sm" data-pl="toggle">{}</button><button class="btn sm danger" data-pl="remove">Remove</button></div><div class="pl-items" {}></div></article>"#,
        esc(s(pl, "url")),
        if subs.is_empty() { String::new() } else { format!(" › {subs}") },
        esc(s(pl, "visibility")),
        if fl.is_empty() { String::new() } else { format!(r#"<p class="dim small">{fl}</p>"#) },
        if c.is_empty() { r#"<span class="dim small">No videos yet</span>"#.to_string() } else { c },
        every_label(id(pl, "check_every_minutes")),
        if s(pl, "last_checked_at").is_empty() { " · not checked yet".to_string() } else { format!(" · last {}", ago(s(pl, "last_checked_at"))) },
        if enabled && !s(pl, "next_check_at").is_empty() { format!(" · next {}", until(s(pl, "next_check_at"))) } else { String::new() },
        health_line(pl),
        if is_open { "Hide videos" } else { "Videos" },
        if n(pl, "failed_count") > 0.0 { r#"<button class="btn sm" data-pl="retry">Retry failed</button>"# } else { "" },
        if enabled { "Pause" } else { "Resume" },
        if is_open { "" } else { "hidden" }
    )
}

/// Why it's struggling, in words: the last listing error, a failing
/// streak, what most failures were, videos that left the source.
fn health_line(pl: &Value) -> String {
    let mut out = String::new();
    if !s(pl, "last_error").is_empty() {
        out.push_str(&format!(r#" · <span class="pl-errtext">{}</span>"#, esc(s(pl, "last_error"))));
    }
    if s(pl, "health") == "failing" {
        out.push_str(r#" · <span class="pl-errtext">couldn't be checked several times in a row</span>"#);
    }
    let reasons = pl["failure_reasons"].as_object().cloned().unwrap_or_default();
    if let Some((k, v)) = reasons.iter().max_by_key(|(_, v)| v.as_i64().unwrap_or(0)) {
        let what = match k.as_str() {
            "youtube_pushback" => "YouTube is slowing downloads down",
            "needs_account" => "needs a signed-in YouTube account",
            "too_large" => "over the upload size limit",
            "unavailable" => "private or removed",
            "timeout" => "timed out",
            _ => "other errors",
        };
        out.push_str(&format!(r#" · <span class="dim">failed mostly: {what} ({})</span>"#, v.as_i64().unwrap_or(0)));
    }
    if n(pl, "gone_count") > 0.0 {
        out.push_str(&format!(" · {} left the source", n(pl, "gone_count")));
    }
    out
}

/// Preview: what following this link would bring in, before saving.
async fn preview(f: Element) -> Result<(), ApiErr> {
    let Some(box_) = q("#pl-preview") else { return Ok(()) };
    let url = fval(&f, "url").trim().to_string();
    if url.is_empty() {
        return Err("Paste a playlist or channel link first.".into());
    }
    set_hidden(&box_, false);
    box_.set_inner_html(r#"<p class="dim">Reading the playlist…</p>"#);
    let mins = |k: &str| fval(&f, k).parse::<f64>().ok().map(|m| (m * 60.0).round() as i64);
    let body = json!({
        "url": url, "skip_shorts": fchecked(&f, "skip_shorts"), "min_seconds": mins("min_minutes"), "max_seconds": mins("max_minutes"),
        "include_words": fval(&f, "include_words"), "exclude_words": fval(&f, "exclude_words"),
        "min_views": fval(&f, "min_views").trim().parse::<i64>().ok(), "published_after": fval(&f, "published_after"),
    });
    let r = match post("/api/playlists/preview", body).await {
        Ok(r) => r,
        Err(e) => {
            box_.set_inner_html(&format!(r#"<p class="bad">{}</p>"#, esc(&e.msg)));
            return Ok(());
        }
    };
    let hours = n(&r, "total_seconds") / 3600.0;
    let filtered: String = arr(&r["filtered"]).iter().map(|x| format!("<li>{} · {}</li>", n(x, "count"), esc(s(x, "reason")))).collect();
    let sample: String = arr(&r["sample"])
        .iter()
        .map(|v| {
            let img = v["thumb"].as_str().map(|t| format!(r#"<img src="{}" alt="" loading="lazy">"#, esc(t))).unwrap_or_default();
            format!(r#"<li>{img}<span>{}</span></li>"#, esc(s(v, "title")))
        })
        .collect();
    box_.set_inner_html(&format!(
        r#"<h4>{}</h4><p><b>{}</b> of {} videos would be imported (about {:.1} hours){}{}</p>{}<ul class="pl-sample">{sample}</ul>"#,
        esc(r["title"].as_str().unwrap_or("Playlist")),
        n(&r, "would_import"),
        n(&r, "videos"),
        hours,
        if n(&r, "unavailable") > 0.0 { format!(", {} unavailable", n(&r, "unavailable")) } else { String::new() },
        if truthy(&r["following"]) { ". You already follow it." } else if truthy(&r["truncated"]) { ". Only the newest part was read." } else { "." },
        if filtered.is_empty() { String::new() } else { format!(r#"<p class="dim small">Left out by the filters:</p><ul class="dim small">{filtered}</ul>"#) },
    ));
    Ok(())
}

fn status_label(st: &str) -> String {
    match st {
        "done" => "Posted".into(),
        "pending" => "Waiting".into(),
        "downloading" => "Downloading".into(),
        "failed" => "Failed".into(),
        "skipped" => "Skipped".into(),
        x => esc(x),
    }
}

async fn load_items(pid: i64, bx: Element) -> Result<(), ApiErr> {
    let d = get(&format!("/api/playlists/{pid}/items")).await?;
    let items = arr(&d["items"]);
    if items.is_empty() {
        bx.set_inner_html(r#"<p class="dim small">No videos yet.</p>"#);
        return Ok(());
    }
    let rows: String = items
        .iter()
        .map(|it| {
            let st = s(it, "status");
            let vid = esc(s(it, "video_id"));
            let dur = n(it, "duration");
            let title_link = if id(it, "media_id") > 0 {
                format!(r#"<a href="/media/{}">{}</a>"#, id(it, "media_id"), esc(it["media_title"].as_str().or(it["title"].as_str()).filter(|t| !t.is_empty()).unwrap_or(s(it, "video_id"))))
            } else {
                format!(r#"<a href="https://www.youtube.com/watch?v={vid}" target="_blank" rel="noopener">{}</a>"#, esc(it["title"].as_str().filter(|t| !t.is_empty()).unwrap_or(s(it, "video_id"))))
            };
            let err = if !s(it, "error").is_empty() && st != "done" {
                let retry = if st == "pending" && !s(it, "retry_at").is_empty() { format!(" · retrying {}", if ago(s(it, "retry_at")).replace(" ago", "") == "just now" { "soon" } else { "later" }) } else { String::new() };
                format!(r#"<small class="dim">{}{retry}</small>"#, esc(s(it, "error")))
            } else {
                String::new()
            };
            let mut acts: Vec<(&str, &str)> = Vec::new();
            if st == "pending" {
                acts.push(("front", "Next"));
            }
            if st == "pending" || st == "failed" {
                acts.push(("skip", "Skip"));
            }
            if st == "failed" || st == "skipped" {
                acts.push(("retry", if st == "skipped" { "Import" } else { "Retry" }));
            }
            format!(
                r#"<li class="pl-v-{}"><span class="pl-badge">{}</span>{}{title_link}{err}<span class="pl-vacts">{}</span></li>"#,
                esc(st),
                status_label(st),
                if dur > 0.0 { format!(r#"<span class="dim small">{}:{:02}</span>"#, (dur / 60.0).floor() as i64, (dur % 60.0).round() as i64) } else { String::new() },
                acts.iter().map(|(a, l)| format!(r#"<button class="link" data-vid="{vid}" data-act="{a}">{l}</button>"#)).collect::<String>()
            )
        })
        .collect();
    bx.set_inner_html(&format!(r#"<ol class="pl-videos">{rows}</ol>"#));
    Ok(())
}

async fn load(p: Rc<P>) -> Result<(), ApiErr> {
    let d = get("/api/playlists").await?;
    let all = arr(&d["playlists"]);
    let (active, saved): (Vec<Value>, Vec<Value>) = all.iter().cloned().partition(|x| s(x, "archived_at").is_empty());
    *p.playlists.borrow_mut() = all;
    if let Some(c) = q("#pl-count") {
        text(&c, &if active.is_empty() { String::new() } else { active.len().to_string() });
    }
    p.list.set_inner_html(&if active.is_empty() { r#"<div class="empty small"><p>No playlists yet. Paste a playlist or channel link to start.</p></div>"#.to_string() } else { active.iter().map(|x| card(&p, x)).collect() });
    if let Some(w) = q("#pl-saved-wrap") {
        set_hidden(&w, saved.is_empty());
    }
    if let Some(c) = q("#pl-saved-count") {
        text(&c, &if saved.is_empty() { String::new() } else { saved.len().to_string() });
    }
    if let Some(sv) = q("#pl-saved") {
        sv.set_inner_html(&saved.iter().map(|x| card(&p, x)).collect::<String>());
    }
    let open: Vec<i64> = p.open.borrow().clone();
    for pid in open {
        if let Some(bx) = q(&format!(".pl-card[data-id=\"{pid}\"] .pl-items")) {
            let _ = load_items(pid, bx).await;
        }
    }
    // Refresh while something is importing.
    cancel(p.timer.get());
    let busy = active.iter().any(|x| truthy(&x["enabled"]) && (n(x, "pending_count") > 0.0 || s(x, "last_checked_at").is_empty()));
    if busy {
        let p2 = p.clone();
        p.timer.set(after(15_000, move || {
            if !document_hidden() {
                spawn(async move {
                    let _ = load(p2).await;
                });
            }
        }));
    }
    Ok(())
}

fn on_click(p: &Rc<P>, e: web_sys::Event) {
    if let Some(v) = closest(&e, "[data-act]") {
        let Some(card) = v.closest(".pl-card").ok().flatten() else { return };
        let (pid, vid, act) = (data(&card, "id").unwrap_or_default(), data(&v, "vid").unwrap_or_default(), data(&v, "act").unwrap_or_default());
        let p2 = p.clone();
        guard(async move {
            post(&format!("/api/playlists/{pid}/items/{}", enc(&vid)), json!({ "action": act })).await?;
            toast(match act.as_str() {
                "front" => "It's next in line.",
                "skip" => "Skipped.",
                _ => "Queued again.",
            });
            load(p2).await
        });
        return;
    }
    let Some(b) = closest(&e, "[data-pl]") else { return };
    let Some(card) = b.closest(".pl-card").ok().flatten() else { return };
    let pid: i64 = data(&card, "id").and_then(|v| v.parse().ok()).unwrap_or(0);
    let Some(pl) = p.playlists.borrow().iter().find(|x| id(x, "id") == pid).cloned() else { return };
    let act = data(&b, "pl").unwrap_or_default();
    let title = pl["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("this playlist").to_string();
    if act == "videos" {
        let Some(bx) = qin(&card, ".pl-items") else { return };
        if p.open.borrow().contains(&pid) {
            p.open.borrow_mut().retain(|x| *x != pid);
            set_hidden(&bx, true);
            text(&b, "Videos");
            return;
        }
        p.open.borrow_mut().push(pid);
        set_hidden(&bx, false);
        text(&b, "Hide videos");
        bx.set_inner_html(r#"<p class="dim small">Loading…</p>"#);
        guard(load_items(pid, bx));
        return;
    }
    if act == "edit" {
        set_editing(p, Some(pl));
        return;
    }
    if act == "remove" && !confirm(&format!("Stop importing “{title}”? It stays under Saved playlists, and videos already posted stay.")) {
        return;
    }
    if act == "forget" && !confirm(&format!("Delete “{title}” for good? Posts already made stay.")) {
        return;
    }
    let p2 = p.clone();
    guard(async move {
        match act.as_str() {
            "remove" => {
                delete(&format!("/api/playlists/{pid}")).await?;
                if p2.editing.borrow().as_ref().is_some_and(|x| id(x, "id") == pid) {
                    set_editing(&p2, None);
                }
            }
            "restore" => {
                patch(&format!("/api/playlists/{pid}"), json!({ "archived": false })).await?;
                toast("Restored. It's checked for new videos now.");
            }
            "forget" => {
                delete(&format!("/api/playlists/{pid}?forever=1")).await?;
            }
            "toggle" => {
                patch(&format!("/api/playlists/{pid}"), json!({ "enabled": !truthy(&pl["enabled"]) })).await?;
            }
            "check" | "retry" => {
                post(&format!("/api/playlists/{pid}/check"), json!({ "retry_failed": act == "retry" })).await?;
                toast(if act == "retry" { "Failed videos will be tried again." } else { "Checking the playlist now." });
            }
            _ => {}
        }
        load(p2).await
    });
}

pub fn start() {
    subs_import();
    let b = boot();
    let (Some(form), Some(list)) = (q("#pl-form"), q("#pl-list")) else { return };
    let p = Rc::new(P {
        form,
        list,
        maxc: b["max_categories"].as_u64().unwrap_or(7) as usize,
        maxs: b["max_subcategories"].as_u64().unwrap_or(10) as usize,
        editing: RefCell::new(None),
        playlists: RefCell::new(Vec::new()),
        open: RefCell::new(Vec::new()),
        timer: Cell::new(0),
    });
    if let Some(ex) = q("#pl-extras") {
        ex.set_inner_html(
            &(0..p.maxc.saturating_sub(1))
                .map(|i| format!(r#"<div class="field"><label>{} category</label><input data-pl-extra="{i}" data-suggest="pl-cat-list" autocomplete="off" placeholder="Optional"></div>"#, ORD.get(i).copied().unwrap_or("Another")))
                .collect::<String>(),
        );
    }
    for inp in cat_inputs(&p) {
        let (p2, me) = (p.clone(), inp.clone());
        crate::select::set_exclude(&inp, Rc::new(move || cat_inputs(&p2).iter().filter(|x| **x != me).map(value).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect()));
        let p2 = p.clone();
        on(&inp, "input", move |_| {
            check(&p2);
        });
    }
    render_subs(&p, Some(Vec::new()));
    check(&p);
    if let Some(c) = q("#pl-cancel") {
        let p2 = p.clone();
        on(&c, "click", move |_| set_editing(&p2, None));
    }
    {
        let p2 = p.clone();
        on(&p.form.clone(), "submit", move |e| {
            e.prevent_default();
            let p = p2.clone();
            let f = p.form.clone();
            let (Some(err), Some(go_btn)) = (qin(&f, ".err"), q("#pl-go")) else { return };
            text(&err, "");
            let msg = check(&p);
            if !msg.is_empty() {
                text(&err, &msg);
                return;
            }
            let cats: Vec<String> = cat_inputs(&p).iter().map(value).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect();
            if cats.is_empty() || fval(&f, "category").trim().is_empty() {
                text(&err, "Pick the main category the videos go in.");
                return;
            }
            let subs: Vec<String> = sub_inputs().iter().map(value).map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect();
            let mins = |k: &str| fval(&f, k).parse::<f64>().ok().map(|m| (m * 60.0).round() as i64);
            let body = json!({
                "category_names": cats, "subcategory_names": subs, "tags": fval(&f, "tags"), "visibility": fval(&f, "visibility"),
                "is_adult": fchecked(&f, "is_adult"), "comments_enabled": fchecked(&f, "comments_enabled"), "downloads_enabled": fchecked(&f, "downloads_enabled"),
                "check_every_minutes": fval(&f, "check_every_minutes").parse::<i64>().unwrap_or(60),
                "skip_shorts": fchecked(&f, "skip_shorts"), "min_seconds": mins("min_minutes"), "max_seconds": mins("max_minutes"),
                "include_words": fval(&f, "include_words"), "exclude_words": fval(&f, "exclude_words"), "title_remove": fval(&f, "title_remove"),
                "add_to_collection": fchecked(&f, "add_to_collection"), "notify_owner": fchecked(&f, "notify_owner"),
                "digest": fchecked(&f, "digest"), "skip_reuploads": fchecked(&f, "skip_reuploads"), "squeeze": fchecked(&f, "squeeze"),
                "min_views": fval(&f, "min_views").trim().parse::<i64>().ok(), "published_after": fval(&f, "published_after"),
                "quality": fval(&f, "quality"), "on_removed": fval(&f, "on_removed"),
            });
            let editing = p.editing.borrow().clone();
            set_disabled(&go_btn, true);
            let label = go_btn.inner_html();
            text(&go_btn, if editing.is_some() { "Saving…" } else { "Reading the playlist…" });
            if editing.is_none() {
                toast("Reading the playlist. Once it's added you can leave; the downloads run on the server.");
            }
            spawn(async move {
                let r: Result<(), ApiErr> = async {
                    if let Some(ed) = editing {
                        let d = patch(&format!("/api/playlists/{}", id(&ed, "id")), body).await?;
                        let applied = id(&d, "applied");
                        toast(&if applied > 0 { format!("Saved. Categories updated on {applied} video{} already posted.", if applied == 1 { "" } else { "s" }) } else { "Saved. New videos use these settings.".into() });
                        set_editing(&p, None);
                    } else {
                        let url = fval(&f, "url").trim().to_string();
                        if url.is_empty() {
                            return Err("Paste a playlist or channel link.".into());
                        }
                        let mut body = body;
                        body["url"] = json!(url);
                        body["import_existing"] = json!(fchecked(&f, "import_existing"));
                        let d = post("/api/playlists", body).await?;
                        let vids = id(&d, "videos");
                        toast(&format!(
                            "“{}” {}: {vids} video{} found, {} queued. The server takes it from here, so you can leave this page.",
                            d["title"].as_str().filter(|t| !t.is_empty()).unwrap_or("Playlist"),
                            if truthy(&d["restored"]) { "restored" } else { "added" },
                            if vids == 1 { "" } else { "s" },
                            id(&d, "queued")
                        ));
                        fill(&p, None);
                        if id(&d["playlist"], "id") > 0 {
                            p.open.borrow_mut().push(id(&d["playlist"], "id"));
                        }
                    }
                    load(p.clone()).await
                }
                .await;
                if let Err(x) = r {
                    text(&err, &x.msg);
                }
                set_disabled(&go_btn, false);
                if go_btn.text_content().unwrap_or_default().ends_with('…') {
                    go_btn.set_inner_html(&label);
                }
            });
        });
    }
    {
        let p2 = p.clone();
        on(&p.list.clone(), "click", move |e| on_click(&p2, e));
    }
    if let Some(sv) = q("#pl-saved") {
        let p2 = p.clone();
        on(&sv, "click", move |e| on_click(&p2, e));
    }
    if let Some(ca) = q("#pl-check-all") {
        let p2 = p.clone();
        on(&ca, "click", move |_| {
            let p3 = p2.clone();
            guard(async move {
                let d = post("/api/playlists/check-all", json!({})).await?;
                let n = id(&d, "playlists");
                toast(&format!("Checking {n} playlist{} now.", if n == 1 { "" } else { "s" }));
                load(p3).await
            });
        });
    }
    let p2 = p.clone();
    spawn(async move {
        if let Err(x) = load(p2.clone()).await {
            p2.list.set_inner_html(&format!(r#"<p class="err">{}</p>"#, esc(&x.msg)));
        }
    });
}

// ---- import YouTube subscriptions (Takeout) ---------------------------------------------------------

/// Reads a Takeout subscriptions file on the server, lists the channels, and
/// follows the chosen ones one at a time through the normal playlist follow
/// (new videos only), so the usual limits and checks apply to each.
pub fn subs_import() {
    let (Some(file), Some(list), Some(go)) = (q("#subs-file"), q("#subs-list"), q("#subs-follow")) else { return };
    let (l2, g2) = (list.clone(), go.clone());
    on(&file, "change", move |e| {
        let Some(input) = e.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()) else { return };
        let Some(f) = input.files().and_then(|fs| fs.get(0)) else { return };
        let (list, go) = (l2.clone(), g2.clone());
        guard(async move {
            let fd = web_sys::FormData::new().map_err(|_| ApiErr::from("form"))?;
            let _ = fd.append_with_blob("file", &f);
            let d = post_form("/api/me/subscriptions/parse", fd).await?;
            let chans = arr(&d["channels"]);
            let mut html = format!("<p class=\"dim small\">{} channels. <a href=\"#\" data-subs-all>Select all new</a></p><div class=\"nx-list\">", chans.len());
            for c in &chans {
                let following = truthy(&c["following"]);
                html.push_str(&format!(
                    "<label class=\"nx-row\"><input type=\"checkbox\" data-sub-url=\"{}\"{}> <span>{}<small>{}</small></span></label>",
                    crate::sync::esc(s(c, "url")),
                    if following { " disabled checked" } else { "" },
                    crate::sync::esc(s(c, "title")),
                    if following { "Already following" } else { "" }
                ));
            }
            html.push_str("</div>");
            list.set_inner_html(&html);
            set_hidden(&go, chans.is_empty());
            Ok(())
        });
    });
    on(&list, "click", |e| {
        if closest(&e, "[data-subs-all]").is_some() {
            e.prevent_default();
            for c in qall("[data-sub-url]:not([disabled])") {
                set_checked(&c, true);
            }
        }
    });
    let busy = Rc::new(Cell::new(false));
    on(&go, "click", move |_| {
        if busy.replace(true) {
            return;
        }
        let urls: Vec<(Element, String)> = qall("[data-sub-url]:not([disabled])").into_iter().filter(|c| checked(c)).filter_map(|c| data(&c, "sub-url").map(|u| (c, u))).collect();
        let cat = q("#subs-cat").map(|c| value(&c)).filter(|c| !c.trim().is_empty()).unwrap_or_else(|| "YouTube".into());
        let busy = busy.clone();
        spawn(async move {
            let (total, mut ok, mut failed) = (urls.len(), 0, 0);
            for (i, (cb, url)) in urls.into_iter().enumerate() {
                if let Some(st) = q("#subs-state") {
                    text(&st, &format!("Following {} of {total}…", i + 1));
                }
                let body = json!({ "url": url, "category_names": [cat], "subcategory_names": [], "visibility": "public", "check_every_minutes": 360, "import_existing": false, "comments_enabled": true, "downloads_enabled": true });
                match post("/api/playlists", body).await {
                    Ok(_) => {
                        ok += 1;
                        let _ = cb.set_attribute("disabled", "");
                    }
                    Err(e) => {
                        failed += 1;
                        if e.status == 400 && e.msg.contains("up to") {
                            toast_kind(&e.msg, "bad");
                            break;
                        }
                    }
                }
            }
            if let Some(st) = q("#subs-state") {
                text(&st, &format!("Following {ok} new channel{}{}.", if ok == 1 { "" } else { "s" }, if failed > 0 { format!(" ({failed} couldn't be followed)") } else { String::new() }));
            }
            busy.set(false);
        });
    });
}
