//! The private downloader (/downloader): a pasted or typed link is looked
//! up on its own (debounced), the card shows title, picture, likes and the
//! top comments, and downloads are listed with live progress.

use crate::dom::*;
use crate::util::*;
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use wasm_bindgen::JsCast;
use web_sys::Element;

struct D {
    input: Element,
    status: Element,
    card: Element,
    jobs: Element,
    clear: Element,
    /// The link last looked up, so the same one isn't asked twice.
    looked: RefCell<String>,
    /// Bumped per lookup; an older answer arriving late is ignored.
    seq: Cell<u32>,
    debounce: Cell<i32>,
    poll: Cell<i32>,
    probe: RefCell<Option<Value>>,
}

/// Looks like a link: has a dot in the host part and no spaces.
fn linkish(s: &str) -> bool {
    let t = s.trim();
    let rest = t.strip_prefix("https://").or_else(|| t.strip_prefix("http://")).unwrap_or(t);
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    !t.is_empty() && !t.contains(char::is_whitespace) && host.contains('.') && !host.ends_with('.') && host.len() > 3
}

fn status(d: &D, msg: &str, bad: bool) {
    text(&d.status, msg);
    class(&d.status, "bad", bad);
}

fn dur(secs: f64) -> String {
    if secs <= 0.0 {
        return String::new();
    }
    clock(secs)
}

fn date(ymd: &str) -> String {
    if ymd.len() == 8 { format!("{}-{}-{}", &ymd[0..4], &ymd[4..6], &ymd[6..8]) } else { String::new() }
}

fn render_card(d: &Rc<D>, p: &Value) {
    let mut h = String::new();
    let thumb = s(p, "thumbnail");
    h.push_str("<div class=\"dl-top\">");
    if !thumb.is_empty() {
        h.push_str(&format!("<div class=\"dl-thumb\"><img src=\"{}\" alt=\"\" referrerpolicy=\"no-referrer\" loading=\"eager\" decoding=\"async\">", esc(thumb)));
        let d_ = dur(n(p, "duration"));
        if !d_.is_empty() {
            h.push_str(&format!("<span class=\"dl-dur\">{}</span>", esc(&d_)));
        }
        h.push_str("</div>");
    }
    h.push_str("<div class=\"dl-meta\">");
    h.push_str(&format!("<h2>{}</h2>", esc(s(p, "title"))));
    let mut line = Vec::new();
    for k in ["uploader", "site"] {
        if !s(p, k).is_empty() {
            line.push(esc(s(p, k)));
        }
    }
    let up = date(s(p, "uploaded"));
    if !up.is_empty() {
        line.push(up);
    }
    if !line.is_empty() {
        h.push_str(&format!("<p class=\"dim\">{}</p>", line.join(" · ")));
    }
    h.push_str("<div class=\"dl-stats\">");
    let stat = |icon: &str, v: &Value, word: &str| -> String {
        if v.is_number() { format!("<span title=\"{word}\">{}{} <small>{word}</small></span>", small_icon(icon), compact(v.as_f64().unwrap_or(0.0))) } else { String::new() }
    };
    h.push_str(&stat("play", &p["views"], "views"));
    h.push_str(&stat("heart", &p["likes"], "likes"));
    h.push_str(&stat("chat", &p["comment_count"], "comments"));
    if p["size"].is_number() {
        h.push_str(&format!("<span>{}</span>", bytes(n(p, "size"))));
    }
    if p["live"].as_bool() == Some(true) {
        h.push_str("<span class=\"dl-live\">Live now</span>");
    }
    h.push_str("</div>");
    // Quality: the heights on offer, best first, plus audio only.
    h.push_str("<div class=\"dl-go\"><select id=\"dl-quality\" aria-label=\"Quality\">");
    let heights = arr(&p["heights"]);
    if p["direct"].as_bool() == Some(true) {
        h.push_str("<option value=\"best\">Original file</option>");
    } else {
        h.push_str("<option value=\"best\">Best quality</option>");
        for v in &heights {
            let hh = v.as_i64().unwrap_or(0);
            let label = match hh { 4320 => "8K".to_string(), 2160 => "4K".to_string(), 1440 => "1440p".to_string(), x => format!("{x}p") };
            h.push_str(&format!("<option value=\"{hh}\">{label}</option>"));
        }
        if p["has_audio"].as_bool() != Some(false) {
            h.push_str("<option value=\"audio\">Audio only</option>");
        }
    }
    h.push_str(&format!("</select><button class=\"btn primary\" id=\"dl-go\" type=\"button\">{}Download</button></div>", small_icon("download")));
    h.push_str("</div></div>");
    let comments = arr(&p["comments"]);
    if !comments.is_empty() {
        let total = p["comment_count"].as_f64();
        let head = match total {
            Some(t) if t > comments.len() as f64 => format!("Top {} of {} comments", comments.len(), compact(t)),
            _ => "Comments".to_string(),
        };
        h.push_str(&format!("<h3 class=\"dl-ch\">{head}</h3><ul class=\"dl-comments\">"));
        for c in &comments {
            let mut meta = String::new();
            if c["pinned"].as_bool() == Some(true) {
                meta.push_str("<span class=\"pill\">Pinned</span> ");
            }
            if !s(c, "when").is_empty() {
                meta.push_str(&format!("<small class=\"dim\">{}</small> ", esc(s(c, "when"))));
            }
            if c["likes"].as_f64().is_some_and(|l| l > 0.0) {
                meta.push_str(&format!("<small class=\"dim\">{}{}</small>", small_icon("heart"), compact(n(c, "likes"))));
            }
            h.push_str(&format!("<li><b>{}</b> {meta}<p>{}</p></li>", esc(s(c, "author")), esc(s(c, "text"))));
        }
        h.push_str("</ul>");
    }
    d.card.set_inner_html(&h);
    set_hidden(&d.card, false);
    if let Some(b) = q("#dl-go") {
        let d2 = d.clone();
        on(&b, "click", move |_| start(&d2));
    }
}

