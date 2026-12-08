//! Auto chapters for videos whose uploader wrote none (and that have no
//! chapters from their YouTube source): boundaries where the transcript
//! changes topic (word-overlap valleys between the minute and a half
//! before and after each point), snapped to a sentence start and then to a
//! scene cut nearby; titles are each chapter's most distinctive words.
//! Silent videos fall back to scene cuts alone ("Part 2"...).
//!
//! Job `auto_chapters`: one video per pass, transcribed videos of 4+
//! minutes; a few ms of CPU each. The uploader can edit or remove them in
//! Studio (`PUT /api/media/:id/chapters`).

use crate::app::{AppRef, uid};
use crate::db::{J, P};
use crate::http::{R, Reply, Req};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};

const MIN_VIDEO: f64 = 240.0;
const MAX_CHAPTERS: usize = 12;
const WINDOW: f64 = 90.0;
const STEP: f64 = 15.0;

static STOP: &[&str] = &[
    "the", "and", "for", "are", "but", "not", "you", "all", "any", "can", "had", "her", "was", "one", "our", "out", "day", "get", "has", "him", "his", "how", "man", "new", "now",
    "old", "see", "two", "way", "who", "boy", "did", "its", "let", "put", "say", "she", "too", "use", "that", "with", "have", "this", "will", "your", "from", "they", "know",
    "want", "been", "good", "much", "some", "time", "very", "when", "come", "here", "just", "like", "long", "make", "many", "more", "only", "over", "such", "take", "than",
    "them", "well", "were", "what", "then", "there", "these", "thing", "things", "think", "about", "would", "could", "should", "their", "which", "really", "going", "gonna",
    "yeah", "okay", "right", "kind", "also", "because", "into", "even", "still", "where", "doing", "being", "those", "back", "something", "actually", "little", "pretty",
    "maybe", "look", "looks", "looking", "need", "said", "says", "every", "after", "before", "through", "other", "again", "yes", "got", "lot", "don", "didn", "doesn", "isn",
    "it's", "i'm", "that's", "you're", "we're", "they're", "there's", "what's", "let's", "can't", "won't", "don't", "didn't", "doesn't", "isn't", "here's", "gotta", "wanna",
    "uh", "um", "oh", "hey", "guys", "video", "videos", "today", "first", "next", "last", "thank", "thanks", "please", "subscribe", "channel", "watch", "watching",
];

fn words(text: &str) -> impl Iterator<Item = String> + '_ {
    text.split(|c: char| !(c.is_alphanumeric() || c == '\'')).map(|w| w.trim_matches('\'').to_lowercase()).filter(|w| w.chars().count() >= 3 && !w.chars().all(|c| c.is_ascii_digit()) && !STOP.contains(&w.as_str()))
}

fn bag(segs: &[(f64, f64, String)], from: f64, to: f64) -> HashMap<String, f64> {
    let mut m = HashMap::new();
    for (_, _, t) in segs.iter().filter(|(s, _, _)| *s >= from && *s < to) {
        for w in words(t) {
            *m.entry(w).or_insert(0.0) += 1.0;
        }
    }
    m
}

fn cosine(a: &HashMap<String, f64>, b: &HashMap<String, f64>) -> f64 {
    let dot: f64 = a.iter().filter_map(|(k, x)| b.get(k).map(|y| x * y)).sum();
    let (na, nb) = (a.values().map(|x| x * x).sum::<f64>().sqrt(), b.values().map(|x| x * x).sum::<f64>().sqrt());
    if na == 0.0 || nb == 0.0 { 0.0 } else { dot / (na * nb) }
}

