//! Seek points that are real restart points.
//!
//! Many YouTube imports mark open-GOP I-frames (H.264 NAL type 1) as sync
//! samples in the MP4 `stss` table, next to the real IDR frames (type 5).
//! A browser seek restarts decoding at the nearest sync sample; from one of
//! those I-frames the following B-frames reference pictures from before it,
//! and Chrome / Safari stop with MEDIA_ERR_DECODE ("This video couldn't
//! load." after rewinding or skipping ahead; reproduced 2026-12-02 on post
//! 6563 at 150 s).
//!
//! The file on disk is never changed. One scan per source finds which sync
//! samples are IDR frames, kept beside its other extras:
//! - `/file` swaps the `stss` box for one listing only IDR frames, padded with
//!   a `free` box to the same length, so every byte offset (and Range reply)
//!   stays the same;
//! - the stream copy's keyframe scan cuts HLS segments at IDR frames only.

use std::fs::File;
use std::io;
use std::os::unix::fs::FileExt;

/// Largest `moov` box read (a 4 h 60 fps video's is ~30 MB).
const MAX_MOOV: u64 = 96 * 1024 * 1024;

/// The players' direct-play URL: `sv` changes when served bytes do, so a
/// browser's cached copy of the old `moov` isn't reused.
pub fn direct_url(url: &str) -> String {
    crate::util::append_query(url, "sv", "1")
}

/// A same-length replacement for one byte range of the file.
#[derive(Debug, Clone, PartialEq)]
pub struct Patch {
    pub offset: u64,
    pub bytes: Vec<u8>,
}

/// What a scan found: one flag per `stss` entry (true = IDR), and the
/// replacement when any of them isn't.
#[derive(Debug, Clone, PartialEq)]
pub struct SyncInfo {
    pub idr: Vec<bool>,
    pub patch: Option<Patch>,
}

#[derive(Clone, Copy)]
struct Bx {
    kind: [u8; 4],
    /// Start of the box (its header) and of its content, end, all relative to `buf`.
    start: usize,
    body: usize,
    end: usize,
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn be64(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..at + 8).map(|s| u64::from_be_bytes(s.try_into().unwrap_or([0; 8])))
}

/// The child boxes of `buf[from..to]`.
fn children(buf: &[u8], from: usize, to: usize) -> Vec<Bx> {
    let mut out = vec![];
    let mut at = from;
    while at + 8 <= to {
        let Some(size32) = be32(buf, at) else { break };
        let mut kind = [0u8; 4];
        kind.copy_from_slice(&buf[at + 4..at + 8]);
        let (size, hdr) = match size32 {
            0 => ((to - at) as u64, 8),
            1 => match be64(buf, at + 8) {
                Some(s) => (s, 16),
                None => break,
            },
            s => (s as u64, 8),
        };
        if size < hdr as u64 || at as u64 + size > to as u64 {
            break;
        }
        let end = at + size as usize;
        out.push(Bx { kind, start: at, body: at + hdr, end });
        at = end;
    }
    out
}

fn child(buf: &[u8], parent: Bx, kind: &[u8; 4]) -> Option<Bx> {
    children(buf, parent.body, parent.end).into_iter().find(|b| &b.kind == kind)
}

/// The `moov` box's file offset and bytes.
fn read_moov(f: &File) -> io::Result<Option<(u64, Vec<u8>)>> {
    let total = f.metadata()?.len();
    let mut at = 0u64;
    let mut hdr = [0u8; 16];
    while at + 8 <= total {
        f.read_exact_at(&mut hdr[..8], at)?;
        let size32 = u32::from_be_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]);
        let size = match size32 {
            0 => total - at,
            1 => {
                f.read_exact_at(&mut hdr[8..16], at + 8)?;
                u64::from_be_bytes(hdr[8..16].try_into().unwrap_or([0; 8]))
            }
            s => s as u64,
        };
        if size < 8 || at + size > total {
            return Ok(None);
        }
        if &hdr[4..8] == b"moov" {
            if size > MAX_MOOV {
                return Ok(None);
            }
            let mut buf = vec![0u8; size as usize];
            f.read_exact_at(&mut buf, at)?;
            return Ok(Some((at, buf)));
        }
        at += size;
    }
    Ok(None)
}

