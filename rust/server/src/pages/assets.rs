//! The site's static files, embedded in the binary and served under
//! content-hashed URLs (`/site/a/<name>?v=<hash>`). A hashed URL never
//! changes meaning, so browsers and Cloudflare keep it for a year, and a
//! deploy can't leave anyone on a stale stylesheet or script: new content
//! means a new URL.

use crate::http::{Payload, R, Reply, Req};
use std::collections::HashMap;
use std::sync::{LazyLock, OnceLock};

pub struct Asset {
    pub body: bytes::Bytes,
    pub ctype: &'static str,
    pub version: String,
    /// Brotli (quality 11) and gzip (level 9) copies, made once on a
    /// background thread at startup (`warm`). Until they exist the request
    /// middleware compresses on the fly, as it does for pages.
    pub br: OnceLock<bytes::Bytes>,
    pub gz: OnceLock<bytes::Bytes>,
}

impl Asset {
    fn new(body: Vec<u8>, ctype: &'static str) -> Self {
        let version = version(&body);
        Self { body: body.into(), ctype, version, br: OnceLock::new(), gz: OnceLock::new() }
    }
}

fn version(bytes: &[u8]) -> String {
    crate::media_files::sha256_bytes(bytes)[..12].to_string()
}

static ASSETS: LazyLock<HashMap<&'static str, Asset>> = LazyLock::new(|| {
    let mut m: HashMap<&'static str, Asset> = HashMap::new();
    for (name, body, ctype) in icons() {
        m.insert(name, Asset::new(body, ctype));
    }
    let mut add = |name: &'static str, body: Vec<u8>, ctype: &'static str| -> String {
        let a = Asset::new(body, ctype);
        let url = format!("/site/a/{name}?v={}", a.version);
        m.insert(name, a);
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

    // The whole browser side: Rust compiled to WebAssembly (crate
    // nyxframe-web) and wasm-bindgen's loader for it, in two builds: the
    // full one for the signed-in app pages, the public one (without the
    // `members` feature, ~30% smaller) for everything else.
    let web_wasm = add("nyxframe_web_bg.wasm", include_bytes!("../../static/web/nyxframe_web_bg.wasm").to_vec(), "application/wasm");
    let web_js = add("nyxframe_web.js", include_bytes!("../../static/web/nyxframe_web.js").to_vec(), JS);
    WEB.set((web_js, web_wasm)).ok();
    let pub_wasm = add("nyxframe_web_public_bg.wasm", include_bytes!("../../static/web/nyxframe_web_public_bg.wasm").to_vec(), "application/wasm");
    let pub_js = add("nyxframe_web_public.js", include_bytes!("../../static/web/nyxframe_web_public.js").to_vec(), JS);
    WEB_PUBLIC.set((pub_js, pub_wasm)).ok();
    m
});

static WEB: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
static WEB_PUBLIC: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();

/// Pages that need the full module (the `members` modules in rust/web).
pub fn needs_members(path: &str) -> bool {
    const FULL: &[&str] = &["/upload", "/studio", "/settings", "/admin", "/messages", "/downloader"];
    FULL.iter().any(|p| path == *p || path.starts_with(&format!("{p}/")))
}

/// The `Link` header value for Early Hints: stylesheet, font, browser module.
pub fn early_links(full: bool) -> String {
    LazyLock::force(&ASSETS);
    let (js, wasm) = if full { WEB.get() } else { WEB_PUBLIC.get() }.cloned().unwrap_or_default();
    format!(
        "<{}>; rel=preload; as=style, <{}>; rel=preload; as=font; type=\"font/woff2\"; crossorigin, <{js}>; rel=modulepreload, <{wasm}>; rel=preload; as=fetch; crossorigin",
        url("site.css"),
        url("inter.woff2")
    )
}

/// The page's one script: loads the Rust module (`rust/web`) and starts it.
/// The module and its wasm are preloaded so they download alongside the CSS.
/// `full`: the signed-in app pages' module (see `needs_members`).
pub fn web_boot_for(full: bool) -> maud::Markup {
    LazyLock::force(&ASSETS);
    let (js, wasm) = if full { WEB.get() } else { WEB_PUBLIC.get() }.cloned().unwrap_or_default();
    maud::html! {
        link rel="modulepreload" href=(js);
        link rel="preload" as="fetch" type="application/wasm" crossorigin href=(wasm);
        script type="module" { (maud::PreEscaped(format!("import init, {{ boot }} from '{js}'; init({{ module_or_path: '{wasm}' }}).then(boot);"))) }
    }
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

/// The public module (embeds, Night Gallery: never a signed-in app page).
pub fn web_boot() -> maud::Markup {
    web_boot_for(false)
}

/// Compresses every text asset once, at the strongest settings, on a
/// background thread (the WASM module takes ~2 s at Brotli 11; paying that
/// per request cost ~30 ms of CPU each time before). Smallest first, so the
/// CSS and loader are ready almost at once.
pub fn warm() {
    std::thread::Builder::new()
        .name("asset-compress".into())
        .spawn(|| {
            let mut list: Vec<&Asset> = ASSETS.values().filter(|a| crate::http::compressible(a.ctype) && a.body.len() >= 512).collect();
            list.sort_by_key(|a| a.body.len());
            for a in list {
                if let Some(b) = crate::http::brotli(&a.body, 11, 22).filter(|b| b.len() < a.body.len()) {
                    let _ = a.br.set(b.into());
                }
                if let Some(g) = crate::http::gzip(&a.body, 9).filter(|g| g.len() < a.body.len()) {
                    let _ = a.gz.set(g.into());
                }
            }
        })
        .ok();
}

/// /site/a/{name}; also answers the older unversioned paths. Sends the
/// pre-compressed copy the client can take (Brotli, else gzip).
pub async fn serve(req: Req) -> R<Reply> {
    let name = req.path.rsplit('/').next().unwrap_or("");
    let Some(a) = ASSETS.get(name) else { return Err(Reply::err(404, "Not found")) };
    let current = req.q("v").as_deref() == Some(a.version.as_str());
    let cc = if current { "public, max-age=31536000, immutable" } else { "public, max-age=60" };
    let packed = match crate::http::Coding::pick(&req.headers) {
        Some(crate::http::Coding::Br) => a.br.get().map(|b| (b, "br")).or_else(|| a.gz.get().map(|b| (b, "gzip"))),
        Some(crate::http::Coding::Gzip) => a.gz.get().map(|b| (b, "gzip")),
        None => None,
    };
    let mut headers = vec![("Cache-Control".into(), cc.into())];
    let body = match packed {
        Some((b, coding)) => {
            headers.push(("Content-Encoding".into(), coding.into()));
            headers.push(("Vary".into(), "Accept-Encoding".into()));
            headers.push(("ETag".into(), format!("W/\"{}\"", a.version)));
            b.clone()
        }
        None => {
            if crate::http::compressible(a.ctype) {
                headers.push(("Vary".into(), "Accept-Encoding".into()));
            }
            headers.push(("ETag".into(), format!("\"{}\"", a.version)));
            a.body.clone()
        }
    };
    if req.header("if-none-match").is_some_and(|t| t.trim_start_matches("W/") == format!("\"{}\"", a.version)) {
        return Ok(Reply { status: 304, payload: Payload::Empty, headers });
    }
    Ok(Reply { status: 200, payload: Payload::Static(body, a.ctype.into()), headers })
}