fn title_case(w: &str) -> String {
    let mut c = w.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// Chapter starts and titles from transcript segments `(start, end, text)`
/// and scene cuts (seconds). Empty when the video is short or nothing
/// clear stands out (fewer than 3 chapters).
pub fn make(segs: &[(f64, f64, String)], cuts: &[f64], duration: f64) -> Vec<(f64, String)> {
    if duration < MIN_VIDEO {
        return Vec::new();
    }
    let min_len = (duration / 15.0).max(60.0);
    let spoken: usize = segs.iter().map(|s| words(&s.2).count()).sum();
    let mut bounds: Vec<f64> = Vec::new();
    if spoken >= 150 {
        let mut scores: Vec<(f64, f64)> = Vec::new();
        let mut t = min_len;
        while t <= duration - min_len {
            let (l, r) = (bag(segs, t - WINDOW, t), bag(segs, t, t + WINDOW));
            if l.values().sum::<f64>() >= 12.0 && r.values().sum::<f64>() >= 12.0 {
                scores.push((t, 1.0 - cosine(&l, &r)));
            }
            t += STEP;
        }
        if scores.len() >= 3 {
            let mean = scores.iter().map(|s| s.1).sum::<f64>() / scores.len() as f64;
            let sd = (scores.iter().map(|s| (s.1 - mean).powi(2)).sum::<f64>() / scores.len() as f64).sqrt();
            let floor = (mean + 0.5 * sd).max(0.6);
            // Local peaks above the floor, strongest first, spaced apart.
            let mut peaks: Vec<(f64, f64)> = (0..scores.len())
                .filter(|&i| scores[i].1 >= floor && (i == 0 || scores[i].1 >= scores[i - 1].1) && (i + 1 == scores.len() || scores[i].1 >= scores[i + 1].1))
                .map(|i| scores[i])
                .collect();
            peaks.sort_by(|a, b| b.1.total_cmp(&a.1));
            for (t, _) in peaks {
                if bounds.len() + 1 >= MAX_CHAPTERS {
                    break;
                }
                // Snap to the sentence starting nearest, then to a scene cut.
                let mut at = segs.iter().map(|s| s.0).filter(|s| (s - t).abs() <= 10.0).min_by(|a, b| (a - t).abs().total_cmp(&(b - t).abs())).unwrap_or(t);
                if let Some(c) = cuts.iter().copied().filter(|c| (c - at).abs() <= 8.0).min_by(|a, b| (a - at).abs().total_cmp(&(b - at).abs())) {
                    at = c;
                }
                if at >= min_len && at <= duration - min_len && bounds.iter().all(|b| (b - at).abs() >= min_len) {
                    bounds.push(at);
                }
            }
        }
    } else {
        // Hardly any speech: scene cuts, spaced like chapters.
        let mut last = 0.0;
        for &c in cuts {
            if c - last >= min_len && duration - c >= min_len && bounds.len() + 1 < MAX_CHAPTERS {
                bounds.push(c);
                last = c;
            }
        }
    }
    bounds.sort_by(f64::total_cmp);
    if bounds.len() < 2 {
        return Vec::new();
    }
    let mut starts = vec![0.0];
    starts.extend(bounds);
    // Titles: words frequent in this chapter and rare in the others.
    let bags: Vec<HashMap<String, f64>> = starts.iter().enumerate().map(|(i, s)| bag(segs, *s, starts.get(i + 1).copied().unwrap_or(duration + 1.0))).collect();
    let n = bags.len() as f64;
    let mut used: HashSet<String> = HashSet::new();
    starts
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let b = &bags[i];
            let mut scored: Vec<(&String, f64)> = b
                .iter()
                .filter(|(_, c)| **c >= 2.0)
                .map(|(w, c)| {
                    let df = bags.iter().filter(|o| o.contains_key(w)).count() as f64;
                    (w, c * (n / df).ln().max(0.05))
                })
                .collect();
            scored.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
            let picks: Vec<String> = scored.into_iter().map(|(w, _)| w.clone()).filter(|w| !used.contains(w)).take(2).collect();
            let title = match picks.as_slice() {
                [] if i == 0 => "Intro".to_string(),
                [] => format!("Part {}", i + 1),
                [a] => title_case(a),
                [a, b, ..] => format!("{} & {}", title_case(a), b),
            };
            used.extend(picks);
            ((*s * 10.0).round() / 10.0, title)
        })
        .collect()
}

/// Playback extras: the stored chapters (auto or edited), or empty.
pub async fn load(app: &crate::app::App, id: i64) -> Vec<Value> {
    app.db.opt("SELECT chapters FROM media_chapters WHERE media_id=$1", &[id.into()]).await.and_then(|r| r["chapters"].as_array().cloned()).unwrap_or_default()
}

/// Job `auto_chapters`: one transcribed video of 4+ minutes per pass.
pub async fn sweep(app: AppRef) -> Option<Value> {
    if !app.db.table_exists("media_chapters").await || crate::jobs::io_stalled() {
        return None;
    }
    let row = app
        .db
        .opt(
            "SELECT m.id, m.user_id, m.storage_path, m.mime_type, m.original_filename, m.file_size, m.media_kind, m.updated_at, m.created_at, m.content_sha256, m.video_codecs, \
             m.description, COALESCE(m.duration_seconds, a.duration) AS duration, t.segments FROM media_items m JOIN media_transcripts t ON t.media_id=m.id AND t.status IN ('done', 'too_long') \
             LEFT JOIN media_audio a ON a.media_id=m.id LEFT JOIN media_chapters c ON c.media_id=m.id \
             WHERE m.media_kind='video' AND m.deleted_at IS NULL AND c.media_id IS NULL AND COALESCE(m.duration_seconds, a.duration) >= $1 ORDER BY m.id DESC LIMIT 1",
            &[MIN_VIDEO.into()],
        )
        .await?;
    let id = row.i("id")?;
    let duration = row.f("duration").unwrap_or(0.0);
    // The uploader's (or YouTube's) chapters win: nothing to make.
    let own = crate::external_comments::chapters(&app, id, &row.s("description").unwrap_or_default()).await;
    let (chapters, source) = if own.len() > 1 {
        (Vec::new(), "none")
    } else {
        let segs: Vec<(f64, f64, String)> = row["segments"].as_array().into_iter().flatten().filter_map(|s| Some((s.f("start")?, s.f("end")?, s.s("text")?))).collect();
        let dir = crate::extras::sprite_dir(&app, id, &row);
        let cuts: Vec<f64> = tokio::task::spawn_blocking(move || crate::nocturne::scenes::load(&dir)).await.ok().flatten().and_then(|v| v.as_array().cloned()).unwrap_or_default().iter().filter_map(|c| c.f("start")).collect();
        let made = tokio::task::spawn_blocking(move || make(&segs, &cuts, duration)).await.unwrap_or_default();
        let src = if made.is_empty() { "none" } else { "auto" };
        (made, src)
    };
    let list: Vec<Value> = chapters.iter().map(|(s, t)| json!({ "start": s, "title": t })).collect();
    let _ = app
        .db
        .exec("INSERT INTO media_chapters (media_id, chapters, source) VALUES ($1, $2, $3) ON CONFLICT (media_id) DO NOTHING", &[id.into(), P::Json(Value::Array(list.clone())), source.into()])
        .await;
    Some(json!({ "media_id": id, "chapters": list.len() }))
}

