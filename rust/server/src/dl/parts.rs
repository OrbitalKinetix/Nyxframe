//! A download made of pieces (bytes in memory, stored files, pieces worked
//! out once earlier ones are read), sent as one file with Range support so
//! a dropped download picks up where it stopped. Nothing is copied to disk:
//! HLS segments become an MP4 and a collection becomes a zip as they go out.

use bytes::Bytes;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncSeekExt};

/// Shared CRC-32 slots (zip entries): filled as files are read.
pub type Crcs = Arc<Mutex<Vec<Option<u32>>>>;

pub enum Part {
    Mem(Bytes),
    /// A stored file; `slot` is its CRC slot when the zip needs one.
    File { path: String, len: u64, slot: Option<usize> },
    /// Bytes that depend on CRCs (zip data descriptors, central directory).
    Lazy { len: u64, make: Box<dyn Fn(&[Option<u32>]) -> Vec<u8> + Send + Sync> },
}

impl Part {
    pub fn len(&self) -> u64 {
        match self {
            Part::Mem(b) => b.len() as u64,
            Part::File { len, .. } | Part::Lazy { len, .. } => *len,
        }
    }
}

pub fn total(parts: &[Part]) -> u64 {
    parts.iter().map(Part::len).sum()
}

/// Files that start before `from` need their CRC before streaming (they
/// won't be read whole in this response).
pub fn needs_crc_before(parts: &[Part], from: u64) -> Vec<(usize, String)> {
    let mut at = 0;
    let mut out = Vec::new();
    for p in parts {
        if let Part::File { path, slot: Some(s), .. } = p {
            if at < from {
                out.push((*s, path.clone()));
            }
        }
        at += p.len();
    }
    out
}

/// CRC-32 of a whole file, read in 1 MB pieces on a blocking thread.
pub async fn crc_of(path: String) -> Option<u32> {
    crate::util::blocking(move || {
        use std::io::Read;
        let mut f = std::fs::File::open(&path).ok()?;
        let mut h = crc32fast::Hasher::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).ok()?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Some(h.finalize())
    })
}

struct Reading {
    file: tokio::fs::File,
    left: u64,
    hash: Option<(crc32fast::Hasher, usize)>,
}

struct State {
    parts: Arc<Vec<Part>>,
    crcs: Crcs,
    /// Index of the next part to open, and the absolute offset it starts at.
    idx: usize,
    at: u64,
    from: u64,
    to: u64,
    cur: Option<Reading>,
    done_slot: Option<Box<dyn Fn(usize, u32) + Send + Sync>>,
}

/// The bytes `from..=to` of the pieces, as a stream.
pub fn stream(parts: Arc<Vec<Part>>, crcs: Crcs, from: u64, to: u64, on_crc: Option<Box<dyn Fn(usize, u32) + Send + Sync>>) -> impl futures_util::Stream<Item = std::io::Result<Bytes>> {
    let st = State { parts, crcs, idx: 0, at: 0, from, to, cur: None, done_slot: on_crc };
    futures_util::stream::unfold(st, |mut st| async move {
        loop {
            if let Some(r) = st.cur.as_mut() {
                if r.left == 0 {
                    let r = st.cur.take()?;
                    if let Some((h, slot)) = r.hash {
                        let c = h.finalize();
                        if let Ok(mut v) = st.crcs.lock() {
                            if let Some(x) = v.get_mut(slot) {
                                *x = Some(c);
                            }
                        }
                        if let Some(f) = &st.done_slot {
                            f(slot, c);
                        }
                    }
                    continue;
                }
                let want = r.left.min(256 * 1024) as usize;
                let mut buf = vec![0u8; want];
                let n = match r.file.read(&mut buf).await {
                    Ok(0) => return Some((Err(std::io::Error::other("file got shorter")), st)),
                    Ok(n) => n,
                    Err(e) => return Some((Err(e), st)),
                };
                buf.truncate(n);
                r.left -= n as u64;
                if let Some((h, _)) = r.hash.as_mut() {
                    h.update(&buf);
                }
                return Some((Ok(Bytes::from(buf)), st));
            }
            if st.at > st.to || st.idx >= st.parts.len() {
                return None;
            }
            let parts = st.parts.clone();
            let p = &parts[st.idx];
            let (start, len) = (st.at, p.len());
            st.idx += 1;
            st.at += len;
            if len == 0 || start + len <= st.from {
                continue;
            }
            let a = st.from.saturating_sub(start);
            let b = (st.to + 1 - start).min(len);
            match p {
                Part::Mem(bytes) => return Some((Ok(bytes.slice(a as usize..b as usize)), st)),
                Part::Lazy { make, .. } => {
                    let v = { let c = st.crcs.lock().map(|c| c.clone()).unwrap_or_default(); make(&c) };
                    return Some((Ok(Bytes::from(v).slice(a as usize..b as usize)), st));
                }
                Part::File { path, slot, .. } => {
                    let mut f = match tokio::fs::File::open(path).await {
                        Ok(f) => f,
                        Err(e) => return Some((Err(e), st)),
                    };
                    if a > 0 && f.seek(std::io::SeekFrom::Start(a)).await.is_err() {
                        return Some((Err(std::io::Error::other("seek")), st));
                    }
                    // Hash only a file read whole (its CRC is then known).
                    let whole = a == 0 && b == len;
                    st.cur = Some(Reading { file: f, left: b - a, hash: slot.filter(|_| whole).map(|s| (crc32fast::Hasher::new(), s)) });
                }
            }
        }
    })
}

