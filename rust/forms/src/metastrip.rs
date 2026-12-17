//! Removes private metadata from uploaded pictures without re-encoding them:
//! EXIF (GPS position, camera serial, time taken), XMP, IPTC and text
//! comments. Colour profiles stay (colours would shift without them), and a
//! JPEG keeps only its orientation so phone photos don't turn sideways.
//!
//! JPEG: APP1 (Exif/XMP), APP13 (IPTC) and COM segments go; PNG: eXIf, tEXt,
//! iTXt, zTXt and tIME chunks go; WebP: EXIF and XMP chunks go (VP8X flags
//! and RIFF size fixed). Anything that doesn't parse is left alone.

/// Stripped bytes, or None when there was nothing to remove (or the file
/// didn't parse; it is then kept as it was).
pub fn strip(data: &[u8], mime: &str) -> Option<Vec<u8>> {
    match mime {
        "image/jpeg" => jpeg(data),
        "image/png" => png(data),
        "image/webp" => webp(data),
        _ => None,
    }
}


// ---- JPEG ------------------------------------------------------------------------------------
fn jpeg(d: &[u8]) -> Option<Vec<u8>> {
    if d.len() < 4 || d[0] != 0xFF || d[1] != 0xD8 {
        return None;
    }
    let mut out = Vec::with_capacity(d.len());
    out.extend_from_slice(&d[..2]);
    let mut pos = 2;
    let mut removed = false;
    let mut orientation = None;
    let mut inserted = false;
    loop {
        if pos + 4 > d.len() || d[pos] != 0xFF {
            return None;
        }
        let marker = d[pos + 1];
        // Fill bytes.
        if marker == 0xFF {
            pos += 1;
            continue;
        }
        // Standalone markers (no length).
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            out.extend_from_slice(&d[pos..pos + 2]);
            pos += 2;
            continue;
        }
        let len = u16::from_be_bytes([d[pos + 2], d[pos + 3]]) as usize;
        if len < 2 || pos + 2 + len > d.len() {
            return None;
        }
        let seg = &d[pos..pos + 2 + len];
        let body = &seg[4..];
        let drop = match marker {
            0xE1 => {
                if body.starts_with(b"Exif\0\0") {
                    orientation = orientation.or_else(|| exif_orientation(&body[6..]));
                }
                true
            }
            0xED | 0xFE => true,
            _ => false,
        };
        // The orientation goes back in right after APP0 (or first).
        if !inserted && marker != 0xE0 {
            if let Some(o) = orientation.filter(|o| *o != 1) {
                if !drop {
                    out.extend_from_slice(&orientation_app1(o));
                    inserted = true;
                }
            }
        }
        if drop {
            removed = true;
        } else {
            out.extend_from_slice(seg);
        }
        pos += 2 + len;
        if marker == 0xDA {
            // Start of scan: the rest is image data (the orientation
            // segment, if any, went in before this kept segment).
            out.extend_from_slice(&d[pos..]);
            break;
        }
    }
    removed.then_some(out)
}

