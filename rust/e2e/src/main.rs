//! `nyx-e2e`: end-to-end checks of a running Nyxframe site, in Rust.
//!
//! Replaces the old scratchpad Playwright (Node) script. Two kinds of
//! checks, all run every time (no fail-fast: the report lists every
//! failure, then the exit code is 1 if any failed):
//!
//! * HTTP contract (reqwest): status, compression, Server-Timing, asset
//!   caching, HLS masters, feeds, old-username redirects.
//! * Browser (a headless Chromium through chromiumoxide): every public page
//!   boots its Rust/WASM module (`data-nyx-boot` on `<html>`) without a
//!   script exception; quick jump; the player plays; embeds; a two-tab
//!   watch party; and, with credentials, the signed-in pages on the full
//!   module.
//!
//! ```sh
//! NYX_E2E_URL=http://127.0.0.1:8788 cargo run --release      # from rust/e2e
//! # optional: NYX_E2E_USER / NYX_E2E_PASS (an account without 2FA),
//! #           NYX_E2E_VIDEO (a public video id), CHROME (browser binary),
//! #           NYX_E2E_ONLY=http (skip the browser checks)
//! #           NYX_E2E_SHOTS=<folder> (screenshots of each look instead of checks)
//! #           NYX_E2E_MENU_SHOT=<file.png> (a picture of the player's open quality menu)
//! ```

mod shots;

use chromiumoxide::Page;
use chromiumoxide::browser::{Browser, BrowserConfig};
use chromiumoxide::cdp::js_protocol::runtime::{EvaluateParams, EventExceptionThrown};
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

type Check = Result<String, String>;

struct Ctx {
    base: String,
    http: reqwest::Client,
    video: Option<i64>,
    user: Option<(String, String)>,
}

fn env(k: &str) -> Option<String> {
    std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

#[tokio::main]
async fn main() {
    let Some(base) = env("NYX_E2E_URL").map(|u| u.trim_end_matches('/').to_string()) else {
        eprintln!("Set NYX_E2E_URL (e.g. http://127.0.0.1:8788).");
        std::process::exit(2);
    };
    let http = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(30)).build().expect("http client");
    let mut ctx = Ctx { base, http, video: env("NYX_E2E_VIDEO").and_then(|v| v.parse().ok()), user: env("NYX_E2E_USER").zip(env("NYX_E2E_PASS")) };
    if ctx.video.is_none() {
        ctx.video = first_public_video(&ctx).await;
    }
    // Screenshot mode: pictures of each look, then stop (no checks).
    if let Some(dir) = env("NYX_E2E_SHOTS") {
        let (browser, handler) = launch().await.unwrap_or_else(|e| {
            eprintln!("launch Chromium: {e}");
            std::process::exit(2);
        });
        let (files, problems) = shots::run(&browser, &ctx, std::path::Path::new(&dir)).await;
        drop(browser);
        handler.abort();
        println!("{} screenshots in {dir}", files.len());
        for p in &problems {
            println!("  problem: {p}");
        }
        std::process::exit(if problems.is_empty() { 0 } else { 1 });
    }
    let mut results: Vec<(&str, Check)> = Vec::new();
    let t0 = Instant::now();

    // ---- HTTP contract ----
    results.push(("http: /api/status", status(&ctx).await));
    results.push(("http: home page (loader, Server-Timing, cache)", home(&ctx).await));
    results.push(("http: WASM asset (Brotli, immutable)", wasm_asset(&ctx).await));
    results.push(("http: signed-in pages need sign-in", signed_in_redirects(&ctx).await));
    results.push(("http: HLS masters", hls(&ctx).await));
    results.push(("http: feeds + sitemap", feeds(&ctx).await));
    results.push(("http: unknown user is a 404", unknown_user(&ctx).await));

    // ---- browser ----
    if env("NYX_E2E_ONLY").as_deref() != Some("http") {
        match launch().await {
            Ok((browser, handler)) => {
                let errors: Arc<Mutex<Vec<String>>> = Arc::default();
                for (name, path) in [
                    ("browser: home boots", "/"),
                    ("browser: browse boots", "/browse"),
                    ("browser: trending boots", "/trending"),
                    ("browser: search boots", "/search?q=a"),
                    ("browser: constellation boots", "/constellation"),
                    ("browser: night gallery boots", "/night-gallery"),
                    ("browser: status boots", "/status"),
                    ("browser: login boots", "/login"),
                ] {
                    results.push((name, page_boots(&browser, &ctx, path, "public", &errors).await));
                }
                results.push(("browser: quick jump (Ctrl+K)", quick_jump(&browser, &ctx).await));
                results.push(("browser: player plays", player(&browser, &ctx).await));
                results.push(("browser: quality menu (Nyx Origin, no retired rungs)", quality_menu(&browser, &ctx).await));
                results.push(("browser: embed player", embed(&browser, &ctx).await));
                results.push(("browser: two-tab watch party", party(&browser, &ctx).await));
                results.push(("browser: player mark (logo, top centre)", player_mark(&browser, &ctx).await));
                results.push(("browser: music card + survives page changes", music_soft_nav(&browser, &ctx).await));
                // Passkeys need the real origin (WebAuthn checks it): only against https.
                if ctx.base.starts_with("https://") && env("NYX_E2E_PASSKEYS").is_some() {
                    results.push(("browser: passkey add + sign-in", passkey_round_trip(&browser, &ctx).await));
                }
                // SwarmPanel: SWARM_E2E_URL (https) + SWARM_E2E_USER/PASS (a throwaway account).
                if let (Some(sp), Some(u), Some(p)) = (env("SWARM_E2E_URL"), env("SWARM_E2E_USER"), env("SWARM_E2E_PASS")) {
                    results.push(("browser: SwarmPanel /app-auth make + use a passkey", swarm_app_auth(&browser, &sp, &u, &p).await));
                }
                // Lumisound's bridge has the same /app-auth flow (LUMI_E2E_URL, https).
                if let Some(lumi) = env("LUMI_E2E_URL") {
                    results.push(("browser: Lumisound /app-auth passkey", lumi_app_auth(&browser, &ctx, &lumi).await));
                }
                if ctx.user.is_some() {
                    for (name, path) in [("browser: settings (full module)", "/settings"), ("browser: upload (full module)", "/upload"), ("browser: studio (full module)", "/studio")] {
                        results.push((name, signed_in_page(&browser, &ctx, path).await));
                    }
                } else {
                    results.push(("browser: signed-in pages", Ok("skipped (no NYX_E2E_USER / NYX_E2E_PASS)".into())));
                }
                drop(browser);
                handler.abort();
            }
            Err(e) => results.push(("browser: launch Chromium", Err(e))),
        }
    }

    // ---- report ----
    let failed = results.iter().filter(|(_, r)| r.is_err()).count();
    println!("\nNyxframe end-to-end — {} ({} checks, {:.1} s)\n", ctx.base, results.len(), t0.elapsed().as_secs_f64());
    for (name, r) in &results {
        match r {
            Ok(note) if note.is_empty() => println!("  ok    {name}"),
            Ok(note) => println!("  ok    {name} — {note}"),
            Err(e) => println!("  FAIL  {name} — {e}"),
        }
    }
    println!("\n{} passed, {failed} failed", results.len() - failed);
    std::process::exit(if failed > 0 { 1 } else { 0 });
}

