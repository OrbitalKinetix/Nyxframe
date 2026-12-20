//! "Apps" downloads: served straight from the hosthub build mirror (~/Projects/hosthub), which
//! keeps the newest successful GitHub Actions build of each app in APP_MIRROR_DIR
//! (mounted read-only). No GitHub calls happen on a request.

use crate::http::{R, Reply, Req};
use crate::serve::file_reply;
use serde_json::Value;

/// Owner/author name every store source shows (AltStore, SideStore, Signulous).
pub const DEVELOPER: &str = "Voxellic";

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
        let mut item = serde_json::json!({ "id": id, "name": name, "blurb": blurb, "website": website, "icon_url": format!("{origin}{}", crate::pages::info::img_url(id)), "builds": builds });
        if *id == "lumisound" {
            item["desktop"] = rpc_builds()
                .await
                .into_iter()
                .map(|b| serde_json::json!({ "platform": b.platform, "label": rpc_label(&b.platform), "version": b.version, "size": b.size, "built_at": b.built_at, "filename": b.filename, "download_url": format!("{origin}/api/projects/lumisound/download?platform={}", b.platform) }))
                .collect::<Vec<_>>()
                .into();
        }
        out.push(item);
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
    /// Download name, e.g. "Lumisound-RPC-Windows-2.4.1.zip".
    pub filename: String,
}

fn mirror_dir() -> String {
    std::env::var("APP_MIRROR_DIR").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| "/app-mirror".into())
}

async fn manifest() -> Value {
    tokio::fs::read(format!("{}/manifest.json", mirror_dir())).await.ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or(Value::Null)
}

/// Mirrored builds of one app (`<app>-<platform>` entries), iOS first. The
/// desktop RPC files (`lumisound-rpc*`) have their own section: [`rpc_builds`].
pub async fn builds(app: &str) -> Vec<Build> {
    all_builds(app).await.into_iter().filter(|b| !b.platform.starts_with("rpc")).collect()
}

/// Lumisound on Discord, the desktop RPC companion: zips (Windows, macOS,
/// Linux) first, then the bare executables.
pub async fn rpc_builds() -> Vec<Build> {
    let order = ["rpcwindows", "rpcmacos", "rpclinux", "rpcwindowsexe", "rpcmacosbin", "rpclinuxbin"];
    let mut v: Vec<Build> = all_builds("lumisound").await.into_iter().filter(|b| order.contains(&b.platform.as_str())).collect();
    v.sort_by_key(|b| order.iter().position(|o| *o == b.platform).unwrap_or(99));
    v
}

/// Button label for a desktop RPC file.
pub fn rpc_label(platform: &str) -> &'static str {
    match platform {
        "rpcwindows" => "Windows",
        "rpcmacos" => "macOS",
        "rpclinux" => "Linux",
        "rpcwindowsexe" => "Windows app only",
        "rpcmacosbin" => "macOS app only",
        "rpclinuxbin" => "Linux app only",
        _ => "Download",
    }
}

async fn all_builds(app: &str) -> Vec<Build> {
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
                filename: e["filename"].as_str().unwrap_or_default().to_string(),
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
    let ctype = if file.ends_with(".apk") {
        "application/vnd.android.package-archive"
    } else if file.ends_with(".zip") {
        "application/zip"
    } else {
        "application/octet-stream"
    };
    let headers = [("Content-Disposition", format!("attachment; filename=\"{name}\"")), ("Cache-Control", "private, max-age=0, no-cache".to_string())];
    file_reply(&req, &path, ctype, &headers, true).await
}

