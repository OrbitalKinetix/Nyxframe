# server/src/watch — to do

Watching & browsing features (2026-12-07). Overview in `mod.rs`; the project list is in `rust/TODO.md`.

## Done
- profiles.rs, hide.rs, progress.rs, queue.rs, notes.rs, prefs.rs: per-profile viewer state (`who()` resolves user + profile)
- audio.rs: one decode per video (nice 15, own thread) → loudness, silences, fingerprints; audio-only HLS from finished TS rungs
- skips.rs (series intro/recap/credits), sponsor.rs (SponsorBlock, cached), chapters.rs (auto chapters), transcript.rs
- premieres.rs (job every 20 s), channels.rs (schedule cached per UTC day), search.rs (pg_trgm suggest + fuzzy), pages.rs

## Open
- [ ] Measure `audio_scan` CPU on the first full sweep; lower its batch if Admin > Speed shows p95 growth
- [ ] `skips::kinds_for` is unused (meant for skip badges on series pages)
- [ ] Profile management API is complete; apps only switch (website manages)
