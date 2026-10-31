//! Repackages real Nyxframe segments when they're present (set
//! NYX_TS_DIR) and writes init+segments for ffprobe to check.

#[test]
fn real_segments() {
    let Ok(dir) = std::env::var("NYX_TS_DIR") else { return };
    for prefix in ["720", "orig"] {
        let mut t = nyxframe_player::transmux::Transmuxer::new();
        let mut out = Vec::new();
        for (i, seg) in ["00000", "00001"].iter().enumerate() {
            let data = std::fs::read(format!("{dir}/{prefix}_{seg}.ts")).unwrap();
            let o = t.push(&data, prefix, i as f64 * 6.0).unwrap();
            println!("{prefix} seg {i}: codecs={} start={:.3} end={:.3} init={} bytes={}", o.codecs, o.start, o.end, o.init.is_some(), o.data.len());
            if let Some(init) = o.init {
                out.extend(init);
            }
            out.extend(o.data);
        }
        std::fs::write(format!("{dir}/{prefix}_out.mp4"), out).unwrap();
    }
}