/// AltStore / sideloading-store details per mirrored app (`<app>-<platform>`):
/// (name, developer subtitle, description, tint, minimum OS).
const STORE: &[(&str, &str, &str, &str, &str, Option<&str>)] = &[
    ("lumisound-ios", "Lumisound", "Your music, lit up: its own sound engine and cloud library.",
     "Lumisound is a music player built around its own audio engine, written in Rust. Bring your own files, download from YouTube or SoundCloud, or stream from your personal cloud library, and it all stays synced to your account.\n\n\
SOUND\n\
• Gapless playback, crossfades in seven styles and DJ-style Smart Crossfade with beat-matching\n\
• Speed and pitch control, volume boost that stays clean, ReplayGain\n\
• LumiEQ: 10-band EQ with presets and Auto EQ that tunes itself to each song\n\
• Spatial Audio rooms with head tracking, reverb and Night Mode\n\
• Effects: Lo-Fi Tape, AM Radio, Vinyl Night, Underwater, Nightcore, Slowed + Reverb\n\
• Music Haptics and Skip Silent Intros\n\
• Advanced Sound Options (Settings → Sound): Lumi Pure, true-peak limiting, LumiBoost 2.0, headphone correction, Hearing Tune, Spatial Surround and 8D Pro; they take priority over the basic setting doing the same job and say when a basic one is needed first\n\n\
LIBRARY\n\
• Cloud library, Lumisound Radio and tracked playlists that download new songs for you\n\
• Lumisound Audio files: the original quality kept, upgraded in the background when a better copy exists\n\
• Duplicate Finder that compares the sound itself, Library Health, backups and Recently Deleted\n\
• Synced lyrics, smart playlists, stats, a yearly Rewind and achievements\n\n\
NOW PLAYING\n\
• 25+ animated artwork styles and 11 seeker styles, or design your own\n\
• An Advanced tab with the advanced sound options as one-tap shortcuts, and LumiBoost 2.0 on its own slider\n\
• Widgets, Live Activity, Siri and Shortcuts, Focus filters and Car Mode\n\n\
TOGETHER\n\
• Listen Together rooms with friends, shared queues and reactions\n\
• Profiles, a guestbook and Discord Rich Presence, with a one-code setup for your Windows or Linux PC (Settings > Discord on your computer)\n\n\
A free in-app account syncs favorites, playlists, settings and history and unlocks the cloud library; sign in with a passkey (Face ID / Touch ID) as well as a password. Everything else works without one.\n\nCOMMUNITY\n\
• Our Discord server, Midnight Gravity Observatory, is right in the app: see who's online and how many are in, then join with one tap",
     "EC4079", Some("26.0")),
    ("lumisound-tvos", "Lumisound TV", "Your Lumisound library and cloud music on Apple TV.",
     "Lumisound for Apple TV, signed in to the same account as your iPhone. Your cloud library, playlists and history are all there, played through the same Rust sound engine.\n\n\
• Gapless playback and crossfades from the Lumisound engine\n\
• LumiEQ presets, Night Mode and room reverb in Settings → Sound\n\
• Browse your library, playlists and Up Next from the Siri Remote, with dictation search\n\
• Synced lyrics panel and animated Now Playing artwork styles\n\
• Join a friend's Listen Together room with its code and the TV follows along\n\
• Listening stats and Aria, Lumisound's assistant\n\n\
Sign in with your Lumisound account. Your music lives in the cloud library because Apple TV has no local file storage.\n\nCOMMUNITY\n\
• Our Discord server, Midnight Gravity Observatory, on the home screen: see who's online and scan the QR code with your phone to join",
     "EC4079", None),
    ("nyxframe-ios", "Nyxframe", "Watch, collect and share videos and art.",
     "Nyxframe is a self-hosted home for videos and art, styled like a gallery magazine on the night sky. This is the native app for it, with the same account as the website.\n\n\
WATCH\n\
• For You and Following swipe feeds, plus an Explore mosaic with search, sort and categories\n\
• Cinema player: chapters, Auto quality up to the original, 0.25x to 3x speed, and it picks up where it left off after a dropped connection\n\
• Replay heatmap and crowd moments show the parts everyone rewatches\n\
• Clip any moment and share it, or start a watch party that plays in sync with friends\n\
• End cards from the original YouTube video at the end of a video: tap one to open it here if it's on Nyxframe\n\
• Save videos for offline in the quality you choose: Nyx Origin untouched, or 720p HEVC in about 40% less space\n\
• Smart downloads delete what you've watched and save what's next, Wi-Fi only if you like, and progress watched offline catches up once you're back online\n\n\
SMARTER WATCHING\n\
• Skip intro, recap and credits on series, and sponsor segments skipped for you (with Undo)\n\
• Play next and a personal queue from any video's long-press menu; Not interested and mute a creator from the same menu\n\
• Transcript with find-in-video, automatic chapters, and captions translated to English\n\
• Smart speed through silences, even volume, audio only, and a cellular data saver\n\
• Private notes at any moment, shown on the progress bar\n\
• Profiles for everyone in the house: Kids, Teen or 18+, each with its own emoji and an optional PIN, added and changed right in the app\n\n\
CREATE\n\
• Upload up to 20 photos and videos at once from Photos or Files, with optional AI fill-in for titles and categories\n\
• Schedule posts and manage everything in Studio, and replace a picture with a better copy (like an upscaled one) without losing its likes and comments\n\
• Upload progress as a Live Activity\n\n\
CONNECT\n\
• Like, react, comment and reply; repost to your channel; follow creators and add friends\n\
• Inbox with activity and messages, collections, and your year in review\n\
• Home Screen widgets\n\
• Nyxframe Radio: one soundtrack for the whole site, the same song on every device at the same moment\n\n\
YOUR DEVICES\n\
• Live sync: progress, queue, notes and settings change on every device the moment they change\n\
• Continue on another device: hand a video to your TV, computer or another phone at the same second\n\
• See every signed-in device, sign one out, or sign out everywhere; offline videos per device\n\
• Switch between saved accounts without signing in again\n\n\
Tonight's issue on Home: a cover story, the top-10 chart and new arrivals, refreshed every day.\n\nSign in with a passkey (Face ID / Touch ID) as well as a password; it's also the way back in if you forget the password.\n\nCOMMUNITY\n\
• Our Discord server, Midnight Gravity Observatory, is right in the app: see who's online and how many are in, then join with one tap",
     "7C5CFF", None),
    ("nyxframe-tvos", "Nyxframe TV", "Nyxframe's gallery and cinema player on Apple TV.",
     "Nyxframe for Apple TV: the whole gallery on the big screen, driven by the Siri Remote.\n\n\
• Prism, the new look: slanted panels across Home where the one you pick opens wide in full colour, creators in glowing rings that open into cards, a cut-corner card style with a cyan-to-magenta edge on focus, and one clean bar along the top\n\
• Featured creators on Home, and Explore: Browse, Trending, Channels and Night Gallery in one place\n\
• Tonight: a Home whose backdrop follows whatever you move to, with premieres counting down and what's on air on Channels\n\
• The Atlas: browse every category and open it into its subcategories, with one-line filters for type, length, sort and 18+\n\
• Watch moods (Quick bites to Feature night), The Chart (Trending with how each video moved since you last looked) and Your Shelf (continue watching, queue, notes, profiles)\n\
• Search (including search by what a picture shows), with your library and profile\n\
• Full-screen player that matches your TV's frame rate, with thumbnails while scrubbing, chapters, Skip, Repeat A-B, every speed from 0.25x to 3x and Picture in Picture\n\
• Up Next: the next video starts on its own, with a countdown\n\
• Channels: always-on themed channels you tune in to, like live TV\n\
• Skip intro, recap, credits and sponsors from the remote; the next episode starts when the credits roll\n\
• Smart speed through silences and even volume between videos\n\
• End cards from the original YouTube video as on-screen buttons near the end\n\
• Long and older videos play as normal videos (no more Live mode)\n\
• Watch parties: start one on any video or join with a code, with reactions on screen\n\
• Save on my iPhone: pick a video on the TV and the iPhone app keeps it for offline\n\
• Comment shower: the video's comments, and its YouTube comments, drift across the picture (switch it off in Account)\n\
• Top Shelf: Continue Watching, Trending and New Videos on the Apple TV Home screen\n\
• Night Gallery: the collection as an ambient picture frame, with the clock and moon phase\n\
• Slideshow mode for photos and art\n\
• Inbox and account screens\n\
• Nyxframe Radio: the site's one soundtrack, the same song as every other device, fading out for videos\n\
• Live sync with your other devices: send a video from your phone and it plays here at the same second\n\n\
Sign in by scanning a code with your phone, or with your Nyxframe username and password.\n\nCOMMUNITY\n\
• Our Discord server, Midnight Gravity Observatory, on the home screen: see who's online and scan the QR code with your phone to join",
     "7C5CFF", None),
    ("pixelboost-ios", "PixelBoost", "AI photo upscaler and full photo editor, all on-device.",
     "PixelBoost upscales photos 2x to 8x with its own neural-network engine, written in Rust from the ground up. No Core ML and no cloud: it runs on your iPhone's CPU or GPU, and your photos never leave the phone.\n\n\
UPSCALE\n\
• Six Real-ESRGAN-family networks, with Auto picking photo or drawn-art models for each image\n\
• Smart settings read noise, JPEG damage and sharpness and choose quality, clarity and detail for you\n\
• Natural clarity keeps the AI's crisp edges but restores the original colours, without halos or outlines\n\
• Standard, High or Max quality, transparency kept, live tile preview while it works\n\
• Custom GPU engine (Metal) with automatic fallback to the CPU\n\
• Zoom & Enhance any part of a photo up to 16x, Fit to a size for Instagram, YouTube, wallpapers and prints, and Merge shots from a burst or Live Photo\n\
• Text mode for screenshots and scans, resume after interruptions, and an Auto that learns your taste\n\n\
RESTORE\n\
• Unblur, Face Refine and JPEG Restore networks (optional downloads, all on-device)\n\
• Old Photo: finds scratches, dust and creases and repairs fading\n\
• Tap to Erase people and objects\n\n\
EDIT\n\
• 12 presets, 13 Looks and .cube LUTs; save your own and copy edits between photos\n\
• Light, colour, curves, HSL mixer and colour-grading wheels\n\
• Brush, gradient and radial masks; heal, clone, skin smoothing and denoise\n\
• Crop, straighten and perspective; portrait, lens, tilt-shift and motion blur\n\
• Text, drawing, stickers, blend modes, frames and cutouts\n\
• Cutouts with new backgrounds, matched lighting, shadows and sticker outlines\n\
• Share any preset as a link, QR code or file; Shortcuts actions; HDR photos keep their glow\n\
• Pixel Art engine: 9 styles and 7 palettes with shading, outlines and sparkles, plus pixel-perfect scaling, sprite sheets and a pixel editor\n\n\
• Replace the original in your library or export JPEG, PNG, WebP or 16-bit TIFF\n\
• Share extension and Home Screen widgets\n\nCOMMUNITY\n\
• Our Discord server, Midnight Gravity Observatory, is right in the app: see who's online and how many are in, then join with one tap",
     "22C55E", None),
    ("swarmpanel-ios", "SwarmPanel", "Mission control for the Aria Discord music bot fleet.",
     "SwarmPanel is the command centre for Aria and a 13-bot Discord music fleet. Watch every bot live and take control from your phone.\n\n\
FLEET\n\
• The whole swarm as a hive: one hexagon per bot, glowing while it plays\n\
• Now Playing with a waveform scrubber and ambient artwork glow\n\
• The Deck: pick a bot and send play, skip, queue, loop and filter orders from a tile grid\n\
• Saved queues you can rename and share\n\
• Widget and Live Activity\n\n\
INSIGHTS\n\
• Leaderboard with a podium for the top tracks\n\
• Learning: what the recommendation engine has picked up, per bot\n\n\
COMMUNITY\n\
• Profiles with banners, status, custom status and live sessions\n\
• Friends, directory and messages that arrive instantly\n\
• Status & Privacy controls: hide last seen or your swarm activity\n\n\
• Sign in with a passkey (Face ID / Touch ID) or a password\n\
• Appearance: Dim and OLED Black, accent colours, text size, high contrast\n\
• Live updates send only what changed: faster, less data and battery\n\
• Owner and moderator tools: diagnostics, telemetry, audit log and accounts\n\nDISCORD\n\
• Our Discord server, Midnight Gravity Observatory, is right in the app: see who's online and how many are in, then join with one tap",
     "38BDF8", None),
    ("swarmpanel-tvos", "SwarmPanel TV", "The SwarmPanel live wall on Apple TV.",
     "SwarmPanel for Apple TV puts the Discord music bot fleet on the big screen, a live wall for the room.\n\n\
THE WALL\n\
• A focusable hive of every bot, with Aria as the conductor and the Medic's watch\n\
• On Air row showing what each bot is playing, with live progress\n\
• Select a bot for its sessions and Up Next queue, loop, filter and volume\n\
• Now Playing wall: after a few idle minutes (or Play/Pause) one live session at a time fills the screen, with slow drift to protect OLED TVs\n\
• Fleet alerts when a bot goes offline or comes back, a session starts or the Medic finds something critical (hidden on Do not disturb)\n\
• Top Shelf shows what's on air; select it to jump straight to that bot\n\
• Honest when the connection drops: progress stops and Live badges grey out, with \"Updated 2m ago\"\n\n\
PEOPLE\n\
• Profiles: everyone in the house keeps their own account on the TV\n\
• Your status and custom status, with a status switcher\n\
• Online friends, each with their profile and what they're listening to\n\n\
• The Resonance look at a steady 60 fps: a dark studio sky with slow sound-wave ribbons\n\n\
Sign in by scanning a QR code with your phone (or typing the short code at the panel's /link page). No passwords with the remote.\n\nCOMMUNITY\n\
• Our Discord server, Midnight Gravity Observatory, on the home screen: see who's online and scan the QR code with your phone to join",
     "38BDF8", None),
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
            "name": name, "bundleIdentifier": bundle, "developerName": DEVELOPER, "subtitle": subtitle,
            "localizedDescription": description, "iconURL": format!("{origin}{}", crate::pages::info::img_url(app)), "tintColor": tint,
            "category": if app == "lumisound" { "entertainment" } else if app == "pixelboost" { "photo-video" } else { "utilities" },
            "screenshotURLs": [],
            // Legacy (AltStore 1.x / Signulous) fields alongside `versions`.
            "version": v["version"], "versionDate": v["date"], "versionDescription": v["localizedDescription"], "downloadURL": v["downloadURL"], "size": size,
            "versions": [v],
        }));
    }
    let src = serde_json::json!({
        "name": "Xenus Apps", "identifier": "studio.xenusanimations.apps", "subtitle": "Lumisound, Nyxframe, PixelBoost and SwarmPanel",
        "description": "Apps by Voxellic for iPhone and Apple TV: Lumisound (music player), Nyxframe (video and art gallery), PixelBoost (AI upscaler and photo editor) and SwarmPanel (Discord music bot control). Each build lands here within a minute of passing CI.",
        "sourceURL": format!("{origin}/altstore.json"), "website": format!("{origin}/other-projects"),
        "iconURL": format!("{origin}{}", crate::pages::info::img_url("nyxframe")), "tintColor": "7C5CFF", "apps": out, "news": [],
    });
    Ok(Reply::ok(src).header("Cache-Control", "public, max-age=60"))
}
