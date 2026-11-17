//! The site's static files, embedded in the binary and served under
//! content-hashed URLs (`/site/a/<name>?v=<hash>`). A hashed URL never
//! changes meaning, so browsers and Cloudflare keep it for a year, and a
//! deploy can't leave anyone on a stale stylesheet or script: new content
//! means a new URL.

use crate::http::{Payload, R, Reply, Req};
use std::collections::HashMap;
use std::sync::LazyLock;

pub struct Asset {
    pub body: bytes::Bytes,
    pub ctype: &'static str,
    pub version: String,
}

fn version(bytes: &[u8]) -> String {
    crate::media_files::sha256_bytes(bytes)[..12].to_string()
}

static ASSETS: LazyLock<HashMap<&'static str, Asset>> = LazyLock::new(|| {
    let mut m: HashMap<&'static str, Asset> = HashMap::new();
    for (name, body, ctype) in icons() {
        let v = version(&body);
        m.insert(name, Asset { body: body.into(), ctype, version: v });
    }
    let mut add = |name: &'static str, body: Vec<u8>, ctype: &'static str| -> String {
        let v = version(&body);
        let url = format!("/site/a/{name}?v={v}");
        m.insert(name, Asset { body: body.into(), ctype, version: v });
        url
    };
    const JS: &str = "application/javascript; charset=utf-8";

    let inter = add("inter.woff2", include_bytes!("../../static/fonts/inter.woff2").to_vec(), "font/woff2");
    let outfit = add("outfit.woff2", include_bytes!("../../static/fonts/outfit.woff2").to_vec(), "font/woff2");
    let fonts = format!(
        "@font-face{{font-family:\"Inter\";font-style:normal;font-weight:400 700;font-display:swap;src:url({inter}) format(\"woff2\")}}\n\
         @font-face{{font-family:\"Outfit\";font-style:normal;font-weight:600 700;font-display:swap;src:url({outfit}) format(\"woff2\")}}\n"
    );
    let css = format!("{fonts}{}", include_str!("../../static/site.css"));
    add("site.css", css.into_bytes(), "text/css; charset=utf-8");

    // Nocturne features: browser side in Rust (crate nocturne-web).
    let noct_wasm = add("nyxframe_nocturne_web_bg.wasm", include_bytes!("../../static/nocturne/nyxframe_nocturne_web_bg.wasm").to_vec(), "application/wasm");
    let noct_js = add("nyxframe_nocturne_web.js", include_bytes!("../../static/nocturne/nyxframe_nocturne_web.js").to_vec(), JS);
    NOCTURNE.set((noct_js.clone(), noct_wasm.clone())).ok();
    let wasm = add("nyxframe_player_web_bg.wasm", include_bytes!("../../static/player/nyxframe_player_web_bg.wasm").to_vec(), "application/wasm");
    let engine = add("nyxframe_player_web.js", include_bytes!("../../static/player/nyxframe_player_web.js").to_vec(), JS);
    let player = include_str!("../../static/player/nyx-player.js").replace("__ENGINE_JS__", &engine).replace("__ENGINE_WASM__", &wasm).replace("__NOCTURNE_JS__", &noct_js).replace("__NOCTURNE_WASM__", &noct_wasm);
    let player = add("nyx-player.js", player.into_bytes(), JS);
    let forms_wasm = add("nyxframe_site_web_bg.wasm", include_bytes!("../../static/site/nyxframe_site_web_bg.wasm").to_vec(), "application/wasm");
    let forms_js = add("nyxframe_site_web.js", include_bytes!("../../static/site/nyxframe_site_web.js").to_vec(), JS);
    let fill = |src: &str| src.replace("__PLAYER_JS__", &player).replace("__FORMS_JS__", &forms_js).replace("__FORMS_WASM__", &forms_wasm);
    let site_js = fill(include_str!("../../static/site.js"));
    add("site.js", site_js.into_bytes(), JS);
    let app_js = fill(include_str!("../../static/app.js"));
    add("app.js", app_js.into_bytes(), JS);
    m
});

static NOCTURNE: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();