/// The first video track's sample table (and its NAL length size), H.264 only.
fn video_stbl(buf: &[u8]) -> Option<(Bx, usize)> {
    let moov = children(buf, 0, buf.len()).into_iter().find(|b| &b.kind == b"moov")?;
    for trak in children(buf, moov.body, moov.end).into_iter().filter(|b| &b.kind == b"trak") {
        let Some(mdia) = child(buf, trak, b"mdia") else { continue };
        let Some(hdlr) = child(buf, mdia, b"hdlr") else { continue };
        if buf.get(hdlr.body + 8..hdlr.body + 12) != Some(b"vide") {
            continue;
        }
        let stbl = child(buf, mdia, b"minf").and_then(|m| child(buf, m, b"stbl"))?;
        let stsd = child(buf, stbl, b"stsd")?;
        // version/flags + entry_count, then the first sample entry.
        let entry = children(buf, stsd.body + 8, stsd.end).into_iter().next()?;
        if &entry.kind != b"avc1" && &entry.kind != b"avc3" {
            return None;
        }
        // VisualSampleEntry: 8 bytes SampleEntry + 70 bytes of fields, then boxes.
        let avcc = children(buf, entry.body + 78, entry.end).into_iter().find(|b| &b.kind == b"avcC")?;
        let nls = (*buf.get(avcc.body + 4)? as usize & 3) + 1;
        return Some((stbl, nls));
    }
    None
}

/// File offset and size of every sample whose 1-based number is in `wanted` (sorted).
fn sample_spans(buf: &[u8], stbl: Bx, wanted: &[u32]) -> Option<Vec<(u64, u32)>> {
    let stsz = child(buf, stbl, b"stsz")?;
    let fixed = be32(buf, stsz.body + 4)?;
    let count = be32(buf, stsz.body + 8)?;
    let size_of = |n: u32| -> Option<u32> { if fixed != 0 { Some(fixed) } else { be32(buf, stsz.body + 12 + 4 * (n as usize - 1)) } };
    let stsc = child(buf, stbl, b"stsc")?;
    let runs: Vec<(u32, u32)> = (0..be32(buf, stsc.body + 4)? as usize).filter_map(|i| Some((be32(buf, stsc.body + 8 + 12 * i)?, be32(buf, stsc.body + 12 + 12 * i)?))).collect();
    let chunks: Vec<u64> = if let Some(stco) = child(buf, stbl, b"stco") {
        (0..be32(buf, stco.body + 4)? as usize).filter_map(|i| be32(buf, stco.body + 8 + 4 * i).map(u64::from)).collect()
    } else {
        let co64 = child(buf, stbl, b"co64")?;
        (0..be32(buf, co64.body + 4)? as usize).filter_map(|i| be64(buf, co64.body + 8 + 8 * i)).collect()
    };
    if runs.is_empty() || chunks.is_empty() {
        return None;
    }
    let mut out = Vec::with_capacity(wanted.len());
    let mut w = wanted.iter().peekable();
    let mut sample = 1u32;
    for (ci, &chunk_off) in chunks.iter().enumerate() {
        let chunk_no = ci as u32 + 1;
        let per = runs.iter().rev().find(|r| r.0 <= chunk_no).map(|r| r.1).unwrap_or(0);
        let mut off = chunk_off;
        for _ in 0..per {
            if sample > count {
                break;
            }
            let sz = size_of(sample)?;
            while w.peek().is_some_and(|n| **n < sample) {
                w.next();
            }
            if w.peek() == Some(&&sample) {
                out.push((off, sz));
                w.next();
            }
            off += sz as u64;
            sample += 1;
        }
        if w.peek().is_none() {
            break;
        }
    }
    (out.len() == wanted.len()).then_some(out)
}

/// The first slice NAL type of the sample at `off` (None if unreadable).
fn first_slice_type(f: &File, off: u64, size: u32, nls: usize) -> Option<u8> {
    let mut at = 0u64;
    let mut hdr = [0u8; 5];
    for _ in 0..32 {
        if at + nls as u64 + 1 > size as u64 {
            return None;
        }
        f.read_exact_at(&mut hdr[..nls + 1], off + at).ok()?;
        let len = hdr[..nls].iter().fold(0u64, |a, b| (a << 8) | *b as u64);
        let t = hdr[nls] & 0x1f;
        if (1..=5).contains(&t) {
            return Some(t);
        }
        at += nls as u64 + len;
    }
    None
}