fn lookup(d: &Rc<D>, force: bool) {
    let url = value(&d.input).trim().to_string();
    set_hidden(&d.clear, url.is_empty());
    if url.is_empty() {
        d.looked.replace(String::new());
        set_hidden(&d.card, true);
        status(d, "", false);
        return;
    }
    // Several links at once: each is looked up and downloaded at its best quality.
    let links: Vec<String> = url.split_whitespace().filter(|l| linkish(l)).map(str::to_string).collect();
    if links.len() > 1 {
        if *d.looked.borrow() != url {
            d.looked.replace(url.clone());
            batch(d, links);
        }
        return;
    }
    if !linkish(&url) {
        status(d, "Paste a full link.", false);
        return;
    }
    if !force && *d.looked.borrow() == url {
        return;
    }
    d.looked.replace(url.clone());
    let my = d.seq.get().wrapping_add(1);
    d.seq.set(my);
    status(d, "Looking it up…", false);
    class(&d.card, "loading", true);
    let d = d.clone();
    spawn(async move {
        let r = post("/api/downloader/probe", json!({ "url": url })).await;
        if d.seq.get() != my {
            return;
        }
        class(&d.card, "loading", false);
        match r {
            Ok(p) => {
                status(&d, "", false);
                render_card(&d, &p);
                d.probe.replace(Some(p));
            }
            Err(e) => {
                d.probe.replace(None);
                set_hidden(&d.card, true);
                status(&d, &e.msg, true);
                // A later edit of the same text can try again.
                d.looked.replace(String::new());
            }
        }
    });
}

