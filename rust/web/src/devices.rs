//! Settings > Devices & sync: every signed-in device (sign one out, all
//! others, or everywhere), the offline videos each device keeps (ask one to
//! delete them), and "use this device's own player settings".

use crate::dom::*;
use crate::sync::esc;
use crate::util::*;
use serde_json::json;

/// localStorage key: this device keeps its own player settings.
pub const OWN_PLAYER_KEY: &str = "nyx-player-own";

pub fn start() {
    let Some(list) = q("#devices") else { return };
    load(list.clone());
    if let Some(cb) = q("#player-own") {
        let on_now = win().local_storage().ok().flatten().and_then(|s| s.get_item(OWN_PLAYER_KEY).ok().flatten()).is_some();
        set_checked(&cb, on_now);
        let c2 = cb.clone();
        on(&cb, "change", move |_| {
            if let Some(st) = win().local_storage().ok().flatten() {
                if checked(&c2) {
                    let _ = st.set_item(OWN_PLAYER_KEY, "1");
                } else {
                    let _ = st.remove_item(OWN_PLAYER_KEY);
                }
            }
            toast_kind("Saved for this device", "good");
        });
    }
    if let Some(b) = q("#devices-others") {
        on(&b, "click", |_| {
            if !confirm("Sign out every other device? This one stays signed in.") {
                return;
            }
            guard(async {
                post("/api/me/sessions/revoke-others", json!({})).await?;
                toast_kind("Every other device is signed out", "good");
                if let Some(l) = q("#devices") {
                    load(l);
                }
                Ok(())
            });
        });
    }
    if let Some(b) = q("#devices-all") {
        on(&b, "click", |_| {
            if !confirm("Sign out everywhere, this browser included?") {
                return;
            }
            guard(async {
                post("/api/auth/logout-everywhere", json!({})).await?;
                let _ = win().location().set_href("/login");
                Ok(())
            });
        });
    }
    on(&list, "click", |e| {
        let Some(b) = closest(&e, "[data-revoke]") else { return };
        let sid = data(&b, "revoke").unwrap_or_default();
        let me = data(&b, "me").is_some();
        if !confirm(if me { "Sign out this browser?" } else { "Sign this device out?" }) {
            return;
        }
        guard(async move {
            post(&format!("/api/me/sessions/{sid}/revoke"), json!({})).await?;
            if me {
                let _ = win().location().set_href("/login");
            } else if let Some(l) = q("#devices") {
                load(l);
            }
            Ok(())
        });
    });
    if let Some(dl) = q("#device-downloads") {
        on(&dl, "click", |e| {
            let Some(b) = closest(&e, "[data-dl-remove]") else { return };
            let device = data(&b, "dl-remove").unwrap_or_default();
            let media: Option<i64> = data(&b, "media").and_then(|m| m.parse().ok());
            guard(async move {
                post("/api/me/downloads/remove", json!({ "device": device, "media_id": media })).await?;
                toast_kind("Asked the device to delete it", "good");
                if let Some(l) = q("#devices") {
                    load(l);
                }
                Ok(())
            });
        });
    }
    // Another device signed in or out: refresh the list.
    on_keep(&win(), "nyx-sync", |e| {
        let kind = e.dyn_ref::<web_sys::CustomEvent>().and_then(|c| c.detail().as_string()).unwrap_or_default();
        if kind == "downloads" || kind == "all" {
            if let Some(l) = q("#devices") {
                load(l);
            }
        }
    });
}

use wasm_bindgen::JsCast;

fn icon_for(kind: &str) -> &'static str {
    match kind {
        "tvos" => "📺",
        "ios" => "📱",
        _ => "💻",
    }
}

fn load(list: web_sys::Element) {
    spawn(async move {
        let sessions = get("/api/me/sessions").await;
        let downloads = get("/api/me/downloads").await;
        if let Ok(d) = sessions {
            let rows = arr(&d["sessions"]);
            let mut html = String::from("<div class=\"nx-list\">");
            for x in &rows {
                let me = truthy(&x["current"]);
                html.push_str(&format!(
                    "<div class=\"nx-row\"><span class=\"nx-ico\">{}</span><span>{}{}<small>{}</small></span><button class=\"btn sm\" data-revoke=\"{}\"{}>Sign out</button></div>",
                    icon_for(s(x, "kind")),
                    esc(s(x, "device")),
                    if me { " <em class=\"pill\">This device</em>" } else if truthy(&x["online"]) { " <em class=\"pill on\">Open now</em>" } else { "" },
                    format_args!("Signed in {} · last active {}", ago(s(x, "created_at")), ago(s(x, "last_seen_at"))),
                    esc(s(x, "id")),
                    if me { " data-me" } else { "" }
                ));
            }
            if rows.is_empty() {
                html.push_str("<p class=\"dim\">No devices listed yet. Devices show up here after their next sign-in.</p>");
            }
            if truthy(&d["legacy"]) {
                html.push_str("<p class=\"dim\">This browser signed in before device lists existed. Sign out and in again to see it here.</p>");
            }
            html.push_str("</div>");
            list.set_inner_html(&html);
        }
        if let (Ok(d), Some(box_)) = (downloads, q("#device-downloads")) {
            let devs = arr(&d["devices"]);
            if devs.is_empty() {
                box_.set_inner_html("<p class=\"dim\">Nothing saved for offline yet.</p>");
                return;
            }
            let mut html = String::new();
            for dv in &devs {
                html.push_str(&format!(
                    "<details class=\"nx-dl\"><summary>{} {} <small>{} videos · {}</small> <button class=\"btn sm\" data-dl-remove=\"{}\">Delete all</button></summary><div class=\"nx-list\">",
                    icon_for(s(dv, "kind")),
                    esc(s(dv, "device")),
                    arr(&dv["items"]).len(),
                    bytes(n(dv, "total_bytes")),
                    esc(s(dv, "id"))
                ));
                for it in arr(&dv["items"]) {
                    html.push_str(&format!(
                        "<div class=\"nx-row\"><a href=\"/media/{m}\">{}</a><small>{} · {}{}</small><button class=\"iconbtn\" data-dl-remove=\"{}\" data-media=\"{m}\" aria-label=\"Delete from that device\">✕</button></div>",
                        esc(s(&it, "title")),
                        esc(s(&it, "quality")),
                        bytes(n(&it, "bytes")),
                        if truthy(&it["removing"]) { " · deleting…" } else { "" },
                        esc(s(dv, "id")),
                        m = id(&it, "media_id")
                    ));
                }
                html.push_str("</div></details>");
            }
            box_.set_inner_html(&html);
        }
    });
}