/// Scans `path`. None: not an MP4 / H.264 file this can read, or no sync table
/// (every frame is a sync sample).
pub fn scan(path: &str) -> io::Result<Option<SyncInfo>> {
    let f = File::open(path)?;
    let Some((moov_at, buf)) = read_moov(&f)? else { return Ok(None) };
    let Some((stbl, nls)) = video_stbl(&buf) else { return Ok(None) };
    let Some(stss) = child(&buf, stbl, b"stss") else { return Ok(None) };
    if stss.body - stss.start != 8 {
        return Ok(None);
    }
    let Some(n) = be32(&buf, stss.body + 4) else { return Ok(None) };
    let entries: Vec<u32> = (0..n as usize).filter_map(|i| be32(&buf, stss.body + 8 + 4 * i)).collect();
    if entries.len() != n as usize || entries.is_empty() || entries.windows(2).any(|w| w[0] >= w[1]) {
        return Ok(None);
    }
    let Some(spans) = sample_spans(&buf, stbl, &entries) else { return Ok(None) };
    // Unreadable samples count as IDR: only frames known to be non-IDR go.
    let idr: Vec<bool> = spans.iter().map(|&(o, s)| first_slice_type(&f, o, s, nls).is_none_or(|t| t == 5)).collect();
    let patch = rewrite_stss(&buf[stss.start..stss.end], &entries, &idr).map(|bytes| Patch { offset: moov_at + stss.start as u64, bytes });
    Ok(Some(SyncInfo { idr, patch }))
}

/// A same-length replacement for the `stss` box `old`: an `stss` keeping only
/// the IDR entries, then a `free` box over the rest. None when nothing changes
/// or it can't be done (a free box needs 8 bytes; no entry may be left).
pub fn rewrite_stss(old: &[u8], entries: &[u32], idr: &[bool]) -> Option<Vec<u8>> {
    let mut keep: Vec<u32> = entries.iter().zip(idr).filter(|(_, i)| **i).map(|(e, _)| *e).collect();
    let dropped = entries.len() - keep.len();
    if dropped == 0 || keep.is_empty() {
        return None;
    }
    // One dropped entry frees 4 bytes, too few for a free box: drop the
    // last IDR entry too (seeks past it just start a little earlier).
    if dropped == 1 {
        if keep.len() < 2 {
            return None;
        }
        keep.pop();
    }
    let stss_len = 16 + 4 * keep.len();
    let free_len = old.len().checked_sub(stss_len)?;
    if free_len < 8 {
        return None;
    }
    let mut out = Vec::with_capacity(old.len());
    out.extend_from_slice(&(stss_len as u32).to_be_bytes());
    out.extend_from_slice(b"stss");
    out.extend_from_slice(&old[8..12]); // version + flags
    out.extend_from_slice(&(keep.len() as u32).to_be_bytes());
    for e in &keep {
        out.extend_from_slice(&e.to_be_bytes());
    }
    out.extend_from_slice(&(free_len as u32).to_be_bytes());
    out.extend_from_slice(b"free");
    out.resize(old.len(), 0);
    Some(out)
}

/// How a Range reply `[start, end]` (inclusive) splits around a patch:
/// file bytes before it, the patch's own bytes, file bytes after it.
#[derive(Debug, PartialEq)]
pub struct Split {
    pub before: Option<(u64, u64)>,
    pub patch: Option<(usize, usize)>,
    pub after: Option<(u64, u64)>,
}

/// `before` / `after` are (file offset, length); `patch` is a slice range of
/// the patch bytes. None when the range doesn't touch the patch.
pub fn split(start: u64, end: u64, p: &Patch) -> Option<Split> {
    let (s, e) = (start, end + 1);
    let (lo, hi) = (p.offset, p.offset + p.bytes.len() as u64);
    if e <= lo || s >= hi {
        return None;
    }
    let before = (s < lo).then(|| (s, lo - s));
    let ps = s.max(lo);
    let pe = e.min(hi);
    let after = (e > hi).then(|| (hi.max(s), e - hi.max(s)));
    Some(Split { before, patch: Some(((ps - lo) as usize, (pe - lo) as usize)), after })
}

// ---- kept per source --------------------------------------------------------------------------------

const IDR_FILE: &str = "sync.idr";
const PATCH_FILE: &str = "sync.patch";

/// The kept scan in `dir`: Some(None) = scanned, nothing to fix (or not scannable).
pub fn load(dir: &str) -> Option<Option<SyncInfo>> {
    let flags = std::fs::read_to_string(format!("{dir}/{IDR_FILE}")).ok()?;
    if flags.trim() == "-" {
        return Some(None);
    }
    let idr: Vec<bool> = flags.trim().bytes().map(|b| b == b'1').collect();
    let patch = std::fs::read(format!("{dir}/{PATCH_FILE}")).ok().filter(|b| b.len() > 8).map(|b| Patch { offset: u64::from_le_bytes(b[..8].try_into().unwrap_or([0; 8])), bytes: b[8..].to_vec() });
    Some(Some(SyncInfo { idr, patch }))
}

