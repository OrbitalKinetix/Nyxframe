//! Settings > Channel page (trailer, start here, shelves, status, stats) and
//! verified links. The form is drawn by the server; this only gathers it,
//! saves it and handles the link checks.

use crate::dom::*;
use crate::sync::esc;
use crate::util::*;
use serde_json::{Value, json};

fn field(form: &web_sys::Element, name: &str) -> Option<web_sys::Element> {
    qin(form, &format!("[name=\"{name}\"]"))
}

fn num(form: &web_sys::Element, name: &str) -> i64 {
    field(form, name).map(|e| value(&e)).and_then(|v| v.parse().ok()).unwrap_or(0)
}

/// "YYYY-MM-DD" -> unix seconds at the end of that day (UTC); 0 when empty.
fn day_end(s: &str) -> i64 {
    let ms = js_sys::Date::parse(&format!("{s}T23:59:59Z"));
    if ms.is_finite() { (ms / 1000.0) as i64 } else { 0 }
}

pub fn start() {
    templates();
    if let Some(form) = q("#channel-extras-form") {
        let f = form.clone();
        on(&form, "submit", move |e| {
            e.prevent_default();
            let f = f.clone();
            let shelves: Vec<Value> = qall_in(&f, ".shelf-row")
                .iter()
                .filter_map(|row| {
                    let get = |n: &str| qin(row, &format!("[name=\"{n}\"]")).map(|e| value(&e)).unwrap_or_default();
                    let kind = get("kind");
                    (!kind.is_empty()).then(|| json!({ "kind": kind, "ref": get("ref").parse::<i64>().unwrap_or(0), "title": get("title"), "vis": get("vis") }))
                })
                .collect();
            let text = field(&f, "status_text").map(|e| value(&e)).unwrap_or_default();
            let until = field(&f, "status_until").map(|e| value(&e)).filter(|v| !v.is_empty()).map(|v| day_end(&v)).unwrap_or(0);
            let body = json!({
                "trailer": num(&f, "trailer"),
                "start_post": num(&f, "start_post"),
                "start_series": num(&f, "start_series"),
                "shelves": shelves,
                "status": { "text": text, "until": until },
                "show_stats": field(&f, "show_stats").is_some_and(|e| checked(&e)),
                "show_calendar": field(&f, "show_calendar").is_some_and(|e| checked(&e)),
            });
            guard(async move {
                api("PUT", "/api/me/channel", Body::Json(body)).await?;
                toast_kind("Channel page saved", "good");
                Ok(())
            });
        });
    }
    if let Some(form) = q("#verify-form") {
        let f = form.clone();
        on(&form, "submit", move |e| {
            e.prevent_default();
            let url = field(&f, "url").map(|e| value(&e)).unwrap_or_default();
            guard(async move {
                let v = post("/api/me/channel/verify", json!({ "url": url })).await?;
                paint(&v["verified"]);
                toast_kind("Link verified", "good");
                Ok(())
            });
        });
    }
    if let Some(list) = q("#verified-links") {
        on(&list, "click", |e| {
            let Some(b) = closest(&e, "[data-unverify]") else { return };
            let url = data(&b, "unverify").unwrap_or_default();
            guard(async move {
                let v = post("/api/me/channel/unverify", json!({ "url": url })).await?;
                paint(&v["verified"]);
                Ok(())
            });
        });
    }
}

fn paint(list: &Value) {
    let Some(ul) = q("#verified-links") else { return };
    let html: String = list
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|v| v["url"].as_str())
        .map(|u| format!("<li class=\"nx-row\"><span>✓ {}</span><button class=\"btn sm\" data-unverify=\"{0}\">Remove</button></li>", esc(u)))
        .collect();
    ul.set_inner_html(&html);
}

// ---- look templates -------------------------------------------------------------------------------
fn templates() {
    let Some(list) = q("#tpl-list") else { return };
    spawn(load_templates());
    if let Some(form) = q("#tpl-save") {
        let f = form.clone();
        on(&form, "submit", move |e| {
            e.prevent_default();
            let name = field(&f, "name").map(|e| value(&e)).unwrap_or_default();
            let public = field(&f, "public").is_some_and(|e| checked(&e));
            guard(async move {
                post("/api/me/look-templates", json!({ "name": name, "public": public })).await?;
                toast_kind("Template saved", "good");
                load_templates().await;
                Ok(())
            });
        });
    }
    on(&list, "click", |e| {
        if let Some(b) = closest(&e, "[data-tpl-apply]") {
            let id = data(&b, "tpl-apply").unwrap_or_default();
            if !confirm("Put this look on your channel? Your current look is replaced (save it as a template first to keep it).") {
                return;
            }
            guard(async move {
                post(&format!("/api/look-templates/{id}/apply"), json!({})).await?;
                let _ = win().location().reload();
                Ok(())
            });
        } else if let Some(b) = closest(&e, "[data-tpl-remove]") {
            let id = data(&b, "tpl-remove").unwrap_or_default();
            guard(async move {
                delete(&format!("/api/me/look-templates/{id}")).await?;
                load_templates().await;
                Ok(())
            });
        }
    });
}

async fn load_templates() {
    let Some(list) = q("#tpl-list") else { return };
    let Ok(v) = get("/api/look-templates").await else { return };
    let swatch = |t: &Value| {
        let c = t["look"]["profile_bg_color"].as_str().filter(|c| c.len() == 7 && c.starts_with('#') && c[1..].bytes().all(|b| b.is_ascii_hexdigit())).unwrap_or("#7c5cff");
        format!("<i class=\"tpl-sw\" style=\"background:{c}\"></i>")
    };
    let row = |t: &Value, mine: bool| {
        let id = t["id"].as_i64().unwrap_or(0);
        let by = if mine { if t["is_public"].as_bool() == Some(true) { "shared".to_string() } else { "only you".to_string() } } else { format!("by @{}", esc(t["username"].as_str().unwrap_or(""))) };
        format!(
            "<li class=\"nx-row\">{}<span class=\"grow\"><b>{}</b> <small class=\"dim\">{by} · used {}</small></span><button class=\"btn sm\" data-tpl-apply=\"{id}\">Use</button>{}</li>",
            swatch(t),
            esc(t["name"].as_str().unwrap_or("")),
            t["uses"].as_i64().unwrap_or(0),
            if mine { format!("<button class=\"btn sm\" data-tpl-remove=\"{id}\">Remove</button>") } else { String::new() }
        )
    };
    let mine: String = v["mine"].as_array().into_iter().flatten().map(|t| row(t, true)).collect();
    let gallery: String = v["gallery"].as_array().into_iter().flatten().map(|t| row(t, false)).collect();
    list.set_inner_html(&format!(
        "{}<h4>Gallery</h4><ul class=\"nx-list\">{}</ul>",
        if mine.is_empty() { String::new() } else { format!("<h4>Yours</h4><ul class=\"nx-list\">{mine}</ul>") },
        if gallery.is_empty() { "<li class=\"dim\">No shared templates yet.</li>".to_string() } else { gallery }
    ));
}
