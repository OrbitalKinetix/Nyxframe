//! MPEG-TS demuxing: 188-byte packets -> PAT/PMT -> PES packets with
//! their timestamps, for the first video and first audio stream.

pub const PACKET: usize = 188;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Codec {
    H264,
    Hevc,
    Aac,
    Mp3,
    Other(u8),
}

impl Codec {
    fn from_stream_type(t: u8) -> Self {
        match t {
            0x1b => Codec::H264,
            0x24 => Codec::Hevc,
            0x0f => Codec::Aac,
            0x03 | 0x04 => Codec::Mp3,
            other => Codec::Other(other),
        }
    }
    fn is_video(self) -> bool {
        matches!(self, Codec::H264 | Codec::Hevc) || matches!(self, Codec::Other(0x01 | 0x02 | 0x10 | 0x1b | 0x24))
    }
    fn is_audio(self) -> bool {
        matches!(self, Codec::Aac | Codec::Mp3) || matches!(self, Codec::Other(0x81 | 0x87 | 0x11))
    }
}

/// One elementary-stream packet: the payload plus PTS/DTS in 90 kHz ticks.
#[derive(Debug, Clone)]
pub struct Pes {
    pub pts: Option<i64>,
    pub dts: Option<i64>,
    pub data: Vec<u8>,
}

#[derive(Debug, Default)]
pub struct Demuxed {
    pub video_codec: Option<Codec>,
    pub audio_codec: Option<Codec>,
    pub video: Vec<Pes>,
    pub audio: Vec<Pes>,
}

#[derive(Default)]
struct Track {
    pid: Option<u16>,
    buf: Vec<u8>,
}

fn timestamp(b: &[u8]) -> i64 {
    (((b[0] as i64 >> 1) & 0x07) << 30) | ((b[1] as i64) << 22) | (((b[2] as i64) >> 1) << 15) | ((b[3] as i64) << 7) | ((b[4] as i64) >> 1)
}

/// Parses an assembled PES packet (starting 00 00 01).
fn parse_pes(raw: &[u8]) -> Option<Pes> {
    if raw.len() < 9 || raw[0] != 0 || raw[1] != 0 || raw[2] != 1 {
        return None;
    }
    let flags = raw[7];
    let header_len = raw[8] as usize;
    let body = 9 + header_len;
    if raw.len() < body {
        return None;
    }
    let mut pts = None;
    let mut dts = None;
    if flags & 0x80 != 0 && raw.len() >= 14 {
        pts = Some(timestamp(&raw[9..14]));
        if flags & 0x40 != 0 && raw.len() >= 19 {
            dts = Some(timestamp(&raw[14..19]));
        }
    }
    Some(Pes { pts, dts: dts.or(pts), data: raw[body..].to_vec() })
}

/// A PSI section's table bytes (after the pointer field), or None if cut.
fn psi_table(payload: &[u8]) -> Option<&[u8]> {
    let ptr = *payload.first()? as usize;
    payload.get(1 + ptr..).filter(|t| t.len() >= 12)
}

/// PAT: the first program's PMT PID.
fn pat_pmt_pid(payload: &[u8]) -> Option<u16> {
    let t = psi_table(payload)?;
    let section_len = (((t[1] & 0x0f) as usize) << 8) | t[2] as usize;
    let end = (3 + section_len).saturating_sub(4).min(t.len());
    let mut j = 8;
    while j + 4 <= end {
        let program = ((t[j] as u16) << 8) | t[j + 1] as u16;
        let pmt = (((t[j + 2] & 0x1f) as u16) << 8) | t[j + 3] as u16;
        if program != 0 {
            return Some(pmt);
        }
        j += 4;
    }
    None
}

/// PMT: every elementary stream as (codec, PID), in order.
fn pmt_streams(payload: &[u8]) -> Vec<(Codec, u16)> {
    let mut out = Vec::new();
    let Some(t) = psi_table(payload) else { return out };
    let section_len = (((t[1] & 0x0f) as usize) << 8) | t[2] as usize;
    let end = (3 + section_len).saturating_sub(4).min(t.len());
    let info_len = (((t[10] & 0x0f) as usize) << 8) | t[11] as usize;
    let mut j = 12 + info_len;
    while j + 5 <= end {
        let codec = Codec::from_stream_type(t[j]);
        let es_pid = (((t[j + 1] & 0x1f) as u16) << 8) | t[j + 2] as u16;
        let es_info = (((t[j + 3] & 0x0f) as usize) << 8) | t[j + 4] as usize;
        out.push((codec, es_pid));
        j += 5 + es_info;
    }
    out
}

