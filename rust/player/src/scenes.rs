//! Scene strip: where a video's scenes change, found from the seek-preview
//! sprite sheet the server already makes (one small frame every few
//! seconds) — no extra pass over the video file.
//!
//! Each frame is summarised as a colour/brightness signature; a scene
//! starts where a frame differs from the one before far more than frames
//! usually do in that video.

/// Signature length: 16 bins (4 greys + 6 hues x 2 brightnesses) for each
/// third of the picture.
pub const SIGNATURE_LEN: usize = 48;
/// Shortest scene kept (seconds).
pub const MIN_SCENE_SECONDS: f64 = 4.0;
/// Most scenes listed.
pub const MAX_SCENES: usize = 16;
/// Smallest frame-to-frame jump that can be a cut (0..2 scale).
pub const MIN_JUMP: f32 = 0.35;

/// A frame's signature from its RGB pixels (`rgb` = 3 bytes per pixel):
/// a 16-bin hue/brightness histogram per third of the picture (top,
/// middle, bottom), normalised so the frame size doesn't matter.
pub fn signature(rgb: &[u8], width: usize, height: usize) -> Vec<f32> {
    let mut sig = vec![0f32; SIGNATURE_LEN];
    if width == 0 || height == 0 || rgb.len() < width * height * 3 {
        return sig;
    }
    let band_h = height.div_ceil(3);
    // Every other pixel is plenty for a 160px tile.
    for y in (0..height).step_by(2) {
        let band = (y / band_h).min(2);
        for x in (0..width).step_by(2) {
            let i = (y * width + x) * 3;
            let (r, g, b) = (rgb[i] as f32, rgb[i + 1] as f32, rgb[i + 2] as f32);
            let luma = 0.299 * r + 0.587 * g + 0.114 * b;
            let max = r.max(g).max(b);
            let min = r.min(g).min(b);
            let bin = if max - min < 28.0 {
                // Greys: 4 brightness steps.
                (luma / 64.0).min(3.0) as usize
            } else {
                // Colours: 6 hue sectors x 2 brightness steps.
                let hue = if max == r {
                    ((g - b) / (max - min)).rem_euclid(6.0)
                } else if max == g {
                    (b - r) / (max - min) + 2.0
                } else {
                    (r - g) / (max - min) + 4.0
                };
                4 + (hue.floor() as usize).min(5) * 2 + usize::from(luma >= 110.0)
            };
            sig[band * 16 + bin] += 1.0;
        }
    }
    for band in 0..3 {
        let total: f32 = sig[band * 16..band * 16 + 16].iter().sum();
        if total > 0.0 {
            for v in &mut sig[band * 16..band * 16 + 16] {
                *v /= total;
            }
        }
    }
    sig
}

/// How different two frames look: 0 (same) .. 2 (nothing in common).
pub fn distance(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(x, y)| (x - y).abs()).sum::<f32>() / 3.0
}

#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    /// Start time in seconds.
    pub start: f64,
    /// The sprite tile that shows it (its first frame after the cut).
    pub tile: usize,
}

