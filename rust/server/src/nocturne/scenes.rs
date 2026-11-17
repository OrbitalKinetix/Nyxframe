//! Scene strip: scene changes read from a video's seek-preview sprite sheet
//! (`sprite.jpg`, a 10x10 grid of frames `interval` seconds apart), found
//! by `nyxframe_player::scenes` and kept beside it as `scenes.v2.json`.
//! Costs one small JPEG decode per video, once.

use nyxframe_player::scenes;
use serde_json::{Value, json};

pub const COLS: u32 = 10;
pub const ROWS: u32 = 10;

/// `[{ start, x, y, w, h }]` (tile rectangles on the sheet), or None while
/// the sprite isn't ready. `dir` is the video's extras folder.
pub fn load(dir: &str) -> Option<Value> {
    let cached = format!("{dir}/scenes.v2.json");
    let sheet = format!("{dir}/sprite.jpg");
    let sheet_time = std::fs::metadata(&sheet).ok()?.modified().ok()?;
    if let Ok(m) = std::fs::metadata(&cached) {
        if m.modified().ok().is_some_and(|t| t >= sheet_time) {
            if let Some(v) = std::fs::read(&cached).ok().and_then(|b| serde_json::from_slice::<Value>(&b).ok()) {
                return Some(v);
            }
        }
    }
    let meta = std::fs::read_to_string(format!("{dir}/sprite.meta")).ok()?;
    let mut it = meta.split_whitespace();
    let interval: f64 = it.next()?.parse().ok()?;
    let duration: f64 = it.next()?.parse().ok()?;
    let img = image::open(&sheet).ok()?.to_rgb8();
    let (tw, th) = (img.width() / COLS, img.height() / ROWS);
    if tw == 0 || th == 0 {
        return None;
    }
    let tiles = ((duration / interval).ceil() as u32).clamp(1, COLS * ROWS);
    let sigs: Vec<Vec<f32>> = (0..tiles)
        .map(|i| {
            let (x0, y0) = ((i % COLS) * tw, (i / COLS) * th);
            let mut px = Vec::with_capacity((tw * th * 3) as usize);
            for y in y0..y0 + th {
                for x in x0..x0 + tw {
                    px.extend_from_slice(&img.get_pixel(x, y).0);
                }
            }
            scenes::signature(&px, tw as usize, th as usize)
        })
        .collect();
    let found = scenes::detect(&sigs, interval, duration);
    let out = Value::Array(
        found
            .iter()
            .map(|s| {
                let t = s.tile as u32;
                json!({ "start": s.start, "x": (t % COLS) * tw, "y": (t / COLS) * th, "w": tw, "h": th })
            })
            .collect(),
    );
    let tmp = format!("{cached}.part");
    if std::fs::write(&tmp, out.to_string()).is_ok() {
        let _ = std::fs::rename(&tmp, &cached);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_sprite_sheet() {
        let dir = std::env::temp_dir().join(format!("nyx-scenes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        // 30 tiles of 16x9: 10 red, 10 blue, 10 green; 2 s apart.
        let mut img = image::RgbImage::new(16 * COLS, 9 * ROWS);
        for i in 0..30u32 {
            let c = match i / 10 {
                0 => [200, 30, 30],
                1 => [30, 30, 200],
                _ => [30, 200, 30],
            };
            for y in 0..9 {
                for x in 0..16 {
                    img.put_pixel((i % COLS) * 16 + x, (i / COLS) * 9 + y, image::Rgb(c));
                }
            }
        }
        img.save(dir.join("sprite.jpg")).unwrap();
        std::fs::write(dir.join("sprite.meta"), "2\n60.000\n").unwrap();
        let d = dir.to_string_lossy().to_string();
        let v = load(&d).unwrap();
        let starts: Vec<f64> = v.as_array().unwrap().iter().map(|s| s["start"].as_f64().unwrap()).collect();
        assert_eq!(starts, vec![0.0, 20.0, 40.0]);
        assert_eq!(v[1]["y"], 9);
        // Second read comes from scenes.json.
        assert!(dir.join("scenes.v2.json").exists());
        assert_eq!(load(&d).unwrap(), v);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
