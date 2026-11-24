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

/// Cuts each `<name>.ts` in NYX_IFRAME_DIR to its first frame (what the
/// I-frame playlist's byte range asks for) as `<name>.first.ts`, so ffmpeg
/// can check the cut decodes to a picture.
#[test]
fn real_first_frames() {
    let Ok(dir) = std::env::var("NYX_IFRAME_DIR") else { return };
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".ts") || name.ends_with(".first.ts") {
            continue;
        }
        let data = std::fs::read(e.path()).unwrap();
        let len = nyxframe_player::ts::first_frame_len(&data, true).expect("a first frame");
        println!("{name}: {} of {} bytes", len, data.len());
        assert!(len < data.len() / 2, "the first frame should be a small part of {name}");
        std::fs::write(format!("{dir}/{}.first.ts", name.trim_end_matches(".ts")), &data[..len]).unwrap();
    }
}