/// Scene starts from per-tile signatures. Tile `i` shows time
/// `i * interval`. `duration` bounds the last tile.
///
/// Sprite frames are seconds apart, so neighbours always differ somewhat
/// (measured on the site: median jump 0.13–0.83). Rather than a statistical
/// cut-off, the biggest jumps above a floor win, aiming for a scene count
/// that grows with the video's length, spaced so scenes aren't bunched.
pub fn detect(signatures: &[Vec<f32>], interval: f64, duration: f64) -> Vec<Scene> {
    let n = signatures.len();
    if n == 0 || interval <= 0.0 {
        return Vec::new();
    }
    let mut scenes = vec![Scene { start: 0.0, tile: 0 }];
    if n < 3 {
        return scenes;
    }
    let diffs: Vec<f32> = (1..n).map(|i| distance(&signatures[i - 1], &signatures[i])).collect();
    let mut sorted = diffs.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    // Ignore the ordinary motion of this video (its 60th percentile).
    let floor = sorted[sorted.len() * 6 / 10].max(MIN_JUMP);
    let target = ((duration / 60.0).round() as usize + 3).clamp(4, MAX_SCENES);
    let min_len = MIN_SCENE_SECONDS.max(duration / (target as f64 * 2.0));
    let min_tiles = (min_len / interval).ceil().max(1.0) as usize;
    let mut candidates: Vec<(usize, f32)> = diffs.iter().enumerate().map(|(k, d)| (k + 1, *d)).filter(|(t, d)| *d >= floor && *t >= min_tiles && (*t as f64) * interval < duration - min_len * 0.5).collect();
    candidates.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal).then(a.0.cmp(&b.0)));
    let mut cuts: Vec<usize> = Vec::new();
    for (t, _) in candidates {
        if cuts.len() + 1 >= target {
            break;
        }
        if cuts.iter().all(|c| c.abs_diff(t) >= min_tiles) {
            cuts.push(t);
        }
    }
    cuts.sort_unstable();
    scenes.extend(cuts.into_iter().map(|tile| Scene { start: tile as f64 * interval, tile }));
    scenes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(r: u8, g: u8, b: u8) -> Vec<f32> {
        let px: Vec<u8> = std::iter::repeat_n([r, g, b], 16 * 9).flatten().collect();
        signature(&px, 16, 9)
    }

    #[test]
    fn signatures_tell_colours_apart() {
        let red = solid(220, 20, 20);
        let blue = solid(20, 20, 220);
        let dark = solid(10, 10, 10);
        assert!(distance(&red, &red) < 1e-6);
        assert!(distance(&red, &blue) > 1.5);
        assert!(distance(&red, &dark) > 1.5);
        assert!((red.iter().sum::<f32>() - 3.0).abs() < 1e-4);
    }

    #[test]
    fn finds_cuts_between_steady_shots() {
        let mut sigs = Vec::new();
        for _ in 0..10 {
            sigs.push(solid(200, 30, 30));
        }
        for _ in 0..10 {
            sigs.push(solid(30, 30, 200));
        }
        for _ in 0..10 {
            sigs.push(solid(30, 200, 30));
        }
        let s = detect(&sigs, 2.0, 60.0);
        assert_eq!(s, vec![Scene { start: 0.0, tile: 0 }, Scene { start: 20.0, tile: 10 }, Scene { start: 40.0, tile: 20 }]);
    }

    #[test]
    fn flicker_closer_than_the_minimum_is_one_cut() {
        let mut sigs = vec![solid(200, 30, 30); 10];
        sigs.push(solid(30, 30, 200));
        sigs.push(solid(30, 200, 30));
        sigs.extend(vec![solid(30, 200, 30); 10]);
        let s = detect(&sigs, 1.0, 22.0);
        assert_eq!(s.len(), 2, "{s:?}");
    }

    #[test]
    fn busy_footage_gets_spaced_scenes() {
        // 100 frames, every one different: the strongest jumps win, spaced out.
        let colours = [(200, 30, 30), (30, 30, 200), (30, 200, 30), (200, 200, 30), (30, 200, 200)];
        let sigs: Vec<Vec<f32>> = (0..100).map(|i| { let c = colours[(i * 7 + i / 3) % 5]; solid(c.0, c.1, c.2) }).collect();
        let s = detect(&sigs, 6.0, 600.0);
        assert!(s.len() >= 4 && s.len() <= MAX_SCENES, "{}", s.len());
        let min_gap = (600.0f64 / (s.len().max(13) as f64 * 2.0)).max(MIN_SCENE_SECONDS);
        assert!(s.windows(2).all(|w| w[1].start - w[0].start >= min_gap - 6.0), "{s:?}");
    }

    #[test]
    fn short_or_empty_inputs() {
        assert!(detect(&[], 1.0, 1.0).is_empty());
        assert_eq!(detect(&[solid(1, 2, 3)], 1.0, 1.0).len(), 1);
    }
}
