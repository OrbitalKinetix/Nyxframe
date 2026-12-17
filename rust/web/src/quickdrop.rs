//! Upload from anywhere: signed in, drop files onto any page (or paste an
//! image) and the upload page opens with them already chosen.
//!
//! Files are handed to the upload page through IndexedDB (a `File` survives
//! there across the full page load the switch to the signed-in module
//! needs); the upload page takes them out on start. IndexedDB is reached
//! through `js_sys::Reflect` (no extra web-sys features).

use crate::dom::*;
use crate::util::*;
use js_sys::{Array, Function, Promise, Reflect};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

const DB: &str = "nyx-quickdrop";
const STORE: &str = "files";

fn get(o: &JsValue, k: &str) -> JsValue {
    Reflect::get(o, &k.into()).unwrap_or(JsValue::UNDEFINED)
}

fn call(o: &JsValue, m: &str, args: &[JsValue]) -> Option<JsValue> {
    let f: Function = get(o, m).dyn_into().ok()?;
    f.apply(o, &args.iter().cloned().collect::<Array>()).ok()
}

/// An IDBRequest as a future of its result.
async fn done(req: JsValue) -> Option<JsValue> {
    let p = Promise::new(&mut |res, rej| {
        let r2 = req.clone();
        let ok = Closure::once_into_js(move || {
            let _ = res.call1(&JsValue::NULL, &get(&r2, "result"));
        });
        let bad = Closure::once_into_js(move || {
            let _ = rej.call0(&JsValue::NULL);
        });
        let _ = Reflect::set(&req, &"onsuccess".into(), &ok);
        let _ = Reflect::set(&req, &"onerror".into(), &bad);
        let up = Closure::once_into_js({
            let req = req.clone();
            move || {
                let db = get(&req, "result");
                let names = get(&db, "objectStoreNames");
                let has = call(&names, "contains", &[STORE.into()]).and_then(|v| v.as_bool()).unwrap_or(false);
                if !has {
                    let _ = call(&db, "createObjectStore", &[STORE.into()]);
                }
            }
        });
        let _ = Reflect::set(&req, &"onupgradeneeded".into(), &up);
    });
    JsFuture::from(p).await.ok()
}

async fn open() -> Option<JsValue> {
    let idb = get(&win(), "indexedDB");
    if idb.is_undefined() || idb.is_null() {
        return None;
    }
    done(call(&idb, "open", &[DB.into(), 1.into()])?).await
}

async fn with_store(mode: &str, f: impl FnOnce(&JsValue) -> Option<JsValue>) -> Option<JsValue> {
    let db = open().await?;
    let tx = call(&db, "transaction", &[STORE.into(), mode.into()])?;
    let store = call(&tx, "objectStore", &[STORE.into()])?;
    let r = done(f(&store)?).await;
    let _ = call(&db, "close", &[]);
    r
}

/// Keep these files for the upload page.
pub async fn stash(files: Array) -> bool {
    with_store("readwrite", |s| call(s, "put", &[files.into(), "pending".into()])).await.is_some()
}

/// The files another page left for the upload page (taken out: once only).
pub async fn take() -> Vec<web_sys::File> {
    let Some(v) = with_store("readonly", |s| call(s, "get", &["pending".into()])).await else { return Vec::new() };
    if v.is_undefined() || v.is_null() {
        return Vec::new();
    }
    let _ = with_store("readwrite", |s| call(s, "delete", &["pending".into()])).await;
    Array::from(&v).iter().filter_map(|f| f.dyn_into::<web_sys::File>().ok()).collect()
}

fn media_files(list: Option<web_sys::FileList>) -> Array {
    let out = Array::new();
    if let Some(l) = list {
        for i in 0..l.length() {
            if let Some(f) = l.get(i) {
                let t = f.type_();
                if t.starts_with("image/") || t.starts_with("video/") {
                    out.push(&f);
                }
            }
        }
    }
    out
}

/// At most this many files / bytes are handed over (the upload page takes a batch, not a library).
const MAX_FILES: u32 = 50;
const MAX_BYTES: f64 = 8.0 * 1024.0 * 1024.0 * 1024.0;

fn hand_over(files: Array) {
    if files.length() == 0 {
        return;
    }
    let total: f64 = files.iter().filter_map(|f| f.dyn_into::<web_sys::File>().ok()).map(|f| f.size()).sum();
    if files.length() > MAX_FILES || total > MAX_BYTES {
        toast_kind(&format!("That's a lot at once. Open Upload and add up to {MAX_FILES} files there."), "bad");
        return;
    }
    let n = files.length();
    spawn(async move {
        if stash(files).await {
            toast_kind(&format!("Opening Upload with {n} file{}…", if n == 1 { "" } else { "s" }), "");
            go("/upload?dropped=1");
        } else {
            toast_kind("Couldn't hold on to those files here. Open Upload and drop them there.", "bad");
        }
    });
}

/// Wire the drop / paste catch on this page (not the upload page, which has its own).
pub fn start() {
    if !signed_in() || matches!(page().as_str(), "upload" | "upload_phone") || q("body.embed, body.nightgallery").is_some() {
        return;
    }
    let has_files = |e: &web_sys::Event| {
        e.dyn_ref::<web_sys::DragEvent>().and_then(|d| d.data_transfer()).is_some_and(|t| t.types().iter().any(|x| x.as_string().as_deref() == Some("Files")))
    };
    on(&win(), "dragover", move |e| {
        if has_files(&e) {
            e.prevent_default();
            if let Some(b) = doc().body() {
                class(&b, "quickdrop", true);
            }
        }
    });
    on(&win(), "dragleave", |e| {
        let out = e.dyn_ref::<web_sys::DragEvent>().is_some_and(|d| d.client_x() <= 0 && d.client_y() <= 0);
        if out && let Some(b) = doc().body() {
            class(&b, "quickdrop", false);
        }
    });
    on(&win(), "drop", move |e| {
        if let Some(b) = doc().body() {
            class(&b, "quickdrop", false);
        }
        if !has_files(&e) {
            return;
        }
        e.prevent_default();
        hand_over(media_files(e.dyn_ref::<web_sys::DragEvent>().and_then(|d| d.data_transfer()).and_then(|t| t.files())));
    });
    on(&doc(), "paste", |e| {
        // Typing somewhere: let the paste go there.
        if doc().active_element().is_some_and(|a| matches!(a.tag_name().as_str(), "INPUT" | "TEXTAREA") || a.has_attribute("contenteditable")) {
            return;
        }
        let files = media_files(e.dyn_ref::<web_sys::ClipboardEvent>().and_then(|c| c.clipboard_data()).and_then(|t| t.files()));
        if files.length() > 0 {
            e.prevent_default();
            hand_over(files);
        }
    });
}