/// GET /api/media/{media_id}/chapters -> `{ chapters, source }` (the stored ones; Studio).
pub async fn get(req: Req) -> R<Reply> {
    let id = super::media_id(&req)?;
    crate::serve::hls_access(&req, id).await?;
    let r = req.app.db.opt("SELECT chapters, source FROM media_chapters WHERE media_id=$1", &[id.into()]).await;
    Ok(Reply::ok(json!({ "chapters": r.as_ref().map(|r| r["chapters"].clone()).unwrap_or(json!([])), "source": r.and_then(|r| r.s("source")) })).header("Cache-Control", "private, no-store"))
}

/// PUT /api/media/{media_id}/chapters `{ chapters: [{start, title}] }`
/// (the uploader; an empty list removes the auto chapters).
pub async fn edit(req: Req) -> R<Reply> {
    let user = req.current_user().await?;
    let id = super::media_id(&req)?;
    let owner = req.app.db.opt("SELECT user_id FROM media_items WHERE id=$1 AND deleted_at IS NULL", &[id.into()]).await.and_then(|r| r.i("user_id"));
    if owner != Some(uid(&user)) && !crate::app::is_site_owner(&user) {
        return Err(Reply::err(403, "Only the uploader can change chapters."));
    }
    let mut list: Vec<(f64, String)> = req
        .json
        .get("chapters")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| Some((c.f("start").filter(|s| s.is_finite() && *s >= 0.0)?, crate::util::cut(c.s("title")?.trim(), 80))))
        .filter(|(_, t)| !t.is_empty())
        .take(60)
        .collect();
    list.sort_by(|a, b| a.0.total_cmp(&b.0));
    list.dedup_by(|a, b| (a.0 - b.0).abs() < 1.0);
    if !list.is_empty() && list[0].0 > 0.0 {
        list.insert(0, (0.0, "Intro".into()));
    }
    let v: Vec<Value> = list.iter().map(|(s, t)| json!({ "start": s, "title": t })).collect();
    req.app
        .db
        .exec(
            "INSERT INTO media_chapters (media_id, chapters, source) VALUES ($1, $2, 'edited') ON CONFLICT (media_id) DO UPDATE SET chapters=EXCLUDED.chapters, source='edited', created_at=now()",
            &[id.into(), P::Json(Value::Array(v.clone()))],
        )
        .await
        .map_err(|e| Reply::err(500, e))?;
    Ok(Reply::ok(json!({ "chapters": v })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn talk(from: f64, to: f64, words: &str) -> Vec<(f64, f64, String)> {
        let mut out = Vec::new();
        let mut t = from;
        while t < to {
            out.push((t, t + 5.0, words.to_string()));
            t += 5.0;
        }
        out
    }

    #[test]
    fn splits_where_the_topic_changes() {
        let mut segs = talk(0.0, 300.0, "engine pistons engine oil pistons cylinder engine timing");
        segs.extend(talk(300.0, 600.0, "wiring battery wiring fuse relay battery alternator wiring"));
        segs.extend(talk(600.0, 900.0, "paint primer sanding paint clearcoat primer polish paint"));
        let ch = make(&segs, &[302.0, 597.0], 900.0);
        assert_eq!(ch.len(), 3, "{ch:?}");
        assert_eq!(ch[0].0, 0.0);
        assert!((ch[1].0 - 300.0).abs() <= 8.0 && (ch[2].0 - 600.0).abs() <= 8.0, "{ch:?}");
        assert!(ch[0].1.starts_with("Engine"), "{ch:?}");
        assert!(ch[1].1.starts_with("Wiring"), "{ch:?}");
        assert!(ch[2].1.starts_with("Paint"), "{ch:?}");
    }

    #[test]
    fn short_or_flat_videos_get_none() {
        assert!(make(&talk(0.0, 200.0, "a b c"), &[], 200.0).is_empty());
        let same = talk(0.0, 900.0, "engine pistons engine oil pistons cylinder engine timing");
        assert!(make(&same, &[], 900.0).len() < 3);
    }

    #[test]
    fn silent_videos_use_scene_cuts() {
        let ch = make(&[], &[10.0, 130.0, 135.0, 400.0, 700.0], 900.0);
        assert_eq!(ch.iter().map(|c| c.0).collect::<Vec<_>>(), vec![0.0, 130.0, 400.0, 700.0]);
        assert_eq!(ch[1].1, "Part 2");
    }
}