/// Bytes from the start of a segment to the end of its first video frame:
/// PAT + PMT + the first video PES (the keyframe an HLS segment starts
/// with), with whatever audio is interleaved. That byte range is what an
/// I-frame playlist (`#EXT-X-I-FRAMES-ONLY`) points at, so a player can show
/// one frame per segment while scrubbing without fetching whole segments.
/// None until a second video PES (or the end of a complete buffer) closes
/// the first one; `complete` says `data` is the whole segment.
pub fn first_frame_len(data: &[u8], complete: bool) -> Option<usize> {
    let start = (0..PACKET.min(data.len())).find(|&i| data[i] == 0x47 && data.get(i + PACKET).is_none_or(|b| *b == 0x47))?;
    let mut pmt_pid = None;
    let mut video_pid = None;
    let mut seen_frame = false;
    let mut i = start;
    while i + PACKET <= data.len() {
        let p = &data[i..i + PACKET];
        let at = i;
        i += PACKET;
        if p[0] != 0x47 {
            continue;
        }
        let pusi = p[1] & 0x40 != 0;
        let pid = (((p[1] & 0x1f) as u16) << 8) | p[2] as u16;
        let afc = (p[3] >> 4) & 0x3;
        let off = if afc == 3 { 5 + p[4] as usize } else { 4 };
        if afc == 0 || afc == 2 || off >= PACKET {
            continue;
        }
        let payload = &p[off..];
        if pid == 0 {
            pmt_pid = pat_pmt_pid(payload).or(pmt_pid);
        } else if Some(pid) == pmt_pid && video_pid.is_none() {
            video_pid = pmt_streams(payload).into_iter().find(|(c, _)| c.is_video()).map(|(_, p)| p);
        } else if Some(pid) == video_pid && pusi {
            if seen_frame {
                return Some(at);
            }
            seen_frame = true;
        }
    }
    (complete && seen_frame).then_some(i)
}

pub fn demux(data: &[u8]) -> Demuxed {
    let mut out = Demuxed::default();
    let mut pmt_pid: Option<u16> = None;
    let mut video = Track::default();
    let mut audio = Track::default();
    // Resync to the first sync byte that repeats every 188 bytes.
    let start = (0..PACKET.min(data.len())).find(|&i| data[i] == 0x47 && data.get(i + PACKET).is_none_or(|b| *b == 0x47)).unwrap_or(0);
    let mut i = start;
    while i + PACKET <= data.len() {
        let p = &data[i..i + PACKET];
        i += PACKET;
        if p[0] != 0x47 {
            continue;
        }
        let pusi = p[1] & 0x40 != 0;
        let pid = (((p[1] & 0x1f) as u16) << 8) | p[2] as u16;
        let afc = (p[3] >> 4) & 0x3;
        let mut off = 4;
        if afc == 2 || afc == 0 {
            continue;
        }
        if afc == 3 {
            off += 1 + p[4] as usize;
        }
        if off >= PACKET {
            continue;
        }
        let payload = &p[off..];
        if pid == 0 {
            if let Some(pmt) = pat_pmt_pid(payload) {
                pmt_pid = Some(pmt);
            }
        } else if Some(pid) == pmt_pid {
            for (codec, es_pid) in pmt_streams(payload) {
                if codec.is_video() && video.pid.is_none() {
                    video.pid = Some(es_pid);
                    out.video_codec = Some(codec);
                } else if codec.is_audio() && audio.pid.is_none() {
                    audio.pid = Some(es_pid);
                    out.audio_codec = Some(codec);
                }
            }
        } else {
            for (track, list) in [(&mut video, &mut out.video), (&mut audio, &mut out.audio)] {
                if track.pid == Some(pid) {
                    if pusi && !track.buf.is_empty() {
                        if let Some(pes) = parse_pes(&track.buf) {
                            list.push(pes);
                        }
                        track.buf.clear();
                    }
                    if pusi || !track.buf.is_empty() {
                        track.buf.extend_from_slice(payload);
                    }
                }
            }
        }
    }
    for (track, list) in [(&mut video, &mut out.video), (&mut audio, &mut out.audio)] {
        if !track.buf.is_empty() {
            if let Some(pes) = parse_pes(&track.buf) {
                list.push(pes);
            }
        }
    }
    out
}

// ---- H.264 ------------------------------------------------------------------------------------------

