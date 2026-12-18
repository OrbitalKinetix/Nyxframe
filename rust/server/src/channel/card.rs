//! The channel's share card: the picture link previews show (1200 x 630):
//! the channel colour as a gradient, the avatar in a circle and a QR code to
//! the channel. Drawn with the `image` crate (no text: the preview's title and
//! description come from the page's meta tags), kept in memory (64 cards at
//! most, about 40 KB each) and cached by browsers and link unfurlers for a day.

use crate::db::J;
use crate::http::{R, Reply, Req};
use image::{ImageBuffer, Rgba, RgbaImage, imageops};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

const W: u32 = 1200;
const H: u32 = 630;
const KEEP: usize = 64;

static CACHE: LazyLock<Mutex<HashMap<String, (Instant, Vec<u8>)>>> = LazyLock::new(Default::default);

fn hex(c: &str) -> Option<[u8; 3]> {
    let c = c.trim().trim_start_matches('#');
    (c.len() == 6).then(|| {
        let p = |i: usize| u8::from_str_radix(&c[i..i + 2], 16).unwrap_or(0);
        [p(0), p(2), p(4)]
    })
}

/// Draws the card. `avatar`: encoded image bytes, if any.
pub fn draw(color: [u8; 3], avatar: Option<&[u8]>, qr_text: &str) -> Option<Vec<u8>> {
    let dark = [10u8, 9, 20];
    let mut img: RgbaImage = ImageBuffer::from_fn(W, H, |x, y| {
        // Diagonal blend from the channel colour (top left) into the night.
        let t = ((x as f32 / W as f32) * 0.6 + (y as f32 / H as f32) * 0.4).clamp(0.0, 1.0);
        let mix = |a: u8, b: u8| (a as f32 * (1.0 - t) + b as f32 * t) as u8;
        Rgba([mix(color[0], dark[0]), mix(color[1], dark[1]), mix(color[2], dark[2]), 255])
    });
    // Avatar: a 300 px circle with a light ring.
    let (cx, cy, r) = (300i64, 315i64, 150i64);
    for y in (cy - r - 8)..(cy + r + 8) {
        for x in (cx - r - 8)..(cx + r + 8) {
            let d2 = (x - cx).pow(2) + (y - cy).pow(2);
            if d2 <= (r + 8).pow(2) && d2 > r.pow(2) {
                img.put_pixel(x as u32, y as u32, Rgba([246, 243, 255, 255]));
            }
        }
    }
    if let Some(av) = avatar.and_then(|b| image::load_from_memory(b).ok()) {
        let sq = av.resize_to_fill((r * 2) as u32, (r * 2) as u32, imageops::FilterType::Triangle).to_rgba8();
        for (x, y, p) in sq.enumerate_pixels() {
            let (dx, dy) = (x as i64 - r, y as i64 - r);
            if dx * dx + dy * dy <= r * r {
                img.put_pixel((cx - r + x as i64) as u32, (cy - r + y as i64) as u32, *p);
            }
        }
    } else {
        for y in (cy - r)..(cy + r) {
            for x in (cx - r)..(cx + r) {
                if (x - cx).pow(2) + (y - cy).pow(2) <= r * r {
                    img.put_pixel(x as u32, y as u32, Rgba([color[0], color[1], color[2], 255]));
                }
            }
        }
    }
    // QR code on a white tile, right side.
    let code = qrcode::QrCode::with_error_correction_level(qr_text.as_bytes(), qrcode::EcLevel::M).ok()?;
    let n = code.width() as u32;
    let module = (320 / (n + 8)).max(4);
    let side = module * (n + 8);
    let (ox, oy) = (W - side - 140, (H - side) / 2);
    for y in 0..side {
        for x in 0..side {
            img.put_pixel(ox + x, oy + y, Rgba([255, 255, 255, 255]));
        }
    }
    for (i, c) in code.to_colors().iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (mx, my) = (i as u32 % n + 4, i as u32 / n + 4);
            for y in 0..module {
                for x in 0..module {
                    img.put_pixel(ox + mx * module + x, oy + my * module + y, Rgba([10, 9, 20, 255]));
                }
            }
        }
    }
    let mut out = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(img).to_rgb8().write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(out.into_inner())
}

/// GET /users/{username}/card.png
pub async fn png(req: Req) -> R<Reply> {
    let name = crate::util::cut(req.p("username").trim(), 40);
    let row = req
        .app
        .db
        .opt("SELECT id, username, profile_color, public_profile, avatar_path, updated_at::text AS v, user_settings::jsonb->>'accent_color' AS accent FROM users WHERE username=$1 AND banned_at IS NULL", &[name.as_str().into()])
        .await
        .ok_or_else(|| Reply::err(404, "No such channel."))?;
    let id = row.i("id").unwrap_or(0);
    let key = format!("{id}:{}", row.s("v").unwrap_or_default());
    if let Some((_, png)) = CACHE.lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return Ok(Reply::bytes(200, png.clone(), "image/png").header("Cache-Control", "public, max-age=86400"));
    }
    req.app.rate_check(&format!("ch-card:{}", req.client_ip), 60, 600).await?;
    let color = row.s("profile_color").as_deref().and_then(hex).or_else(|| row.s("accent").as_deref().and_then(hex)).unwrap_or([124, 92, 255]);
    let public = row.b("public_profile");
    // Avatars are small (the upload is capped); anything odd is skipped.
    let avatar = if public { crate::media_files::get_avatar_file(&req.app.db, id).await.map(|(_, b)| b).filter(|b| b.len() < 5 * 1024 * 1024) } else { None };
    let url = format!("{}/@{}", req.origin(), row.s("username").unwrap_or_default());
    let png = tokio::task::spawn_blocking(move || draw(color, avatar.as_deref(), &url)).await.ok().flatten().ok_or_else(|| Reply::err(500, "Couldn't draw the card."))?;
    {
        let mut c = CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if c.len() >= KEEP {
            if let Some(old) = c.iter().min_by_key(|(_, (t, _))| *t).map(|(k, _)| k.clone()) {
                c.remove(&old);
            }
        }
        c.retain(|_, (t, _)| t.elapsed() < Duration::from_secs(86_400));
        c.insert(key, (Instant::now(), png.clone()));
    }
    Ok(Reply::bytes(200, png, "image/png").header("Cache-Control", "public, max-age=86400"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn draws_a_png() {
        let png = super::draw([124, 92, 255], None, "https://nyx.example/@ava").unwrap();
        assert_eq!(&png[1..4], b"PNG");
        let img = image::load_from_memory(&png).unwrap();
        assert_eq!((img.width(), img.height()), (1200, 630));
    }
}
