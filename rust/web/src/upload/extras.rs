//! The upload page's extras: saved details (drafts), apply-to-all, the
//! frame scrubber and trim buttons, choosing a folder, files handed over
//! from another page, sending from a phone (QR), the storage preview and
//! the recent-uploads list with Retry.

use super::*;

pub(super) fn start(u: &Rc<U>) {
    drafts(u);
    apply_all(u);
    scrubber(u);
    trim_buttons(u);
    folder(u);
    handoff();
    spawn(history());
    quota_preview(u);
    // Files dropped or pasted on another page.
    if query("dropped").is_some() {
        let u2 = u.clone();
        spawn(async move {
            let files = crate::quickdrop::take().await;
            if !files.is_empty() {
                set_file_vec(&u2, files);
            }
            replace_url("/upload");
        });
    }
}

// ---- drafts -------------------------------------------------------------------------------------------

/// The parts of a file's details worth keeping as a reusable set (not its
/// title, description or source, which belong to that one file).
fn shared_fields(d: &Value) -> Value {
    let mut out = json!({});
    for k in ["tags", "category", "extras", "subs", "visibility", "expires_in_hours", "publish_at"] {
        out[k] = d[k].clone();
    }
    for k in TOGGLES {
        out[k] = d[k].clone();
    }
    out
}

fn merge_shared(base: &Value, shared: &Value) -> Value {
    let mut d = base.clone();
    if let Some(o) = shared.as_object() {
        for (k, v) in o {
            if !v.is_null() {
                d[k] = v.clone();
            }
        }
    }
    d
}

