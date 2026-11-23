//! Home-screen widget data. The widget extension can't call the server
//! itself on a free / sideloaded install reliably, and should stay tiny, so
//! the app's Rust core writes a snapshot into the shared App Group folder:
//! `widget.json` plus small poster files. The widget (SwiftUI, required by
//! WidgetKit) only reads them.
//!
//! Sections: "Continue watching" (signed in, with progress) and "From
//! people you follow", or "Trending" for signed-out installs.

use crate::{CoreError, NyxCore};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;

#[derive(Serialize)]
struct WidgetItem {
    id: i64,
    title: String,
    creator: String,
    /// File name inside the snapshot folder (None if the poster failed).
    image: Option<String>,
    /// 0...1 watched (Continue watching only).
    progress: Option<f64>,
    is_video: bool,
    link: String,
}

#[derive(Serialize)]
struct WidgetSection {
    title: String,
    items: Vec<WidgetItem>,
}

#[derive(Serialize)]
struct Snapshot {
    updated_at: i64,
    signed_in: bool,
    sections: Vec<WidgetSection>,
}

const PER_SECTION: usize = 6;

#[uniffi::export]
impl NyxCore {
    /// Writes the widget snapshot into `directory` (the App Group folder)
    /// and returns how many posts it holds. Swift then asks WidgetKit to
    /// reload the timelines.
    pub async fn refresh_widget(&self, directory: String) -> Result<u32, CoreError> {
        let i = self.inner.clone();
        let signed_in = self.is_signed_in();
        crate::on_rt(async move {
            let dir = Path::new(&directory);
            std::fs::create_dir_all(dir).map_err(|e| CoreError::Network { message: e.to_string() })?;
            let none = HashMap::new();
            let list = |v: Value| -> Vec<Value> { v["media"].as_array().cloned().unwrap_or_default() };
            let get = |path: String| {
                let i = i.clone();
                let none = none.clone();
                async move { i.exchange_json("GET", &path, &none, None).await.ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()).unwrap_or_default() }
            };
            let mut raw: Vec<(String, Vec<Value>, bool)> = Vec::new();
            if signed_in {
                raw.push(("Continue watching".into(), list(get(format!("/api/me/continue-watching?limit={PER_SECTION}")).await), true));
                raw.push(("From people you follow".into(), list(get(format!("/api/feed/following?limit={PER_SECTION}")).await), false));
            }
            if raw.iter().all(|(_, v, _)| v.is_empty()) {
                raw = vec![("Trending".into(), list(get(format!("/api/media/trending?days=7&limit={PER_SECTION}")).await), false)];
            }
            let mut keep: Vec<String> = vec!["widget.json".into()];
            let mut sections = Vec::new();
            let mut count = 0u32;
            for (title, rows, with_progress) in raw {
                let mut items = Vec::new();
                for m in rows.iter().take(PER_SECTION) {
                    let id = m["id"].as_i64().or_else(|| m["id"].as_str().and_then(|s| s.parse().ok())).unwrap_or(0);
                    if id <= 0 {
                        continue;
                    }
                    let file = format!("w-{id}.jpg");
                    let path = dir.join(&file);
                    let image = if path.exists() {
                        Some(file.clone())
                    } else {
                        let mut q = HashMap::new();
                        q.insert("w".to_string(), "320".to_string());
                        if let Some(a) = m["thumb_url"].as_str().and_then(|u| u.split("access=").nth(1)).map(|a| a.split('&').next().unwrap_or("").to_string()).filter(|a| !a.is_empty()) {
                            q.insert("access".to_string(), a);
                        }
                        match i.exchange("GET", &format!("/api/media/{id}/thumb"), &q, crate::transport::Payload::None, None).await {
                            Ok(b) if !b.is_empty() && std::fs::write(&path, &b).is_ok() => Some(file.clone()),
                            _ => None,
                        }
                    };
                    if image.is_some() {
                        keep.push(file);
                    }
                    let progress = with_progress
                        .then(|| {
                            let (p, d) = (m["watch_position_seconds"].as_f64()?, m["watch_duration_seconds"].as_f64()?);
                            (d > 0.0).then(|| (p / d).clamp(0.0, 1.0))
                        })
                        .flatten();
                    items.push(WidgetItem {
                        id,
                        title: m["title"].as_str().filter(|t| !t.trim().is_empty()).unwrap_or("Untitled").to_string(),
                        creator: m["display_name"].as_str().or(m["username"].as_str()).unwrap_or("").to_string(),
                        image,
                        progress,
                        is_video: m["media_kind"].as_str() == Some("video"),
                        link: crate::links::app_link_for_media(id, None, None),
                    });
                    count += 1;
                }
                if !items.is_empty() {
                    sections.push(WidgetSection { title, items });
                }
            }
            let snap = Snapshot { updated_at: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0), signed_in, sections };
            let body = serde_json::to_vec(&snap).map_err(|e| CoreError::Decoding { message: e.to_string() })?;
            let tmp = dir.join("widget.json.tmp");
            std::fs::write(&tmp, body).and_then(|_| std::fs::rename(&tmp, dir.join("widget.json"))).map_err(|e| CoreError::Network { message: e.to_string() })?;
            // Posters no section uses any more.
            if let Ok(rd) = std::fs::read_dir(dir) {
                for e in rd.flatten() {
                    let n = e.file_name().to_string_lossy().to_string();
                    if n.starts_with("w-") && n.ends_with(".jpg") && !keep.contains(&n) {
                        let _ = std::fs::remove_file(e.path());
                    }
                }
            }
            Ok(count)
        })
        .await
    }
}
