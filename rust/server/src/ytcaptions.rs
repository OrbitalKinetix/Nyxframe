//! YouTube's own captions for videos imported from YouTube, so Whisper only
//! runs for videos YouTube has no captions for.
//!
//! One `yt-dlp -J` run (idle CPU/disk class, see `crate::ytdlp::command`)
//! lists the tracks; the chosen WebVTT is fetched straight from the URL it
//! gives. Pick order: captions someone wrote, in the video's own language,
//! then English, then any; else YouTube's speech recognition in the
//! original language (`<lang>-orig`). For a video in another language,
//! YouTube's English translation (or written English captions) is kept as
//! the translated track too, so Whisper doesn't translate it either.
//!
//! YouTube's automatic captions "roll": each cue repeats the line before
//! and carries word timings (`<00:00:01.079><c> word</c>`), with 10 ms
//! cues in between. `clean_vtt` turns that into one cue per line.

use nyxframe_ml::whisper::Segment;
use serde_json::Value;
use std::time::Duration;

/// Where the captions came from (saved as `captions.src` and as the
/// transcript's model).
pub const SRC_WRITTEN: &str = "youtube";
pub const SRC_AUTO: &str = "youtube-auto";

/// Caption files are text; anything bigger isn't one.
const MAX_VTT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct Track {
    /// yt-dlp's key ("en", "ja", "en-orig", "pt-BR").
    pub key: String,
    /// YouTube's speech recognition (or its machine translation).
    pub auto: bool,
    pub url: String,
}

impl Track {
    /// Language code without region or "-orig" ("en-US" -> "en").
    pub fn language(&self) -> String {
        base(&self.key)
    }
}

#[derive(Debug)]
pub struct Captions {
    pub segments: Vec<Segment>,
    pub language: String,
    pub auto: bool,
    /// English captions for a video in another language.
    pub english: Option<Vec<Segment>>,
}

fn base(code: &str) -> String {
    code.trim_end_matches("-orig").split(['-', '_']).next().unwrap_or("").to_ascii_lowercase()
}

fn vtt_url(list: &Value) -> Option<String> {
    list.as_array()?.iter().find(|f| f["ext"] == "vtt").and_then(|f| f["url"].as_str()).filter(|u| u.starts_with("https://")).map(str::to_string)
}

fn tracks(map: &Value, auto: bool) -> Vec<Track> {
    let mut v: Vec<Track> = map
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| !k.starts_with("live_chat"))
        .filter_map(|(k, list)| vtt_url(list).map(|url| Track { key: k.clone(), auto, url }))
        .collect();
    v.sort_by(|a, b| a.key.cmp(&b.key));
    v
}

/// The captions track to use and, for a video not in English, an English
/// one. `None` when YouTube has no captions for the video.
pub fn pick(info: &Value) -> Option<(Track, Option<Track>)> {
    let written = tracks(&info["subtitles"], false);
    let auto = tracks(&info["automatic_captions"], true);
    let lang = info["language"].as_str().map(base).filter(|l| !l.is_empty());
    let in_lang = |t: &&Track| lang.as_deref().is_some_and(|l| t.language() == l);
    let main = written
        .iter()
        .find(in_lang)
        .or_else(|| written.iter().find(|t| t.language() == "en"))
        .or(written.first())
        .or_else(|| auto.iter().find(|t| t.key.ends_with("-orig") && in_lang(t)))
        .or_else(|| auto.iter().find(|t| t.key.ends_with("-orig")))
        .or_else(|| lang.as_deref().and_then(|l| auto.iter().find(|t| t.key == l)))
        .or_else(|| auto.iter().find(|t| t.key == "en"))?
        .clone();
    let english = (main.language() != "en")
        .then(|| written.iter().find(|t| t.language() == "en").or_else(|| auto.iter().find(|t| t.key == "en")).cloned())
        .flatten();
    Some((main, english))
}