async fn load_drafts() -> Result<(), ApiErr> {
    let Some(sel) = q("#draft-pick") else { return Ok(()) };
    let r = get("/api/upload/drafts").await?;
    let list = arr(&r["drafts"]);
    let opts: String = list.iter().map(|d| format!(r#"<option value="{}">{}</option>"#, id(d, "id"), esc(s(d, "name")))).collect();
    sel.set_inner_html(&format!(r#"<option value="">{}</option>{opts}"#, if list.is_empty() { "No saved details yet" } else { "Use saved details…" }));
    DRAFTS.with(|c| *c.borrow_mut() = list);
    if let Some(d) = q("#draft-del") {
        set_hidden(&d, true);
    }
    Ok(())
}

thread_local! {
    static DRAFTS: RefCell<Vec<Value>> = const { RefCell::new(Vec::new()) };
}

fn drafts(u: &Rc<U>) {
    let Some(sel) = q("#draft-pick") else { return };
    guard(load_drafts());
    {
        let (u2, sel2) = (u.clone(), sel.clone());
        on(&sel, "change", move |_| {
            let want: i64 = value(&sel2).parse().unwrap_or(0);
            if let Some(d) = q("#draft-del") {
                set_hidden(&d, want == 0);
            }
            let Some(draft) = DRAFTS.with(|c| c.borrow().iter().find(|d| id(d, "id") == want).cloned()) else { return };
            if u2.batch.borrow().is_none() {
                toast_kind("Choose a file first, then pick the saved details.", "");
                return;
            }
            restore(&u2, &merge_shared(&snapshot(&u2), &draft["fields"]));
            toast_kind(&format!("Used \u{201c}{}\u{201d}.", s(&draft, "name")), "good");
        });
    }
    if let Some(b) = q("#draft-save") {
        let u2 = u.clone();
        on(&b, "click", move |_| {
            let fields = shared_fields(&snapshot(&u2));
            let guess = s(&fields, "category").to_string();
            let Some(name) = prompt_with("Name these details (category, tags, visibility and options):", if guess.is_empty() { "My upload details" } else { &guess }) else { return };
            guard(async move {
                post("/api/upload/drafts", json!({ "name": name, "fields": fields })).await?;
                toast_kind("Saved. Pick them from \u{201c}Use saved details\u{201d} next time.", "good");
                load_drafts().await
            });
        });
    }
    if let Some(b) = q("#draft-del") {
        let sel2 = sel.clone();
        on(&b, "click", move |_| {
            let want = value(&sel2);
            if want.is_empty() || !confirm("Delete these saved details?") {
                return;
            }
            guard(async move {
                delete(&format!("/api/upload/drafts/{want}")).await?;
                load_drafts().await
            });
        });
    }
}

fn prompt_with(msg: &str, default: &str) -> Option<String> {
    win().prompt_with_message_and_default(msg, default).ok().flatten().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

// ---- apply to all -------------------------------------------------------------------------------------

/// The current file's placement, tags and options copied to every other
/// file in the queue (their own titles stay).
fn apply_all(u: &Rc<U>) {
    let Some(b) = q("#apply-all") else { return };
    let u2 = u.clone();
    on(&b, "click", move |_| {
        let n = u2.files.borrow().len();
        if n < 2 || u2.sending.borrow().is_some() {
            return;
        }
        let cur_d = snapshot(&u2);
        let shared = shared_fields(&cur_d);
        let cur = u2.batch.borrow().as_ref().map(|b| b.current()).unwrap_or(0);
        let mut ready = 0;
        for i in 0..n {
            if i == cur {
                continue;
            }
            let base = u2
                .batch
                .borrow()
                .as_ref()
                .and_then(|b| b.details(i).map(str::to_string))
                .and_then(|t| serde_json::from_str::<Value>(&t).ok())
                .or_else(|| u2.drafts.borrow().get(i).cloned().flatten())
                .unwrap_or_else(|| fresh_for(&u2, i));
            let d = merge_shared(&base, &shared);
            let mut batch = u2.batch.borrow_mut();
            let Some(b) = batch.as_mut() else { return };
            if problem(&d).is_none() {
                b.save(i, d.to_string());
                ready += 1;
                if let Some(slot) = u2.drafts.borrow_mut().get_mut(i) {
                    *slot = None;
                }
            } else if let Some(slot) = u2.drafts.borrow_mut().get_mut(i) {
                *slot = Some(d);
            }
        }
        render_queue(&u2);
        toast_kind(&format!("Copied to {} other file{} ({ready} ready to go).", n - 1, if n == 2 { "" } else { "s" }), "good");
    });
}

// ---- thumbnail frame + trim ---------------------------------------------------------------------------

fn preview_video(u: &U) -> Option<web_sys::HtmlVideoElement> {
    qin(&u.drop, ".drop-preview video").and_then(|v| v.dyn_into().ok())
}

/// A slider over the whole video: drag to the frame you want, then "Use
/// current frame".
fn scrubber(u: &Rc<U>) {
    let Some(r) = q("#thumb-scrub") else { return };
    let (u2, r2) = (u.clone(), r.clone());
    on(&r, "input", move |_| {
        let Some(v) = preview_video(&u2) else { return };
        let d = v.duration();
        if d.is_finite() && d > 0.0 {
            let _ = v.pause();
            v.set_current_time(d * value(&r2).parse::<f64>().unwrap_or(0.0) / 1000.0);
        }
    });
}

fn trim_buttons(u: &Rc<U>) {
    for (btn, name) in [("#trim-from-here", "trim_start"), ("#trim-to-here", "trim_end")] {
        let Some(b) = q(btn) else { continue };
        let u2 = u.clone();
        on(&b, "click", move |_| {
            let Some(v) = preview_video(&u2) else {
                toast_kind("Trimming is for videos.", "");
                return;
            };
            if let Some(f) = field(&u2.form, name) {
                set_value(&f, &clock(v.current_time()));
            }
        });
    }
    if let Some(b) = q("#trim-clear") {
        let u2 = u.clone();
        on(&b, "click", move |_| {
            for k in ["trim_start", "trim_end"] {
                if let Some(f) = field(&u2.form, k) {
                    set_value(&f, "");
                }
            }
        });
    }
    // Show the trim fields only for videos.
    if let Some(card) = q("#edit-trim") {
        let u2 = u.clone();
        every(700, move || {
            set_hidden(&card, preview_video(&u2).is_none());
        });
    }
}

// ---- folder -------------------------------------------------------------------------------------------

fn folder(u: &Rc<U>) {
    let Some(fi) = q("#folder").and_then(|f| f.dyn_into::<HtmlInputElement>().ok()) else { return };
    let _ = fi.set_attribute("webkitdirectory", "");
    let (u2, fi2) = (u.clone(), fi.clone());
    on(&fi, "change", move |_| {
        if let Some(l) = fi2.files() {
            set_file_vec(&u2, (0..l.length()).filter_map(|i| l.get(i)).collect());
        }
        fi2.set_value("");
    });
}

/// Folders dragged onto the drop zone: their pictures and videos (up to
/// 500 files, 8 levels deep), each knowing the folder it came from. False
/// when nothing dropped is a folder (the plain file list is used).
pub(crate) fn dropped(u: &Rc<U>, dt: &web_sys::DataTransfer) -> bool {
    // Entries must be taken during the drop event itself.
    let items = dt.items();
    let entries: Vec<JsValue> = (0..items.length())
        .filter_map(|i| items.get(i))
        .filter_map(|it| call(&it, "webkitGetAsEntry", &[]).filter(|e| !e.is_null() && !e.is_undefined()))
        .collect();
    let is_dir = |e: &JsValue| js_sys::Reflect::get(e, &"isDirectory".into()).ok().and_then(|v| v.as_bool()).unwrap_or(false);
    if !entries.iter().any(is_dir) {
        return false;
    }
    let u2 = u.clone();
    spawn(async move {
        let mut files = Vec::new();
        let mut stack: Vec<(JsValue, u32)> = entries.into_iter().map(|e| (e, 0)).collect();
        while let Some((e, depth)) = stack.pop() {
            if files.len() >= 500 {
                break;
            }
            if is_dir(&e) {
                if depth >= 8 {
                    continue;
                }
                for child in read_dir(&e).await {
                    stack.push((child, depth + 1));
                }
            } else if let Some(f) = entry_file(&e).await {
                // "/Trip/beach/a.jpg" -> "beach" (as webkitRelativePath gives it for the picker).
                let path = js_sys::Reflect::get(&e, &"fullPath".into()).ok().and_then(|v| v.as_string()).unwrap_or_default();
                let _ = js_sys::Reflect::set(&f, &"nyxFolder".into(), &path.trim_start_matches('/').to_string().into());
                files.push(f);
            }
        }
        if files.len() >= 500 {
            toast_kind("Only the first 500 files were added.", "bad");
        }
        set_file_vec(&u2, files);
    });
    true
}

/// All entries of a folder (readEntries hands them out in batches).
async fn read_dir(dir: &JsValue) -> Vec<JsValue> {
    let Some(reader) = call(dir, "createReader", &[]) else { return Vec::new() };
    let mut out = Vec::new();
    for _ in 0..100 {
        let p = js_sys::Promise::new(&mut |res, rej| {
            let _ = call(&reader, "readEntries", &[res.into(), rej.into()]);
        });
        let Ok(batch) = JsFuture::from(p).await else { break };
        let batch = js_sys::Array::from(&batch);
        if batch.length() == 0 {
            break;
        }
        out.extend(batch.iter());
        if out.len() > 2000 {
            break;
        }
    }
    out
}

async fn entry_file(entry: &JsValue) -> Option<File> {
    let p = js_sys::Promise::new(&mut |res, rej| {
        let _ = call(entry, "file", &[res.into(), rej.into()]);
    });
    JsFuture::from(p).await.ok()?.dyn_into::<File>().ok()
}

// ---- phone handoff ------------------------------------------------------------------------------------

fn handoff() {
    let (Some(b), Some(dlg)) = (q("#handoff-open"), q("#handoff-dialog")) else { return };
    on(&b, "click", move |_| {
        let dlg = dlg.clone();
        guard(async move {
            let r = post("/api/upload/handoff", json!({})).await?;
            if let Some(qr) = qin(&dlg, "#handoff-qr") {
                // The SVG comes from our own server (a QR code: paths only).
                qr.set_inner_html(s(&r, "qr_svg"));
            }
            if let Some(l) = qin(&dlg, "#handoff-link") {
                set_value(&l, s(&r, "url"));
            }
            dialog_open(&dlg);
            Ok(())
        });
    });
    if let Some(c) = q("#handoff-close") {
        on(&c, "click", |_| {
            if let Some(d) = q("#handoff-dialog") {
                dialog_close(&d);
            }
        });
    }
}

// ---- recent uploads + storage -------------------------------------------------------------------------

async fn history() {
    let Some(box_) = q("#up-history") else { return };
    let Ok(r) = get("/api/media/upload/jobs").await else { return };
    let jobs = arr(&r["jobs"]);
    if jobs.is_empty() {
        return;
    }
    set_hidden(&box_, false);
    let rows: String = jobs
        .iter()
        .take(20)
        .map(|j| {
            let st = match s(j, "status") {
                "done" => format!(r#"<a class="ok" href="/media/{}">Posted</a>"#, id(j, "media_id")),
                "error" if truthy(&j["can_retry"]) => format!(r#"<span class="bad">{}</span> <button class="btn sm" type="button" data-retry-job="{}">Retry</button>"#, esc(s(j, "detail")), esc(s(j, "id"))),
                "error" => format!(r#"<span class="bad">{}</span>"#, esc(s(j, "detail"))),
                other => format!(r#"<span class="dim">{}</span>"#, esc(if s(j, "stage").is_empty() { other } else { s(j, "stage") })),
            };
            format!(r#"<li><b>{}</b><span class="dim"> · {}</span><span class="grow"></span>{st}</li>"#, esc(s(j, "filename")), human(n(j, "size")))
        })
        .collect();
    if let Some(l) = qin(&box_, "ol") {
        l.set_inner_html(&rows);
        for b in qall_in(&l, "[data-retry-job]") {
            let b2 = b.clone();
            on(&b, "click", move |_| {
                let Some(jid) = data(&b2, "retry-job") else { return };
                set_disabled(&b2, true);
                guard(async move {
                    post(&format!("/api/media/upload/job/{}/retry", enc(&jid)), json!({})).await?;
                    toast_kind("Processing it again.", "good");
                    sleep(1500).await;
                    history().await;
                    Ok(())
                });
            });
        }
    }
}

/// "After these files: X of Y used" under the storage line, as files are picked.
fn quota_preview(u: &Rc<U>) {
    let Some(line) = q("#up-room") else { return };
    let u2 = u.clone();
    spawn(async move {
        let Ok(r) = get("/api/me/upload-quota").await else { return };
        let (used, quota) = (n(&r, "used"), r["quota"].as_f64());
        let Some(quota) = quota.filter(|q| *q > 0.0) else { return };
        let base = line.text_content().unwrap_or_default();
        let mut last = -1.0;
        every(800, move || {
            let picked: f64 = u2.files.borrow().iter().map(|f| f.size()).sum();
            if picked == last {
                return;
            }
            last = picked;
            if picked <= 0.0 {
                text(&line, &base);
                return;
            }
            let after = used + picked;
            let msg = if after > quota {
                format!("{base} These files need {} and only {} is left.", bytes(picked), bytes((quota - used).max(0.0)))
            } else {
                format!("{base} After these files: {} of {} used.", bytes(after), bytes(quota))
            };
            text(&line, &msg);
            class(&line, "bad", after > quota);
        });
    });
}
