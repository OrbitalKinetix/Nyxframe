//! "Apps" downloads: served straight from the hosthub build mirror (~/Projects/hosthub), which
//! keeps the newest successful GitHub Actions build of each app in APP_MIRROR_DIR
//! (mounted read-only). No GitHub calls happen on a request.

use crate::http::{R, Reply, Req};
use crate::serve::file_reply;
use serde_json::Value;

/// The apps on the Apps page: (id, name, blurb, website).
pub const APPS: &[(&str, &str, &str, Option<&str>)] = &[
    ("nyxframe", "Nyxframe", "This site as a native app, with the swipe feed and the big-screen player.", None),
    ("lumisound", "Lumisound", "A music app for iPhone and Apple TV.", None),
    ("lumimusic", "LumiMusic", "The Android edition of Lumisound: same account, same cloud library.", None),
    ("pixelboost", "PixelBoost", "On-device photo upscaling and editing for iPhone.", None),
    ("swarmpanel", "SwarmPanel", "Dashboard and control panel for a Discord bot swarm.", Some("https://swarmpanel.xenusanimations.studio")),
];

/// GET /api/projects: the Apps page as JSON (for the apps).
pub async fn list(req: Req) -> R<Reply> {
    let origin = req.origin();
    let mut out = Vec::with_capacity(APPS.len());
    for (id, name, blurb, website) in APPS {
        let builds: Vec<Value> = builds(id)
            .await
            .into_iter()
            .map(|b| {
                serde_json::json!({
                    "platform": b.platform, "version": b.version, "build": b.build, "size": b.size, "built_at": b.built_at,
                    "download_url": format!("{origin}/api/projects/{id}/download?platform={}", b.platform),
                })
            })
            .collect();
        out.push(serde_json::json!({ "id": id, "name": name, "blurb": blurb, "website": website, "icon_url": format!("{origin}/site/img/{id}.png"), "builds": builds }));
    }
    Ok(Reply::ok(serde_json::json!({ "apps": out })).header("Cache-Control", "public, max-age=300"))
}

/// One installable build, as listed in the mirror's manifest.json.
pub struct Build {
    pub platform: String,
    pub version: Option<String>,
    /// CI run number when the file is a test build newer than the last release.
    pub build: Option<String>,
    pub size: u64,
    pub built_at: String,
}

fn mirror_dir() -> String {
    std::env::var("APP_MIRROR_DIR").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "/app-mirror".into())
}

async fn manifest() -> Value {
    tokio::fs::read(format!("{}/manifest.json", mirror_dir())).await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

/// Mirrored builds of one app (`<app>-<platform>` entries), iOS first.
pub async fn builds(app: &str) -> Vec<Build> {
    let m = manifest().await;
    let mut out: Vec<Build> = m["apps"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(id, e)| {
            let platform = id.strip_prefix(app)?.strip_prefix('-')?.to_string();
            Some(Build {
                platform,
                version: e["version"].as_str().map(str::to_string),
                build: (e["source"].as_str() == Some("build")).then(|| e["build"].as_str().map(str::to_string)).flatten(),
                size: e["size"].as_u64().unwrap_or(0),
                built_at: e["built_at"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect();
    let rank = |p: &str| ["ios", "tvos", "android"].iter().position(|x| *x == p).unwrap_or(9);
    out.sort_by_key(|b| rank(&b.platform));
    out
}

/// GET /api/projects/{app}/download[?platform=ios|tvos|android]
pub async fn download(req: Req) -> R<Reply> {
    let app: String = req.p("app").chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    let platform: String = req.q("platform").unwrap_or_default().chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
    req.app.rate_check(&format!("project_download:{}", req.client_ip), 30, 3600).await?;
    let m = manifest().await;
    let apps = m["apps"].as_object().cloned().unwrap_or_default();
    // No platform given: the first of iOS, Android, tvOS that exists.
    let id = if platform.is_empty() { ["ios", "android", "tvos"].iter().map(|p| format!("{app}-{p}")).find(|k| apps.contains_key(k)) } else { Some(format!("{app}-{platform}")) };
    let Some(e) = id.and_then(|k| apps.get(&k).cloned()) else { return Err(Reply::err(404, "No build of that app is available yet.")) };
    let file = e["file"].as_str().unwrap_or_default();
    if file.is_empty() || file.contains('/') {
        return Err(Reply::err(404, "No build of that app is available yet."));
    }
    let path = format!("{}/{file}", mirror_dir());
    let name = e["filename"].as_str().unwrap_or(file).replace('"', "");
    let ctype = if file.ends_with(".apk") { "application/vnd.android.package-archive" } else { "application/octet-stream" };
    let headers = [("Content-Disposition", format!("attachment; filename=\"{name}\"")), ("Cache-Control", "private, max-age=0, no-cache".to_string())];
    file_reply(&req, &path, ctype, &headers, true).await
}