/// NAL units of an Annex-B byte stream (start codes removed).
pub fn nal_units(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= data.len() {
        if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    for (n, &s) in starts.iter().enumerate() {
        let mut end = starts.get(n + 1).map(|&next| next - 3).unwrap_or(data.len());
        // A 4-byte start code leaves a trailing zero on the previous unit.
        while end > s && data[end - 1] == 0 && n + 1 < starts.len() {
            end -= 1;
        }
        if end > s {
            out.push(&data[s..end]);
        }
    }
    out
}

struct Bits<'a> {
    data: Vec<u8>,
    pos: usize,
    _p: std::marker::PhantomData<&'a ()>,
}

impl Bits<'_> {
    fn new(nal: &[u8]) -> Self {
        // Remove emulation-prevention bytes (00 00 03 -> 00 00).
        let mut data = Vec::with_capacity(nal.len());
        let mut zeros = 0;
        for &b in nal {
            if zeros >= 2 && b == 3 {
                zeros = 0;
                continue;
            }
            zeros = if b == 0 { zeros + 1 } else { 0 };
            data.push(b);
        }
        Bits { data, pos: 0, _p: std::marker::PhantomData }
    }
    fn bit(&mut self) -> u32 {
        let byte = self.data.get(self.pos / 8).copied().unwrap_or(0);
        let b = (byte >> (7 - self.pos % 8)) & 1;
        self.pos += 1;
        b as u32
    }
    fn bits(&mut self, n: u32) -> u32 {
        (0..n).fold(0, |acc, _| (acc << 1) | self.bit())
    }
    fn ue(&mut self) -> u32 {
        let mut zeros = 0;
        while self.bit() == 0 && zeros < 32 {
            zeros += 1;
        }
        if zeros == 0 { 0 } else { ((1u64 << zeros) - 1 + self.bits(zeros) as u64) as u32 }
    }
    fn se(&mut self) -> i32 {
        let v = self.ue() as i64;
        if v % 2 == 0 { -(v / 2) as i32 } else { ((v + 1) / 2) as i32 }
    }
}

/// Coded width and height from an SPS NAL unit.
pub fn sps_dimensions(sps: &[u8]) -> Option<(u32, u32)> {
    let mut b = Bits::new(sps.get(1..)?);
    let profile = b.bits(8);
    b.bits(16); // constraint flags + level
    b.ue(); // seq_parameter_set_id
    let mut chroma_format = 1;
    if [100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 139, 134, 135].contains(&profile) {
        chroma_format = b.ue();
        if chroma_format == 3 {
            b.bit();
        }
        b.ue();
        b.ue();
        b.bit();
        if b.bit() == 1 {
            let lists = if chroma_format != 3 { 8 } else { 12 };
            for i in 0..lists {
                if b.bit() == 1 {
                    let size = if i < 6 { 16 } else { 64 };
                    let (mut last, mut next) = (8i32, 8i32);
                    for _ in 0..size {
                        if next != 0 {
                            next = (last + b.se() + 256) % 256;
                        }
                        last = if next == 0 { last } else { next };
                    }
                }
            }
        }
    }
    b.ue(); // log2_max_frame_num
    let poc_type = b.ue();
    if poc_type == 0 {
        b.ue();
    } else if poc_type == 1 {
        b.bit();
        b.se();
        b.se();
        let n = b.ue();
        for _ in 0..n {
            b.se();
        }
    }
    b.ue(); // max_num_ref_frames
    b.bit();
    let width_mbs = b.ue() + 1;
    let height_map = b.ue() + 1;
    let frame_mbs_only = b.bit();
    if frame_mbs_only == 0 {
        b.bit();
    }
    b.bit();
    let (mut cl, mut cr, mut ct, mut cb) = (0, 0, 0, 0);
    if b.bit() == 1 {
        cl = b.ue();
        cr = b.ue();
        ct = b.ue();
        cb = b.ue();
    }
    let (sub_w, sub_h) = match chroma_format {
        0 | 3 => (1, 1),
        2 => (2, 1),
        _ => (2, 2),
    };
    let crop_x = sub_w * (cl + cr);
    let crop_y = sub_h * (2 - frame_mbs_only) * (ct + cb);
    let w = (width_mbs * 16).saturating_sub(crop_x);
    let h = ((2 - frame_mbs_only) * height_map * 16).saturating_sub(crop_y);
    (w > 0 && h > 0).then_some((w, h))
}

// ---- AAC --------------------------------------------------------------------------------------------

pub const AAC_RATES: [u32; 13] = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350];

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AdtsConfig {
    /// Audio object type (2 = AAC-LC).
    pub object_type: u8,
    pub rate_index: u8,
    pub channels: u8,
}