/// The one-line loader that starts the Nocturne WebAssembly module on a
/// page (wasm-bindgen's generated JS instantiates it; everything else is
/// Rust: `rust/nocturne-web`).
pub fn nocturne_boot() -> maud::Markup {
    LazyLock::force(&ASSETS);
    let (js, wasm) = NOCTURNE.get().cloned().unwrap_or_default();
    // One shared start-up promise: the page and the player must never
    // instantiate the module twice (two instances would split its object
    // table and break whichever started first).
    maud::html! { script type="module" { (maud::PreEscaped(format!("(window.__nyxNocturne ??= import('{js}').then(async (m) => {{ await m.default({{ module_or_path: '{wasm}' }}); return m; }})).then((m) => m.boot());"))) } }
}

// ---- icons ----------------------------------------------------------------------------------------
// One SVG mark (an ember "N" on the near-black tile); every PNG and the ICO
// are rendered from it at startup.

const MARK: &str = r##"<path d="M19 45V19l26 26V19" fill="none" stroke="url(#g)" stroke-width="7.5" stroke-linecap="round" stroke-linejoin="round"/>"##;
const DEFS: &str = r##"<defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#ff8a5c"/><stop offset="1" stop-color="#e8455f"/></linearGradient><radialGradient id="bg" cx=".2" cy=".1" r=".9"><stop offset="0" stop-color="#3a1520"/><stop offset="1" stop-color="#0b0c12"/></radialGradient></defs>"##;

/// The favicon: rounded tile.
pub fn favicon_svg() -> String {
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">{DEFS}<rect width="64" height="64" rx="15" fill="url(#bg)"/>{MARK}</svg>"##)
}

/// Full-bleed square with the mark scaled into the middle (`scale` < 1
/// leaves the safe zone maskable/home-screen icons need).
fn square_svg(scale: f64) -> String {
    let off = 32.0 * (1.0 - scale);
    format!(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64">{DEFS}<rect width="64" height="64" fill="url(#bg)"/><g transform="translate({off} {off}) scale({scale})">{MARK}</g></svg>"##)
}

fn png(svg: &str, size: u32) -> Vec<u8> {
    let tree = resvg::usvg::Tree::from_str(svg, &resvg::usvg::Options::default()).expect("icon svg");
    let mut pix = resvg::tiny_skia::Pixmap::new(size, size).expect("pixmap");
    let s = size as f32 / tree.size().width();
    resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(s, s), &mut pix.as_mut());
    pix.encode_png().expect("png")
}

/// An .ico holding PNG images (supported by every browser since IE Vista).
fn ico(images: &[(u32, Vec<u8>)]) -> Vec<u8> {
    let mut out = vec![0, 0, 1, 0];
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len() as u32;
    for (size, data) in images {
        let d = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[d, d, 0, 0, 1, 0, 32, 0]);
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in images {
        out.extend_from_slice(data);
    }
    out
}

fn icons() -> Vec<(&'static str, Vec<u8>, &'static str)> {
    let fav = favicon_svg();
    vec![
        ("favicon.svg", fav.clone().into_bytes(), "image/svg+xml"),
        ("favicon.ico", ico(&[(16, png(&fav, 16)), (32, png(&fav, 32)), (48, png(&fav, 48))]), "image/x-icon"),
        ("apple-touch-icon.png", png(&square_svg(0.86), 180), "image/png"),
        ("pwa-192.png", png(&square_svg(0.86), 192), "image/png"),
        ("pwa-512.png", png(&square_svg(0.72), 512), "image/png"),
    ]
}

/// Versioned URL of an embedded asset.
pub fn url(name: &str) -> String {
    match ASSETS.get(name) {
        Some(a) => format!("/site/a/{name}?v={}", a.version),
        None => format!("/site/a/{name}"),
    }
}

/// /site/a/{name}; also answers the older unversioned paths.
pub async fn serve(req: Req) -> R<Reply> {
    let name = req.path.rsplit('/').next().unwrap_or("");
    let Some(a) = ASSETS.get(name) else { return Err(Reply::err(404, "Not found")) };
    let current = req.q("v").as_deref() == Some(a.version.as_str());
    let cc = if current { "public, max-age=31536000, immutable" } else { "public, max-age=60" };
    Ok(Reply { status: 200, payload: Payload::Static(a.body.clone(), a.ctype.into()), headers: vec![("Cache-Control".into(), cc.into()), ("ETag".into(), format!("\"{}\"", a.version))] })
}