// ---- helpers ----------------------------------------------------------------------------------
fn ensure(ok: bool, msg: impl Into<String>) -> Result<(), String> {
    if ok { Ok(()) } else { Err(msg.into()) }
}

async fn get(ctx: &Ctx, path: &str, headers: &[(&str, &str)]) -> Result<reqwest::Response, String> {
    let mut r = ctx.http.get(format!("{}{path}", ctx.base));
    for (k, v) in headers {
        r = r.header(*k, *v);
    }
    r.send().await.map_err(|e| format!("GET {path}: {e}"))
}

fn header(r: &reqwest::Response, k: &str) -> String {
    r.headers().get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string()
}

async fn first_public_video(ctx: &Ctx) -> Option<i64> {
    let r = get(ctx, "/api/media?media_kind=video&limit=20", &[]).await.ok()?;
    let v: Value = r.json().await.ok()?;
    let items = v["items"].as_array().or_else(|| v["media"].as_array()).or_else(|| v.as_array())?;
    items.iter().find(|m| m["media_kind"].as_str() == Some("video") && m["is_adult"].as_bool() != Some(true)).and_then(|m| m["id"].as_i64())
}

// ---- HTTP checks ------------------------------------------------------------------------------
async fn status(ctx: &Ctx) -> Check {
    let r = get(ctx, "/api/status", &[]).await?;
    ensure(r.status() == 200, format!("status {}", r.status()))?;
    let v: Value = r.json().await.map_err(|e| e.to_string())?;
    ensure(v.is_object(), "not a JSON object")?;
    Ok(format!("up {} s", v["uptime_seconds"].as_i64().unwrap_or(0)))
}

async fn home(ctx: &Ctx) -> Check {
    let r = get(ctx, "/", &[("Accept-Encoding", "br, gzip")]).await?;
    ensure(r.status() == 200, format!("status {}", r.status()))?;
    let timing = header(&r, "server-timing");
    ensure(timing.contains("app;dur=") && timing.contains("db;dur="), format!("Server-Timing missing or odd: {timing:?}"))?;
    let enc = header(&r, "content-encoding");
    ensure(enc == "br" || enc == "gzip", format!("page not compressed (content-encoding {enc:?})"))?;
    // The client doesn't decompress: read the markup uncompressed.
    let html = get(ctx, "/", &[]).await?.text().await.map_err(|e| e.to_string())?;
    ensure(html.contains("nyxframe_web_public.js"), "home page doesn't load the public module")?;
    ensure(!html.contains("/nyxframe_web.js?"), "home page loads the full module")?;
    Ok(format!("{enc}; {timing}"))
}

