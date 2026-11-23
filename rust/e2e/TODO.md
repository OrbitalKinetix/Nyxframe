# e2e (nyx-e2e) — to do

End-to-end checks of a running site in Rust (reqwest + chromiumoxide). Outside the workspace (own Cargo.lock),
so server builds never compile Chromium bindings. Replaces the old scratchpad Playwright (Node) script.

    NYX_E2E_URL=http://127.0.0.1:8788 cargo run --release    # optional NYX_E2E_USER/PASS, NYX_E2E_VIDEO, CHROME

- [x] HTTP: status, home (public module, Server-Timing, compression), WASM Brotli + immutable, sign-in redirects,
      HLS masters (no HEVC for Chrome, CODECS + private for Apple), feeds, unknown user 404 (2026-11-22)
- [x] Browser: 8 public pages boot without exceptions, quick jump, player plays, embed, two-tab party, signed-in
      pages on the full module (2026-11-22)
- [x] CI: .github/workflows/e2e.yml (repo variable NYX_E2E_URL, secrets NYX_E2E_USER / NYX_E2E_PASS)
- [ ] First run (needs the stack up); generate Cargo.lock; set the repo variable
- [ ] Port the remaining old checks: upload, Studio edit, appearance autosave, messages, playlists (need a test account)
