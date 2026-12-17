//! /upload/phone#<token>: a phone sends files to the account that showed
//! the QR code, without signing in here. The token (from the address's
//! `#` part, which never reaches server logs) rides along as
//! `X-Upload-Handoff` on the upload endpoints only; files are posted
//! private with their file names as titles, to be finished on the computer.

use crate::dom::*;
use crate::upload::{read_bytes, sha256_hex};
use crate::util::*;
use serde_json::{Value, json};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::JsFuture;
use web_sys::{File, HtmlInputElement};

const CHUNK: f64 = 4.0 * 1024.0 * 1024.0;

fn token() -> String {
    win().location().hash().unwrap_or_default().trim_start_matches('#').to_string()
}

async fn call(method: &str, url: &str, body: Option<Vec<u8>>, json_body: Option<Value>, extra: &[(&str, String)]) -> Result<Value, ApiErr> {
    let init = web_sys::RequestInit::new();
    init.set_method(method);
    let h = web_sys::Headers::new().map_err(|_| ApiErr::from("headers"))?;
    let _ = h.set("X-Upload-Handoff", &token());
    for (k, v) in extra {
        let _ = h.set(k, v);
    }
    if let Some(j) = json_body {
        let _ = h.set("Content-Type", "application/json");
        init.set_body(&j.to_string().into());
    } else if let Some(b) = body {
        let _ = h.set("Content-Type", "application/octet-stream");
        init.set_body(&js_sys::Uint8Array::from(b.as_slice()).into());
    }
    init.set_headers(&h);
    let resp: web_sys::Response = JsFuture::from(win().fetch_with_str_and_init(url, &init)).await.map_err(|_| ApiErr::from("Network error"))?.dyn_into().map_err(|_| ApiErr::from("Network error"))?;
    let status = resp.status();
    let text = JsFuture::from(resp.text().map_err(|_| ApiErr::from("read"))?).await.ok().and_then(|t| t.as_string()).unwrap_or_default();
    let v: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
    if (200..300).contains(&status) {
        Ok(v)
    } else {
        Err(ApiErr { msg: v["detail"].as_str().map(str::to_string).unwrap_or_else(|| format!("Upload failed ({status})")), status, payload: v })
    }
}

async fn send(f: File, row: web_sys::Element) -> Result<(), ApiErr> {
    let size = f.size();
    let init = call("POST", "/api/media/upload/init", None, Some(json!({ "total_size": size, "filename": f.name() })), &[]).await?;
    let sid = s(&init, "session_id").to_string();
    let total = ((size / CHUNK).ceil() as usize).max(1);
    for i in 0..total {
        let (a, b) = (i as f64 * CHUNK, ((i + 1) as f64 * CHUNK).min(size));
        let piece = read_bytes(&f, a, b).await?;
        let sum = sha256_hex(&piece);
        let url = format!("/api/media/upload/chunk?session_id={}&index={i}&offset={}", enc(&sid), a as i64);
        let mut tries = 0;
        loop {
            match call("POST", &url, Some(piece.clone()), None, &[("X-Chunk-Sha256", sum.clone())]).await {
                Ok(_) => break,
                Err(e) if tries < 4 && (e.status == 0 || e.status >= 500 || e.status == 429 || e.payload["retry"] == json!(true)) => {
                    tries += 1;
                    sleep(800 * tries).await;
                }
                Err(e) => return Err(e),
            }
        }
        text(&row, &format!("{} · {}%", f.name(), ((b / size) * 100.0).round()));
    }
    let title = nyxframe_forms::title_from_filename(&f.name());
    let job = call(
        "POST",
        "/api/media/upload/finish",
        None,
        Some(json!({ "session_id": sid, "total_size": size, "title": title, "visibility": "private", "auto_ai": "true" })),
        &[],
    )
    .await?;
    if job.get("media").is_none_or(Value::is_null) {
        let jid = s(&job, "job_id").to_string();
        loop {
            sleep(1500).await;
            let st = call("GET", &format!("/api/media/upload/job/{}", enc(&jid)), None, None, &[]).await?;
            match s(&st, "status") {
                "done" => break,
                "error" if !truthy(&st["retrying"]) => return Err(st["detail"].as_str().unwrap_or("Processing failed.").to_string().into()),
                _ => text(&row, &format!("{} · processing…", f.name())),
            }
        }
    }
    row.set_inner_html(&format!(r#"<b>{}</b> <span class="ok">Sent</span>"#, esc(&f.name())));
    Ok(())
}

pub fn start() {
    let (Some(fi), Some(list)) = (q("#phone-file").and_then(|f| f.dyn_into::<HtmlInputElement>().ok()), q("#phone-list")) else { return };
    if token().is_empty() {
        list.set_inner_html(r#"<li class="bad">This link is missing its code. Scan the QR code on the upload page again.</li>"#);
        return;
    }
    let fi2 = fi.clone();
    on(&fi, "change", move |_| {
        let Some(l) = fi2.files() else { return };
        let files: Vec<File> = (0..l.length().min(50)).filter_map(|i| l.get(i)).collect();
        fi2.set_value("");
        let list = list.clone();
        spawn(async move {
            for f in files {
                let row = make("li", "");
                text(&row, &format!("{} · waiting", f.name()));
                let _ = list.append_child(&row);
                if let Err(e) = send(f.clone(), row.clone()).await {
                    let expired = e.status == 401;
                    row.set_inner_html(&format!(
                        r#"<b>{}</b> <span class="bad">{}</span>"#,
                        esc(&f.name()),
                        esc(if expired { "This link has expired. Show a new QR code on the computer." } else { &e.msg })
                    ));
                    if expired {
                        break;
                    }
                }
            }
        });
    });
}