impl AdtsConfig {
    pub fn sample_rate(&self) -> u32 {
        AAC_RATES.get(self.rate_index as usize).copied().unwrap_or(44100)
    }
    /// AudioSpecificConfig for the esds box.
    pub fn audio_specific_config(&self) -> [u8; 2] {
        let v: u16 = ((self.object_type as u16) << 11) | ((self.rate_index as u16) << 7) | ((self.channels as u16) << 3);
        v.to_be_bytes()
    }
}

/// Raw AAC frames from an ADTS stream, plus its configuration.
pub fn adts_frames(data: &[u8]) -> (Option<AdtsConfig>, Vec<&[u8]>) {
    let mut cfg = None;
    let mut out = Vec::new();
    let mut i = 0;
    while i + 7 <= data.len() {
        if data[i] != 0xff || data[i + 1] & 0xf0 != 0xf0 {
            i += 1;
            continue;
        }
        let protection_absent = data[i + 1] & 1;
        let header = if protection_absent == 1 { 7 } else { 9 };
        let len = (((data[i + 3] & 0x03) as usize) << 11) | ((data[i + 4] as usize) << 3) | ((data[i + 5] as usize) >> 5);
        if len < header || i + len > data.len() {
            break;
        }
        if cfg.is_none() {
            cfg = Some(AdtsConfig { object_type: ((data[i + 2] >> 6) & 0x3) + 1, rate_index: (data[i + 2] >> 2) & 0xf, channels: ((data[i + 2] & 1) << 2) | (data[i + 3] >> 6) });
        }
        out.push(&data[i + header..i + len]);
        i += len;
    }
    (cfg, out)
}

// ---- audio only -------------------------------------------------------------------------------------

/// MPEG-2 CRC-32 (PSI sections).
pub fn crc32_mpeg2(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= (b as u32) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 { (crc << 1) ^ 0x04c1_1db7 } else { crc << 1 };
        }
    }
    crc
}

/// A PMT payload with only its audio streams (PCR moved to the first one),
/// CRC recomputed; None if the section doesn't fit one packet or has no audio.
fn audio_pmt(payload: &[u8]) -> Option<(Vec<u8>, Vec<u16>)> {
    let ptr = *payload.first()? as usize;
    let t = payload.get(1 + ptr..)?;
    if t.len() < 12 || t[0] != 0x02 {
        return None;
    }
    let section_len = (((t[1] & 0x0f) as usize) << 8) | t[2] as usize;
    if 3 + section_len > t.len() {
        return None;
    }
    let end = 3 + section_len - 4;
    let info_len = (((t[10] & 0x0f) as usize) << 8) | t[11] as usize;
    let mut j = 12 + info_len;
    let mut kept: Vec<u8> = Vec::new();
    let mut pids = Vec::new();
    while j + 5 <= end {
        let es_info = (((t[j + 3] & 0x0f) as usize) << 8) | t[j + 4] as usize;
        let entry = t.get(j..j + 5 + es_info)?;
        if Codec::from_stream_type(t[j]).is_audio() {
            pids.push((((t[j + 1] & 0x1f) as u16) << 8) | t[j + 2] as u16);
            kept.extend_from_slice(entry);
        }
        j += 5 + es_info;
    }
    let pcr = *pids.first()?;
    let mut sec = t[..12 + info_len].to_vec();
    sec[8] = 0xe0 | (pcr >> 8) as u8;
    sec[9] = pcr as u8;
    sec.extend_from_slice(&kept);
    let new_len = sec.len() - 3 + 4;
    sec[1] = (sec[1] & 0xf0) | ((new_len >> 8) as u8 & 0x0f);
    sec[2] = new_len as u8;
    let crc = crc32_mpeg2(&sec);
    sec.extend_from_slice(&crc.to_be_bytes());
    let mut out = vec![0u8];
    out.extend_from_slice(&sec);
    Some((out, pids))
}

