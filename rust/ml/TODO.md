# ml (nyxframe-ml) — to do

Local AI in Rust (candle on the CPU): Whisper speech-to-text for captions + transcripts, CLIP embeddings for
search by meaning. Used by `server/src/localai.rs`. Model files download into `<drive>/_models/`.

- [x] Whisper (base, multilingual): mel bank computed (`mel.rs`), greedy decode with OpenAI's timestamp rules,
      window seek to the last complete timestamp, no-speech + compression-ratio guards, language detection, VTT
- [x] CLIP ViT-B/32: text and image halves load separately; CLIP preprocessing (bicubic, centre crop, mean/std)
- [x] Niced rayon pool (`init_threads`)
- [ ] First build + unit tests (`cargo test -p nyxframe-ml --no-fail-fast`); check mel values against OpenAI's npz
- [ ] Measure Whisper speed (x realtime) and peak RAM on this machine; consider whisper-small if fast enough
- [ ] Temperature fallback (0.2...1.0) when a window fails the guards, instead of dropping it
- [ ] Chapters from transcript topic changes (suggestions in Studio)