fn secs(t: &str) -> Option<f64> {
    let t = t.trim().replace(',', ".");
    let parts: Vec<&str> = t.split(':').collect();
    let (h, m, s) = match parts.as_slice() {
        [h, m, s] => (h.parse::<f64>().ok()?, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        [m, s] => (0.0, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        _ => return None,
    };
    Some(h * 3600.0 + m * 60.0 + s)
}

/// Text without tags (`<c>`, `<i>`, word timings) and HTML entities.
fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_tag = false;
    for ch in line.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    let out = out.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&");
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn timed(line: &str) -> bool {
    line.contains("<c>") || line.contains("</c>") || (line.contains("<0") && line.contains('>'))
}

/// One cue per caption line from YouTube's WebVTT (rolling automatic
/// captions or written ones).
pub fn clean_vtt(text: &str) -> Vec<Segment> {
    // (start, end, lines)
    let mut cues: Vec<(f64, f64, Vec<String>)> = Vec::new();
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let Some((a, b)) = l.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (secs(a), secs(b.split_whitespace().next().unwrap_or(""))) else { continue };
        let mut body = Vec::new();
        while let Some(t) = lines.peek() {
            if t.trim().is_empty() {
                break;
            }
            body.push(t.to_string());
            lines.next();
        }
        cues.push((start, end, body));
    }
    let rolling = cues.iter().any(|(_, _, b)| b.iter().any(|l| timed(l)));
    let mut out: Vec<Segment> = Vec::new();
    for (start, end, body) in cues {
        let text = if rolling {
            // The line with word timings is the new one; the rest repeat.
            match body.iter().find(|l| timed(l)) {
                Some(l) => plain(l),
                None => continue,
            }
        } else {
            let mut ls: Vec<String> = body.iter().map(|l| plain(l)).filter(|l| !l.is_empty()).collect();
            // Two-line rolling captions without word timings: drop the
            // line the previous cue already showed.
            if ls.len() > 1 && out.last().is_some_and(|p| p.text.ends_with(&ls[0])) {
                ls.remove(0);
            }
            ls.join(" ")
        };
        if text.is_empty() || end <= start {
            continue;
        }
        match out.last_mut() {
            Some(p) if p.text == text && start - p.end < 0.05 => p.end = end.max(p.end),
            _ => out.push(Segment { start, end, text }),
        }
    }
    out
}

async fn download_vtt(client: &reqwest::Client, url: &str) -> Result<Vec<Segment>, String> {
    let resp = client.get(url).timeout(Duration::from_secs(60)).send().await.map_err(|e| format!("captions download: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("captions download: HTTP {}", resp.status().as_u16()));
    }
    let body = resp.bytes().await.map_err(|e| format!("captions download: {e}"))?;
    if body.len() > MAX_VTT_BYTES {
        return Err("captions file too large".into());
    }
    Ok(clean_vtt(&String::from_utf8_lossy(&body)))
}

/// yt-dlp's details for one video (no download, idle CPU class). Signed in
/// (the site's cookies) only when YouTube refuses without.
async fn info(video_id: &str) -> Result<Value, String> {
    let mut last = String::new();
    for signed_in in [false, true] {
        let cookies = if signed_in { crate::ytdlp::private_copy("cc").await } else { None };
        if signed_in && cookies.is_none() {
            break;
        }
        let mut c = crate::ytdlp::command(crate::ytdlp::Load::Background);
        // Captions don't need a playable format, so a video with none still
        // answers; but see `blocked` for when that hides YouTube's bot check.
        // Signed in with yt-dlp's default clients (the TV client can answer
        // "DRM protected" for videos the web player plays).
        c.args(["-J", "--skip-download", "--no-warnings", "--no-playlist", "--ignore-no-formats-error", "--socket-timeout", "20"]);
        if let Some(p) = &cookies {
            c.arg("--cookies").arg(p);
        }
        c.arg("--").arg(video_id).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
        let out = match c.spawn() {
            Ok(child) => tokio::time::timeout(Duration::from_secs(120), child.wait_with_output()).await,
            Err(e) => Ok(Err(e)),
        };
        if let Some(p) = cookies {
            let _ = tokio::fs::remove_file(p).await;
        }
        let out = out.map_err(|_| "yt-dlp timed out".to_string())?.map_err(|e| format!("yt-dlp could not start: {e}"))?;
        if out.status.success() {
            let v: Value = serde_json::from_slice(&out.stdout).map_err(|e| format!("bad yt-dlp output: {e}"))?;
            if !blocked(&v) {
                return Ok(v);
            }
            // The player was refused: try signed in, else try again later.
            last = "YouTube sent no player details (bot check); not a bot".into();
            continue;
        }
        let err = String::from_utf8_lossy(&out.stderr);
        last = err.lines().rev().find(|l| l.contains("ERROR")).unwrap_or("yt-dlp failed").trim().chars().take(300).collect();
        if !crate::ytdlp::needs_account(&last) {
            break;
        }
    }
    Err(last)
}

/// An answer with neither formats nor any caption track: YouTube refused
/// the player (its bot check), so it says nothing about captions. A video
/// that really has no captions still lists its formats.
pub fn blocked(info: &Value) -> bool {
    let empty = |k: &str| info[k].as_object().is_none_or(|m| m.is_empty()) && info[k].as_array().is_none_or(|a| a.is_empty());
    empty("formats") && empty("subtitles") && empty("automatic_captions")
}

/// YouTube's captions for a video: `Ok(None)` when it has none (Whisper's
/// turn), `Err` when YouTube couldn't be asked (try again later).
pub async fn fetch(client: &reqwest::Client, video_id: &str) -> Result<Option<Captions>, String> {
    let info = info(video_id).await?;
    let Some((main, english)) = pick(&info) else { return Ok(None) };
    let segments = download_vtt(client, &main.url).await?;
    if segments.is_empty() {
        return Ok(None);
    }
    let english = match english {
        Some(t) => download_vtt(client, &t.url).await.ok().filter(|s| !s.is_empty()),
        None => None,
    };
    Ok(Some(Captions { segments, language: main.language(), auto: main.auto, english }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn t(url: &str) -> Value {
        json!([{ "ext": "json3", "url": "https://x/j" }, { "ext": "vtt", "url": url }])
    }

    #[test]
    fn written_captions_in_the_videos_language_come_first() {
        let info = json!({
            "language": "ja",
            "subtitles": { "en": t("https://w/en"), "ja": t("https://w/ja"), "live_chat": t("https://w/chat") },
            "automatic_captions": { "ja-orig": t("https://a/ja"), "en": t("https://a/en") },
        });
        let (main, en) = pick(&info).unwrap();
        assert_eq!((main.key.as_str(), main.auto), ("ja", false));
        // English: the written track beats YouTube's machine translation.
        assert_eq!(en.unwrap().url, "https://w/en");
    }

    #[test]
    fn speech_recognition_in_the_original_language_when_nobody_wrote_any() {
        let info = json!({ "language": "en-US", "subtitles": {}, "automatic_captions": { "de": t("https://a/de"), "en": t("https://a/en"), "en-orig": t("https://a/orig") } });
        let (main, en) = pick(&info).unwrap();
        assert_eq!((main.key.as_str(), main.auto, main.language()), ("en-orig", true, "en".to_string()));
        assert!(en.is_none(), "an English video needs no translation");
        let none = json!({ "language": "en", "subtitles": {}, "automatic_captions": {} });
        assert!(pick(&none).is_none());
        // Tracks without a WebVTT link don't count.
        let json3_only = json!({ "subtitles": { "en": [{ "ext": "json3", "url": "https://x" }] } });
        assert!(pick(&json3_only).is_none());
    }

    #[test]
    fn rolling_auto_captions_become_one_cue_per_line() {
        let vtt = "WEBVTT\nKind: captions\nLanguage: en\n\n\
00:00:00.420 --> 00:00:00.630 align:start position:0%\n \n[Music]\n\n\
00:00:00.630 --> 00:00:00.640 align:start position:0%\n[Music]\n \n\n\
00:00:00.640 --> 00:00:02.470 align:start position:0%\n[Music]\nI<00:00:00.799><c> already</c><00:00:01.079><c> loaded</c>\n\n\
00:00:02.470 --> 00:00:02.480 align:start position:0%\nI already loaded\n \n\n\
00:00:02.480 --> 00:00:04.150 align:start position:0%\nI already loaded\nthe<00:00:02.600><c> wrong</c><c> game &amp; more</c>\n";
        let s = clean_vtt(vtt);
        let texts: Vec<&str> = s.iter().map(|c| c.text.as_str()).collect();
        assert_eq!(texts, vec!["I already loaded", "the wrong game & more"]);
        assert!((s[0].start - 0.64).abs() < 1e-9 && (s[1].end - 4.15).abs() < 1e-9);
    }

    #[test]
    fn written_captions_keep_their_lines() {
        let vtt = "WEBVTT\n\n1\n00:00:01.000 --> 00:00:03.000\n<i>Hello</i> there,\nfriend.\n\n2\n00:00:03.000 --> 00:00:04,500\nBye.\n";
        let s = clean_vtt(vtt);
        assert_eq!(s.len(), 2);
        assert_eq!(s[0].text, "Hello there, friend.");
        assert!((s[1].end - 4.5).abs() < 1e-9);
    }

    #[test]
    fn an_answer_without_formats_or_captions_counts_as_blocked() {
        assert!(blocked(&json!({ "id": "x", "formats": [], "subtitles": {}, "automatic_captions": {} })));
        assert!(blocked(&json!({ "id": "x" })));
        assert!(!blocked(&json!({ "formats": [{ "format_id": "18" }], "automatic_captions": {} })), "no captions, but a real answer");
        assert!(!blocked(&json!({ "formats": [], "automatic_captions": { "en": t("https://a/en") } })));
    }
}
