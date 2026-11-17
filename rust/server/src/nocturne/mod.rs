//! Nocturne features (2026-11-16): ten additions that ride on what the site
//! already stores, each in its own module.
//!
//! | Module | What it adds |
//! | --- | --- |
//! | [`heat`] | Replay heatmap above the seek bar (`media_watch_heat`) |
//! | [`moments`] | Crowd moments: times mentioned in comments as seek-bar markers |
//! | [`clips`] | Clip links (`?t=&end=`) and clip downloads (`clip.mp4`) |
//! | [`party`] | Watch parties: synced rooms over Server-Sent Events, guests welcome |
//! | [`embed`] | `/embed/:id` player + `/oembed` + inline video cards |
//! | [`gallery`] | Night Gallery: ambient full-screen slideshow, diptychs for portraits |
//! | [`constellation`] | The tag map: tags as stars, linked by how often they meet |
//! | [`variants`] | Variant stacks: near-identical pictures grouped (perceptual hashes) |
//! | [`palette`] | Colour palettes per post (k-means on the thumbnail), swatch search |
//! | [`scenes`] | Scene strip from the seek-preview sprite sheet |

pub mod clips;
pub mod constellation;
pub mod embed;
pub mod gallery;
pub mod heat;
pub mod moments;
pub mod palette;
pub mod party;
pub mod scenes;
pub mod variants;

use std::time::{SystemTime, UNIX_EPOCH};

/// Wall clock in ms (watch-party timestamps).
pub fn now_ms() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64() * 1000.0).unwrap_or(0.0)
}

/// Viewer key used for once-per-viewer rules (same as views).
pub fn viewer_key(req: &crate::http::Req, viewer: Option<i64>) -> String {
    viewer.map(|v| format!("user:{v}")).unwrap_or_else(|| format!("ip:{}", req.client_ip))
}