/// Pasted links one after another (at most 20); the server runs two at a
/// time, so a busy answer waits and tries the same link again.
fn batch(d: &Rc<D>, mut links: Vec<String>) {
    links.truncate(20);
    set_hidden(&d.card, true);
    let my = d.seq.get().wrapping_add(1);
    d.seq.set(my);
    let d = d.clone();
    spawn(async move {
        let total = links.len();
        let mut done = 0;
        let mut failed = 0;
        for (i, url) in links.into_iter().enumerate() {
            if d.seq.get() != my {
                return;
            }
            status(&d, &format!("Link {} of {total}: looking it up…", i + 1), false);
            let p = match post("/api/downloader/probe", json!({ "url": url })).await {
                Ok(p) => p,
                Err(_) => {
                    failed += 1;
                    continue;
                }
            };
            loop {
                match post("/api/downloader/download", json!({ "probe_id": s(&p, "probe_id"), "quality": "best" })).await {
                    Ok(_) => {
                        done += 1;
                        refresh(&d);
                        break;
                    }
                    Err(e) if e.status == 429 => {
                        status(&d, &format!("Link {} of {total}: waiting for a download to finish…", i + 1), false);
                        sleep(8000).await;
                        if d.seq.get() != my {
                            return;
                        }
                    }
                    Err(_) => {
                        failed += 1;
                        break;
                    }
                }
            }
        }
        let msg = if failed > 0 { format!("Started {done} of {total}; {failed} couldn't be downloaded.") } else { format!("Started all {total}.") };
        status(&d, &msg, failed > 0);
    });
}

fn start(d: &Rc<D>) {
    let Some(p) = d.probe.borrow().clone() else { return };
    let quality = q("#dl-quality").map(|e| value(&e)).unwrap_or_else(|| "best".into());
    let btn = q("#dl-go");
    if let Some(b) = &btn {
        set_disabled(b, true);
    }
    let d = d.clone();
    spawn(async move {
        let r = post("/api/downloader/download", json!({ "probe_id": s(&p, "probe_id"), "quality": quality })).await;
        if let Some(b) = &btn {
            set_disabled(b, false);
        }
        match r {
            Ok(_) => {
                toast("Download started.");
                refresh(&d);
            }
            Err(e) => {
                toast_kind(&e.msg, "bad");
                if e.status == 400 {
                    lookup(&d, true);
                }
            }
        }
    });
}

fn job_html(j: &Value) -> String {
    let st = s(j, "status");
    let id = esc(s(j, "id"));
    let mut h = format!("<li class=\"dl-job {}\" data-id=\"{id}\"><div class=\"dl-job-main\"><b class=\"dl-job-title\">{}</b>", esc(st), esc(s(j, "title")));
    let q_ = match s(j, "quality") { "best" => "Best".to_string(), "audio" => "Audio".to_string(), x => format!("{x}p") };
    match st {
        "done" => {
            h.push_str(&format!("<small class=\"dim\">{q_} · {} · deleted from the server {}</small>", esc(s(j, "size_text")), esc(&until_ts(n(j, "expires")))));
        }
        "failed" => h.push_str(&format!("<small class=\"bad\">{}</small>", esc(if s(j, "error").is_empty() { "Failed" } else { s(j, "error") }))),
        "cancelled" => h.push_str("<small class=\"dim\">Cancelled</small>"),
        _ => {
            let pct = n(j, "percent");
            let mut bits = vec![format!("{} · {:.0}%", esc(s(j, "stage")), pct)];
            for k in ["speed", "eta"] {
                if !s(j, k).is_empty() {
                    bits.push(esc(s(j, k)));
                }
            }
            h.push_str(&format!("<small class=\"dim\">{q_} · {}</small><div class=\"dl-bar\"><i style=\"width:{:.1}%\"></i></div>", bits.join(" · "), pct.clamp(0.0, 100.0)));
        }
    }
    h.push_str("</div><div class=\"dl-job-acts\">");
    if st == "done" {
        h.push_str(&format!("<a class=\"btn primary\" href=\"{}\" download>{}Save</a>", esc(s(j, "file_url")), small_icon("download")));
        h.push_str(&format!("<button class=\"btn\" type=\"button\" data-dl-post=\"{id}\" title=\"Keep it on your account as a private post\">{}Post privately</button>", small_icon("plus")));
    }
    let label = if matches!(st, "queued" | "downloading" | "merging") { "Stop" } else { "Remove" };
    h.push_str(&format!("<button class=\"btn\" type=\"button\" data-dl-del=\"{id}\" title=\"{label}\">{}{label}</button></div></li>", small_icon(if label == "Stop" { "x" } else { "trash" })));
    h
}

/// "in 23 h" for a Unix time.
fn until_ts(ts: f64) -> String {
    let left = ts - now_ms() / 1000.0;
    if left <= 0.0 {
        "soon".into()
    } else if left >= 3600.0 {
        format!("in {} h", (left / 3600.0).round())
    } else {
        format!("in {} min", (left / 60.0).ceil())
    }
}

