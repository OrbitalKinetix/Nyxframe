//! Screenshots of the live site for review (NYX_E2E_SHOTS=<folder>).
//!
//! Signs in as NYX_E2E_USER, wears each look below in turn (through the same
//! PATCH /api/me/settings the Appearance page uses), and saves phone and
//! desktop pictures of a few pages for each. The account's own settings are
//! put back at the end, whatever happened.

use crate::{Ctx, eval, open, tab, wait_for};
use chromiumoxide::Page;
use chromiumoxide::browser::Browser;
use chromiumoxide::cdp::browser_protocol::emulation::SetDeviceMetricsOverrideParams;
use chromiumoxide::cdp::browser_protocol::page::CaptureScreenshotFormat;
use chromiumoxide::page::ScreenshotParams;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// (name, settings patch). Every look starts from the section 6 defaults so
/// one look's options never leak into the next.
fn looks() -> Vec<(&'static str, Value)> {
    let base = json!({
        "theme_schedule": "off", "surface_material": "standard", "text_size": "100", "line_spacing": "normal",
        "reading_width": "normal", "focus_ring": "normal", "ambient_layer": "none", "vision_palette": "normal",
        "card_radius": "soft", "card_title_lines": "1", "player_skin": "classic", "player_bar_size": "normal",
        "logo_style": "classic", "start_page": "home", "calm_mode": false, "accent_follow_video": false,
        "player_bar_color": "", "theme_bg": "", "theme_text": "", "theme_panel": "", "wallpaper_media_id": 0,
        "gallery_font": "system"
    });
    let with = |extra: Value| {
        let mut v = base.clone();
        if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
            for (k, x) in e {
                o.insert(k.clone(), x.clone());
            }
        }
        v
    };
    vec![
        ("default-dark", with(json!({ "theme_mode": "dark" }))),
        ("default-light", with(json!({ "theme_mode": "light" }))),
        ("glass-stars-dark", with(json!({ "theme_mode": "dark", "surface_material": "glass", "ambient_layer": "stars", "card_radius": "round", "card_title_lines": "2", "player_skin": "floating", "player_bar_size": "thick", "player_bar_color": "#37c9a7", "logo_style": "glow", "accent_follow_video": true }))),
        ("studio-sepia-light", with(json!({ "theme_mode": "light", "theme_bg": "#f4ecd8", "theme_text": "#2b2620", "theme_panel": "#fbf6ea", "gallery_font": "serif", "line_spacing": "relaxed", "reading_width": "narrow", "card_radius": "sharp", "logo_style": "outline" }))),
        ("calm-oled-readable", with(json!({ "theme_mode": "dark", "surface_material": "oled", "calm_mode": true, "gallery_font": "readable", "text_size": "120", "focus_ring": "strong", "vision_palette": "deutan", "player_skin": "minimal", "player_bar_size": "thin" }))),
    ]
}

const VIEWPORTS: [(&str, i64, i64, f64, bool); 2] = [("desktop", 1440, 900, 1.0, false), ("phone", 390, 844, 2.0, true)];

async fn api(page: &Page, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    let js = format!(
        "fetch({}, {{ method: {}, credentials: 'same-origin', headers: {{ 'Content-Type': 'application/json' }}{} }}).then(async r => ({{ status: r.status, body: await r.json().catch(() => null) }}))",
        json!(path),
        json!(method),
        body.map(|b| format!(", body: JSON.stringify({b})")).unwrap_or_default()
    );
    let r: Value = eval(page, &js).await?;
    let st = r["status"].as_i64().unwrap_or(0);
    if !(200..300).contains(&st) {
        return Err(format!("{method} {path}: {st} {}", r["body"]));
    }
    Ok(r["body"].clone())
}

async fn shoot(page: &Page, ctx: &Ctx, path: &str, file: &Path) -> Result<(), String> {
    open(page, ctx, path).await?;
    wait_for(page, "document.readyState === 'complete' && document.documentElement.dataset.nyxBoot !== undefined", 25).await?;
    // Fonts, thumbnails and the first animation frame.
    let _ = eval::<bool>(page, "document.fonts.ready.then(() => true)").await;
    tokio::time::sleep(Duration::from_millis(1200)).await;
    let params = ScreenshotParams::builder().format(CaptureScreenshotFormat::Png).build();
    page.save_screenshot(params, file).await.map_err(|e| format!("screenshot {path}: {e}"))?;
    Ok(())
}

/// Takes every picture; returns the files written and the problems met.
pub async fn run(browser: &Browser, ctx: &Ctx, dir: &Path) -> (Vec<PathBuf>, Vec<String>) {
    let mut files = Vec::new();
    let mut problems = Vec::new();
    let Some((user, pass)) = ctx.user.clone() else {
        return (files, vec!["NYX_E2E_USER / NYX_E2E_PASS are needed for screenshots".into()]);
    };
    let _ = std::fs::create_dir_all(dir);
    let (page, _errs) = match tab(browser).await {
        Ok(t) => t,
        Err(e) => return (files, vec![e]),
    };
    if let Err(e) = open(&page, ctx, "/login").await {
        return (files, vec![e]);
    }
    if let Err(e) = api(&page, "POST", "/api/auth/login", Some(&json!({ "username": user, "email": user, "password": pass }))).await {
        return (files, vec![format!("sign-in: {e}")]);
    }
    let saved = match api(&page, "GET", "/api/me", None).await {
        Ok(me) => me["user"]["user_settings"].clone(),
        Err(e) => return (files, vec![format!("read settings: {e}")]),
    };
    let video = ctx.video.unwrap_or(0);
    let pages: Vec<(&str, String)> = vec![
        ("home", "/?home".into()),
        ("watch", format!("/media/{video}")),
        ("download", format!("/media/{video}/download")),
        ("settings", "/settings#appearance".into()),
    ];
    for (look, patch) in looks() {
        if let Err(e) = api(&page, "PATCH", "/api/me/settings", Some(&patch)).await {
            problems.push(format!("{look}: {e}"));
            continue;
        }
        for (vp, w, h, scale, mobile) in VIEWPORTS {
            if let Err(e) = page.execute(SetDeviceMetricsOverrideParams::new(w, h, scale, mobile)).await {
                problems.push(format!("{vp}: {e}"));
                continue;
            }
            for (name, path) in &pages {
                if video == 0 && *name != "home" && *name != "settings" {
                    continue;
                }
                let file = dir.join(format!("{look}--{vp}--{name}.png"));
                match shoot(&page, ctx, path, &file).await {
                    Ok(()) => files.push(file),
                    Err(e) => problems.push(format!("{look}/{vp}/{name}: {e}")),
                }
            }
        }
    }
    // Put the account back the way it was.
    if saved.is_object()
        && let Err(e) = api(&page, "PATCH", "/api/me/settings", Some(&saved)).await
    {
        problems.push(format!("restore settings: {e}"));
    }
    let _ = page.close().await;
    (files, problems)
}