/// The reply: 200 or 206 with Content-Length, ETag and Accept-Ranges.
pub async fn reply(req: &crate::http::Req, parts: Vec<Part>, crcs: Crcs, ctype: &str, etag: &str, headers: Vec<(&str, String)>, on_crc: Option<Box<dyn Fn(usize, u32) + Send + Sync>>) -> crate::http::R<crate::http::Reply> {
    use crate::http::Reply;
    let total = total(&parts);
    // A changed file set (If-Range doesn't match) starts over from 0.
    let range = req.header("range").filter(|_| req.header("if-range").is_none_or(|t| t == etag));
    let (status, from, to) = crate::serve::parse_range(range, total);
    if status == 416 {
        return Ok(Reply::bytes(416, vec![], ctype).header("Content-Range", format!("bytes */{total}")));
    }
    // CRCs of files this response won't read whole.
    let need = needs_crc_before(&parts, from);
    if !need.is_empty() {
        for (slot, path) in need {
            let known = crcs.lock().ok().and_then(|c| c.get(slot).copied().flatten());
            if known.is_none() {
                let c = crc_of(path).await.ok_or_else(|| Reply::err(404, "A file in this download is missing."))?;
                if let Ok(mut v) = crcs.lock() {
                    v[slot] = Some(c);
                }
                if let Some(f) = &on_crc {
                    f(slot, c);
                }
            }
        }
    }
    let len = if total == 0 { 0 } else { to - from + 1 };
    let body = axum::body::Body::from_stream(crate::serve::meter(stream(Arc::new(parts), crcs, from, to, on_crc), true));
    let mut r = Reply::stream(status, body, ctype).header("Content-Length", len.to_string()).header("Accept-Ranges", "bytes").header("ETag", etag.to_string());
    if status == 206 {
        r = r.header("Content-Range", format!("bytes {from}-{to}/{total}"));
    }
    for (k, v) in headers {
        r = r.header(k, v);
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    async fn collect(parts: Vec<Part>, from: u64, to: u64) -> Vec<u8> {
        let crcs: Crcs = Arc::new(Mutex::new(vec![None; 4]));
        let s = stream(Arc::new(parts), crcs, from, to, None);
        let v: Vec<_> = s.collect().await;
        v.into_iter().flat_map(|b| b.unwrap().to_vec()).collect()
    }

    #[tokio::test]
    async fn ranges_cross_parts() {
        let dir = std::env::temp_dir().join(format!("nyx-parts-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.bin");
        std::fs::write(&f, b"0123456789").unwrap();
        let p = f.to_string_lossy().to_string();
        let mk = || vec![Part::Mem(Bytes::from_static(b"ab")), Part::File { path: p.clone(), len: 10, slot: Some(0) }, Part::Lazy { len: 3, make: Box::new(|_| b"xyz".to_vec()) }];
        assert_eq!(collect(mk(), 0, 14).await, b"ab0123456789xyz");
        assert_eq!(collect(mk(), 5, 13).await, b"3456789xy");
        assert_eq!(collect(mk(), 12, 14).await, b"xyz");
        std::fs::remove_dir_all(&dir).ok();
    }
}
