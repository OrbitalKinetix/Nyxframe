//! Passkeys in the browser (2026-11-30): navigator.credentials glue for the
//! sign-in page, Settings > Passkeys, and `/app-auth` (the page the iPhone /
//! Apple TV apps open in Apple's sign-in sheet). The server (webauthn-rs)
//! sends options with base64url byte strings; WebAuthn takes and returns
//! ArrayBuffers, so both directions are converted here.
//!
//!   [data-passkey-login]                 sign in (on /app-auth: then back to the app)
//!   [data-passkey-register]              add a passkey (data-name-from="#input";
//!                                        data-then-app: then back to the app)
//!   [data-passkey-delete=ID]             remove one
//!   [data-passkey-only] / [data-passkey-missing]   shown when passkeys can / can't work
//!   [data-app-continue]                  /app-auth: hand the signed-in account to the app

use crate::dom::*;
use crate::util::*;
use js_sys::{Array, Reflect, Uint8Array};
use serde_json::{Value, json};
use wasm_bindgen::{JsCast, JsValue};
use wasm_bindgen_futures::JsFuture;
use web_sys::Element;

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64url_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 4 / 3 + 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        let k = chunk.len() + 1;
        for i in 0..k {
            out.push(B64[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

fn b64url_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        } as u32)
    };
    let v: Vec<u32> = s.bytes().filter_map(val).collect();
    let mut out = Vec::with_capacity(v.len() * 3 / 4);
    for chunk in v.chunks(4) {
        let mut n = 0u32;
        for (i, x) in chunk.iter().enumerate() {
            n |= x << (18 - 6 * i);
        }
        for i in 0..chunk.len().saturating_sub(1) {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    out
}

fn supported() -> bool {
    Reflect::has(&win(), &JsValue::from_str("PublicKeyCredential")).unwrap_or(false) && win().is_secure_context()
}

fn get(o: &JsValue, k: &str) -> JsValue {
    Reflect::get(o, &JsValue::from_str(k)).unwrap_or(JsValue::UNDEFINED)
}
fn set(o: &JsValue, k: &str, v: &JsValue) {
    let _ = Reflect::set(o, &JsValue::from_str(k), v);
}
fn buf(v: &JsValue) -> JsValue {
    Uint8Array::from(b64url_decode(&v.as_string().unwrap_or_default()).as_slice()).buffer().into()
}
fn b64(v: &JsValue) -> Value {
    if v.is_undefined() || v.is_null() {
        return Value::Null;
    }
    Value::String(b64url_encode(&Uint8Array::new(v).to_vec()))
}

/// Server `{publicKey: {...}}` -> JS options with ArrayBuffers.
fn js_options(opts: &Value) -> Result<JsValue, String> {
    let o = js_sys::JSON::parse(&opts.to_string()).map_err(|_| "Bad options".to_string())?;
    let pk = get(&o, "publicKey");
    set(&pk, "challenge", &buf(&get(&pk, "challenge")));
    let user = get(&pk, "user");
    if user.is_object() {
        set(&user, "id", &buf(&get(&user, "id")));
    }
    for list in ["excludeCredentials", "allowCredentials"] {
        let a = get(&pk, list);
        if Array::is_array(&a) {
            for c in Array::from(&a).iter() {
                set(&c, "id", &buf(&get(&c, "id")));
            }
        }
    }
    Ok(o)
}

fn credential_json(cred: &JsValue) -> Value {
    let resp = get(cred, "response");
    let mut r = serde_json::Map::new();
    for k in ["clientDataJSON", "attestationObject", "authenticatorData", "signature", "userHandle"] {
        let v = get(&resp, k);
        if !v.is_undefined() {
            r.insert(k.into(), b64(&v));
        }
    }
    json!({ "id": get(cred, "id").as_string(), "rawId": b64(&get(cred, "rawId")), "type": "public-key", "response": Value::Object(r), "extensions": {} })
}

async fn credentials(method: &str, opts: JsValue) -> Result<JsValue, String> {
    let creds = get(&win().navigator(), "credentials");
    let f: js_sys::Function = get(&creds, method).dyn_into().map_err(|_| "Passkeys aren't available in this browser".to_string())?;
    let p: js_sys::Promise = f.call1(&creds, &opts).map_err(|_| "Passkeys aren't available".to_string())?.dyn_into().map_err(|_| "Passkeys aren't available".to_string())?;
    JsFuture::from(p).await.map_err(|e| match get(&e, "name").as_string().unwrap_or_default().as_str() {
        "NotAllowedError" => "Cancelled".to_string(),
        "InvalidStateError" => "This passkey is already registered".to_string(),
        _ => get(&e, "message").as_string().unwrap_or_else(|| "Passkey failed".into()),
    })
}

/// The app's request on /app-auth (None elsewhere).
fn app_request() -> Option<Value> {
    q("[data-app-auth]").and_then(|m| data(&m, "app-auth")).and_then(|a| serde_json::from_str(&a).ok())
}

/// /app-auth: give the signed-in account to the app (nyxframe://auth?code=..).
pub async fn hand_off() -> Result<(), String> {
    let app = app_request().ok_or("Not an app sign-in")?;
    let r = post("/api/auth/app-handoff", json!({ "app": app })).await.map_err(|e| e.msg)?;
    if let Some(to) = r["redirect"].as_str() {
        go(to);
    }
    Ok(())
}

fn say(msg: &str) {
    match q("#auth .err") {
        Some(e) => text(&e, msg),
        None => toast_kind(msg, "bad"),
    }
}

async fn login(el: Element) {
    set_disabled(&el, true);
    let res: Result<(), String> = async {
        let start = post("/api/passkeys/login/start", json!({})).await.map_err(|e| e.msg)?;
        let cred = credentials("get", js_options(&start["options"])?).await?;
        let mut body = json!({ "challenge_id": start["challenge_id"], "credential": credential_json(&cred) });
        if let Some(app) = app_request() {
            body["app"] = app;
        }
        let fin = post("/api/passkeys/login/finish", body).await.map_err(|e| e.msg)?;
        let to = fin["redirect"].as_str().map(str::to_string).unwrap_or_else(|| query("next").filter(|n| n.starts_with('/')).unwrap_or_else(|| "/".into()));
        go(&to);
        Ok(())
    }
    .await;
    set_disabled(&el, false);
    if let Err(e) = res {
        if e != "Cancelled" {
            say(&e);
        }
    }
}

async fn register(el: Element) {
    set_disabled(&el, true);
    let name = data(&el, "name-from").and_then(|sel| q(&sel)).map(|i| value(&i)).unwrap_or_default();
    let res: Result<(), String> = async {
        let start = post("/api/passkeys/register/start", json!({})).await.map_err(|e| e.msg)?;
        let cred = credentials("create", js_options(&start["options"])?).await?;
        post("/api/passkeys/register/finish", json!({ "challenge_id": start["challenge_id"], "credential": credential_json(&cred), "name": name })).await.map_err(|e| e.msg)?;
        Ok(())
    }
    .await;
    set_disabled(&el, false);
    match res {
        Ok(()) if el.has_attribute("data-then-app") => {
            if let Err(e) = hand_off().await {
                say(&e);
            }
        }
        Ok(()) => {
            toast_kind("Passkey added.", "good");
            reload_after(600);
        }
        Err(e) if e == "Cancelled" => {}
        Err(e) => say(&e),
    }
}

fn set_disabled(el: &Element, on: bool) {
    if on {
        let _ = el.set_attribute("disabled", "");
    } else {
        let _ = el.remove_attribute("disabled");
    }
}

/// Shows passkey controls where they work and wires their clicks.
pub fn start() {
    let ok = supported();
    for el in qall("[data-passkey-login], [data-passkey-register], [data-passkey-only]") {
        set_hidden(&el, !ok);
    }
    for el in qall("[data-passkey-missing]") {
        set_hidden(&el, ok);
    }
    for el in qall("[data-passkey-login]") {
        let e2 = el.clone();
        on(&el, "click", move |ev| {
            ev.prevent_default();
            spawn(login(e2.clone()));
        });
    }
    for el in qall("[data-passkey-register]") {
        let e2 = el.clone();
        on(&el, "click", move |ev| {
            ev.prevent_default();
            spawn(register(e2.clone()));
        });
    }
    for el in qall("[data-passkey-delete]") {
        let id = data(&el, "passkey-delete").unwrap_or_default();
        on(&el, "click", move |_| {
            if !confirm("Remove this passkey? You won't be able to sign in with it any more.") {
                return;
            }
            let id = id.clone();
            spawn(async move {
                match post(&format!("/api/passkeys/{id}/delete"), json!({})).await {
                    Ok(_) => reload(),
                    Err(e) => toast_kind(&e.msg, "bad"),
                }
            });
        });
    }
    for el in qall("[data-app-continue]") {
        on(&el, "click", move |_| {
            spawn(async {
                if let Err(e) = hand_off().await {
                    say(&e);
                }
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base64url_round_trips() {
        for n in 0..40u8 {
            let v: Vec<u8> = (0..n).map(|i| i.wrapping_mul(37).wrapping_add(n)).collect();
            assert_eq!(b64url_decode(&b64url_encode(&v)), v);
        }
        assert_eq!(b64url_encode(b"\xfb\xff"), "-_8");
    }
}