async fn wasm_asset(ctx: &Ctx) -> Check {
    let html = get(ctx, "/", &[]).await?.text().await.map_err(|e| e.to_string())?;
    let url = html.split('\'').chain(html.split('"')).find(|s| s.starts_with("/site/a/nyxframe_web_public_bg.wasm?v=")).ok_or("no wasm URL in the page")?.to_string();
    // Pre-compressed copies are made a few seconds after start: allow for it.
    let mut last = String::new();
    for _ in 0..10 {
        let r = get(ctx, &url, &[("Accept-Encoding", "br, gzip")]).await?;
        ensure(r.status() == 200, format!("status {}", r.status()))?;
        let cc = header(&r, "cache-control");
        ensure(cc.contains("immutable"), format!("versioned asset not immutable: {cc:?}"))?;
        let enc = header(&r, "content-encoding");
        let len = r.bytes().await.map_err(|e| e.to_string())?.len();
        if enc == "br" {
            let g = get(ctx, &url, &[("Accept-Encoding", "gzip")]).await?;
            let genc = header(&g, "content-encoding");
            let glen = g.bytes().await.map_err(|e| e.to_string())?.len();
            ensure(genc == "gzip", format!("gzip-only client got {genc:?}"))?;
            return Ok(format!("br {} KB, gzip {} KB", len / 1024, glen / 1024));
        }
        last = format!("content-encoding {enc:?}");
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    Err(format!("no Brotli copy after 10 s ({last})"))
}

async fn signed_in_redirects(ctx: &Ctx) -> Check {
    let mut notes = Vec::new();
    for p in ["/upload", "/settings", "/studio"] {
        let r = get(ctx, p, &[]).await?;
        let loc = header(&r, "location");
        ensure(r.status().is_redirection() && loc.contains("/login"), format!("{p}: {} -> {loc:?}", r.status()))?;
        notes.push(p);
    }
    Ok(notes.join(", "))
}

async fn hls(ctx: &Ctx) -> Check {
    let Some(id) = ctx.video else { return Ok("skipped (no public video)".into()) };
    let r = get(ctx, &format!("/api/media/{id}/hls/master.m3u8"), &[]).await?;
    ensure(r.status() == 200, format!("master status {}", r.status()))?;
    let chrome = r.text().await.map_err(|e| e.to_string())?;
    ensure(chrome.starts_with("#EXTM3U") && chrome.contains("#EXT-X-STREAM-INF"), "master has no variants")?;
    ensure(!chrome.contains("-hevc/"), "a non-Apple player got HEVC rungs")?;
    // Nyx Origin ladder: the original is named Nyx Origin (not its size), and
    // the retired rungs are never offered.
    ensure(chrome.contains("NAME=\"Nyx Origin\""), "the original isn't named Nyx Origin")?;
    for q in RETIRED {
        ensure(!chrome.contains(&format!("NAME=\"{q}\"")), format!("the master offers retired {q}"))?;
    }
    let a = get(ctx, &format!("/api/media/{id}/hls/master.m3u8"), &[("User-Agent", "AppleCoreMedia/1.0.0.21E236 (iPhone; U; CPU OS 17_4 like Mac OS X; en_us)")]).await?;
    let cc = header(&a, "cache-control");
    let apple = a.text().await.map_err(|e| e.to_string())?;
    let hevc = apple.matches("-hevc/").count();
    if hevc > 0 {
        ensure(apple.contains("CODECS=\"hvc1."), "HEVC rungs without CODECS")?;
        ensure(cc.starts_with("private"), format!("Apple master with HEVC is shared-cacheable: {cc:?}"))?;
    }
    Ok(format!("video {id}: {} rungs, {hevc} HEVC for Apple", chrome.matches("#EXT-X-STREAM-INF").count()))
}

async fn feeds(ctx: &Ctx) -> Check {
    for p in ["/feed.xml", "/sitemap.xml"] {
        let r = get(ctx, p, &[]).await?;
        ensure(r.status() == 200, format!("{p}: status {}", r.status()))?;
        let t = r.text().await.map_err(|e| e.to_string())?;
        ensure(t.trim_start().starts_with("<?xml"), format!("{p}: not XML"))?;
    }
    Ok(String::new())
}

async fn unknown_user(ctx: &Ctx) -> Check {
    let r = get(ctx, "/users/zz-nobody-e2e-404", &[]).await?;
    ensure(r.status() == 404, format!("status {}", r.status()))?;
    let r = get(ctx, "/api/users/zz-nobody-e2e-404", &[]).await?;
    ensure(r.status() == 404, format!("API status {}", r.status()))?;
    Ok(String::new())
}

// ---- passkeys ---------------------------------------------------------------------------------------
/// A throwaway account (NYX_E2E_PASSKEYS=1, https base): sign in, add a
/// passkey in Settings with Chrome's virtual authenticator, sign out, sign
/// back in with the passkey. Prints the account name so it can be removed.
async fn passkey_round_trip(browser: &Browser, ctx: &Ctx) -> Result<String, String> {
    use chromiumoxide::cdp::browser_protocol::web_authn::{AddVirtualAuthenticatorParams, AuthenticatorProtocol, AuthenticatorTransport, EnableParams, VirtualAuthenticatorOptions};
    let n: u32 = (Instant::now().elapsed().as_nanos() as u32) ^ std::process::id().wrapping_mul(2654435761);
    let (user, pass) = (format!("e2epk{n:08x}"), format!("Pk-{n:08x}-pass!"));
    let r = ctx.http.post(format!("{}/api/auth/register", ctx.base)).json(&serde_json::json!({ "username": user, "password": pass })).send().await.map_err(|e| e.to_string())?;
    ensure(r.status().is_success(), format!("register {user}: {}", r.status()))?;
    let (page, errs) = tab(browser).await?;
    page.execute(EnableParams::default()).await.map_err(|e| format!("WebAuthn.enable: {e}"))?;
    let opts = VirtualAuthenticatorOptions::builder()
        .protocol(AuthenticatorProtocol::Ctap2)
        .transport(AuthenticatorTransport::Internal)
        .has_resident_key(true)
        .has_user_verification(true)
        .is_user_verified(true)
        .automatic_presence_simulation(true)
        .build()
        .map_err(|e| e.to_string())?;
    page.execute(AddVirtualAuthenticatorParams::new(opts)).await.map_err(|e| format!("addVirtualAuthenticator: {e}"))?;
    open(&page, ctx, "/login").await?;
    let login = format!("fetch('/api/auth/login',{{method:'POST',headers:{{'content-type':'application/json'}},body:JSON.stringify({{username:'{user}',password:'{pass}'}})}}).then(r=>r.status)");
    ensure(eval::<i64>(&page, &login).await? == 200, "password sign-in failed")?;
    open(&page, ctx, "/settings").await?;
    wait_for(&page, "(()=>{const b=document.querySelector('[data-passkey-register]');return !!b&&!b.hidden})()", 15).await?;
    eval::<bool>(&page, "(document.querySelector('[data-passkey-register]').click(),true)").await?;
    wait_for(&page, "document.querySelectorAll('.passkey-row').length>0", 20).await.map_err(|e| format!("passkey not added: {e}"))?;
    eval::<i64>(&page, "fetch('/api/auth/logout',{method:'POST'}).then(r=>r.status)").await?;
    open(&page, ctx, "/login").await?;
    wait_for(&page, "(()=>{const b=document.querySelector('[data-passkey-login]');return !!b&&!b.hidden})()", 15).await?;
    eval::<bool>(&page, "(document.querySelector('[data-passkey-login]').click(),true)").await?;
    wait_for(&page, "location.pathname!=='/login'", 20).await.map_err(|e| format!("passkey sign-in didn't leave /login: {e}"))?;
    let me: i64 = eval(&page, "fetch('/api/me').then(r=>r.status)").await?;
    ensure(me == 200, format!("signed-in check answered {me}"))?;
    no_errors(&errs)?;
    let _ = page.close().await;
    Ok(format!("account {user} (remove it afterwards)"))
}

/// SwarmPanel `/app-auth?mode=create`: password sign-in, "Make a passkey"
/// (virtual authenticator), the page then submits the hand-off form; then
/// `/app-auth` with only the passkey must hand back a swarmpanel://auth code.
async fn swarm_app_auth(browser: &Browser, base: &str, user: &str, pass: &str) -> Result<String, String> {
    use chromiumoxide::cdp::browser_protocol::web_authn::{AddVirtualAuthenticatorParams, AuthenticatorProtocol, AuthenticatorTransport, EnableParams, VirtualAuthenticatorOptions};
    let base = base.trim_end_matches('/');
    let (page, errs) = tab(browser).await?;
    page.execute(EnableParams::default()).await.map_err(|e| format!("WebAuthn.enable: {e}"))?;
    let opts = VirtualAuthenticatorOptions::builder().protocol(AuthenticatorProtocol::Ctap2).transport(AuthenticatorTransport::Internal).has_resident_key(true).has_user_verification(true).is_user_verified(true).automatic_presence_simulation(true).build().map_err(|e| e.to_string())?;
    page.execute(AddVirtualAuthenticatorParams::new(opts)).await.map_err(|e| format!("addVirtualAuthenticator: {e}"))?;
    let q = "state=abcdefgh12&challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM&redirect=swarmpanel%3A%2F%2Fauth";
    page.goto(format!("{base}/app-auth?{q}&mode=create")).await.map_err(|e| format!("goto: {e}"))?;
    wait_for(&page, "!!document.querySelector('input[name=password]')", 15).await?;
    eval::<bool>(&page, &format!("(()=>{{const f=document.querySelector('input[name=password]').form;f.querySelector('[name=username]').value='{user}';f.querySelector('[name=password]').value='{pass}';f.requestSubmit();return true}})()")).await?;
    wait_for(&page, "(()=>{const b=document.querySelector('[data-passkey-register]');return !!b&&!b.hidden})()", 20).await.map_err(|e| format!("password step: {e}"))?;
    // Record the hand-off form submit instead of following it to swarmpanel://.
    eval::<bool>(&page, "(window.__submitted=null,HTMLFormElement.prototype.submit=function(){window.__submitted=this.id||'form'},true)").await?;
    eval::<bool>(&page, "(document.querySelector('[data-passkey-register]').click(),true)").await?;
    wait_for(&page, "window.__submitted==='app-continue'", 25).await.map_err(|e| format!("passkey not made / no hand-off: {e}"))?;
    // Sign out of the web session, then sign in with the passkey only.
    let _ = eval::<i64>(&page, "fetch('/api/session/logout',{method:'POST'}).then(r=>r.status)").await;
    page.goto(format!("{base}/app-auth?{q}")).await.map_err(|e| format!("goto: {e}"))?;
    wait_for(&page, "(()=>{const b=document.querySelector('[data-passkey-login]');return !!b&&!b.hidden})()", 15).await?;
    eval::<bool>(&page, "(()=>{window.__handoff=null;const f=window.fetch;window.fetch=async(...a)=>{const r=await f(...a);if(String(a[0]&&a[0].url||a[0]).includes('login/finish')){r.clone().json().then(j=>{if(j.redirect)window.__handoff=j.redirect})}return r};return true})()").await?;
    eval::<bool>(&page, "(document.querySelector('[data-passkey-login]').click(),true)").await?;
    wait_for(&page, "!!window.__handoff", 25).await.map_err(|e| format!("passkey sign-in: {e}"))?;
    let to: String = eval(&page, "window.__handoff").await?;
    ensure(to.starts_with("swarmpanel://auth?code="), format!("odd hand-off {to}"))?;
    no_errors(&errs)?;
    let _ = page.close().await;
    Ok(String::new())
}

/// Lumisound: a throwaway account signs in on /app-auth?mode=create with its
/// password, saves a passkey (virtual authenticator), then signs in on
/// /app-auth with only the passkey; the page's hand-off answer (the
/// lumisound://auth?code=.. redirect) is read from the page's fetch.
async fn lumi_app_auth(browser: &Browser, ctx: &Ctx, base: &str) -> Result<String, String> {
    use chromiumoxide::cdp::browser_protocol::web_authn::{AddVirtualAuthenticatorParams, AuthenticatorProtocol, AuthenticatorTransport, EnableParams, VirtualAuthenticatorOptions};
    let base = base.trim_end_matches('/');
    let n: u32 = std::process::id().wrapping_mul(2654435761) ^ (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(7));
    let (user, pass) = (format!("e2epk{n:08x}"), format!("Pk-{n:08x}-pass!"));
    let r = ctx.http.post(format!("{base}/auth/register")).json(&serde_json::json!({ "username": user, "email": format!("{user}@outlook.com"), "password": pass })).send().await.map_err(|e| e.to_string())?;
    ensure(r.status().is_success(), format!("register: {} {}", r.status(), r.text().await.unwrap_or_default().chars().take(160).collect::<String>()))?;
    let (page, errs) = tab(browser).await?;
    page.execute(EnableParams::default()).await.map_err(|e| format!("WebAuthn.enable: {e}"))?;
    let opts = VirtualAuthenticatorOptions::builder().protocol(AuthenticatorProtocol::Ctap2).transport(AuthenticatorTransport::Internal).has_resident_key(true).has_user_verification(true).is_user_verified(true).automatic_presence_simulation(true).build().map_err(|e| e.to_string())?;
    page.execute(AddVirtualAuthenticatorParams::new(opts)).await.map_err(|e| format!("addVirtualAuthenticator: {e}"))?;
    // Record hand-off answers instead of following them to lumisound://.
    let spy = "(()=>{window.__handoff=null;const f=window.fetch;window.fetch=async(...a)=>{const r=await f(...a);try{if(String(a[0]).match(/app-handoff|login\\/finish/)){r.clone().json().then(j=>{if(j.redirect)window.__handoff=j.redirect})}}catch(e){}return r};return true})()";
    let q = "state=abcdefgh12&challenge=E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";
    page.goto(format!("{base}/app-auth?{q}&mode=create")).await.map_err(|e| format!("goto: {e}"))?;
    wait_for(&page, "!!document.querySelector('#pw-form')", 15).await?;
    eval::<bool>(&page, spy).await?;
    eval::<bool>(&page, &format!("(document.querySelector('[name=username]').value='{user}',document.querySelector('[name=password]').value='{pass}',document.querySelector('#pw-form').requestSubmit(),true)")).await?;
    if let Err(e) = wait_for(&page, "(()=>{const c=document.querySelector('#pk-create');return !!c&&!c.hidden})()", 20).await {
        let state: String = eval(&page, "JSON.stringify({err:document.querySelector('#err')?.textContent,pk:!document.querySelector('#pk-login')?.hidden,missing:!document.querySelector('#pk-missing')?.hidden,code:!document.querySelector('#code-row')?.hidden,href:location.href})").await.unwrap_or_default();
        return Err(format!("password step: {e}; page {state}; exceptions {:?}", errs.lock().unwrap()));
    }
    eval::<bool>(&page, "(document.querySelector('#pk-register').click(),true)").await?;
    wait_for(&page, "!!window.__handoff", 25).await.map_err(|e| format!("passkey not saved / no hand-off: {e}"))?;
    let first: String = eval(&page, "window.__handoff").await?;
    ensure(first.starts_with("lumisound://auth?code="), format!("odd hand-off {first}"))?;
    page.goto(format!("{base}/app-auth?{q}")).await.map_err(|e| format!("goto: {e}"))?;
    wait_for(&page, "(()=>{const b=document.querySelector('#pk-login');return !!b&&!b.hidden})()", 15).await?;
    eval::<bool>(&page, spy).await?;
    eval::<bool>(&page, "(document.querySelector('#pk-login').click(),true)").await?;
    wait_for(&page, "!!window.__handoff", 25).await.map_err(|e| format!("passkey sign-in: {e}"))?;
    no_errors(&errs)?;
    let _ = page.close().await;
    Ok(format!("account {user} (remove it afterwards)"))
}

// ---- browser checks ---------------------------------------------------------------------------
async fn launch() -> Result<(Browser, tokio::task::JoinHandle<()>), String> {
    let mut cfg = BrowserConfig::builder()
        .no_sandbox()
        .window_size(1280, 900)
        // Pages of 127.0.0.1 in iframes (embeds) need these off.
        .arg("--disable-features=LocalNetworkAccessChecks,PrivateNetworkAccessChecks")
        .arg("--autoplay-policy=no-user-gesture-required")
        .arg("--mute-audio");
    if let Some(c) = env("CHROME") {
        cfg = cfg.chrome_executable(c);
    }
    let (browser, mut handler) = Browser::launch(cfg.build()?).await.map_err(|e| format!("launch: {e}"))?;
    let task = tokio::spawn(async move {
        // Newer Chromium sends CDP messages this chromiumoxide can't parse:
        // those arrive as errors here and must not stop the loop.
        while handler.next().await.is_some() {}
    });
    Ok((browser, task))
}

async fn eval<T: serde::de::DeserializeOwned>(page: &Page, js: &str) -> Result<T, String> {
    let params = EvaluateParams::builder().expression(js).await_promise(true).return_by_value(true).build().map_err(|e| e.to_string())?;
    page.evaluate_expression(params).await.map_err(|e| format!("eval: {e}"))?.into_value::<T>().map_err(|e| format!("eval value: {e}"))
}

/// Polls `js` (a boolean expression) until true or `secs` pass.
async fn wait_for(page: &Page, js: &str, secs: u64) -> Result<(), String> {
    let until = Instant::now() + Duration::from_secs(secs);
    loop {
        if eval::<bool>(page, js).await.unwrap_or(false) {
            return Ok(());
        }
        if Instant::now() > until {
            return Err(format!("timed out waiting for `{js}`"));
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// A new tab that records uncaught script exceptions.
async fn tab(browser: &Browser) -> Result<(Page, Arc<Mutex<Vec<String>>>), String> {
    let page = browser.new_page("about:blank").await.map_err(|e| format!("new tab: {e}"))?;
    let errs: Arc<Mutex<Vec<String>>> = Arc::default();
    let mut ex = page.event_listener::<EventExceptionThrown>().await.map_err(|e| e.to_string())?;
    let e2 = errs.clone();
    tokio::spawn(async move {
        while let Some(ev) = ex.next().await {
            let d = &ev.exception_details;
            let text = d.exception.as_ref().and_then(|e| e.description.clone()).unwrap_or_else(|| d.text.clone());
            e2.lock().unwrap().push(text);
        }
    });
    Ok((page, errs))
}

async fn open(page: &Page, ctx: &Ctx, path: &str) -> Result<(), String> {
    page.goto(format!("{}{path}", ctx.base)).await.map_err(|e| format!("goto {path}: {e}"))?;
    Ok(())
}

fn no_errors(errs: &Arc<Mutex<Vec<String>>>) -> Result<(), String> {
    let e = errs.lock().unwrap();
    ensure(e.is_empty(), format!("script exceptions: {}", e.join(" | ")))
}

async fn page_boots(browser: &Browser, ctx: &Ctx, path: &str, module: &str, _all: &Arc<Mutex<Vec<String>>>) -> Check {
    let (page, errs) = tab(browser).await?;
    open(&page, ctx, path).await?;
    let r = async {
        wait_for(&page, "document.documentElement.dataset.nyxBoot !== undefined", 20).await?;
        let got: String = eval(&page, "document.documentElement.dataset.nyxBoot").await?;
        ensure(got == module, format!("booted the {got} module, expected {module}"))?;
        tokio::time::sleep(Duration::from_millis(400)).await;
        no_errors(&errs)?;
        let ms: f64 = eval(&page, "(performance.getEntriesByType('navigation')[0] || {}).domContentLoadedEventEnd || 0").await.unwrap_or(0.0);
        Ok(format!("DOMContentLoaded {ms:.0} ms"))
    }
    .await;
    let _ = page.close().await;
    r
}

async fn quick_jump(browser: &Browser, ctx: &Ctx) -> Check {
    let (page, errs) = tab(browser).await?;
    open(&page, ctx, "/").await?;
    let r = async {
        wait_for(&page, "!!document.documentElement.dataset.nyxBoot", 20).await?;
        eval::<bool>(&page, "document.dispatchEvent(new KeyboardEvent('keydown', { key: 'k', code: 'KeyK', ctrlKey: true, bubbles: true })), true").await?;
        wait_for(&page, "!!document.querySelector('.qj .qj-field input')", 5).await?;
        no_errors(&errs)?;
        Ok(String::new())
    }
    .await;
    let _ = page.close().await;
    r
}

/// Rungs the Nyx Origin ladder retired (2026-12-20): never in a menu.
const RETIRED: [&str; 3] = ["1080p", "1440p", "480p"];

/// The website player's quality menu: Nyx Origin first after Auto, no
/// retired rung. NYX_E2E_MENU_SHOT=<file> also saves a picture of it.
async fn quality_menu(browser: &Browser, ctx: &Ctx) -> Check {
    let Some(id) = ctx.video else { return Ok("skipped (no public video)".into()) };
    let (page, errs) = tab(browser).await?;
    open(&page, ctx, &format!("/media/{id}")).await?;
    let r = async {
        wait_for(&page, "!!document.documentElement.dataset.nyxBoot && !!document.querySelector('[data-a=settings]')", 20).await?;
        eval::<bool>(&page, "(() => { const v = document.querySelector('video'); v.muted = true; v.play().catch(() => {}); return true })()").await?;
        wait_for(&page, "(document.querySelector('video') || {}).currentTime > 0.5", 30).await?;
        eval::<bool>(&page, "(document.querySelector('[data-a=settings]').click(), true)").await?;
        wait_for(&page, "(() => { const m = document.querySelector('.nyxp-menu'); return !!m && !m.hidden && m.querySelectorAll('[data-q]').length > 1 })()", 15).await?;
        let names: Vec<String> = eval(&page, "[...document.querySelectorAll('.nyxp-menu [data-q]')].map(b => b.textContent.trim())").await?;
        if let Some(file) = env("NYX_E2E_MENU_SHOT") {
            eval::<bool>(&page, "(document.querySelector('video').pause(), true)").await?;
            tokio::time::sleep(Duration::from_millis(600)).await;
            let params = chromiumoxide::page::ScreenshotParams::builder().format(chromiumoxide::cdp::browser_protocol::page::CaptureScreenshotFormat::Png).build();
            page.save_screenshot(params, &file).await.map_err(|e| format!("menu screenshot: {e}"))?;
        }
        ensure(names.get(1).map(String::as_str) == Some("Nyx Origin"), format!("menu {names:?}: Nyx Origin isn't right after Auto"))?;
        ensure(!names.iter().any(|n| RETIRED.iter().any(|q| n.contains(q))), format!("menu {names:?} offers a retired rung"))?;
        no_errors(&errs)?;
        Ok(format!("video {id}: {}", names.join(" / ")))
    }
    .await;
    let _ = page.close().await;
    r
}

async fn player(browser: &Browser, ctx: &Ctx) -> Check {
    let Some(id) = ctx.video else { return Ok("skipped (no public video)".into()) };
    let (page, errs) = tab(browser).await?;
    open(&page, ctx, &format!("/media/{id}")).await?;
    let r = async {
        wait_for(&page, "!!document.documentElement.dataset.nyxBoot && !!document.querySelector('video')", 20).await?;
        eval::<bool>(&page, "(() => { const v = document.querySelector('video'); v.muted = true; v.play().catch(() => {}); return true })()").await?;
        wait_for(&page, "(document.querySelector('video') || {}).currentTime > 0.5", 30).await?;
        no_errors(&errs)?;
        let t: f64 = eval(&page, "document.querySelector('video').currentTime").await?;
        Ok(format!("video {id} at {t:.1} s"))
    }
    .await;
    let _ = page.close().await;
    r
}

async fn embed(browser: &Browser, ctx: &Ctx) -> Check {
    let Some(id) = ctx.video else { return Ok("skipped (no public video)".into()) };
    let (page, errs) = tab(browser).await?;
    open(&page, ctx, &format!("/embed/{id}")).await?;
    let r = async {
        wait_for(&page, "document.documentElement.dataset.nyxBoot === 'public' && !!document.querySelector('video')", 20).await?;
        no_errors(&errs)?;
        Ok(String::new())
    }
    .await;
    let _ = page.close().await;
    r
}

async fn party(browser: &Browser, ctx: &Ctx) -> Check {
    let Some(id) = ctx.video else { return Ok("skipped (no public video)".into()) };
    let created: Value = ctx
        .http
        .post(format!("{}/api/parties", ctx.base))
        .json(&json!({ "media_id": id, "position": 0 }))
        .send()
        .await
        .map_err(|e| e.to_string())?
        .json()
        .await
        .map_err(|e| e.to_string())?;
    let code = created["code"].as_str().ok_or_else(|| format!("create failed: {created}"))?.to_string();
    let key = created["host_key"].as_str().unwrap_or("").to_string();
    let (host, herr) = tab(browser).await?;
    let (guest, gerr) = tab(browser).await?;
    let r = async {
        // Same-origin storage first: the host's key, the guest's name.
        open(&host, ctx, "/status").await?;
        eval::<bool>(&host, &format!("localStorage.setItem('nyx.party.{code}', {}), true", json!(key))).await?;
        open(&guest, ctx, "/status").await?;
        eval::<bool>(&guest, "localStorage.setItem('nyx.party.name', 'E2E Guest'), true").await?;
        open(&host, ctx, &format!("/party/{code}")).await?;
        open(&guest, ctx, &format!("/party/{code}")).await?;
        let two = "document.querySelectorAll('#party .party-who').length >= 2";
        wait_for(&host, two, 20).await?;
        wait_for(&guest, two, 20).await?;
        wait_for(&host, "!!document.querySelector('#party .party-who.host.me')", 5).await?;
        // The host plays: the guest's room state follows.
        eval::<bool>(&host, "(() => { const v = document.querySelector('video'); v.muted = true; v.play().catch(() => {}); return true })()").await?;
        wait_for(&guest, "(document.querySelector('video') || {}).paused === false", 20).await?;
        no_errors(&herr)?;
        no_errors(&gerr)?;
        Ok(format!("room {code}"))
    }
    .await;
    let _ = ctx.http.delete(format!("{}/api/parties/{code}", ctx.base)).json(&json!({ "host_key": key })).send().await;
    let _ = host.close().await;
    let _ = guest.close().await;
    r
}

async fn player_mark(browser: &Browser, ctx: &Ctx) -> Check {
    let Some(id) = ctx.video else { return Ok("skipped (no public video)".into()) };
    let (page, errs) = tab(browser).await?;
    open(&page, ctx, &format!("/media/{id}")).await?;
    let r = async {
        wait_for(&page, "!!document.querySelector('#nyx-player .nyxp-mark')", 20).await?;
        let v: Value = eval(&page, "(() => { const m = document.querySelector('#nyx-player .nyxp-mark'), p = document.querySelector('#nyx-player'); const a = m.getBoundingClientRect(), b = p.getBoundingClientRect(); return { text: m.textContent, op: +getComputedStyle(m).opacity, centre: Math.abs((a.left + a.width / 2) - (b.left + b.width / 2)), top: a.top - b.top, pe: getComputedStyle(m).pointerEvents } })()").await?;
        ensure(v["text"].as_str().is_some_and(|t| t.contains("Nyxframe")), format!("mark text {v}"))?;
        ensure(v["op"].as_f64().is_some_and(|o| o > 0.1 && o < 0.8), format!("mark should be see-through: {v}"))?;
        ensure(v["centre"].as_f64().is_some_and(|c| c < 4.0) && v["top"].as_f64().is_some_and(|t| t < 40.0), format!("mark not top centre: {v}"))?;
        ensure(v["pe"].as_str() == Some("none"), "mark takes clicks")?;
        no_errors(&errs)?;
        Ok(String::new())
    }
    .await;
    let _ = page.close().await;
    r
}

/// Music starts (autoplay allowed in the test browser), its "Now playing"
/// card pops, and a click to another page swaps the page without stopping it.
async fn music_soft_nav(browser: &Browser, ctx: &Ctx) -> Check {
    let has_music = get(ctx, "/api/background-music", &[]).await?.json::<Value>().await.ok().and_then(|v| v["tracks"].as_array().map(|a| !a.is_empty())).unwrap_or(false);
    if !has_music {
        return Ok("skipped (no background music)".into());
    }
    let (page, errs) = tab(browser).await?;
    open(&page, ctx, "/status").await?;
    let r = async {
        eval::<bool>(&page, "localStorage.removeItem('nyx.music.prefs'), localStorage.removeItem('nyx.player.music.muted'), sessionStorage.clear(), true").await?;
        open(&page, ctx, "/").await?;
        wait_for(&page, "!!document.querySelector('.nyx-music')", 20).await?;
        // Autoplay may still want a gesture.
        eval::<bool>(&page, "document.body.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true })), true").await?;
        wait_for(&page, "!!document.querySelector('.nyx-music.playing')", 25).await?;
        // The panel opens. Skip is "Skip for everyone", the site owner's alone
        // (site radio, 2026-12-08): signed in as the owner, skip and the new
        // track pops its card; anyone else must not get the button.
        eval::<bool>(&page, "document.querySelector('.nyx-music').click(), true").await?;
        wait_for(&page, "document.querySelector('.nx-panel').classList.contains('open')", 5).await?;
        let owner = get(ctx, "/api/background-music/now", &[]).await?.json::<Value>().await.ok().and_then(|v| v["can_control"].as_bool()).unwrap_or(false);
        let has_skip: bool = eval(&page, "!!document.querySelector('.nx-panel [data-m=next]')").await?;
        ensure(has_skip == owner, if owner { "the owner has no Skip for everyone" } else { "a guest got Skip for everyone" })?;
        if owner {
            eval::<bool>(&page, "document.querySelector('.nx-panel [data-m=next]').click(), true").await?;
            wait_for(&page, "!!document.querySelector('.nx-pop[data-key=music]')", 15).await?;
        }
        eval::<bool>(&page, "(document.querySelector('.nyx-music').__keep = 42), true").await?;
        // A soft navigation via a real link click.
        eval::<bool>(&page, "(() => { const a = [...document.querySelectorAll('a[href=\"/browse\"]')][0]; a.click(); return true })()").await?;
        wait_for(&page, "location.pathname === '/browse' && !!document.documentElement.dataset.nyxBoot", 15).await?;
        let kept: bool = eval(&page, "document.querySelector('.nyx-music').__keep === 42 && document.querySelector('.nyx-music').classList.contains('playing')").await?;
        ensure(kept, "the page reloaded or the music stopped on navigation")?;
        // Back button: soft too.
        eval::<bool>(&page, "history.back(), true").await?;
        wait_for(&page, "location.pathname === '/'", 15).await?;
        let kept: bool = eval(&page, "document.querySelector('.nyx-music').__keep === 42").await?;
        ensure(kept, "back reloaded the page")?;
        no_errors(&errs)?;
        Ok(String::new())
    }
    .await;
    let _ = page.close().await;
    r
}

async fn signed_in_page(browser: &Browser, ctx: &Ctx, path: &str) -> Check {
    let (user, pass) = ctx.user.clone().unwrap_or_default();
    let (page, errs) = tab(browser).await?;
    open(&page, ctx, "/login").await?;
    let r = async {
        let js = format!(
            "fetch('/api/auth/login', {{ method: 'POST', credentials: 'same-origin', headers: {{ 'Content-Type': 'application/json' }}, body: JSON.stringify({}) }}).then(r => r.status)",
            json!({ "username": user, "email": user, "password": pass })
        );
        let st: i64 = eval(&page, &js).await?;
        ensure(st == 200, format!("sign-in answered {st}"))?;
        open(&page, ctx, path).await?;
        wait_for(&page, "document.documentElement.dataset.nyxBoot !== undefined", 20).await?;
        let got: String = eval(&page, "document.documentElement.dataset.nyxBoot").await?;
        ensure(got == "full", format!("{path} booted the {got} module"))?;
        tokio::time::sleep(Duration::from_millis(400)).await;
        no_errors(&errs)?;
        Ok(String::new())
    }
    .await;
    let _ = page.close().await;
    r
}
