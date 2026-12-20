//! Store-only ZIP64 written as it's sent ([`super::parts`]): the same files
//! always give the same bytes, so Range resumes work, and nothing is built
//! on disk first (the old way copied up to 8 GB into a temp zip).
//!
//! Each entry: local header with ZIP64 sizes, the file's bytes, a ZIP64
//! data descriptor carrying the CRC (worked out while reading). Then the
//! central directory, ZIP64 end record, locator and classic end record.

use super::parts::{Crcs, Part};
use bytes::Bytes;
use std::sync::{Arc, Mutex};

pub enum Src {
    File { path: String, len: u64 },
    Mem(Vec<u8>),
}

pub struct Entry {
    pub name: String,
    pub src: Src,
}

/// 2026-01-01 00:00 in DOS form: fixed, so every build is byte-identical.
const DOS_DATE: u16 = ((2026 - 1980) << 9) | (1 << 5) | 1;
const FLAGS: u16 = 0x0808; // data descriptor + UTF-8 names
const VER: u16 = 45;

fn len_of(e: &Entry) -> u64 {
    match &e.src {
        Src::File { len, .. } => *len,
        Src::Mem(b) => b.len() as u64,
    }
}

fn local(name: &[u8], size: u64) -> Vec<u8> {
    let mut h = Vec::with_capacity(50 + name.len());
    h.extend(0x04034b50u32.to_le_bytes());
    h.extend(VER.to_le_bytes());
    h.extend(FLAGS.to_le_bytes());
    h.extend(0u16.to_le_bytes()); // stored
    h.extend(0u16.to_le_bytes());
    h.extend(DOS_DATE.to_le_bytes());
    h.extend(0u32.to_le_bytes()); // CRC: in the descriptor
    h.extend(u32::MAX.to_le_bytes());
    h.extend(u32::MAX.to_le_bytes());
    h.extend((name.len() as u16).to_le_bytes());
    h.extend(20u16.to_le_bytes());
    h.extend(name);
    h.extend(1u16.to_le_bytes());
    h.extend(16u16.to_le_bytes());
    h.extend(size.to_le_bytes());
    h.extend(size.to_le_bytes());
    h
}

fn descriptor(crc: u32, size: u64) -> Vec<u8> {
    let mut d = Vec::with_capacity(24);
    d.extend(0x08074b50u32.to_le_bytes());
    d.extend(crc.to_le_bytes());
    d.extend(size.to_le_bytes());
    d.extend(size.to_le_bytes());
    d
}

fn central(name: &[u8], crc: u32, size: u64, offset: u64) -> Vec<u8> {
    let mut c = Vec::with_capacity(74 + name.len());
    c.extend(0x02014b50u32.to_le_bytes());
    c.extend((VER | (3 << 8)).to_le_bytes());
    c.extend(VER.to_le_bytes());
    c.extend(FLAGS.to_le_bytes());
    c.extend(0u16.to_le_bytes());
    c.extend(0u16.to_le_bytes());
    c.extend(DOS_DATE.to_le_bytes());
    c.extend(crc.to_le_bytes());
    c.extend(u32::MAX.to_le_bytes());
    c.extend(u32::MAX.to_le_bytes());
    c.extend((name.len() as u16).to_le_bytes());
    c.extend(28u16.to_le_bytes());
    c.extend(0u16.to_le_bytes()); // comment
    c.extend(0u16.to_le_bytes()); // disk
    c.extend(0u16.to_le_bytes()); // internal attrs
    c.extend((0o100644u32 << 16).to_le_bytes());
    c.extend(u32::MAX.to_le_bytes());
    c.extend(name);
    c.extend(1u16.to_le_bytes());
    c.extend(24u16.to_le_bytes());
    c.extend(size.to_le_bytes());
    c.extend(size.to_le_bytes());
    c.extend(offset.to_le_bytes());
    c
}

