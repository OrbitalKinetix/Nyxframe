//! Fragmented MP4 (CMAF) segments as they come from the server's encoder:
//! the codec string from an init segment, moving a segment onto the
//! playlist timeline (so the browser engine can append it as it is, no
//! repackaging), and the byte length of a segment's first frame (I-frame
//! playlists for Apple TV scrubbing).
//!
//! Everything here reads untrusted bytes: every access is bounds-checked
//! and anything that doesn't parse gives None instead of panicking.

/// One box: its type, where it starts, header length and total size.
#[derive(Debug, Clone, Copy)]
struct Bx {
    kind: [u8; 4],
    start: usize,
    header: usize,
    size: usize,
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_be_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

/// The boxes in `b[from..to]` (stops at the first one that doesn't fit).
fn boxes(b: &[u8], from: usize, to: usize) -> Vec<Bx> {
    let mut out = Vec::new();
    let mut i = from;
    let to = to.min(b.len());
    while i + 8 <= to {
        let Some(size32) = u32_at(b, i) else { break };
        let Some(kind) = b.get(i + 4..i + 8).and_then(|k| <[u8; 4]>::try_from(k).ok()) else { break };
        let (header, size) = match size32 {
            1 => match u64_at(b, i + 8) {
                Some(s) if s >= 16 && s <= usize::MAX as u64 => (16, s as usize),
                _ => break,
            },
            0 => (8, to - i),
            s if s >= 8 => (8, s as usize),
            _ => break,
        };
        out.push(Bx { kind, start: i, header, size });
        match i.checked_add(size) {
            Some(n) if n > i => i = n,
            _ => break,
        }
    }
    out
}

fn child(b: &[u8], parent: &Bx, kind: &[u8; 4]) -> Option<Bx> {
    boxes(b, parent.start + parent.header, parent.start + parent.size).into_iter().find(|x| &x.kind == kind)
}

fn children(b: &[u8], parent: &Bx, kind: &[u8; 4]) -> Vec<Bx> {
    boxes(b, parent.start + parent.header, parent.start + parent.size).into_iter().filter(|x| &x.kind == kind).collect()
}

/// Finds the first box of `kind` anywhere below the top level (depth-first).
fn find_deep(b: &[u8], from: usize, to: usize, kind: &[u8; 4], depth: u32) -> Option<Bx> {
    if depth > 12 {
        return None;
    }
    for x in boxes(b, from, to) {
        if &x.kind == kind {
            return Some(x);
        }
        // Containers worth looking into (sample entries have 8 + 78/28 bytes before their children).
        let inner = match &x.kind {
            b"moov" | b"trak" | b"mdia" | b"minf" | b"stbl" | b"edts" | b"mvex" => Some(x.start + x.header),
            b"stsd" => Some(x.start + x.header + 8),
            b"avc1" | b"avc3" | b"hvc1" | b"hev1" => Some(x.start + x.header + 78),
            b"mp4a" => Some(x.start + x.header + 28),
            _ => None,
        };
        if let Some(i) = inner {
            if let Some(f) = find_deep(b, i, x.start + x.size, kind, depth + 1) {
                return Some(f);
            }
        }
    }
    None
}

/// The MSE codec string of an init segment: `avc1.PPCCLL`, plus
/// `mp4a.40.N` with audio. None for anything else (HEVC goes to Apple's own
/// player, not this engine).
pub fn codecs(init: &[u8]) -> Option<String> {
    let avcc = find_deep(init, 0, init.len(), b"avcC", 0)?;
    let p = avcc.start + avcc.header;
    let (profile, compat, level) = (*init.get(p + 1)?, *init.get(p + 2)?, *init.get(p + 3)?);
    let mut out = format!("avc1.{profile:02x}{compat:02x}{level:02x}");
    if find_deep(init, 0, init.len(), b"mp4a", 0).is_some() {
        // Audio object type from the AudioSpecificConfig in esds (2 = AAC-LC, 5 = HE-AAC).
        let aot = find_deep(init, 0, init.len(), b"esds", 0).and_then(|e| {
            let body = init.get(e.start + e.header + 4..e.start + e.size)?;
            // DecoderSpecificInfo tag 0x05, then a length (1-4 bytes), then the config.
            let i = body.iter().position(|b| *b == 0x05)?;
            let mut j = i + 1;
            while body.get(j).is_some_and(|b| b & 0x80 != 0) {
                j += 1;
            }
            Some(body.get(j + 1)? >> 3)
        });
        out.push_str(&format!(",mp4a.40.{}", aot.filter(|a| (1..=31).contains(a)).unwrap_or(2)));
    }
    Some(out)
}

/// An init segment that is all there (its `moov` box fits in the bytes and
/// has a track): not one an encoder is still writing.
pub fn init_complete(init: &[u8]) -> bool {
    boxes(init, 0, init.len()).into_iter().find(|x| &x.kind == b"moov").is_some_and(|m| m.start + m.size <= init.len()) && !tracks(init).is_empty()
}

/// (track id, timescale, is video) for each track of an init segment.
pub fn tracks(init: &[u8]) -> Vec<(u32, u32, bool)> {
    let Some(moov) = boxes(init, 0, init.len()).into_iter().find(|x| &x.kind == b"moov") else { return Vec::new() };
    children(init, &moov, b"trak")
        .iter()
        .filter_map(|trak| {
            let tkhd = child(init, trak, b"tkhd")?;
            let v = *init.get(tkhd.start + tkhd.header)?;
            let id = u32_at(init, tkhd.start + tkhd.header + if v == 1 { 20 } else { 12 })?;
            let mdia = child(init, trak, b"mdia")?;
            let mdhd = child(init, &mdia, b"mdhd")?;
            let mv = *init.get(mdhd.start + mdhd.header)?;
            let scale = u32_at(init, mdhd.start + mdhd.header + if mv == 1 { 20 } else { 12 })?;
            let hdlr = child(init, &mdia, b"hdlr")?;
            let video = init.get(hdlr.start + hdlr.header + 8..hdlr.start + hdlr.header + 12) == Some(b"vide");
            (scale > 0).then_some((id, scale, video))
        })
        .collect()
}

/// Moves a media segment onto the playlist timeline: every track's decode
/// time shifts by the same amount (so audio and video stay in step). With
/// `shift` None it is worked out from the video track so the segment starts
/// at `playlist_start`; the shift used is returned (keep it for the rest of
/// the rendition). None when the segment doesn't parse (left untouched).
pub fn retime(seg: &mut [u8], tracks: &[(u32, u32, bool)], playlist_start: f64, shift: Option<f64>) -> Option<f64> {
    // (tfdt value offset, version, track id) for every traf of every moof.
    let mut spots: Vec<(usize, u8, u32)> = Vec::new();
    for moof in boxes(seg, 0, seg.len()).into_iter().filter(|x| &x.kind == b"moof") {
        for traf in children(seg, &moof, b"traf") {
            let tfhd = child(seg, &traf, b"tfhd")?;
            let track = u32_at(seg, tfhd.start + tfhd.header + 4)?;
            let tfdt = child(seg, &traf, b"tfdt")?;
            let v = *seg.get(tfdt.start + tfdt.header)?;
            spots.push((tfdt.start + tfdt.header + 4, v, track));
        }
    }
    let read = |seg: &[u8], at: usize, v: u8| if v == 1 { u64_at(seg, at) } else { u32_at(seg, at).map(u64::from) };
    let scale_of = |track: u32| tracks.iter().find(|t| t.0 == track).map(|t| t.1).filter(|s| *s > 0);
    let shift = match shift {
        Some(s) => s,
        None => {
            let (at, v, track) = *spots.iter().find(|(_, _, t)| tracks.iter().any(|x| x.0 == *t && x.2)).or(spots.first())?;
            let t0 = read(seg, at, v)? as f64 / scale_of(track)? as f64;
            playlist_start - t0
        }
    };
    for (at, v, track) in spots {
        let Some(scale) = scale_of(track) else { continue };
        let Some(old) = read(seg, at, v) else { continue };
        let new = (old as f64 + shift * scale as f64).round().max(0.0) as u64;
        if v == 1 {
            seg.get_mut(at..at + 8)?.copy_from_slice(&new.to_be_bytes());
        } else {
            seg.get_mut(at..at + 4)?.copy_from_slice(&(new.min(u32::MAX as u64) as u32).to_be_bytes());
        }
    }
    Some(shift)
}

/// Bytes from the start of a segment through its first video frame (a
/// keyframe: every segment starts with one). `complete`: `buf` is the whole
/// segment. None until enough has been read (or it doesn't parse).
/// `video_track`: the video track id (from the init segment); None takes
/// the fragment's first track.
pub fn first_frame_len(buf: &[u8], complete: bool, video_track: Option<u32>) -> Option<usize> {
    let moof = boxes(buf, 0, buf.len()).into_iter().find(|x| &x.kind == b"moof")?;
    if moof.start + moof.size > buf.len() {
        return None;
    }
    let trafs = children(buf, &moof, b"traf");
    let traf = match video_track {
        Some(id) => *trafs.iter().find(|t| child(buf, t, b"tfhd").and_then(|h| u32_at(buf, h.start + h.header + 4)) == Some(id))?,
        None => *trafs.first()?,
    };
    let tfhd = child(buf, &traf, b"tfhd")?;
    let tflags = u32_at(buf, tfhd.start + tfhd.header)? & 0x00ff_ffff;
    // tfhd: version/flags, track id, then the optional fields in order.
    let mut i = tfhd.start + tfhd.header + 8;
    if tflags & 0x01 != 0 {
        i += 8; // base data offset
    }
    if tflags & 0x02 != 0 {
        i += 4; // sample description index
    }
    if tflags & 0x08 != 0 {
        i += 4; // default duration
    }
    let default_size = if tflags & 0x10 != 0 { u32_at(buf, i) } else { None };
    let trun = child(buf, &traf, b"trun")?;
    let flags = u32_at(buf, trun.start + trun.header)? & 0x00ff_ffff;
    let count = u32_at(buf, trun.start + trun.header + 4)?;
    if count == 0 {
        return None;
    }
    let mut j = trun.start + trun.header + 8;
    let data_offset = if flags & 0x01 != 0 {
        let d = u32_at(buf, j)? as i32;
        j += 4;
        Some(d)
    } else {
        None
    };
    if flags & 0x04 != 0 {
        j += 4; // first sample flags
    }
    if flags & 0x100 != 0 {
        j += 4; // duration
    }
    let size = if flags & 0x200 != 0 { u32_at(buf, j)? } else { default_size? };
    let start = match data_offset {
        Some(d) => usize::try_from(moof.start as i64 + d as i64).ok()?,
        None => {
            let mdat = boxes(buf, moof.start + moof.size, buf.len()).into_iter().find(|x| &x.kind == b"mdat")?;
            mdat.start + mdat.header
        }
    };
    let end = start.checked_add(size as usize)?;
    // Not all read yet (or a truncated file when `complete`): no answer.
    let _ = complete;
    (end <= buf.len()).then_some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut v = ((body.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(body);
        v
    }

    fn sample_segment() -> Vec<u8> {
        // tfhd (flags 0, track 1), tfdt v1 = 90000 (1 s at 90 kHz), trun with data offset + size.
        let tfhd = bx(b"tfhd", &[0, 0, 0, 0, 0, 0, 0, 1]);
        let mut tfdt_body = vec![1, 0, 0, 0];
        tfdt_body.extend_from_slice(&90_000u64.to_be_bytes());
        let tfdt = bx(b"tfdt", &tfdt_body);
        let mut trun_body = vec![0, 0, 0x02, 0x01]; // data offset + sample size
        trun_body.extend_from_slice(&1u32.to_be_bytes());
        let trun_pos_placeholder = trun_body.len();
        trun_body.extend_from_slice(&0u32.to_be_bytes()); // data offset, filled below
        trun_body.extend_from_slice(&5u32.to_be_bytes()); // first sample: 5 bytes
        let mut trun = bx(b"trun", &trun_body);
        let traf_len = 8 + tfhd.len() + tfdt.len() + trun.len();
        let moof_len = 8 + traf_len;
        let data_offset = (moof_len + 8) as u32;
        trun[8 + trun_pos_placeholder..8 + trun_pos_placeholder + 4].copy_from_slice(&data_offset.to_be_bytes());
        let mut traf = Vec::new();
        traf.extend(tfhd);
        traf.extend(tfdt);
        traf.extend(trun);
        let moof = bx(b"moof", &bx(b"traf", &traf));
        let mut seg = moof;
        seg.extend(bx(b"mdat", &[9, 9, 9, 9, 9, 7, 7]));
        seg
    }

    #[test]
    fn first_frame_and_retime() {
        let seg = sample_segment();
        let moof_len = seg.len() - 15;
        assert_eq!(first_frame_len(&seg, true, None), Some(moof_len + 8 + 5));
        assert_eq!(first_frame_len(&seg[..moof_len + 4], false, Some(1)), None, "not enough read yet");
        let mut s = seg.clone();
        let shift = retime(&mut s, &[(1, 90_000, true)], 12.0, None).unwrap();
        assert!((shift - 11.0).abs() < 1e-9);
        // The decode time is now 12 s (90 kHz).
        let at = s.windows(4).position(|w| w == b"tfdt").unwrap() + 8;
        assert_eq!(u64_at(&s, at), Some(12 * 90_000));
        // A given shift is applied as is (11 s more).
        let again = retime(&mut s, &[(1, 90_000, true)], 0.0, Some(shift)).unwrap();
        assert_eq!(again, shift);
        assert_eq!(u64_at(&s, at), Some(23 * 90_000));
    }

    /// Segments as the server's ffmpeg (6.1, hls muxer, fmp4) writes them.
    #[test]
    fn real_ffmpeg_segments() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/testdata/cmaf");
        let init = std::fs::read(format!("{dir}/init.mp4")).unwrap();
        let seg = std::fs::read(format!("{dir}/seg_00001.m4s")).unwrap();
        let c = codecs(&init).unwrap();
        assert!(c.starts_with("avc1.4d") && c.ends_with(",mp4a.40.2"), "{c}");
        let t = tracks(&init);
        assert_eq!(t.len(), 2, "{t:?}");
        assert!(init_complete(&init));
        assert!(!init_complete(&init[..init.len() - 10]), "cut short");
        let video = t.iter().find(|x| x.2).unwrap();
        // The first frame is a keyframe: more than a few bytes, less than the segment.
        let len = first_frame_len(&seg, true, Some(video.0)).unwrap();
        assert!(len > 200 && len < seg.len(), "{len} of {}", seg.len());
        assert_eq!(first_frame_len(&seg[..len - 1], false, Some(video.0)), None);
        // Segment 1 starts at 2 s; placed at 10 s it moves by 8 s.
        let mut s2 = seg.clone();
        let shift = retime(&mut s2, &t, 10.0, None).unwrap();
        assert!((shift - 8.0).abs() < 0.1, "{shift}");
        assert_eq!(s2.len(), seg.len());
        let pl = crate::m3u8::parse_media(&std::fs::read_to_string(format!("{dir}/playlist.m3u8")).unwrap());
        assert_eq!(pl.map.as_deref(), Some("init.mp4"));
        assert_eq!(pl.segments.len(), 2);
    }

    #[test]
    fn garbage_never_panics() {
        let mut seed: u64 = 0x1234_5678_9abc_def1;
        for n in 0..3000 {
            let mut buf: Vec<u8> = (0..(n % 200)).map(|_| {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                seed as u8
            }).collect();
            if n % 3 == 0 {
                let mut h = sample_segment();
                h.truncate((seed as usize) % (h.len() + 1));
                buf = h;
            }
            let _ = codecs(&buf);
            let _ = tracks(&buf);
            let _ = first_frame_len(&buf, n % 2 == 0, Some(1));
            let _ = retime(&mut buf, &[(1, 90_000, true)], 3.0, None);
        }
    }
}