/// A segment with its video taken out: the PAT, a PMT listing only the
/// audio, and the audio packets. What "Audio only" streams (a few % of the
/// video rung's bytes); None when the segment can't be split (the caller
/// serves it whole).
pub fn audio_only(data: &[u8]) -> Option<Vec<u8>> {
    let start = (0..PACKET.min(data.len())).find(|&i| data[i] == 0x47 && data.get(i + PACKET).is_none_or(|b| *b == 0x47))?;
    let mut out = Vec::with_capacity(data.len() / 8);
    let mut pmt_pid: Option<u16> = None;
    let mut audio: Vec<u16> = Vec::new();
    let mut i = start;
    while i + PACKET <= data.len() {
        let p = &data[i..i + PACKET];
        i += PACKET;
        if p[0] != 0x47 {
            continue;
        }
        let pid = (((p[1] & 0x1f) as u16) << 8) | p[2] as u16;
        let afc = (p[3] >> 4) & 0x3;
        let off = match afc {
            1 => 4,
            3 => 5 + p[4] as usize,
            _ => PACKET,
        };
        if pid == 0 {
            if let Some(pmt) = p.get(off..).filter(|_| p[1] & 0x40 != 0).and_then(pat_pmt_pid) {
                pmt_pid = Some(pmt);
            }
            out.extend_from_slice(p);
        } else if Some(pid) == pmt_pid {
            if p[1] & 0x40 == 0 || off >= PACKET {
                continue;
            }
            let (payload, pids) = audio_pmt(&p[off..])?;
            audio = pids;
            let mut np = vec![p[0], p[1], p[2], 0x10 | (p[3] & 0x0f)];
            np.extend_from_slice(&payload);
            if np.len() > PACKET {
                return None;
            }
            np.resize(PACKET, 0xff);
            out.extend_from_slice(&np);
        } else if audio.contains(&pid) {
            out.extend_from_slice(p);
        }
    }
    (!audio.is_empty()).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn packet(pid: u16, pusi: bool, payload: &[u8]) -> Vec<u8> {
        let mut p = vec![0x47, ((pusi as u8) << 6) | ((pid >> 8) as u8 & 0x1f), pid as u8, 0x10];
        p.extend_from_slice(payload);
        p.resize(PACKET, 0xff);
        p
    }

    fn pat() -> Vec<u8> {
        // pointer, table 0, section len 13, ts id, version, sections, program 1 -> PMT 0x1000, CRC.
        packet(0, true, &[0, 0x00, 0xb0, 0x0d, 0, 1, 0xc1, 0, 0, 0, 1, 0xf0, 0x00, 0, 0, 0, 0])
    }

    fn pmt() -> Vec<u8> {
        // H.264 on 0x100, AAC on 0x101.
        packet(0x1000, true, &[0, 0x02, 0xb0, 0x17, 0, 1, 0xc1, 0, 0, 0xe1, 0x00, 0xf0, 0x00, 0x1b, 0xe1, 0x00, 0xf0, 0x00, 0x0f, 0xe1, 0x01, 0xf0, 0x00, 0, 0, 0, 0])
    }

    #[test]
    fn first_frame_ends_at_the_next_video_pes() {
        let mut data = pat();
        data.extend(pmt());
        data.extend(packet(0x100, true, &[0, 0, 1, 0xe0]));
        data.extend(packet(0x100, false, &[1, 2, 3]));
        data.extend(packet(0x101, true, &[0, 0, 1, 0xc0]));
        data.extend(packet(0x100, false, &[4, 5, 6]));
        let second = data.len();
        data.extend(packet(0x100, true, &[0, 0, 1, 0xe0]));
        assert_eq!(first_frame_len(&data, false), Some(second));
        // Cut before the next frame: unknown, unless it is the whole segment.
        assert_eq!(first_frame_len(&data[..second], false), None);
        assert_eq!(first_frame_len(&data[..second], true), Some(second));
        // The demuxer still reads the same tables.
        let d = demux(&data);
        assert_eq!(d.video_codec, Some(Codec::H264));
        assert_eq!(d.audio_codec, Some(Codec::Aac));
    }

    #[test]
    fn audio_only_keeps_tables_and_audio() {
        assert_eq!(crc32_mpeg2(b"123456789"), 0x0376_e6e7);
        let mut data = pat();
        data.extend(pmt());
        data.extend(packet(0x100, true, &[0, 0, 1, 0xe0]));
        data.extend(packet(0x101, true, &[0, 0, 1, 0xc0, 9]));
        data.extend(packet(0x100, false, &[1, 2, 3]));
        let out = audio_only(&data).expect("split");
        assert_eq!(out.len(), 3 * PACKET);
        let d = demux(&out);
        assert_eq!(d.video_codec, None);
        assert_eq!(d.audio_codec, Some(Codec::Aac));
        // The new PMT's CRC checks out (CRC over section incl. CRC = 0).
        let pmt = &out[PACKET + 5..];
        let len = 3 + ((((pmt[1] & 0x0f) as usize) << 8) | pmt[2] as usize);
        assert_eq!(crc32_mpeg2(&pmt[..len]), 0);
        // PCR now on the audio PID.
        assert_eq!((((pmt[8] & 0x1f) as u16) << 8) | pmt[9] as u16, 0x101);
        assert!(audio_only(&[0u8; 400]).is_none());
    }

    #[test]
    fn garbage_has_no_frame() {
        assert_eq!(first_frame_len(&[0u8; 1000], true), None);
        assert_eq!(first_frame_len(&[], true), None);
    }
}
