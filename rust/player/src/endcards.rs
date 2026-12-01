//! End cards: the video / playlist / channel / link tiles a YouTube video
//! shows over its last seconds, imported for posts whose source is a
//! YouTube video (server `endcards.rs`). Shared by the website and the
//! apps: parsing YouTube's `endscreenRenderer`, the shape the API serves,
//! and which cards show at a given time.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EndCard {
    /// "video", "playlist", "channel", "link" or "subscribe".
    pub kind: String,
    pub title: String,
    /// Second line ("12K views", the channel's tagline, a site name).
    #[serde(default)]
    pub subtitle: String,
    /// Picture (the target's thumbnail or avatar). A video on this site
    /// uses its own thumbnail.
    #[serde(default)]
    pub image: String,
    /// Placement over the picture, as fractions of its width / height.
    pub left: f64,
    pub top: f64,
    pub width: f64,
    /// Width / height of the card.
    pub aspect: f64,
    /// When it shows, in seconds of the video.
    pub start: f64,
    pub end: f64,
    /// Where it goes on YouTube (always set).
    pub url: String,
    /// The YouTube video it points to (video / playlist cards).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub video_id: Option<String>,
    /// The same video on this site, when it was imported here: open that
    /// post instead of leaving for YouTube.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_id: Option<i64>,
}

fn text(v: &Value) -> String {
    if let Some(s) = v["simpleText"].as_str() {
        return s.trim().to_string();
    }
    v["runs"].as_array().map(|r| r.iter().filter_map(|x| x["text"].as_str()).collect::<String>().trim().to_string()).unwrap_or_default()
}

fn ms(v: &Value) -> Option<f64> {
    v.as_str().and_then(|s| s.parse::<f64>().ok()).or_else(|| v.as_f64()).map(|m| m / 1000.0)
}

/// Largest thumbnail; protocol-relative URLs get https.
fn best_image(v: &Value) -> String {
    let u = v["thumbnails"].as_array().and_then(|a| a.iter().max_by_key(|t| t["width"].as_u64().unwrap_or(0))).and_then(|t| t["url"].as_str()).unwrap_or("");
    if let Some(rest) = u.strip_prefix("//") { format!("https://{rest}") } else { u.to_string() }
}