fn refresh(d: &Rc<D>) {
    let d = d.clone();
    spawn(async move {
        let Ok(v) = get("/api/downloader/jobs").await else { return };
        let jobs = arr(&v["jobs"]);
        if jobs.is_empty() {
            d.jobs.set_inner_html("<p class=\"dim\">Nothing yet.</p>");
        } else {
            let html: String = jobs.iter().map(job_html).collect();
            d.jobs.set_inner_html(&format!("<ul class=\"dl-jobs\">{html}</ul>"));
        }
        // Poll quickly only while something runs.
        let busy = v["busy"].as_bool() == Some(true);
        if busy && d.poll.get() == 0 {
            let d2 = d.clone();
            d.poll.set(every_handle(2000, move || {
                if !document_hidden() {
                    refresh(&d2);
                }
            }));
        } else if !busy && d.poll.get() != 0 {
            stop_every(d.poll.get());
            d.poll.set(0);
        }
    });
}

pub fn start_page() {
    let (Some(input), Some(st), Some(card), Some(jobs), Some(clear)) = (q("#dl-url"), q("#dl-status"), q("#dl-card"), q("#dl-jobs"), q("#dl-clear")) else { return };
    let d = Rc::new(D { input, status: st, card, jobs, clear, looked: RefCell::new(String::new()), seq: Cell::new(0), debounce: Cell::new(0), poll: Cell::new(0), probe: RefCell::new(None) });
    {
        // Typing waits a moment; a paste is looked up right away.
        let d2 = d.clone();
        on(&d.input, "input", move |_| {
            cancel(d2.debounce.get());
            let d3 = d2.clone();
            d2.debounce.set(after(450, move || lookup(&d3, false)));
        });
        let d2 = d.clone();
        on(&d.input, "paste", move |_| {
            cancel(d2.debounce.get());
            let d3 = d2.clone();
            d2.debounce.set(after(0, move || lookup(&d3, false)));
        });
        let d2 = d.clone();
        on(&d.input, "keydown", move |e| {
            if e.dyn_ref::<web_sys::KeyboardEvent>().is_some_and(|k| k.key() == "Enter") {
                e.prevent_default();
                cancel(d2.debounce.get());
                lookup(&d2, true);
            }
        });
        let d2 = d.clone();
        on(&d.clear, "click", move |_| {
            set_value(&d2.input, "");
            lookup(&d2, false);
            focus(&d2.input);
        });
        let d2 = d.clone();
        on(&d.jobs, "click", move |e| {
            if let Some(b) = closest(&e, "[data-dl-post]") {
                let Some(id) = data(&b, "dl-post") else { return };
                set_disabled(&b, true);
                spawn(async move {
                    match post(&format!("/api/downloader/jobs/{}/post", enc(&id)), json!({})).await {
                        Ok(_) => toast("Posting it privately. It shows up on your channel (only you can see it) once processed."),
                        Err(e) => {
                            set_disabled(&b, false);
                            toast_kind(&e.msg, "bad");
                        }
                    }
                });
                return;
            }
            let Some(b) = closest(&e, "[data-dl-del]") else { return };
            let Some(id) = data(&b, "dl-del") else { return };
            set_disabled(&b, true);
            let d3 = d2.clone();
            guard(async move {
                delete(&format!("/api/downloader/jobs/{}", enc(&id))).await?;
                refresh(&d3);
                Ok(())
            });
        });
    }
    // A link in the address (?url=…) is looked up at once.
    if let Some(u) = query("url") {
        set_value(&d.input, &u);
        lookup(&d, false);
    } else {
        focus(&d.input);
    }
    refresh(&d);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_detection() {
        for ok in ["youtu.be/abc", "https://www.youtube.com/watch?v=x", "example.com/v.mp4", "http://a.bc"] {
            assert!(linkish(ok), "{ok}");
        }
        for bad in ["", "hello", "two words.com", "abc.", "a.b"] {
            assert!(!linkish(bad), "{bad}");
        }
    }
}