pub fn save(dir: &str, info: Option<&SyncInfo>) {
    let _ = std::fs::create_dir_all(dir);
    if let Some(p) = info.and_then(|i| i.patch.as_ref()) {
        let mut b = p.offset.to_le_bytes().to_vec();
        b.extend_from_slice(&p.bytes);
        let tmp = format!("{dir}/{PATCH_FILE}.tmp");
        if std::fs::write(&tmp, b).is_ok() {
            let _ = std::fs::rename(&tmp, format!("{dir}/{PATCH_FILE}"));
        }
    }
    let flags: String = match info {
        Some(i) => i.idr.iter().map(|b| if *b { '1' } else { '0' }).collect(),
        None => "-".into(),
    };
    let tmp = format!("{dir}/{IDR_FILE}.tmp");
    if std::fs::write(&tmp, flags).is_ok() {
        let _ = std::fs::rename(&tmp, format!("{dir}/{IDR_FILE}"));
    }
}

/// Key flags in decode order with the non-IDR ones cleared, when `idr`
/// lines up with them one to one (the MP4 demuxer's key flags are the stss).
pub fn idr_only(keys: &mut [bool], idr: &[bool]) -> bool {
    if keys.iter().filter(|k| **k).count() != idr.len() || idr.iter().all(|i| *i) {
        return false;
    }
    let mut it = idr.iter();
    for k in keys.iter_mut().filter(|k| **k) {
        *k = *it.next().unwrap_or(&true);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stss(entries: &[u32]) -> Vec<u8> {
        let mut b = ((16 + 4 * entries.len()) as u32).to_be_bytes().to_vec();
        b.extend_from_slice(b"stss");
        b.extend_from_slice(&[0, 0, 0, 0]);
        b.extend_from_slice(&(entries.len() as u32).to_be_bytes());
        for e in entries {
            b.extend_from_slice(&e.to_be_bytes());
        }
        b
    }

    #[test]
    fn rewrite_keeps_length_and_idr_entries() {
        let e = [1, 90, 120, 300, 420];
        let old = stss(&e);
        let new = rewrite_stss(&old, &e, &[true, false, false, true, true]).unwrap();
        assert_eq!(new.len(), old.len());
        let boxes = children(&new, 0, new.len());
        assert_eq!(boxes.len(), 2);
        assert_eq!(&boxes[0].kind, b"stss");
        assert_eq!(&boxes[1].kind, b"free");
        assert_eq!(be32(&new, 12), Some(3));
        assert_eq!((be32(&new, 16), be32(&new, 20), be32(&new, 24)), (Some(1), Some(300), Some(420)));
    }

    #[test]
    fn rewrite_single_drop_makes_room_for_free_box() {
        let e = [1, 50, 100];
        let old = stss(&e);
        let new = rewrite_stss(&old, &e, &[true, false, true]).unwrap();
        assert_eq!(new.len(), old.len());
        assert_eq!(be32(&new, 12), Some(1));
        assert_eq!(&children(&new, 0, new.len())[1].kind, b"free");
        // Nothing to drop / nothing left: no patch.
        assert!(rewrite_stss(&old, &e, &[true, true, true]).is_none());
        assert!(rewrite_stss(&old, &e, &[false, false, false]).is_none());
        assert!(rewrite_stss(&stss(&[1, 2]), &[1, 2], &[true, false]).is_none());
    }

    #[test]
    fn split_ranges() {
        let p = Patch { offset: 100, bytes: vec![0; 50] };
        assert_eq!(split(0, 99, &p), None);
        assert_eq!(split(150, 200, &p), None);
        assert_eq!(split(0, 199, &p), Some(Split { before: Some((0, 100)), patch: Some((0, 50)), after: Some((150, 50)) }));
        assert_eq!(split(120, 129, &p), Some(Split { before: None, patch: Some((20, 30)), after: None }));
        assert_eq!(split(140, 160, &p), Some(Split { before: None, patch: Some((40, 50)), after: Some((150, 11)) }));
        assert_eq!(split(90, 100, &p), Some(Split { before: Some((90, 10)), patch: Some((0, 1)), after: None }));
    }

    #[test]
    fn idr_only_clears_open_gop_keys() {
        let mut k = vec![true, false, true, false, true];
        assert!(idr_only(&mut k, &[true, false, true]));
        assert_eq!(k, vec![true, false, false, false, true]);
        let mut k2 = vec![true, true];
        assert!(!idr_only(&mut k2, &[true]));
    }

    /// NYX_SYNC_FILE=/path/to.mp4 cargo test -p ... mp4sync -- --ignored --nocapture
    #[test]
    #[ignore]
    fn scan_real_file() {
        let Ok(p) = std::env::var("NYX_SYNC_FILE") else { return };
        let info = scan(&p).unwrap();
        println!("{info:?}");
    }
}
