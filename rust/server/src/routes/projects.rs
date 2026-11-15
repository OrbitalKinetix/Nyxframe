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

/// AltStore / sideloading-store details per mirrored app (`<app>-<platform>`):
/// (name, developer subtitle, description, tint, minimum OS).
const STORE: &[(&str, &str, &str, &str, &str, Option<&str>)] = &[
    ("lumisound-ios", "Lumisound", "Music player with the Rust audio engine, cloud library and Lumisound Radio.",
     "Lumisound is a full-featured music player: its own Rust audio engine (gapless, Smart Crossfade with beat-matching, pitch and speed, 10-band EQ, spatial audio), a personal cloud library, Lumisound Radio, Aria lyrics and Music Haptics.",
     "EC4079", Some("26.0")),
    ("lumisound-tvos", "Lumisound TV", "Lumisound for Apple TV.", "Your Lumisound library and cloud music on the big screen.", "EC4079", None),
    ("nyxframe-ios", "Nyxframe", "The Nyxframe gallery as a native app.", "Browse, watch and upload to Nyxframe with the swipe feed and the cinema player.", "7C5CFF", None),
    ("nyxframe-tvos", "Nyxframe TV", "Nyxframe for Apple TV.", "The Nyxframe gallery and player on Apple TV.", "7C5CFF", None),
    ("pixelboost-ios", "PixelBoost", "On-device photo upscaling and editing.", "Upscale and edit photos on your iPhone with PixelBoost's own neural engine.", "22C55E", None),
    ("swarmpanel-ios", "SwarmPanel", "Dashboard for a Discord music bot swarm.", "Watch and control a swarm of Discord music bots: live status, queues and controls.", "38BDF8", None),
    ("swarmpanel-tvos", "SwarmPanel TV", "SwarmPanel for Apple TV.", "The SwarmPanel live wall on Apple TV.", "38BDF8", None),
];

/// GET /altstore.json: one AltStore-format source for every app in the build
/// mirror (Signulous, AltStore, SideStore, Feather...). The GitHub repos are
/// private, so the old per-repo source (raw.githubusercontent + release
/// assets) can't be read by those stores any more; this one is public and
/// follows the mirror, i.e. every successful build within a minute.
pub async fn altstore(req: Req) -> R<Reply> {
    let origin = req.origin();
    let m = manifest().await;
    let apps = m["apps"].as_object().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for (id, name, subtitle, description, tint, min_os) in STORE {
        let Some(e) = apps.get(*id) else { continue };
        let Some(bundle) = e["bundle_id"].as_str() else { continue };
        let (app, platform) = id.split_once('-').unwrap_or((id, "ios"));
        let version = e["version"].as_str().unwrap_or("1.0").to_string();
        let build = e["build"].as_str().map(str::to_string);
        let date = e["built_at"].as_str().unwrap_or_default().to_string();
        let size = e["size"].as_u64().unwrap_or(0);
        // The file name carries the build so stores see each new build as an update.
        let download = format!("{origin}/api/projects/{app}/download?platform={platform}&v={}", e["sha256"].as_str().map(|s| &s[..12.min(s.len())]).unwrap_or(""));
        let mut v = serde_json::json!({
            "version": version, "date": date, "downloadURL": download, "size": size,
            "localizedDescription": match &build { Some(b) => format!("Build {b}"), None => format!("Version {version}") },
        });
        // No `buildVersion`: the mirror's build number is the CI run number, not the IPA's
        // CFBundleVersion, and SideStore refuses to install when the two differ
        // ("does not match the build number specified by the source").
        if let Some(os) = min_os {
            v["minOSVersion"] = Value::String(os.to_string());
        }
        out.push(serde_json::json!({
            "name": name, "bundleIdentifier": bundle, "developerName": "HollowHeavenXR", "subtitle": subtitle,
            "localizedDescription": description, "iconURL": format!("{origin}/site/img/{app}.png"), "tintColor": tint,
            "category": if app == "lumisound" { "entertainment" } else if app == "pixelboost" { "photo-video" } else { "utilities" },
            "screenshotURLs": [],
            // Legacy (AltStore 1.x / Signulous) fields alongside `versions`.
            "version": v["version"], "versionDate": v["date"], "versionDescription": v["localizedDescription"], "downloadURL": v["downloadURL"], "size": size,
            "versions": [v],
        }));
    }
    let src = serde_json::json!({
        "name": "Xenus Apps", "identifier": "studio.xenusanimations.apps", "subtitle": "Lumisound, Nyxframe, PixelBoost and SwarmPanel",
        "sourceURL": format!("{origin}/altstore.json"), "website": format!("{origin}/other-projects"),
        "iconURL": format!("{origin}/site/img/nyxframe.png"), "tintColor": "7C5CFF", "apps": out, "news": [],
    });
    Ok(Reply::ok(src).header("Cache-Control", "public, max-age=60"))
}
