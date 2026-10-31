//! Scrub-preview thumbnails: the sprite sheet's WebVTT maps time ranges to
//! a rectangle of one JPEG (`sprite.jpg#xywh=x,y,w,h`).

#[derive(Debug, Clone, PartialEq)]
pub struct Thumb {
    pub start: f64,
    pub end: f64,
    pub url: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

fn timestamp(s: &str) -> Option<f64> {
    let parts: Vec<&str> = s.trim().split(':').collect();
    let mut total = 0.0;
    for p in &parts {
        total = total * 60.0 + p.replace(',', ".").parse::<f64>().ok()?;
    }
    Some(total)
}

pub fn parse_sprites(text: &str) -> Vec<Thumb> {
    let mut out = Vec::new();
    let mut lines = text.lines().map(str::trim).peekable();
    while let Some(line) = lines.next() {
        let Some((a, b)) = line.split_once("-->") else { continue };
        let (Some(start), Some(end)) = (timestamp(a), timestamp(b.split_whitespace().next().unwrap_or(""))) else { continue };
        let Some(target) = lines.next() else { break };
        let (url, frag) = target.split_once("#xywh=").unwrap_or((target, "0,0,0,0"));
        let n: Vec<u32> = frag.split(',').filter_map(|v| v.trim().parse().ok()).collect();
        if n.len() == 4 {
            out.push(Thumb { start, end, url: url.to_string(), x: n[0], y: n[1], w: n[2], h: n[3] });
        }
    }
    out
}

/// The thumbnail to show while hovering/scrubbing at `t`.
pub fn thumb_at(thumbs: &[Thumb], t: f64) -> Option<&Thumb> {
    let i = thumbs.partition_point(|c| c.end <= t);
    thumbs.get(i).or_else(|| thumbs.last())
}

#[cfg(test)]
mod tests {
    #[test]
    fn sprites() {
        let t = super::parse_sprites("WEBVTT\n\n00:00:00.000 --> 00:00:05.000\nsprite.jpg#xywh=0,0,160,90\n\n00:00:05.000 --> 00:00:10.000\nsprite.jpg#xywh=160,0,160,90\n");
        assert_eq!(t.len(), 2);
        assert_eq!(super::thumb_at(&t, 7.0).unwrap().x, 160);
        assert_eq!(super::thumb_at(&t, 99.0).unwrap().x, 160);
    }
}