fn end(count: u64, cd_size: u64, cd_at: u64) -> Vec<u8> {
    let mut e = Vec::with_capacity(98);
    let z64_at = cd_at + cd_size;
    e.extend(0x06064b50u32.to_le_bytes());
    e.extend(44u64.to_le_bytes());
    e.extend((VER | (3 << 8)).to_le_bytes());
    e.extend(VER.to_le_bytes());
    e.extend(0u32.to_le_bytes());
    e.extend(0u32.to_le_bytes());
    e.extend(count.to_le_bytes());
    e.extend(count.to_le_bytes());
    e.extend(cd_size.to_le_bytes());
    e.extend(cd_at.to_le_bytes());
    e.extend(0x07064b50u32.to_le_bytes());
    e.extend(0u32.to_le_bytes());
    e.extend(z64_at.to_le_bytes());
    e.extend(1u32.to_le_bytes());
    e.extend(0x06054b50u32.to_le_bytes());
    e.extend(0u16.to_le_bytes());
    e.extend(0u16.to_le_bytes());
    e.extend(u16::MAX.to_le_bytes());
    e.extend(u16::MAX.to_le_bytes());
    e.extend(u32::MAX.to_le_bytes());
    e.extend(u32::MAX.to_le_bytes());
    e.extend(0u16.to_le_bytes());
    e
}

/// The zip's pieces and its CRC slots (`known`: CRCs already on file,
/// by entry index). In-memory entries get theirs here.
pub fn build(entries: Vec<Entry>, known: &[Option<u32>]) -> (Vec<Part>, Crcs) {
    let mut crcs: Vec<Option<u32>> = (0..entries.len()).map(|i| known.get(i).copied().flatten()).collect();
    let mut parts = Vec::with_capacity(entries.len() * 3 + 1);
    let mut cd_rows: Vec<(Vec<u8>, u64, u64)> = Vec::new(); // name, size, offset
    let mut at = 0u64;
    for (i, e) in entries.into_iter().enumerate() {
        let size = len_of(&e);
        let name = e.name.into_bytes();
        let head = local(&name, size);
        cd_rows.push((name, size, at));
        at += head.len() as u64 + size + 24;
        parts.push(Part::Mem(Bytes::from(head)));
        match e.src {
            Src::File { path, len } => parts.push(Part::File { path, len, slot: Some(i) }),
            Src::Mem(b) => {
                crcs[i] = Some(crc32fast::hash(&b));
                parts.push(Part::Mem(Bytes::from(b)));
            }
        }
        parts.push(Part::Lazy { len: 24, make: Box::new(move |c| descriptor(c.get(i).copied().flatten().unwrap_or(0), size)) });
    }
    let cd_size: u64 = cd_rows.iter().map(|(n, _, _)| 74 + n.len() as u64).sum();
    let count = cd_rows.len() as u64;
    let cd_at = at;
    parts.push(Part::Lazy {
        len: cd_size + 98,
        make: Box::new(move |c| {
            let mut v = Vec::with_capacity(cd_size as usize + 98);
            for (i, (n, size, off)) in cd_rows.iter().enumerate() {
                v.extend(central(n, c.get(i).copied().flatten().unwrap_or(0), *size, *off));
            }
            v.extend(end(count, cd_size, cd_at));
            v
        }),
    });
    (parts, Arc::new(Mutex::new(crcs)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    #[tokio::test]
    async fn unzip_reads_it() {
        let dir = std::env::temp_dir().join(format!("nyx-zip-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("v.bin");
        std::fs::write(&f, vec![7u8; 300_000]).unwrap();
        let entries = vec![
            Entry { name: "1-video.bin".into(), src: Src::File { path: f.to_string_lossy().into(), len: 300_000 } },
            Entry { name: "captions.vtt".into(), src: Src::Mem(b"WEBVTT\n".to_vec()) },
        ];
        let (parts, crcs) = build(entries, &[]);
        let total = crate::dl::parts::total(&parts);
        let s = crate::dl::parts::stream(Arc::new(parts), crcs, 0, total - 1, None);
        let bytes: Vec<u8> = s.collect::<Vec<_>>().await.into_iter().flat_map(|b| b.unwrap().to_vec()).collect();
        assert_eq!(bytes.len() as u64, total);
        let z = dir.join("out.zip");
        std::fs::write(&z, &bytes).unwrap();
        // `unzip -t` checks every CRC and the ZIP64 records, when it's installed.
        if let Ok(o) = std::process::Command::new("unzip").arg("-t").arg(&z).output() {
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stdout));
        }
        std::fs::remove_dir_all(&dir).ok();
    }
}
