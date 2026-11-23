//! Colour palettes: the handful of colours a picture (or a video's poster)
//! is made of, worked out once from its cached thumbnail and kept in
//! `media_items.palette` as `#rrggbb:share` pairs (`#1b1530:41,#c04870:22`).
//! The post page shows them as a strip; a swatch searches by that colour.
//!
//! k-means in OKLab (a perceptual colour space, so "close" means "looks
//! close"), seeded by farthest-point picks so the result is stable.

use crate::app::{App, AppRef};
use crate::db::J;
use serde_json::{Value, json};
use std::time::Duration;

/// Most colours kept.
pub const MAX_COLOURS: usize = 6;
/// A colour must cover this share of the picture to be listed.
const MIN_SHARE: f64 = 0.03;
/// Colours closer than this (OKLab distance) are merged.
const MERGE_DIST: f64 = 0.045;
const SAMPLE_EDGE: u32 = 64;

type Lab = [f64; 3];

fn to_linear(c: u8) -> f64 {
    let c = c as f64 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

fn to_srgb(c: f64) -> u8 {
    let c = c.clamp(0.0, 1.0);
    let v = if c <= 0.0031308 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
    (v * 255.0).round().clamp(0.0, 255.0) as u8
}

pub fn oklab(r: u8, g: u8, b: u8) -> Lab {
    let (r, g, b) = (to_linear(r), to_linear(g), to_linear(b));
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    [0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s, 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s, 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s]
}

pub fn rgb(lab: Lab) -> [u8; 3] {
    let l = (lab[0] + 0.3963377774 * lab[1] + 0.2158037573 * lab[2]).powi(3);
    let m = (lab[0] - 0.1055613458 * lab[1] - 0.0638541728 * lab[2]).powi(3);
    let s = (lab[0] - 0.0894841775 * lab[1] - 1.2914855480 * lab[2]).powi(3);
    [
        to_srgb(4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s),
        to_srgb(-1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s),
        to_srgb(-0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s),
    ]
}

fn dist2(a: &Lab, b: &Lab) -> f64 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

/// The palette of RGB pixels (3 bytes each): `(hex, share 0..1)`, biggest first.
pub fn palette(pixels: &[u8]) -> Vec<(String, f64)> {
    let pts: Vec<Lab> = pixels.chunks_exact(3).map(|p| oklab(p[0], p[1], p[2])).collect();
    if pts.is_empty() {
        return Vec::new();
    }
    let k = MAX_COLOURS.min(pts.len());
    // Farthest-point seeds, starting from the mean colour.
    let mean = {
        let mut m = [0.0; 3];
        for p in &pts {
            for i in 0..3 {
                m[i] += p[i];
            }
        }
        m.map(|v| v / pts.len() as f64)
    };
    let mut centres: Vec<Lab> = vec![*pts.iter().min_by(|a, b| dist2(a, &mean).partial_cmp(&dist2(b, &mean)).unwrap_or(std::cmp::Ordering::Equal)).unwrap()];
    while centres.len() < k {
        let far = pts.iter().max_by(|a, b| {
            let da = centres.iter().map(|c| dist2(a, c)).fold(f64::MAX, f64::min);
            let db = centres.iter().map(|c| dist2(b, c)).fold(f64::MAX, f64::min);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        });
        match far {
            Some(p) if centres.iter().all(|c| dist2(p, c) > 1e-9) => centres.push(*p),
            _ => break,
        }
    }
    let mut assign = vec![0usize; pts.len()];
    for _ in 0..12 {
        let mut moved = false;
        for (i, p) in pts.iter().enumerate() {
            let best = (0..centres.len()).min_by(|&a, &b| dist2(p, &centres[a]).partial_cmp(&dist2(p, &centres[b])).unwrap_or(std::cmp::Ordering::Equal)).unwrap_or(0);
            if assign[i] != best {
                assign[i] = best;
                moved = true;
            }
        }
        let mut sums = vec![([0.0; 3], 0usize); centres.len()];
        for (i, p) in pts.iter().enumerate() {
            let s = &mut sums[assign[i]];
            for c in 0..3 {
                s.0[c] += p[c];
            }
            s.1 += 1;
        }
        for (c, (sum, n)) in centres.iter_mut().zip(&sums) {
            if *n > 0 {
                *c = sum.map(|v| v / *n as f64);
            }
        }
        if !moved {
            break;
        }
    }
    let mut clusters: Vec<(Lab, usize)> = centres.iter().enumerate().map(|(i, c)| (*c, assign.iter().filter(|a| **a == i).count())).filter(|c| c.1 > 0).collect();
    clusters.sort_by(|a, b| b.1.cmp(&a.1));
    // Merge near-identical colours into the bigger one.
    let mut merged: Vec<(Lab, usize)> = Vec::new();
    for (c, n) in clusters {
        match merged.iter_mut().find(|(m, _)| dist2(m, &c).sqrt() < MERGE_DIST) {
            Some(m) => m.1 += n,
            None => merged.push((c, n)),
        }
    }
    merged.sort_by(|a, b| b.1.cmp(&a.1));
    let total = pts.len() as f64;
    merged
        .into_iter()
        .map(|(c, n)| {
            let [r, g, b] = rgb(c);
            (format!("#{r:02x}{g:02x}{b:02x}"), n as f64 / total)
        })
        .filter(|(_, s)| *s >= MIN_SHARE)
        .take(MAX_COLOURS)
        .collect()
}

/// The stored form: `#rrggbb:pct,...`.
pub fn encode(p: &[(String, f64)]) -> String {
    p.iter().map(|(h, s)| format!("{h}:{}", (s * 100.0).round() as i64)).collect::<Vec<_>>().join(",")
}

/// Parsed stored palette: `[(hex, percent)]`.
pub fn decode(s: &str) -> Vec<(String, i64)> {
    s.split(',')
        .filter_map(|p| {
            let (h, pct) = p.split_once(':').unwrap_or((p, "0"));
            let h = h.trim();
            (h.len() == 7 && h.starts_with('#') && h[1..].chars().all(|c| c.is_ascii_hexdigit())).then(|| (h.to_lowercase(), pct.trim().parse().unwrap_or(0)))
        })
        .collect()
}

/// Palette of an image file (decoded and shrunk first).
pub fn from_file(path: &str) -> Option<Vec<(String, f64)>> {
    let bytes = std::fs::read(path).ok()?;
    let img = image::load_from_memory(&bytes).ok()?;
    let small = img.thumbnail(SAMPLE_EDGE, SAMPLE_EDGE).to_rgb8();
    let p = palette(small.as_raw());
    (!p.is_empty()).then_some(p)
}

pub(crate) fn thumb_candidates(app: &App, id: i64, kind: &str) -> Vec<String> {
    let up = &app.settings.uploads_dir;
    if kind == "video" {
        let sh = crate::video::shard(id);
        ["640", "520", "master", "1280"].iter().map(|w| format!("{up}/_thumb_cache/{sh}/{id}_{w}.webp")).collect()
    } else {
        [640, 520, 1280, 320].iter().map(|w| crate::serve::image_thumb_path(app, id, *w)).collect()
    }
}

/// One pass: palettes for posts that don't have one yet (job, every 15 min).
pub async fn sweep(app: AppRef) -> Option<Value> {
    let rows = app.db.all("SELECT id, media_kind FROM media_items WHERE palette IS NULL AND deleted_at IS NULL AND media_kind IN ('image', 'video') ORDER BY id DESC LIMIT 300", &[]).await;
    let (mut done, mut missing) = (0, 0);
    for r in rows {
        let id = r.i("id").unwrap_or(0);
        let paths = thumb_candidates(&app, id, &r.s("media_kind").unwrap_or_default());
        let p = tokio::task::spawn_blocking(move || paths.iter().find(|p| std::path::Path::new(p).is_file()).and_then(|p| from_file(p))).await.ok().flatten();
        let value = match p {
            Some(p) => {
                done += 1;
                encode(&p)
            }
            None => {
                missing += 1;
                String::new()
            }
        };
        let _ = app.db.exec("UPDATE media_items SET palette=$1 WHERE id=$2", &[value.into(), id.into()]).await;
        tokio::time::sleep(Duration::from_millis(40)).await;
    }
    (done + missing > 0).then(|| json!({ "palettes": done, "no_thumbnail": missing }))
}

/// GET /api/media/:id/palette -> `{ palette: [{ hex, percent }] }` (the apps).
pub async fn api(req: crate::http::Req) -> crate::http::R<crate::http::Reply> {
    let id = req.pi("media_id").ok_or_else(|| crate::http::Reply::err(404, "Media not found."))?;
    let viewer = req.viewer().await;
    let item = crate::media::fetch_by_id(&req, id, viewer).await;
    crate::media::ensure_visible(&req, item.as_ref(), viewer).await?;
    let raw = req.app.db.opt("SELECT palette FROM media_items WHERE id=$1", &[id.into()]).await.and_then(|r| r.s("palette")).unwrap_or_default();
    let list: Vec<Value> = decode(&raw).into_iter().map(|(hex, pct)| json!({ "hex": hex, "percent": pct })).collect();
    Ok(crate::http::Reply::ok(json!({ "palette": list })).header("Cache-Control", "private, max-age=600"))
}

/// Clears a post's palette so the next pass reads its new thumbnail.
pub async fn forget(app: &App, id: i64) {
    let _ = app.db.exec("UPDATE media_items SET palette=NULL WHERE id=$1", &[id.into()]).await;
    // Same for its search-by-meaning embedding.
    crate::localai::forget_embedding(app, id).await;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oklab_round_trips() {
        for c in [[0u8, 0, 0], [255, 255, 255], [200, 30, 90], [12, 140, 220]] {
            let back = rgb(oklab(c[0], c[1], c[2]));
            for i in 0..3 {
                assert!((back[i] as i32 - c[i] as i32).abs() <= 1, "{c:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn finds_the_colours_by_share() {
        let mut px = Vec::new();
        for _ in 0..600 {
            px.extend_from_slice(&[20, 18, 48]); // night blue 60%
        }
        for _ in 0..300 {
            px.extend_from_slice(&[230, 80, 120]); // pink 30%
        }
        for _ in 0..90 {
            px.extend_from_slice(&[250, 240, 200]); // cream 9%
        }
        for _ in 0..10 {
            px.extend_from_slice(&[0, 255, 0]); // 1%: dropped
        }
        let p = palette(&px);
        assert_eq!(p.len(), 3, "{p:?}");
        assert_eq!(p[0].0, "#141230");
        assert!((p[0].1 - 0.6).abs() < 0.02);
        assert_eq!(p[1].0, "#e65078");
        assert_eq!(p[2].0, "#faf0c8");
    }

    #[test]
    fn near_shades_merge() {
        let mut px = Vec::new();
        for i in 0..500 {
            px.extend_from_slice(&[100 + (i % 3) as u8, 100, 100]);
        }
        assert_eq!(palette(&px).len(), 1);
    }

    #[test]
    fn stored_form() {
        let s = encode(&[("#141230".into(), 0.604), ("#e65078".into(), 0.3)]);
        assert_eq!(s, "#141230:60,#e65078:30");
        assert_eq!(decode(&s), vec![("#141230".to_string(), 60), ("#e65078".to_string(), 30)]);
        assert!(decode("").is_empty());
        assert_eq!(decode("#zzzzzz:4,#ABCDEF").len(), 1);
    }
}