/// IFD0 orientation (tag 0x0112) from a TIFF block.
fn exif_orientation(t: &[u8]) -> Option<u16> {
    if t.len() < 8 {
        return None;
    }
    let le = match &t[..2] {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |i: usize| t.get(i..i + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let u32_at = |i: usize| t.get(i..i + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    let ifd = u32_at(4)? as usize;
    let n = u16_at(ifd)? as usize;
    for i in 0..n.min(512) {
        let e = ifd + 2 + i * 12;
        if u16_at(e)? == 0x0112 {
            return u16_at(e + 8).filter(|o| (1..=8).contains(o));
        }
    }
    None
}

/// An APP1 segment holding only the orientation.
fn orientation_app1(o: u16) -> Vec<u8> {
    let mut tiff = Vec::with_capacity(26);
    tiff.extend_from_slice(b"MM\0\x2A\0\0\0\x08"); // big-endian, IFD0 at 8
    tiff.extend_from_slice(&1u16.to_be_bytes()); // one entry
    tiff.extend_from_slice(&0x0112u16.to_be_bytes()); // Orientation
    tiff.extend_from_slice(&3u16.to_be_bytes()); // SHORT
    tiff.extend_from_slice(&1u32.to_be_bytes()); // count
    tiff.extend_from_slice(&o.to_be_bytes());
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&0u32.to_be_bytes()); // no next IFD
    let mut seg = vec![0xFF, 0xE1];
    let len = (2 + 6 + tiff.len()) as u16;
    seg.extend_from_slice(&len.to_be_bytes());
    seg.extend_from_slice(b"Exif\0\0");
    seg.extend_from_slice(&tiff);
    seg
}

// ---- PNG -------------------------------------------------------------------------------------
fn png(d: &[u8]) -> Option<Vec<u8>> {
    const SIG: &[u8] = b"\x89PNG\r\n\x1a\n";
    if !d.starts_with(SIG) {
        return None;
    }
    let mut out = Vec::with_capacity(d.len());
    out.extend_from_slice(SIG);
    let mut pos = SIG.len();
    let mut removed = false;
    while pos + 12 <= d.len() {
        let len = u32::from_be_bytes([d[pos], d[pos + 1], d[pos + 2], d[pos + 3]]) as usize;
        let end = pos.checked_add(12)?.checked_add(len)?;
        if end > d.len() {
            return None;
        }
        let kind = &d[pos + 4..pos + 8];
        if matches!(kind, b"eXIf" | b"tEXt" | b"iTXt" | b"zTXt" | b"tIME") {
            removed = true;
        } else {
            out.extend_from_slice(&d[pos..end]);
        }
        pos = end;
        if kind == b"IEND" {
            break;
        }
    }
    removed.then_some(out)
}

// ---- WebP ------------------------------------------------------------------------------------
fn webp(d: &[u8]) -> Option<Vec<u8>> {
    if d.len() < 12 || &d[..4] != b"RIFF" || &d[8..12] != b"WEBP" {
        return None;
    }
    let mut out = Vec::with_capacity(d.len());
    out.extend_from_slice(&d[..12]);
    let mut pos = 12;
    let mut removed = false;
    let mut vp8x_at = None;
    while pos + 8 <= d.len() {
        let len = u32::from_le_bytes([d[pos + 4], d[pos + 5], d[pos + 6], d[pos + 7]]) as usize;
        let padded = len + (len & 1);
        let end = (pos + 8).checked_add(padded)?.min(d.len());
        if pos + 8 + len > d.len() {
            return None;
        }
        let kind = &d[pos..pos + 4];
        if matches!(kind, b"EXIF" | b"XMP ") {
            removed = true;
        } else {
            if kind == b"VP8X" {
                vp8x_at = Some(out.len());
            }
            out.extend_from_slice(&d[pos..end]);
        }
        pos = end;
    }
    if !removed {
        return None;
    }
    if let Some(at) = vp8x_at {
        // Flags byte: bit 3 = EXIF, bit 2 = XMP.
        if let Some(f) = out.get_mut(at + 8) {
            *f &= !(0x08 | 0x04);
        }
    }
    let riff = (out.len() - 8) as u32;
    out[4..8].copy_from_slice(&riff.to_le_bytes());
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn jpeg_with(app1: &[u8]) -> Vec<u8> {
        let mut v = vec![0xFF, 0xD8];
        v.extend_from_slice(&[0xFF, 0xE0, 0x00, 0x10]);
        v.extend_from_slice(b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0");
        v.extend_from_slice(app1);
        v.extend_from_slice(&[0xFF, 0xFE, 0x00, 0x06, b'h', b'i', b'!', b'!']);
        v.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x02]);
        v.extend_from_slice(&[1, 2, 3, 0xFF, 0xD9]);
        v
    }

    #[test]
    fn jpeg_keeps_only_orientation() {
        let app1 = orientation_app1(6);
        let src = jpeg_with(&app1);
        let out = strip(&src, "image/jpeg").unwrap();
        assert!(!out.windows(4).any(|w| w == b"hi!!"));
        let at = out.windows(6).position(|w| w == b"Exif\0\0").unwrap();
        assert_eq!(exif_orientation(&out[at + 6..]), Some(6));
        assert!(out.ends_with(&[1, 2, 3, 0xFF, 0xD9]));
    }

    #[test]
    fn jpeg_upright_drops_all_exif() {
        let src = jpeg_with(&orientation_app1(1));
        let out = strip(&src, "image/jpeg").unwrap();
        assert!(!out.windows(4).any(|w| w == b"Exif"));
    }

    #[test]
    fn png_text_removed() {
        let mut v = b"\x89PNG\r\n\x1a\n".to_vec();
        let chunk = |k: &[u8], body: &[u8]| {
            let mut c = (body.len() as u32).to_be_bytes().to_vec();
            c.extend_from_slice(k);
            c.extend_from_slice(body);
            c.extend_from_slice(&[0, 0, 0, 0]);
            c
        };
        v.extend(chunk(b"IHDR", &[0; 13]));
        v.extend(chunk(b"tEXt", b"GPS\0here"));
        v.extend(chunk(b"IDAT", &[1, 2]));
        v.extend(chunk(b"IEND", &[]));
        let out = strip(&v, "image/png").unwrap();
        assert!(!out.windows(4).any(|w| w == b"tEXt"));
        assert!(out.windows(4).any(|w| w == b"IDAT"));
    }

    #[test]
    fn untouched_when_clean() {
        let mut v = vec![0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02, 9, 0xFF, 0xD9];
        assert!(strip(&v, "image/jpeg").is_none());
        v[0] = 0;
        assert!(strip(&v, "image/jpeg").is_none());
    }
}


#[cfg(test)]
mod fuzz {
    /// Garbage, truncated and lying headers must never panic (the website
    /// runs this on any picture someone picks; a panic there aborts the module).
    #[test]
    fn never_panics() {
        let mut seed: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let heads: [&[u8]; 6] = [
            b"\xFF\xD8",
            b"\xFF\xD8\xFF\xE1\xFF\xFFExif\0\0MM\0*",
            b"\xFF\xD8\xFF\xE1\x00\x02",
            b"\x89PNG\r\n\x1a\n\x00\x00\x00\x0deXIf",
            b"\x89PNG\r\n\x1a\n\xFF\xFF\xFF\xFFtEXt",
            b"RIFF\xFF\xFF\xFF\xFFWEBPVP8X\x0a\x00\x00\x00",
        ];
        for round in 0..4000 {
            let head = heads[round % heads.len()];
            let len = (next() % 300) as usize;
            let mut data = head.to_vec();
            data.extend((0..len).map(|_| (next() & 0xFF) as u8));
            for mime in ["image/jpeg", "image/png", "image/webp"] {
                let _ = super::strip(&data, mime);
                let cut = (next() as usize) % (data.len() + 1);
                let _ = super::strip(&data[..cut], mime);
            }
        }
    }
}
