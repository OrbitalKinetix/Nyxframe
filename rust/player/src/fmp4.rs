//! Fragmented MP4 (ISO BMFF) writing: the init segment (ftyp + moov) and
//! media fragments (moof + mdat) that Media Source Extensions accept.

pub const VIDEO_TRACK: u32 = 1;
pub const AUDIO_TRACK: u32 = 2;
pub const VIDEO_TIMESCALE: u32 = 90_000;

fn bx(kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(body.len() + 8);
    out.extend_from_slice(&((body.len() + 8) as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(body);
    out
}

fn full(kind: &[u8; 4], version: u8, flags: u32, body: &[u8]) -> Vec<u8> {
    let mut b = Vec::with_capacity(body.len() + 4);
    b.push(version);
    b.extend_from_slice(&flags.to_be_bytes()[1..]);
    b.extend_from_slice(body);
    bx(kind, &b)
}

fn cat(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

fn matrix() -> Vec<u8> {
    MATRIX.iter().flat_map(|v| v.to_be_bytes()).collect()
}

#[derive(Debug, Clone)]
pub struct VideoConfig {
    pub sps: Vec<u8>,
    pub pps: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl VideoConfig {
    /// RFC 6381 codec string, e.g. "avc1.64001f".
    pub fn codec(&self) -> String {
        format!("avc1.{:02x}{:02x}{:02x}", self.sps.get(1).unwrap_or(&0x64), self.sps.get(2).unwrap_or(&0), self.sps.get(3).unwrap_or(&0x1f))
    }
}

#[derive(Debug, Clone)]
pub struct AudioConfig {
    pub object_type: u8,
    pub sample_rate: u32,
    pub channels: u16,
    pub asc: Vec<u8>,
}

impl AudioConfig {
    pub fn codec(&self) -> String {
        format!("mp4a.40.{}", self.object_type)
    }
}

fn tkhd(track: u32, width: u32, height: u32, audio: bool) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&[0; 8]); // creation, modification
    b.extend_from_slice(&track.to_be_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&[0; 4]); // duration
    b.extend_from_slice(&[0; 8]);
    b.extend_from_slice(&[0, 0, 0, 0]); // layer, alternate group
    b.extend_from_slice(if audio { &[1, 0] } else { &[0, 0] });
    b.extend_from_slice(&[0, 0]);
    b.extend(matrix());
    b.extend_from_slice(&(width << 16).to_be_bytes());
    b.extend_from_slice(&(height << 16).to_be_bytes());
    full(b"tkhd", 0, 3, &b)
}

fn mdhd(timescale: u32) -> Vec<u8> {
    let mut b = vec![0; 8];
    b.extend_from_slice(&timescale.to_be_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&[0x55, 0xc4, 0, 0]); // "und"
    full(b"mdhd", 0, 0, &b)
}

fn hdlr(kind: &[u8; 4], name: &str) -> Vec<u8> {
    let mut b = vec![0; 4];
    b.extend_from_slice(kind);
    b.extend_from_slice(&[0; 12]);
    b.extend_from_slice(name.as_bytes());
    b.push(0);
    full(b"hdlr", 0, 0, &b)
}

fn dinf() -> Vec<u8> {
    let url = full(b"url ", 0, 1, &[]);
    let mut dref = 1u32.to_be_bytes().to_vec();
    dref.extend(url);
    bx(b"dinf", &full(b"dref", 0, 0, &dref))
}

fn stbl(entry: Vec<u8>) -> Vec<u8> {
    let mut stsd = 1u32.to_be_bytes().to_vec();
    stsd.extend(entry);
    cat(&[
        full(b"stsd", 0, 0, &stsd),
        full(b"stts", 0, 0, &[0; 4]),
        full(b"stsc", 0, 0, &[0; 4]),
        full(b"stsz", 0, 0, &[0; 8]),
        full(b"stco", 0, 0, &[0; 4]),
    ])
}

fn avc1(v: &VideoConfig) -> Vec<u8> {
    let mut avcc = vec![1, *v.sps.get(1).unwrap_or(&0x64), *v.sps.get(2).unwrap_or(&0), *v.sps.get(3).unwrap_or(&0x1f), 0xff, 0xe1];
    avcc.extend_from_slice(&(v.sps.len() as u16).to_be_bytes());
    avcc.extend_from_slice(&v.sps);
    avcc.push(1);
    avcc.extend_from_slice(&(v.pps.len() as u16).to_be_bytes());
    avcc.extend_from_slice(&v.pps);
    let mut b = vec![0; 6];
    b.extend_from_slice(&1u16.to_be_bytes());
    b.extend_from_slice(&[0; 16]);
    b.extend_from_slice(&(v.width as u16).to_be_bytes());
    b.extend_from_slice(&(v.height as u16).to_be_bytes());
    b.extend_from_slice(&0x0048_0000u32.to_be_bytes());
    b.extend_from_slice(&0x0048_0000u32.to_be_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&1u16.to_be_bytes());
    b.extend_from_slice(&[0; 32]);
    b.extend_from_slice(&[0x00, 0x18, 0xff, 0xff]);
    b.extend(bx(b"avcC", &avcc));
    bx(b"avc1", &b)
}

fn descriptor(tag: u8, body: &[u8]) -> Vec<u8> {
    let mut out = vec![tag];
    // Four-byte length form, as most muxers write it.
    let n = body.len() as u32;
    out.extend_from_slice(&[0x80 | ((n >> 21) & 0x7f) as u8, 0x80 | ((n >> 14) & 0x7f) as u8, 0x80 | ((n >> 7) & 0x7f) as u8, (n & 0x7f) as u8]);
    out.extend_from_slice(body);
    out
}

fn mp4a(a: &AudioConfig) -> Vec<u8> {
    let dsi = descriptor(0x05, &a.asc);
    let mut dcd = vec![0x40, 0x15, 0, 0, 0];
    dcd.extend_from_slice(&[0; 8]);
    dcd.extend(dsi);
    let mut es = vec![0, 0, 0];
    es.extend(descriptor(0x04, &dcd));
    es.extend(descriptor(0x06, &[0x02]));
    let esds = full(b"esds", 0, 0, &descriptor(0x03, &es));
    let mut b = vec![0; 6];
    b.extend_from_slice(&1u16.to_be_bytes());
    b.extend_from_slice(&[0; 8]);
    b.extend_from_slice(&a.channels.to_be_bytes());
    b.extend_from_slice(&16u16.to_be_bytes());
    b.extend_from_slice(&[0; 4]);
    b.extend_from_slice(&(a.sample_rate << 16).to_be_bytes());
    b.extend(esds);
    bx(b"mp4a", &b)
}

fn trex(track: u32) -> Vec<u8> {
    let mut b = track.to_be_bytes().to_vec();
    b.extend_from_slice(&1u32.to_be_bytes());
    b.extend_from_slice(&[0; 12]);
    full(b"trex", 0, 0, &b)
}

/// ftyp + moov for whichever tracks are present.
pub fn init_segment(video: Option<&VideoConfig>, audio: Option<&AudioConfig>) -> Vec<u8> {
    let ftyp = bx(b"ftyp", b"isom\0\0\0\x01isomiso6avc1mp41");
    let mut mvhd = vec![0; 8];
    mvhd.extend_from_slice(&1000u32.to_be_bytes());
    mvhd.extend_from_slice(&[0; 4]);
    mvhd.extend_from_slice(&0x0001_0000u32.to_be_bytes());
    mvhd.extend_from_slice(&[1, 0]);
    mvhd.extend_from_slice(&[0; 10]);
    mvhd.extend(matrix());
    mvhd.extend_from_slice(&[0; 24]);
    mvhd.extend_from_slice(&0xffff_ffffu32.to_be_bytes());
    let mut moov = vec![full(b"mvhd", 0, 0, &mvhd)];
    let mut mvex = Vec::new();
    if let Some(v) = video {
        let minf = bx(b"minf", &cat(&[full(b"vmhd", 0, 1, &[0; 8]), dinf(), bx(b"stbl", &stbl(avc1(v)))]));
        let mdia = bx(b"mdia", &cat(&[mdhd(VIDEO_TIMESCALE), hdlr(b"vide", "VideoHandler"), minf]));
        moov.push(bx(b"trak", &cat(&[tkhd(VIDEO_TRACK, v.width, v.height, false), mdia])));
        mvex.push(trex(VIDEO_TRACK));
    }
    if let Some(a) = audio {
        let minf = bx(b"minf", &cat(&[full(b"smhd", 0, 0, &[0; 4]), dinf(), bx(b"stbl", &stbl(mp4a(a)))]));
        let mdia = bx(b"mdia", &cat(&[mdhd(a.sample_rate), hdlr(b"soun", "SoundHandler"), minf]));
        moov.push(bx(b"trak", &cat(&[tkhd(AUDIO_TRACK, 0, 0, true), mdia])));
        mvex.push(trex(AUDIO_TRACK));
    }
    moov.push(bx(b"mvex", &cat(&mvex)));
    cat(&[ftyp, bx(b"moov", &cat(&moov))])
}

#[derive(Debug, Clone)]
pub struct Sample {
    pub duration: u32,
    pub size: u32,
    pub keyframe: bool,
    /// Composition offset (PTS - DTS), in the track's timescale.
    pub cto: i32,
}

/// One track's run inside a fragment.
pub struct Run<'a> {
    pub track: u32,
    pub base_decode_time: u64,
    pub samples: &'a [Sample],
    pub data: &'a [u8],
}

fn traf(run: &Run, data_offset: i32) -> Vec<u8> {
    let tfhd = full(b"tfhd", 0, 0x020000, &run.track.to_be_bytes());
    let tfdt = full(b"tfdt", 1, 0, &run.base_decode_time.to_be_bytes());
    let mut t = (run.samples.len() as u32).to_be_bytes().to_vec();
    t.extend_from_slice(&data_offset.to_be_bytes());
    for s in run.samples {
        t.extend_from_slice(&s.duration.to_be_bytes());
        t.extend_from_slice(&s.size.to_be_bytes());
        let flags: u32 = if s.keyframe { 0x0200_0000 } else { 0x0101_0000 };
        t.extend_from_slice(&flags.to_be_bytes());
        t.extend_from_slice(&s.cto.to_be_bytes());
    }
    let trun = full(b"trun", 1, 0x000f01, &t);
    bx(b"traf", &cat(&[tfhd, tfdt, trun]))
}

/// moof + mdat holding each run's samples back to back.
pub fn fragment(sequence: u32, runs: &[Run]) -> Vec<u8> {
    let runs: Vec<&Run> = runs.iter().filter(|r| !r.samples.is_empty()).collect();
    let mfhd = full(b"mfhd", 0, 0, &sequence.to_be_bytes());
    // First pass to learn the moof size (offsets don't change its length).
    let draft: Vec<u8> = cat(&[mfhd.clone(), runs.iter().map(|r| traf(r, 0)).collect::<Vec<_>>().concat()]);
    let moof_size = draft.len() + 8;
    let mut offset = moof_size + 8;
    let mut trafs = Vec::new();
    for r in &runs {
        trafs.push(traf(r, offset as i32));
        offset += r.data.len();
    }
    let moof = bx(b"moof", &cat(&[mfhd, trafs.concat()]));
    let mut mdat_body = Vec::with_capacity(offset);
    for r in &runs {
        mdat_body.extend_from_slice(r.data);
    }
    cat(&[moof, bx(b"mdat", &mdat_body)])
}