/// A YouTube redirect link ("/redirect?...&q=<url>") -> the real URL.
fn unwrap_redirect(u: &str) -> String {
    if u.contains("/redirect?") {
        if let Some(q) = u.split(['?', '&']).find_map(|kv| kv.strip_prefix("q=")) {
            return percent_decode(q);
        }
    }
    if u.starts_with('/') { format!("https://www.youtube.com{u}") } else { u.to_string() }
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'%' if i + 2 < b.len() => {
                match u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("zz"), 16) {
                    Ok(x) => {
                        out.push(x);
                        i += 3;
                    }
                    Err(_) => {
                        out.push(b'%');
                        i += 1;
                    }
                }
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            c => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Cards from a player response's `endscreen.endscreenRenderer`.
pub fn parse_youtube(player_response: &Value) -> Vec<EndCard> {
    let Some(els) = player_response.pointer("/endscreen/endscreenRenderer/elements").and_then(Value::as_array) else { return Vec::new() };
    let mut out = Vec::new();
    for el in els {
        let r = &el["endscreenElementRenderer"];
        if r.is_null() {
            continue;
        }
        let style = r["style"].as_str().unwrap_or("");
        let ep = &r["endpoint"];
        let (kind, url, video_id) = match style {
            "VIDEO" => {
                let Some(v) = ep.pointer("/watchEndpoint/videoId").and_then(Value::as_str) else { continue };
                ("video", format!("https://www.youtube.com/watch?v={v}"), Some(v.to_string()))
            }
            "PLAYLIST" => {
                let v = ep.pointer("/watchEndpoint/videoId").and_then(Value::as_str);
                let l = ep.pointer("/watchEndpoint/playlistId").and_then(Value::as_str).unwrap_or("");
                let url = match (v, l.is_empty()) {
                    (Some(v), false) => format!("https://www.youtube.com/watch?v={v}&list={l}"),
                    (None, false) => format!("https://www.youtube.com/playlist?list={l}"),
                    (Some(v), true) => format!("https://www.youtube.com/watch?v={v}"),
                    (None, true) => continue,
                };
                ("playlist", url, v.map(str::to_string))
            }
            "CHANNEL" => {
                let Some(c) = ep.pointer("/browseEndpoint/browseId").and_then(Value::as_str) else { continue };
                // The video's own channel shows as a subscribe button.
                let kind = if r["isSubscribe"].as_bool() == Some(true) { "subscribe" } else { "channel" };
                (kind, format!("https://www.youtube.com/channel/{c}"), None)
            }
            "WEBSITE" | "CREATOR_MERCHANDISE" => {
                let Some(u) = ep.pointer("/urlEndpoint/url").and_then(Value::as_str) else { continue };
                ("link", unwrap_redirect(u), None)
            }
            _ => continue,
        };
        let (Some(start), Some(end)) = (ms(&r["startMs"]), ms(&r["endMs"])) else { continue };
        let width = r["width"].as_f64().unwrap_or(0.0);
        if width <= 0.0 || end <= start {
            continue;
        }
        let subtitle = [text(&r["metadata"]), text(&r["videoDuration"])].into_iter().find(|s| !s.is_empty()).unwrap_or_default();
        out.push(EndCard {
            kind: kind.into(),
            title: text(&r["title"]),
            // Channel blurbs are long: the first line is plenty.
            subtitle: subtitle.lines().next().unwrap_or("").chars().take(90).collect(),
            image: best_image(&r["image"]),
            left: r["left"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0),
            top: r["top"].as_f64().unwrap_or(0.0).clamp(0.0, 1.0),
            width: width.clamp(0.02, 1.0),
            aspect: r["aspectRatio"].as_f64().filter(|a| *a > 0.0).unwrap_or(16.0 / 9.0),
            start,
            end,
            url,
            video_id,
            post_id: None,
        });
    }
    out
}

/// `var ytInitialPlayerResponse = {...};` out of a watch page.
pub fn player_response_from_html(html: &str) -> Option<Value> {
    let marker = "ytInitialPlayerResponse = ";
    let i = html.find(marker)? + marker.len();
    let mut it = serde_json::Deserializer::from_str(&html[i..]).into_iter::<Value>();
    it.next()?.ok()
}

/// Cards showing at `t` seconds. A video can end a little before the
/// card's end (the source was trimmed / re-encoded): cards still showing
/// at the last second stay up after it ends (`ended`).
pub fn visible(cards: &[EndCard], t: f64, duration: f64, ended: bool) -> Vec<usize> {
    cards
        .iter()
        .enumerate()
        .filter(|(_, c)| {
            let end = if duration > 0.0 && c.end >= duration - 1.0 { f64::MAX } else { c.end };
            (t >= c.start && t < end) || (ended && c.end >= duration - 1.5)
        })
        .map(|(i, _)| i)
        .collect()
}

/// Cards from the API (`playback-extras` → `end_cards`).
pub fn from_api(v: &Value) -> Vec<EndCard> {
    v.as_array().map(|a| a.iter().filter_map(|c| serde_json::from_value(c.clone()).ok()).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn sample() -> Value {
        json!({ "endscreen": { "endscreenRenderer": { "elements": [
            { "endscreenElementRenderer": { "style": "VIDEO", "image": { "thumbnails": [{ "url": "https://i.ytimg.com/a.jpg", "width": 120 }, { "url": "https://i.ytimg.com/b.jpg", "width": 480 }] },
                "left": 0.05, "top": 0.2, "width": 0.4, "aspectRatio": 1.7777, "startMs": "600000", "endMs": "620000",
                "title": { "simpleText": "Next one" }, "metadata": { "simpleText": "1.2M views" }, "endpoint": { "watchEndpoint": { "videoId": "abc123" } } } },
            { "endscreenElementRenderer": { "style": "CHANNEL", "isSubscribe": true, "image": { "thumbnails": [{ "url": "//yt3.ggpht.com/x", "width": 250 }] },
                "left": 0.8, "top": 0.6, "width": 0.15, "aspectRatio": 1, "startMs": "601000", "endMs": "620000",
                "title": { "simpleText": "Markiplier" }, "metadata": { "simpleText": "Hi.\nMore" }, "endpoint": { "browseEndpoint": { "browseId": "UC1" } } } },
            { "endscreenElementRenderer": { "style": "WEBSITE", "left": 0.5, "top": 0.1, "width": 0.2, "aspectRatio": 1, "startMs": "605000", "endMs": "615000",
                "title": { "runs": [{ "text": "Shop" }] }, "endpoint": { "urlEndpoint": { "url": "https://www.youtube.com/redirect?event=endscreen&q=https%3A%2F%2Fshop.example.com%2Fx%3Fa%3D1" } } } },
            { "endscreenElementRenderer": { "style": "VIDEO", "left": 0.1, "top": 0.1, "width": 0.0, "startMs": "1", "endMs": "2", "endpoint": { "watchEndpoint": { "videoId": "bad" } } } }
        ] } } })
    }

    #[test]
    fn parses_youtube_end_screens() {
        let c = parse_youtube(&sample());
        assert_eq!(c.len(), 3);
        assert_eq!((c[0].kind.as_str(), c[0].video_id.as_deref(), c[0].image.as_str(), c[0].start, c[0].end), ("video", Some("abc123"), "https://i.ytimg.com/b.jpg", 600.0, 620.0));
        assert_eq!((c[1].kind.as_str(), c[1].subtitle.as_str(), c[1].image.as_str()), ("subscribe", "Hi.", "https://yt3.ggpht.com/x"));
        assert_eq!(c[2].url, "https://shop.example.com/x?a=1");
        assert!(parse_youtube(&json!({})).is_empty());
    }

    #[test]
    fn finds_the_player_response_in_a_page() {
        let html = format!("<script>var ytInitialPlayerResponse = {};var meta = 1;</script>", sample());
        assert_eq!(parse_youtube(&player_response_from_html(&html).unwrap()).len(), 3);
        assert!(player_response_from_html("<html></html>").is_none());
    }

    #[test]
    fn shows_cards_in_their_window_and_after_the_end() {
        let c = parse_youtube(&sample());
        assert_eq!(visible(&c, 599.0, 620.0, false), Vec::<usize>::new());
        assert_eq!(visible(&c, 606.0, 620.0, false), vec![0, 1, 2]);
        assert_eq!(visible(&c, 616.0, 620.0, false), vec![0, 1]);
        // Re-encoded copy a second shorter: still up at the end.
        assert_eq!(visible(&c, 619.4, 619.5, true), vec![0, 1]);
        let back: Vec<EndCard> = from_api(&serde_json::to_value(&c).unwrap());
        assert_eq!(back, c);
    }
}
