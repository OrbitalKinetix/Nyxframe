// Nyxframe player. The Rust engine (WebAssembly, nyxframe_player_web)
// decides what to fetch, picks quality and repackages MPEG-TS into MP4;
// this file does the browser I/O (fetch, Media Source) and draws the
// controls. Works in three modes: engine (Media Source), native HLS
// (Safari without Media Source) and the plain file.

const ENGINE_URL = "__ENGINE_JS__";
const ENGINE_WASM = "__ENGINE_WASM__";
// Nocturne features (heatmap, comment moments, scenes, clips) are Rust: rust/nocturne-web.
const NOCTURNE_JS = "__NOCTURNE_JS__";
const NOCTURNE_WASM = "__NOCTURNE_WASM__";
let enginePromise = null;
function loadEngine() {
  if (!enginePromise) enginePromise = import(ENGINE_URL).then(async (m) => { await m.default({ module_or_path: ENGINE_WASM }); return m; });
  return enginePromise;
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
// Plain Media Source only: iPhone Safari's ManagedMediaSource evicts and
// throttles on its own schedule, and Safari plays HLS natively anyway.
const MS = () => window.MediaSource;
const PROBE_TYPE = 'video/mp4; codecs="avc1.640028,mp4a.40.2"';

/// GET with retries: honours 503 + Retry-After (a rendition still
/// starting to encode) and retries dropped connections.
async function fetchRetry(url, { signal, binary = false, budget = 180000, withUrl = false, timing = null } = {}) {
  const until = Date.now() + budget;
  let attempt = 0;
  for (;;) {
    let r;
    try {
      r = await fetch(url, { credentials: "same-origin", signal });
    } catch (e) {
      if (signal && signal.aborted) throw e;
      if (Date.now() > until || attempt++ > 6) throw e;
      await sleep(500 * attempt);
      continue;
    }
    if (r.status === 503 && Date.now() < until) {
      const wait = parseFloat(r.headers.get("retry-after") || "3");
      await sleep(Math.min(15, Math.max(1, wait)) * 1000);
      continue;
    }
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    if (timing) timing.headers = performance.now();
    if (binary) return new Uint8Array(await r.arrayBuffer());
    const text = await r.text();
    return withUrl ? { text, url: r.url } : text;
  }
}

/// Streams an HLS master playlist into a <video> through the Rust engine.
export class Stream {
  constructor(video, masterUrl, { onQualities, onError, onActive, onTop } = {}) {
    // Called instead of streaming the full-quality rung, when the page can
    // play the stored file itself (see NyxPlayer.load).
    this.onTop = onTop || null;
    this.video = video;
    this.url = masterUrl;
    this.onQualities = onQualities || (() => {});
    this.onError = onError || (() => {});
    this.onActive = onActive || (() => {});
    this.queue = [];
    this.busy = false;
    this.stopped = false;
    this.abort = null;
    this.codecs = null;
    this.mode = "none";
  }

  /// The engine path needs Media Source that can decode H.264 + AAC.
  static supported() {
    const Source = MS();
    try { return !!Source && Source.isTypeSupported(PROBE_TYPE); } catch (_) { return false; }
  }

  async start(startAt = 0) {
    const Source = MS();
    if (!Source) throw new Error("no media source");
    const [eng, master] = await Promise.all([loadEngine(), fetchRetry(this.url)]);
    this.mod = eng;
    this.engine = new eng.Engine(new URL(this.url, location.href).href, master);
    // Start Auto at what this browser measured last time, not at 480p.
    try { const bw = +localStorage.getItem("nyx.player.bandwidth"); if (bw > 0) this.engine.set_start_estimate(bw); } catch (_) {}
    this.names = Array.from(this.engine.qualities());
    // The full-quality rung (the stream copy, named by its size).
    this.top = this.names.findIndex((_, i) => /\/hls\/original\//.test(this.engine.playlist_url(i)));
    this.onQualities(this.engine.qualities());
    this.ms = new Source();
    this.video.src = URL.createObjectURL(this.ms);
    await new Promise((res) => this.ms.addEventListener("sourceopen", res, { once: true }));
    this.mode = "engine";
    this.startAt = startAt;
    this.engine.seek(startAt);
    this.video.addEventListener("seeking", () => this.onSeek());
    this.video.addEventListener("timeupdate", () => this.kick());
    this.loop();
  }

  async setQuality(index) {
    if (!this.engine) return;
    const t = this.video.currentTime;
    // Stop the old quality's download, drop what's buffered past the
    // playhead, and refetch from there at the new quality.
    this.engine.switch_quality(index, t + 0.5);
    if (this.abort) this.abort.abort();
    if (this.sb) {
      await this.whenIdle();
      this.flushAhead(t + 0.5);
      await this.whenIdle();
    }
    this.kick();
  }

  bufferedEnd(t) {
    const b = this.video.buffered;
    for (let i = 0; i < b.length; i++) if (b.start(i) <= t + 0.3 && b.end(i) > t) return b.end(i);
    return t;
  }

  onSeek() {
    const t = this.video.currentTime;
    if (this.bufferedEnd(t) - t > 0.5) return;
    if (this.abort) this.abort.abort();
    this.engine.seek(t);
    this.ended = false;
    this.kick();
  }

  /// Wake the loop early (seek, playhead moved, quality change).
  kick() {
    if (this.wake) this.wake();
    else if (!this.running && !this.stopped) this.loop();
  }

  stop() {
    this.stopped = true;
    if (this.abort) this.abort.abort();
  }

  async loop() {
    if (this.running || this.stopped) return;
    this.running = true;
    try {
      while (!this.stopped) {
        const t = this.video.currentTime;
        const plan = this.engine.plan(t, this.bufferedEnd(t));
        if (this.onTop && (plan.kind === "playlist" || plan.kind === "segment") && plan.variant === this.top) {
          this.stopped = true;
          this.onTop();
          break;
        }
        if (plan.kind === "playlist") {
          const pl = await fetchRetry(plan.url, { withUrl: true });
          this.engine.set_playlist(plan.variant, pl.text, pl.url);
          this.updateDuration();
          continue;
        }
        if (plan.kind === "segment") {
          this.abort = new AbortController();
          const timing = {};
          let bytes;
          try {
            bytes = await fetchRetry(plan.url, { signal: this.abort.signal, binary: true, timing });
          } catch (e) {
            if (this.abort.signal.aborted) continue;
            throw e;
          }
          // Body time only: the wait before the first byte (tunnel round
          // trip, a segment still being written) says nothing about how
          // much the connection can carry, and counting it kept Auto low.
          const secs = Math.max(0.05, (performance.now() - timing.headers) / 1000);
          this.engine.record_download(bytes.length, secs);
          const bw = this.engine.bandwidth();
          if (bw > 0) try { localStorage.setItem("nyx.player.bandwidth", String(Math.round(bw))); } catch (_) {}
          let out;
          try {
            out = this.engine.push(bytes, plan.variant, plan.index);
          } catch (e) {
            if (String(e).startsWith("unsupported")) {
              this.engine.mark_unsupported(plan.variant);
              if (!this.engine.playable()) throw new Error(String(e));
              this.engine.seek(this.video.currentTime);
              continue;
            }
            throw e;
          }
          this.onActive(this.engine.active_quality());
          await this.append(out);
          this.trimBehind();
          continue;
        }
        if (plan.kind === "end") {
          this.updateDuration();
          if (this.ms.readyState === "open" && !this.sb?.updating) {
            try { this.ms.endOfStream(); } catch (_) {}
          }
          this.ended = true;
          await this.idle(2000);
          continue;
        }
        if (plan.kind === "wait") {
          if (plan.reload) {
            await this.idle(plan.seconds * 1000);
            try { const pl = await fetchRetry(plan.url, { withUrl: true }); this.engine.set_playlist(plan.variant, pl.text, pl.url); this.updateDuration(); } catch (_) {}
          } else {
            await this.idle(plan.seconds * 1000);
          }
          continue;
        }
        throw new Error("This video can't play in this browser.");
      }
    } catch (e) {
      if (!this.stopped) this.onError(e);
    } finally {
      this.running = false;
    }
  }

  idle(ms) {
    return new Promise((res) => {
      const t = setTimeout(() => { this.wake = null; res(); }, ms);
      this.wake = () => { clearTimeout(t); this.wake = null; res(); };
    });
  }

  updateDuration() {
    const d = this.engine.duration();
    if (d > 0 && this.ms.readyState === "open" && !(this.sb && this.sb.updating)) {
      if (!isFinite(this.ms.duration) || this.ms.duration < d || this.engine.ended()) {
        try { this.ms.duration = d; } catch (_) {}
      }
    }
  }

  async append(out) {
    const type = `video/mp4; codecs="${out.codecs}"`;
    if (!this.sb) {
      this.sb = this.ms.addSourceBuffer(type);
      this.sb.mode = "segments";
      this.codecs = out.codecs;
    } else if (out.codecs !== this.codecs && this.sb.changeType) {
      await this.whenIdle();
      this.sb.changeType(type);
      this.codecs = out.codecs;
    }
    if (out.init) await this.appendBuffer(out.init);
    await this.appendBuffer(out.data);
    this.updateDuration();
  }

  whenIdle() {
    return this.sb.updating ? new Promise((r) => this.sb.addEventListener("updateend", r, { once: true })) : Promise.resolve();
  }

  async appendBuffer(bytes) {
    await this.whenIdle();
    try {
      this.sb.appendBuffer(bytes);
    } catch (e) {
      if (e.name !== "QuotaExceededError") throw e;
      this.trimBehind(10);
      await this.whenIdle();
      this.sb.appendBuffer(bytes);
    }
    await this.whenIdle();
  }

  /// Keep about a minute behind the playhead; free the rest.
  trimBehind(keep = 60) {
    const t = this.video.currentTime;
    if (!this.sb || this.sb.updating || t < keep + 10) return;
    try { this.sb.remove(0, t - keep); } catch (_) {}
  }

  flushAhead(from) {
    if (!this.sb || this.sb.updating) return;
    const d = isFinite(this.ms.duration) ? this.ms.duration : 1e9;
    if (from < d) try { this.sb.remove(from, d); } catch (_) {}
  }
}

// ---- the player UI -----------------------------------------------------------------------------

const ICONS = {
  play: "M8 5v14l11-7z",
  pause: "M7 5h4v14H7zM13 5h4v14h-4z",
  back: "M11 7 6 12l5 5M18 7l-5 5 5 5",
  fwd: "M13 7l5 5-5 5M6 7l5 5-5 5",
  vol: "M5 9v6h4l5 4V5L9 9zM16 9a4 4 0 0 1 0 6M18.5 6.5a8 8 0 0 1 0 11",
  mute: "M5 9v6h4l5 4V5L9 9zM17 9l5 6M22 9l-5 6",
  cc: "M4 6h16v12H4zM10 10.5a2 2 0 1 0 0 3M16 10.5a2 2 0 1 0 0 3",
  gear: "M12 15a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM19 12l2-1-1-3-2 .2-1.3-1.3L17 5l-3-1-1 2h-2L10 4 7 5l.3 2L6 8.3 4 8l-1 3 2 1v1.5L3 15l1 3 2-.2L7.3 19 7 21l3 1 1-2h2l1 2 3-1-.3-2 1.3-1.3 2 .3 1-3-2-1z",
  pip: "M4 5h16v14H4zM12 12h6v5h-6z",
  theater: "M3 7h18v10H3z",
  full: "M4 9V4h5M20 9V4h-5M4 15v5h5M20 15v5h-5",
  exit: "M9 4v5H4M15 4v5h5M9 20v-5H4M15 20v-5h5",
  replay: "M4 12a8 8 0 1 0 2.3-5.6M4 4v5h5",
  prevch: "M6 6v12M18 6l-9 6 9 6z",
  nextch: "M18 6v12M6 6l9 6-9 6z",
};
const icon = (n) => `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="${ICONS[n]}"/></svg>`;
const pref = {
  get(k, d) { try { const v = localStorage.getItem(`nyx.player.${k}`); return v === null ? d : JSON.parse(v); } catch (_) { return d; } },
  set(k, v) { try { localStorage.setItem(`nyx.player.${k}`, JSON.stringify(v)); } catch (_) {} },
};
const fmt = (s) => {
  s = Math.max(0, Math.floor(s || 0));
  const h = Math.floor(s / 3600), m = Math.floor(s / 60) % 60, x = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${x}` : `${m}:${x}`;
};

export class NyxPlayer {
  /// opts: { id, qs, poster, resume, direct, directPlay, signedIn, next: {href, title, thumb} }
  constructor(root, opts) {
    this.root = root;
    this.o = opts;
    this.saved = 0;
    this.lastSave = 0;
    this.qualityNames = [];
    root.classList.add("nyxp");
    root.innerHTML = `
      <video playsinline preload="metadata"${opts.poster ? ` poster="${opts.poster}"` : ""}></video>
      <div class="nyxp-shade"></div>
      <div class="nyxp-spin" hidden></div>
      <button class="nyxp-big" aria-label="Play">${icon("play")}</button>
      <div class="nyxp-flash" aria-hidden="true"></div>
      <div class="nyxp-toast" hidden></div>
      <div class="nyxp-error" hidden><p></p><button class="nyxp-retry">${icon("replay")} Try again</button></div>
      <div class="nyxp-next" hidden></div>
      <div class="nyxp-ui">
        <div class="nyxp-bar" role="slider" aria-label="Seek" tabindex="0">
          <div class="nyxp-track"><div class="nyxp-buf"></div><div class="nyxp-played"></div><div class="nyxp-ab" hidden></div></div>
          <div class="nyxp-marks"></div>
          <div class="nyxp-knob"></div>
          <div class="nyxp-hover" hidden><div class="nyxp-thumb"></div><em></em><span></span></div>
        </div>
        <div class="nyxp-row">
          <button data-a="play" aria-label="Play">${icon("play")}</button>
          <button data-a="back" aria-label="Back 10 seconds">${icon("back")}</button>
          <button data-a="fwd" aria-label="Forward 10 seconds">${icon("fwd")}</button>
          <div class="nyxp-vol"><button data-a="mute" aria-label="Mute">${icon("vol")}</button><input type="range" min="0" max="1" step="0.05" aria-label="Volume"></div>
          <span class="nyxp-time">0:00 / 0:00</span>
          <button class="nyxp-chname" data-a="chapters" hidden></button>
          <span class="nyxp-grow"></span>
          <button data-a="cc" aria-label="Captions" hidden>${icon("cc")}</button>
          <div class="nyxp-menuwrap"><button data-a="settings" aria-label="Settings">${icon("gear")}<b class="nyxp-badge"></b></button><div class="nyxp-menu" hidden></div></div>
          <button data-a="pip" aria-label="Picture in picture">${icon("pip")}</button>
          <button data-a="theater" aria-label="Theater mode">${icon("theater")}</button>
          <button data-a="full" aria-label="Full screen">${icon("full")}</button>
        </div>
      </div>`;
    this.v = root.querySelector("video");
    this.$ = (s) => root.querySelector(s);
    // Playback telemetry (same endpoint and fields as the apps): sent once,
    // on an error or when the page goes away.
    this.stats = { t0: performance.now(), firstFrame: null, stalls: 0, stallMs: 0, stallAt: 0, fallbacks: 0, recoveries: 0, errorCode: null, sent: false };
    this.recoverTries = 0;
    this.v.volume = pref.get("volume", 1);
    this.v.muted = pref.get("muted", false);
    this.v.playbackRate = pref.get("speed", 1);
    if (!document.pictureInPictureEnabled) this.$("[data-a=pip]").hidden = true;
    this.v.loop = pref.get("loop", false);
    this.bind();
    this.load();
    this.setupAmbient();
    this.setupMini();
    this.setupMediaSession();
    (window.__nyxNocturne ??= import(NOCTURNE_JS).then(async (m) => { await m.default({ module_or_path: NOCTURNE_WASM }); return m; })).then((m) => { this.noct = new m.Player(root, this.v, JSON.stringify(opts)); if (this.extrasJson) this.noct.extras(this.extrasJson); this.renderMenu(); }).catch(() => {});
  }

  masterUrl() {
    // v=3: the ladder changed (browsers held the old master for a year).
    const qs = this.o.qs || "";
    return `/api/media/${this.o.id}/hls/master.m3u8${qs}${qs ? "&" : "?"}v=3`;
  }

  async load() {
    const explicit = this.o.start != null && isFinite(this.o.start); // a link's ?t=
    const startAt = explicit ? +this.o.start : this.o.resume || 0;
    // "direct" was the old "Source file" choice: now the top rung.
    if (pref.get("quality", "auto") === "direct") pref.set("quality", "auto");
    try {
      if (Stream.supported()) {
        this.stream = new Stream(this.v, this.masterUrl(), {
          onQualities: (names) => { this.qualityNames = Array.from(names); this.applyQualityPref(); this.renderMenu(); },
          onActive: (i) => { this.active = i; this.updateBadge(); },
          onError: (e) => this.fallback(e),
          // Full quality = the stored file when it plays as is: the top
          // rung is a copy of it rebuilt on the media drive (slow to write).
          onTop: this.o.direct && this.o.directPlay ? () => {
            const playing = !this.v.paused;
            this.playDirect();
            if (playing) this.v.play().catch(() => {});
            this.updateBadge();
          } : null,
        });
        await this.stream.start(startAt);
      } else if (this.v.canPlayType("application/vnd.apple.mpegurl")) {
        // Safari: its own HLS player, with our quality choices on top
        // (the names come from the server's master playlist).
        this.native = true;
        this.qualityNames = await fetch(this.masterUrl(), { credentials: "same-origin" })
          .then((r) => (r.ok ? r.text() : ""))
          .then((t) => Array.from(t.matchAll(/#EXT-X-STREAM-INF:[^\n]*NAME="([^"]+)"/g), (m) => m[1]))
          .catch(() => []);
        this.v.src = this.nativeUrl(pref.get("quality", "auto"));
        this.renderMenu();
      } else {
        this.playDirect();
      }
    } catch (e) {
      this.fallback(e);
    }
    this.v.addEventListener("loadedmetadata", () => (explicit ? this.seekTo(startAt) : this.resume(startAt)), { once: true });
    this.loadExtras();
    loadEngine().then((m) => { this.eng = m; }).catch(() => {});
  }

  /// Safari's native player: the master for Auto, else one rendition.
  nativeUrl(q) {
    const i = this.qualityNames.findIndex((n) => n.toLowerCase() === String(q).toLowerCase());
    if (i < 0) return this.masterUrl();
    // The first name is the full-quality stream copy.
    const key = i === 0 ? "original" : this.qualityNames[i].toLowerCase();
    return `/api/media/${this.o.id}/hls/${key}/playlist.m3u8${this.o.qs || ""}`;
  }

  playDirect() {
    if (!this.o.direct) throw new Error("No playable source.");
    if (this.stream) { this.stream.stop(); this.stream = null; }
    const t = this.v.currentTime;
    this.v.src = this.o.direct;
    if (t) this.v.addEventListener("loadedmetadata", () => { this.v.currentTime = t; }, { once: true });
    this.direct = true;
    this.renderMenu();
  }

  report(outcome, error) {
    const s = this.stats;
    if (s.sent || !this.o.id) return;
    s.sent = true;
    if (s.stallAt) { s.stallMs += performance.now() - s.stallAt; s.stallAt = 0; }
    const name = this.direct ? "direct" : (this.qualityNames[this.active] || (this.native ? "native" : "auto"));
    const body = JSON.stringify({
      outcome, quality: String(name).toLowerCase(), error: error ? String(error).slice(0, 200) : undefined,
      time_to_first_frame_ms: s.firstFrame, stall_count: s.stalls, stall_total_ms: Math.round(s.stallMs),
      quality_downgrade_count: s.fallbacks, recoveries: s.recoveries, media_error_code: s.errorCode, using_hls_js: false, client: "web",
    });
    const url = `/api/media/${this.o.id}/diagnostics/playback`;
    try {
      if (!navigator.sendBeacon || !navigator.sendBeacon(url, new Blob([body], { type: "application/json" }))) throw 0;
    } catch (_) {
      fetch(url, { method: "POST", credentials: "same-origin", keepalive: true, headers: { "Content-Type": "application/json" }, body }).catch(() => {});
    }
  }

  /// The file (or Safari's own HLS) dropped out: a network blip, Cloudflare
  /// cutting a long response, or the media drive answering late. Reload the
  /// same source at the same spot, waiting 1, 2, then 4 s, before falling
  /// back or showing an error. Returns false once the tries are used up.
  recover() {
    if (this.stream || this.recoverTries >= 3) return false;
    const v = this.v;
    const src = v.currentSrc || v.src;
    if (!src) return false;
    this.recoverTries++;
    this.stats.recoveries++;
    const at = v.currentTime || this.lastTime || this.o.resume || 0;
    const play = !v.paused || this.wantPlay;
    this.$(".nyxp-spin").hidden = false;
    clearTimeout(this.recoverTimer);
    this.recoverTimer = setTimeout(() => {
      v.addEventListener("loadedmetadata", () => {
        try { if (at) v.currentTime = at; } catch (_) {}
        if (play) v.play().catch(() => {});
      }, { once: true });
      v.src = src;
      v.load();
    }, 1000 * 2 ** (this.recoverTries - 1));
    return true;
  }

  fallback(err) {
    this.stats.fallbacks++;
    if (!this.direct && this.o.direct && this.o.directPlay) {
      try { this.playDirect(); this.v.play().catch(() => {}); return; } catch (_) {}
    }
    this.showError(err && err.message ? err.message : "This video couldn't load.");
  }

  showError(msg) {
    this.report("error", msg);
    this.$(".nyxp-error p").textContent = msg;
    this.$(".nyxp-error").hidden = false;
    this.$(".nyxp-spin").hidden = true;
  }

  async loadExtras() {
    try {
      const r = await fetch(`/api/media/${this.o.id}/playback-extras${this.o.qs || ""}`, { credentials: "same-origin" });
      const x = await r.json();
      this.extrasJson = JSON.stringify(x); if (this.noct) this.noct.extras(this.extrasJson);
      if (Array.isArray(x.chapters) && x.chapters.length > 1) {
        if (!this.eng) this.eng = await loadEngine();
        this.setChapters(x.chapters);
      }
      if (x.sprite && x.sprite.status === "ready" && x.sprite.vtt_url) {
        const text = await (await fetch(x.sprite.vtt_url, { credentials: "same-origin" })).text();
        const m = await loadEngine();
        this.thumbEngine = new m.Engine(location.href, "");
        this.thumbEngine.load_thumbnails(text, new URL(x.sprite.vtt_url, location.href).href);
      }
      if (x.captions && x.captions.status === "ready" && x.captions.vtt_url) {
        const tr = document.createElement("track");
        Object.assign(tr, { kind: "subtitles", label: "English (auto)", srclang: "en", src: x.captions.vtt_url });
        this.v.appendChild(tr);
        this.$("[data-a=cc]").hidden = false;
        if (pref.get("captions", false)) setTimeout(() => this.setCaptions(true), 300);
      }
    } catch (_) {}
  }

  /// Jump to `t` seconds (timestamps in the description call this).
  seekTo(t, play) {
    const v = this.v;
    if (!isFinite(t)) return;
    const go = () => { v.currentTime = Math.max(0, Math.min(t, (v.duration || t + 1) - 0.1)); if (play) v.play().catch(() => {}); };
    if (v.readyState >= 1) go(); else v.addEventListener("loadedmetadata", go, { once: true });
    this.poke();
  }

  // ---- chapters (worked out by the server from the description) --------------------------------
  setChapters(list) {
    if (!this.eng || !Array.isArray(list) || list.length < 2) return;
    this.chapters = new this.eng.Chapters(Float64Array.from(list.map((c) => +c.start || 0)), list.map((c) => String(c.title || "")));
    this.chaptersFit = false;
    this.fitChapters();
  }

  fitChapters() {
    const c = this.chapters, d = this.v.duration;
    if (!c || this.chaptersFit || !isFinite(d) || !d) return;
    this.chaptersFit = true;
    c.fit(d);
    if (!c.len()) { this.chapters = null; return; }
    const marks = this.$(".nyxp-marks");
    marks.innerHTML = "";
    for (let i = 1; i < c.len(); i++) {
      const m = document.createElement("i");
      m.style.left = `${(c.start(i) / d) * 100}%`;
      marks.appendChild(m);
    }
    this.root.classList.add("has-chapters");
    this.$(".nyxp-chname").hidden = false;
    this.paintChapter();
    this.renderMenu();
  }

  paintChapter() {
    const c = this.chapters;
    if (!c) return;
    const i = c.at(this.v.currentTime);
    if (i === this.chapterIndex) return;
    this.chapterIndex = i;
    this.$(".nyxp-chname").textContent = i >= 0 ? `· ${c.title(i)}` : "";
    // The chapter list on the watch page follows along.
    document.querySelectorAll(".chapters [data-seek]").forEach((b, k) => b.classList.toggle("on", k === i));
  }

  chapterJump(dir) {
    const c = this.chapters;
    if (!c) return false;
    const t = dir > 0 ? c.next_start(this.v.currentTime) : c.previous_start(this.v.currentTime);
    if (t < 0) return false;
    this.v.currentTime = t;
    const i = c.at(t);
    this.flash(i >= 0 ? c.title(i) : fmt(t));
    return true;
  }

  // ---- A-B repeat ------------------------------------------------------------------------------
  abStep() {
    const t = this.v.currentTime;
    if (this.abA == null) { this.abA = t; this.abB = null; this.flash(`Repeat from ${fmt(t)}…`); }
    else if (this.abB == null && t > this.abA + 0.5) { this.abB = t; this.flash(`Repeating ${fmt(this.abA)}–${fmt(t)}`); }
    else { this.abA = this.abB = null; this.flash("Repeat off"); }
    this.paintAb();
    this.renderMenu();
  }

  paintAb() {
    const el = this.$(".nyxp-ab"), d = this.v.duration;
    if (this.abA == null || !isFinite(d) || !d) { el.hidden = true; return; }
    const b = this.abB == null ? this.v.currentTime : this.abB;
    el.hidden = false;
    el.style.left = `${(this.abA / d) * 100}%`;
    el.style.width = `${(Math.max(0, b - this.abA) / d) * 100}%`;
    el.classList.toggle("open", this.abB == null);
  }

  // ---- frame stepping and snapshots -------------------------------------------------------------
  frameStep(dir) {
    const v = this.v;
    if (!v.paused) v.pause();
    const q = v.getVideoPlaybackQuality ? v.getVideoPlaybackQuality() : null;
    const fps = this.eng && q ? this.eng.estimate_fps(q.totalVideoFrames, this.playedSeconds || 0) : 0;
    const step = this.eng ? this.eng.frame_seconds(fps || this.fps || 0) : 1 / 30;
    if (fps) this.fps = fps;
    v.currentTime = Math.max(0, Math.min((v.duration || 1e9) - 0.01, v.currentTime + dir * step));
    this.flash(dir > 0 ? "Next frame" : "Previous frame");
  }

  snapshot() {
    const v = this.v;
    if (!v.videoWidth) return;
    const c = document.createElement("canvas");
    c.width = v.videoWidth; c.height = v.videoHeight;
    try {
      c.getContext("2d").drawImage(v, 0, 0);
      c.toBlob((b) => {
        if (!b) return;
        const a = document.createElement("a");
        const base = String(this.o.title || "nyxframe").replace(/[^\w\- ]+/g, "").trim().replace(/\s+/g, "-").slice(0, 60) || "nyxframe";
        a.href = URL.createObjectURL(b);
        a.download = `${base}-${fmt(v.currentTime).replace(/:/g, "-")}.png`;
        document.body.appendChild(a); a.click(); a.remove();
        setTimeout(() => URL.revokeObjectURL(a.href), 4000);
        this.flash("Frame saved");
      }, "image/png");
    } catch (_) { this.flash("Can't save this frame"); }
  }

  setCaptionSize(size) {
    pref.set("ccsize", size);
    this.root.dataset.cc = size;
    this.renderMenu();
  }

  resume(saved) {
    const d = this.v.duration;
    const at = this.eng ? this.eng.resume_position(saved, isFinite(d) ? d : 0) : (saved > 5 ? saved : 0);
    if (at > 0) {
      if (Math.abs(this.v.currentTime - at) > 1) this.v.currentTime = at;
      this.toast(`Resumed at ${fmt(at)}`, "Start over", () => { this.v.currentTime = 0; });
    }
  }

  // ---- quality ---------------------------------------------------------------------------------
  applyQualityPref() {
    const q = pref.get("quality", "auto");
    if (!this.stream || q === "auto") return;
    const i = this.stream.engine.quality_index(q);
    if (i >= 0) this.stream.engine.set_quality(i);
  }

  setQuality(name) {
    pref.set("quality", name);
    if (this.native) {
      const t = this.v.currentTime, playing = !this.v.paused;
      this.v.src = this.nativeUrl(name);
      this.v.addEventListener("loadedmetadata", () => { this.v.currentTime = t; if (playing) this.v.play().catch(() => {}); }, { once: true });
    }
    else if (this.direct || !this.stream) { location.reload(); return; }
    else this.stream.setQuality(name === "auto" ? -1 : this.stream.engine.quality_index(name));
    this.renderMenu();
    this.updateBadge();
  }

  updateBadge() {
    const b = this.$(".nyxp-badge");
    // Playing the stored file is the full-quality rung (listed first).
    const name = this.direct ? this.qualityNames[0] || "" : this.qualityNames[this.active] || "";
    const lines = parseInt(name, 10) || 0;
    b.textContent = lines >= 2160 ? "4K" : lines >= 1080 ? "HD" : "";
  }

  renderMenu() {
    const q = pref.get("quality", "auto");
    const speeds = this.eng ? Array.from(this.eng.speeds()) : [0.5, 0.75, 1, 1.25, 1.5, 2];
    const activeName = this.qualityNames[this.active];
    const c = this.chapters;
    const chapterList = c && c.len() ? `<div class="nyxp-mhead">Chapters</div><div class="nyxp-chlist">${Array.from({ length: c.len() }, (_, i) => `<button data-ch="${i}" class="${i === this.chapterIndex ? "on" : ""}"><span>${fmt(c.start(i))}</span>${c.title(i).replace(/[&<]/g, (x) => (x === "&" ? "&amp;" : "&lt;"))}</button>`).join("")}</div>` : "";
    const ab = this.abA == null ? "Repeat a section" : this.abB == null ? `Repeat from ${fmt(this.abA)} (set the end)` : `Repeating ${fmt(this.abA)}–${fmt(this.abB)}`;
    const hasCc = !this.$("[data-a=cc]").hidden;
    const cc = this.root.dataset.cc || "m";
    const qualities = [["auto", `Auto${q === "auto" && activeName ? ` (${activeName})` : ""}`], ...this.qualityNames.map((n) => [n, n])];
    this.$(".nyxp-menu").innerHTML = `
      <div class="nyxp-mhead">Quality</div>
      ${qualities.map(([k, l]) => `<button data-q="${k}" class="${q === k ? "on" : ""}">${l}</button>`).join("")}
      <div class="nyxp-mhead">Speed</div>
      <div class="nyxp-speeds">${speeds.map((s) => `<button data-s="${s}" class="${this.v.playbackRate === s ? "on" : ""}">${s}×</button>`).join("")}</div>
      ${chapterList}
      ${hasCc ? `<div class="nyxp-mhead">Caption size</div><div class="nyxp-speeds">${[["s", "Small"], ["m", "Normal"], ["l", "Large"], ["xl", "Huge"]].map(([k, l]) => `<button data-cc="${k}" class="${cc === k ? "on" : ""}">${l}</button>`).join("")}</div>` : ""}
      <div class="nyxp-mhead">Playback</div>
      <button data-t="ab" class="${this.abA != null ? "on" : ""}"><span>${ab}</span></button>
      <button data-t="snap"><span>Save this frame</span></button>
      <button data-t="loop" class="nyxp-tog ${this.v.loop ? "on" : ""}"><span>Loop</span><i></i></button>
      <button data-t="autonext" class="nyxp-tog ${pref.get("autonext", true) ? "on" : ""}"><span>Autoplay next</span><i></i></button>
      <button data-t="ambient" class="nyxp-tog ${pref.get("ambient", true) ? "on" : ""}"><span>Ambient glow</span><i></i></button>
      <button data-t="stats" class="nyxp-tog ${this.statsOn ? "on" : ""}"><span>Stats for nerds</span><i></i></button>
      <button data-t="keys"><span>Keyboard shortcuts</span></button>${this.noct ? this.noct.menu_html() : ""}`;
  }

  toggle(name) {
    if (this.noct && this.noct.menu_action(name)) { this.renderMenu(); return; }
    if (name === "loop") { this.v.loop = !this.v.loop; pref.set("loop", this.v.loop); this.flash(this.v.loop ? "Loop on" : "Loop off"); }
    if (name === "autonext") { const on = !pref.get("autonext", true); pref.set("autonext", on); this.flash(on ? "Autoplay next on" : "Autoplay next off"); }
    if (name === "ambient") { const on = !pref.get("ambient", true); pref.set("ambient", on); this.setupAmbient(); }
    if (name === "stats") this.setStats(!this.statsOn);
    if (name === "keys") this.showKeys();
    if (name === "ab") { this.abStep(); return; }
    if (name === "snap") { this.snapshot(); return; }
    this.renderMenu();
  }

  // ---- extras: ambient glow, mini player, stats, shortcuts, media session ---------------------
  setupAmbient() {
    const theatre = this.root.closest(".theatre");
    if (!theatre) return;
    let c = theatre.querySelector(".nyxp-ambient");
    if (!pref.get("ambient", true)) { if (c) c.remove(); clearInterval(this.ambientTimer); return; }
    if (!c) { c = document.createElement("canvas"); c.className = "nyxp-ambient"; c.width = 32; c.height = 18; theatre.prepend(c); }
    const ctx = c.getContext("2d", { willReadFrequently: false });
    clearInterval(this.ambientTimer);
    const draw = () => { if (this.v.readyState >= 2 && !document.hidden) { try { ctx.drawImage(this.v, 0, 0, 32, 18); c.classList.add("on"); } catch (_) {} } };
    this.ambientTimer = setInterval(draw, 600);
    this.v.addEventListener("seeked", draw);
  }

  setupMini() {
    const stage = this.root.closest(".stage");
    if (!stage || !("IntersectionObserver" in window) || matchMedia("(max-width: 640px)").matches) return;
    const close = document.createElement("button");
    close.className = "nyxp-mini-close";
    close.setAttribute("aria-label", "Close mini player");
    close.innerHTML = "×";
    this.root.appendChild(close);
    close.addEventListener("click", (e) => { e.stopPropagation(); this.miniDismissed = true; this.v.pause(); this.root.classList.remove("mini"); });
    new IntersectionObserver(([en]) => {
      const out = !en.isIntersecting && !this.v.paused && !this.miniDismissed && !document.fullscreenElement;
      this.root.classList.toggle("mini", out);
      if (en.isIntersecting) this.miniDismissed = false;
    }, { threshold: 0.25 }).observe(stage);
    this.root.addEventListener("dblclick", (e) => { if (this.root.classList.contains("mini")) { e.stopPropagation(); stage.scrollIntoView({ behavior: "smooth", block: "center" }); } }, true);
  }

  setStats(on) {
    this.statsOn = on;
    let box = this.$(".nyxp-stats");
    if (!on) { if (box) box.remove(); clearInterval(this.statsTimer); return; }
    if (!box) { box = document.createElement("div"); box.className = "nyxp-stats"; this.root.appendChild(box); }
    const tick = () => {
      const v = this.v, s = this.stream, eng = s && s.engine;
      const q = v.getVideoPlaybackQuality ? v.getVideoPlaybackQuality() : null;
      let ahead = 0;
      for (let i = 0; i < v.buffered.length; i++) if (v.buffered.start(i) <= v.currentTime + 0.3) ahead = Math.max(ahead, v.buffered.end(i) - v.currentTime);
      const rows = [
        ["Mode", this.direct ? "Direct file" : this.native ? "Native HLS" : "Rust engine (MSE)"],
        ["Quality", eng ? `${this.qualityNames[eng.active_quality()] || "-"}${pref.get("quality", "auto") === "auto" ? " (auto)" : ""}` : pref.get("quality", "auto")],
        ["Resolution", `${v.videoWidth}×${v.videoHeight}`],
        ["Bandwidth", eng && eng.bandwidth() ? `${(eng.bandwidth() / 1e6).toFixed(1)} Mb/s` : "-"],
        ["Buffer", `${ahead.toFixed(1)} s`],
        ["Dropped frames", q ? `${q.droppedVideoFrames} / ${q.totalVideoFrames}` : "-"],
        ["Codecs", (s && s.codecs) || "-"],
      ];
      box.innerHTML = rows.map(([k, val]) => `<div><span>${k}</span><b>${val}</b></div>`).join("") + '<button class="nyxp-stats-x" aria-label="Close">×</button>';
      box.querySelector(".nyxp-stats-x").onclick = (e) => { e.stopPropagation(); this.setStats(false); this.renderMenu(); };
    };
    tick();
    clearInterval(this.statsTimer);
    this.statsTimer = setInterval(tick, 1000);
  }

  showKeys() {
    let box = this.$(".nyxp-keys");
    if (box) { box.remove(); return; }
    box = document.createElement("div");
    box.className = "nyxp-keys";
    const keys = [["Space / K", "Play or pause (hold for 2×)"], ["J / L", "Back / forward 10 s (press again for more)"], ["← / →", "Back / forward 5 s"], ["Shift + ← / →", "Previous / next chapter"], [", / .", "Previous / next frame (paused)"], ["↑ / ↓", "Volume"], ["M", "Mute"], ["F", "Full screen"], ["T", "Theater mode"], ["I", "Picture in picture"], ["C", "Captions"], ["R", "Repeat a section (press at the start, then the end)"], ["< / >", "Slower / faster"], ["0–9", "Jump to 0–90%"], ["?", "This list"]];
    box.innerHTML = `<h3>Keyboard shortcuts</h3>${keys.map(([k, d]) => `<div><kbd>${k}</kbd><span>${d}</span></div>`).join("")}<button class="nyxp-keys-x">Close</button>`;
    box.addEventListener("click", (e) => { e.stopPropagation(); if (e.target.closest(".nyxp-keys-x")) box.remove(); });
    this.root.appendChild(box);
  }

  setupMediaSession() {
    if (!("mediaSession" in navigator)) return;
    const ms = navigator.mediaSession, v = this.v;
    try {
      ms.metadata = new MediaMetadata({ title: this.o.title || "Nyxframe", artist: this.o.creator || "Nyxframe", album: "Nyxframe", artwork: this.o.poster ? [{ src: this.o.poster, sizes: "1280x720", type: "image/webp" }] : [] });
    } catch (_) {}
    const h = { play: () => v.play(), pause: () => v.pause(), seekbackward: (d) => this.skip(-(d.seekOffset || 10)), seekforward: (d) => this.skip(d.seekOffset || 10), seekto: (d) => { v.currentTime = d.seekTime; }, nexttrack: this.o.next && this.o.next.href ? () => { location.href = this.o.next.href; } : null };
    for (const [k, fn] of Object.entries(h)) { try { ms.setActionHandler(k, fn); } catch (_) {} }
    const pos = () => { try { if (isFinite(v.duration) && v.duration > 0) ms.setPositionState({ duration: v.duration, position: Math.min(v.currentTime, v.duration), playbackRate: v.playbackRate }); } catch (_) {} };
    v.addEventListener("timeupdate", () => { if ((this._ps = (this._ps || 0) + 1) % 8 === 0) pos(); });
    v.addEventListener("play", () => { ms.playbackState = "playing"; pos(); });
    v.addEventListener("pause", () => { ms.playbackState = "paused"; });
  }

  // ---- interaction -----------------------------------------------------------------------------
  bind() {
    const v = this.v, root = this.root;
    const act = {
      play: () => (v.paused || v.ended ? v.play().catch(() => {}) : v.pause()),
      back: () => this.skip(-10),
      fwd: () => this.skip(10),
      mute: () => { v.muted = !v.muted; },
      cc: () => this.setCaptions(!this.captionsOn()),
      settings: () => { const m = this.$(".nyxp-menu"); m.hidden = !m.hidden; root.classList.toggle("menu-open", !m.hidden); },
      pip: () => (document.pictureInPictureElement ? document.exitPictureInPicture() : v.requestPictureInPicture()).catch(() => {}),
      theater: () => { document.body.classList.toggle("theater"); pref.set("theater", document.body.classList.contains("theater")); },
      full: () => this.toggleFull(),
      chapters: () => { const m = this.$(".nyxp-menu"); if (m.hidden) act.settings(); const l = this.$(".nyxp-chlist .on") || this.$(".nyxp-chlist button"); if (l) l.scrollIntoView({ block: "nearest" }); },
    };
    this.root.dataset.cc = pref.get("ccsize", "m");
    if (pref.get("theater", false)) document.body.classList.add("theater");
    root.addEventListener("click", (e) => {
      const b = e.target.closest("[data-a]");
      if (b) { e.stopPropagation(); act[b.dataset.a](); this.poke(); return; }
      const q = e.target.closest("[data-q]");
      if (q) { e.stopPropagation(); this.setQuality(q.dataset.q); return; }
      const tg = e.target.closest("[data-t]");
      if (tg) { e.stopPropagation(); this.toggle(tg.dataset.t); return; }
      const s = e.target.closest("[data-s]");
      if (s) { e.stopPropagation(); v.playbackRate = +s.dataset.s; pref.set("speed", v.playbackRate); this.renderMenu(); return; }
      const ch = e.target.closest("[data-ch]");
      if (ch) { e.stopPropagation(); if (this.chapters) { v.currentTime = this.chapters.start(+ch.dataset.ch); act.settings(); } return; }
      const ccs = e.target.closest("[data-cc]");
      if (ccs) { e.stopPropagation(); this.setCaptionSize(ccs.dataset.cc); return; }
      if (e.target.closest(".nyxp-retry")) { location.reload(); return; }
      if (e.target.closest(".nyxp-ui, .nyxp-next, .nyxp-toast, .nyxp-menu")) return;
      if (this.swallowClick && Date.now() - this.swallowClick < 400) { this.swallowClick = 0; return; }
      if (!this.$(".nyxp-menu").hidden) { act.settings(); return; }
      // Taps toggle the controls on touch; clicks toggle playback.
      if (e.pointerType === "touch" || this.touched) { this.touched = false; root.classList.toggle("idle"); if (!root.classList.contains("idle")) this.poke(); return; }
      act.play();
    });
    this.$(".nyxp-big").addEventListener("click", (e) => { e.stopPropagation(); v.play().catch(() => {}); });
    root.addEventListener("touchstart", () => { this.touched = true; }, { passive: true });
    // Double-tap the left/right third to skip; keep tapping to skip more.
    let lastTap = 0, tapRun = 0, tapRunAt = 0;
    root.addEventListener("touchend", (e) => {
      if (e.target.closest(".nyxp-ui, .nyxp-menu, .nyxp-next")) return;
      if (this.holding) return;
      const now = Date.now();
      if (now - lastTap < 300 || now - tapRunAt < 700) {
        const x = e.changedTouches[0].clientX - root.getBoundingClientRect().left;
        const w = root.clientWidth;
        tapRun = now - tapRunAt < 700 ? tapRun + 1 : 0;
        tapRunAt = now;
        if (x < w / 3) this.skip(-10, true);
        else if (x > (2 * w) / 3) this.skip(10, true);
        lastTap = 0;
      } else lastTap = now;
    });
    // Press and hold the picture to watch at 2× until you let go.
    let holdTimer = null;
    const holdStart = (e) => {
      if (e.button > 0 || e.target.closest(".nyxp-ui, .nyxp-menu, .nyxp-next, .nyxp-toast, .nyxp-big") || v.paused) return;
      clearTimeout(holdTimer);
      holdTimer = setTimeout(() => {
        this.holding = { rate: v.playbackRate };
        v.playbackRate = this.eng ? this.eng.hold_speed() : 2;
        root.classList.add("holding");
       
      }, 450);
    };
    const holdEnd = () => {
      clearTimeout(holdTimer);
      if (!this.holding) return;
      v.playbackRate = this.holding.rate;
      root.classList.remove("holding");
      // Swallow the click that ends the hold (it would pause).
      this.swallowClick = Date.now();
      setTimeout(() => { this.holding = null; }, 50);
    };
    root.addEventListener("pointerdown", holdStart);
    root.addEventListener("pointerup", holdEnd);
    root.addEventListener("pointercancel", holdEnd);
    root.addEventListener("pointerleave", holdEnd);
    root.addEventListener("dblclick", (e) => { if (!e.target.closest(".nyxp-ui")) this.toggleFull(); });
    root.addEventListener("pointermove", () => this.poke());
    root.addEventListener("pointerleave", () => { if (!v.paused) root.classList.add("idle"); });

    const vol = this.$(".nyxp-vol input");
    vol.value = v.muted ? 0 : v.volume;
    // Scroll over the volume control to change it.
    this.$(".nyxp-vol").addEventListener("wheel", (e) => {
      e.preventDefault();
      v.volume = Math.max(0, Math.min(1, v.volume + (e.deltaY < 0 ? 0.05 : -0.05)));
      v.muted = v.volume === 0;
      this.flash(`${Math.round(v.volume * 100)}%`);
    }, { passive: false });
    vol.addEventListener("input", () => { v.volume = +vol.value; v.muted = v.volume === 0; });
    v.addEventListener("volumechange", () => {
      vol.value = v.muted ? 0 : v.volume;
      this.$("[data-a=mute]").innerHTML = icon(v.muted || v.volume === 0 ? "mute" : "vol");
      pref.set("volume", v.volume);
      pref.set("muted", v.muted);
    });

    const playIcon = () => {
      const p = v.paused || v.ended;
      this.$("[data-a=play]").innerHTML = icon(p ? "play" : "pause");
      this.$("[data-a=play]").setAttribute("aria-label", p ? "Play" : "Pause");
      root.classList.toggle("paused", p);
      if (p) root.classList.remove("idle");
    };
    v.addEventListener("play", () => { playIcon(); this.$(".nyxp-next").hidden = true; this.poke(); });
    v.addEventListener("pause", () => { playIcon(); this.save(true); });
    v.addEventListener("ended", () => { playIcon(); this.save(true); this.upNext(); });
    v.addEventListener("waiting", () => {
      this.$(".nyxp-spin").hidden = false;
      const s = this.stats;
      if (s.firstFrame != null && !s.stallAt && !v.seeking) { s.stalls++; s.stallAt = performance.now(); }
    });
    v.addEventListener("playing", () => {
      this.$(".nyxp-spin").hidden = true; this.$(".nyxp-error").hidden = true;
      const s = this.stats;
      if (s.firstFrame == null) s.firstFrame = Math.round(performance.now() - s.t0);
      if (s.stallAt) { s.stallMs += performance.now() - s.stallAt; s.stallAt = 0; }
    });
    v.addEventListener("canplay", () => { this.$(".nyxp-spin").hidden = true; });
    let lastT = 0;
    v.addEventListener("timeupdate", () => {
      // Seconds actually played (for the frame-rate estimate).
      const dt = v.currentTime - lastT;
      if (dt > 0 && dt < 1.5 && !v.paused) this.playedSeconds = (this.playedSeconds || 0) + dt / (v.playbackRate || 1);
      lastT = v.currentTime;
      if (this.abA != null && this.abB != null && this.eng) {
        const back = this.eng.ab_jump(v.currentTime, this.abA, this.abB);
        if (back >= 0) v.currentTime = back;
      }
      this.paint(); this.paintChapter(); if (this.abA != null) this.paintAb(); this.save(false);
    });
    v.addEventListener("progress", () => this.paint());
    v.addEventListener("durationchange", () => { this.paint(); this.fitChapters(); });
    v.addEventListener("error", () => {
      if (this.stream) return;
      const code = v.error ? v.error.code : 0;
      this.stats.errorCode = code || null;
      if (code === 1) return; // aborted on purpose (a new source)
      if (this.recover()) return;
      this.fallback(new Error(code === 4 && this.stats.firstFrame == null ? "This video can't play in this browser." : "This video couldn't load."));
    });
    // A load that hangs (no error, no data) gets the same treatment after 15 s.
    const stuck = () => {
      clearTimeout(this.stuckTimer);
      if (this.stream) return;
      this.stuckTimer = setTimeout(() => {
        if (!v.paused && v.readyState < 3 && !v.seeking) this.recover();
      }, 15000);
    };
    v.addEventListener("waiting", stuck);
    v.addEventListener("stalled", stuck);
    v.addEventListener("play", () => { this.wantPlay = true; });
    v.addEventListener("pause", () => { if (!v.seeking && v.readyState >= 3) this.wantPlay = false; });
    v.addEventListener("timeupdate", () => { if (v.currentTime > 0) this.lastTime = v.currentTime; });
    v.addEventListener("playing", () => {
      clearTimeout(this.stuckTimer);
      // Played fine for 20 s: the next hiccup gets all three tries again.
      clearTimeout(this.healthyTimer);
      this.healthyTimer = setTimeout(() => { this.recoverTries = 0; }, 20000);
    });
    v.addEventListener("canplay", () => clearTimeout(this.stuckTimer));
    document.addEventListener("fullscreenchange", () => {
      const on = document.fullscreenElement === root;
      root.classList.toggle("full", on);
      this.$("[data-a=full]").innerHTML = icon(on ? "exit" : "full");
    });
    window.addEventListener("pagehide", () => { this.save(true); this.report(this.stats.firstFrame != null ? "played" : "abandoned"); });
    setInterval(() => { if (!v.paused && this.o.id) fetch(`/api/media/${this.o.id}/viewing`, { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json" }, body: "{}" }).catch(() => {}); }, 20000);
    playIcon();

    // Scrubbing with hover previews.
    const bar = this.$(".nyxp-bar"), hover = this.$(".nyxp-hover");
    const at = (x) => {
      const r = bar.getBoundingClientRect();
      return Math.min(1, Math.max(0, (x - r.left) / r.width)) * (v.duration || 0);
    };
    const preview = (x) => {
      if (!isFinite(v.duration) || !v.duration) return;
      const t = at(x), r = bar.getBoundingClientRect();
      hover.hidden = false;
      hover.querySelector("span").textContent = fmt(t);
      const ci = this.chapters ? this.chapters.at(t) : -1;
      hover.querySelector("em").textContent = ci >= 0 ? this.chapters.title(ci) : "";
      const th = this.thumbEngine && this.thumbEngine.thumbnail(t);
      const box = hover.querySelector(".nyxp-thumb");
      if (th) {
        box.hidden = false;
        Object.assign(box.style, { width: `${th.w}px`, height: `${th.h}px`, backgroundImage: `url("${th.url}")`, backgroundPosition: `-${th.x}px -${th.y}px` });
      } else box.hidden = true;
      const w = hover.offsetWidth;
      hover.style.left = `${Math.min(r.width - w / 2, Math.max(w / 2, x - r.left))}px`;
    };
    let dragging = false;
    bar.addEventListener("pointerdown", (e) => { dragging = true; bar.setPointerCapture(e.pointerId); root.classList.add("scrubbing"); preview(e.clientX); this.scrubTo = at(e.clientX); this.paint(this.scrubTo); });
    bar.addEventListener("pointermove", (e) => { preview(e.clientX); if (dragging) { this.scrubTo = at(e.clientX); this.paint(this.scrubTo); } });
    bar.addEventListener("pointerup", (e) => { if (dragging) { dragging = false; v.currentTime = at(e.clientX); this.scrubTo = null; root.classList.remove("scrubbing"); } });
    bar.addEventListener("pointerleave", () => { if (!dragging) hover.hidden = true; });
    bar.addEventListener("keydown", (e) => {
      if (e.key === "ArrowLeft") { this.skip(-5); e.preventDefault(); }
      if (e.key === "ArrowRight") { this.skip(5); e.preventDefault(); }
    });

    // Keyboard shortcuts while the page (not a text field) has focus.
    // Space / K: tap to play or pause, hold to watch at 2×.
    let keyHold = null;
    document.addEventListener("keyup", (e) => {
      const k = e.key.toLowerCase();
      if ((k === " " || k === "k") && keyHold) {
        clearTimeout(keyHold.timer);
        if (keyHold.held) { v.playbackRate = keyHold.rate; root.classList.remove("holding"); }
        else act.play();
        keyHold = null;
        this.poke();
      }
    });
    document.addEventListener("keydown", (e) => {
      if (e.target.closest && e.target.closest("input, textarea, select, [contenteditable], .nsel, [role=combobox]")) return;
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      const k = e.key.toLowerCase();
      if (k === " " || k === "k") {
        e.preventDefault();
        if (e.repeat || keyHold) return;
        if (v.paused) { act.play(); return; }
        keyHold = { rate: v.playbackRate, held: false };
        keyHold.timer = setTimeout(() => { if (!keyHold) return; keyHold.held = true; v.playbackRate = this.eng ? this.eng.hold_speed() : 2; root.classList.add("holding"); }, 450);
        return;
      }
      if (e.shiftKey && (k === "arrowleft" || k === "arrowright")) {
        if (this.chapterJump(k === "arrowright" ? 1 : -1)) { e.preventDefault(); this.poke(); }
        return;
      }
      const run = {
        j: () => this.skip(-10, true), l: () => this.skip(10, true),
        ",": () => { if (v.paused) this.frameStep(-1); }, ".": () => { if (v.paused) this.frameStep(1); },
        r: () => this.abStep(),
        arrowleft: () => this.skip(-5), arrowright: () => this.skip(5),
        arrowup: () => { v.volume = Math.min(1, v.volume + 0.1); v.muted = false; this.flash(`${Math.round(v.volume * 100)}%`); },
        arrowdown: () => { v.volume = Math.max(0, v.volume - 0.1); this.flash(`${Math.round(v.volume * 100)}%`); },
        m: act.mute, f: act.full, c: () => { if (!this.$("[data-a=cc]").hidden) act.cc(); }, t: act.theater, i: act.pip,
        ">": () => this.speed(1), "<": () => this.speed(-1), "?": () => this.showKeys(),
      }[k] || (/^[0-9]$/.test(k) ? () => { v.currentTime = (v.duration || 0) * (+k / 10); } : null);
      if (!run) return;
      e.preventDefault();
      run();
      this.poke();
    });
  }

  /// Skip `s` seconds. With `grow`, quick repeats in the same direction
  /// skip further each time (10, 20, 30 s ...) and the flash shows the total.
  skip(s, grow) {
    const v = this.v, now = Date.now(), dir = Math.sign(s);
    let amount = Math.abs(s);
    if (grow && this.eng) {
      const r = this.skipRun && this.skipRun.dir === dir && now - this.skipRun.at < 700 ? this.skipRun : { dir, n: -1, total: 0 };
      r.n += 1; r.at = now;
      amount = this.eng.skip_amount(r.n);
      r.total += amount;
      this.skipRun = r;
    } else this.skipRun = null;
    v.currentTime = Math.min(Math.max(0, v.currentTime + dir * amount), (v.duration || 1e9) - 0.1);
    const total = this.skipRun ? this.skipRun.total : amount;
    this.flash(dir > 0 ? `+${total}s` : `−${total}s`);
  }

  speed(dir) {
    const next = this.eng ? this.eng.step_speed(this.v.playbackRate, dir) : Math.max(0.25, Math.min(3, this.v.playbackRate + dir * 0.25));
    this.v.playbackRate = next;
    pref.set("speed", next);
    this.flash(`${next}×`);
    this.renderMenu();
  }

  captionsOn() {
    const t = this.v.textTracks[0];
    return !!t && t.mode === "showing";
  }

  setCaptions(on) {
    const t = this.v.textTracks[0];
    if (!t) return;
    t.mode = on ? "showing" : "hidden";
    pref.set("captions", on);
    this.$("[data-a=cc]").classList.toggle("on", on);
    this.flash(on ? "Captions on" : "Captions off");
  }

  toggleFull() {
    const root = this.root;
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    else if (root.requestFullscreen) root.requestFullscreen().catch(() => {});
    else if (this.v.webkitEnterFullscreen) this.v.webkitEnterFullscreen();
  }

  flash(text) {
    const f = this.$(".nyxp-flash");
    f.textContent = text;
    f.classList.remove("show");
    void f.offsetWidth;
    f.classList.add("show");
  }

  toast(text, action, fn) {
    const t = this.$(".nyxp-toast");
    t.innerHTML = `<span>${text}</span>${action ? `<button>${action}</button>` : ""}`;
    t.hidden = false;
    if (action) t.querySelector("button").onclick = (e) => { e.stopPropagation(); fn(); t.hidden = true; };
    clearTimeout(this.toastTimer);
    this.toastTimer = setTimeout(() => { t.hidden = true; }, 6000);
  }

  poke() {
    this.root.classList.remove("idle");
    clearTimeout(this.idleTimer);
    this.idleTimer = setTimeout(() => { if (!this.v.paused && this.$(".nyxp-menu").hidden) this.root.classList.add("idle"); }, 2800);
  }

  paint(scrub) {
    const v = this.v, d = v.duration;
    const t = scrub != null ? scrub : this.scrubTo != null ? this.scrubTo : v.currentTime;
    const pct = d && isFinite(d) ? (t / d) * 100 : 0;
    this.$(".nyxp-played").style.width = `${pct}%`;
    this.$(".nyxp-knob").style.left = `${pct}%`;
    let end = 0;
    for (let i = 0; i < v.buffered.length; i++) if (v.buffered.start(i) <= v.currentTime + 0.5) end = Math.max(end, v.buffered.end(i));
    this.$(".nyxp-buf").style.width = d && isFinite(d) ? `${Math.min(100, (end / d) * 100)}%` : "0";
    this.$(".nyxp-time").textContent = `${fmt(t)} / ${isFinite(d) ? fmt(d) : "--:--"}`;
    this.$(".nyxp-bar").setAttribute("aria-valuenow", Math.round(t));
  }

  save(force) {
    if (!this.o.signedIn || !this.o.id) return;
    const v = this.v, d = v.duration;
    if (!d || !isFinite(d)) return;
    const pos = v.currentTime;
    const ok = this.eng ? this.eng.should_save(pos, this.lastSave, !force && !v.paused) : force || Math.abs(pos - this.lastSave) >= 10;
    if (!ok || Math.abs(pos - this.lastSave) < 1) return;
    this.lastSave = pos;
    fetch(`/api/media/${this.o.id}/watch-progress`, { method: "POST", credentials: "same-origin", keepalive: true, headers: { "Content-Type": "application/json" }, body: JSON.stringify({ position_seconds: pos, duration_seconds: d }) }).catch(() => {});
  }

  upNext() {
    const n = this.o.next;
    if (!n || !n.href || this.v.loop || !pref.get("autonext", true)) return;
    const box = this.$(".nyxp-next");
    let left = 8;
    box.innerHTML = `<div class="nyxp-ncard">${n.thumb ? `<img src="${n.thumb}" alt="">` : ""}<div><small>Up next in <b>${left}</b></small><strong></strong><div class="nyxp-nacts"><button class="play">${icon("play")} Play now</button><button class="cancel">Cancel</button></div></div></div>`;
    box.querySelector("strong").textContent = n.title || "Next video";
    box.hidden = false;
    const go = () => { location.href = n.href; };
    const timer = setInterval(() => {
      left -= 1;
      const b = box.querySelector("b");
      if (b) b.textContent = left;
      if (left <= 0) { clearInterval(timer); go(); }
    }, 1000);
    box.querySelector(".play").onclick = (e) => { e.stopPropagation(); clearInterval(timer); go(); };
    box.querySelector(".cancel").onclick = (e) => { e.stopPropagation(); clearInterval(timer); box.hidden = true; };
  }
}

/// Muted background playback (home hero): the engine without controls.
export async function attachBackground(video, masterUrl) {
  if (Stream.supported()) {
    const s = new Stream(video, masterUrl, {
      onQualities: () => { const i = s.engine.quality_index("480p"); if (i >= 0) s.engine.set_quality(i); },
    });
    await s.start(0);
    return s;
  }
  video.src = masterUrl;
  return null;
}

// ---- background music ----------------------------------------------------------------------------
// The admin's soundtrack, shuffled by the Rust engine, playing quietly while
// people browse -- the same behaviour as the apps. Browsers only allow sound
// after an interaction, so it starts on the first click/key if autoplay is
// refused. It fades down under any video playing with sound, remembers mute,
// and carries the track and position across page loads.
export async function startMusic() {
  if (window.__nyxMusic) return;
  window.__nyxMusic = true;
  let tracks = [];
  try { tracks = (await (await fetch("/api/background-music", { credentials: "same-origin" })).json()).tracks || []; } catch (_) { return; }
  if (!tracks.length) return;
  const eng = await loadEngine();
  const M = eng.Music;
  const NORMAL = M.normal_volume(), DUCK = M.duck_volume(), FADE = M.fade_seconds() * 1000;
  const queue = new M(tracks.length, Date.now() % 2147483647);
  const audio = new Audio();
  audio.preload = "auto";
  let muted = pref.get("music.muted", false);
  let ducked = false, level = NORMAL, fadeTimer = null;

  const btn = document.createElement("button");
  btn.className = "nyx-music";
  btn.setAttribute("aria-label", "Background music");
  const paint = () => {
    btn.classList.toggle("off", muted);
    btn.classList.toggle("playing", !muted && !audio.paused);
    btn.title = muted ? "Music off" : `Now playing: ${(tracks[current] || {}).title || ""}`;
    btn.innerHTML = `<svg viewBox="0 0 24 24" aria-hidden="true"><path d="M9 18V5l11-2v13"/><circle cx="6" cy="18" r="3"/><circle cx="17" cy="16" r="3"/>${muted ? '<path d="M3 3l18 18"/>' : ""}</svg><span class="bars"><i></i><i></i><i></i></span>`;
  };
  document.body.appendChild(btn);

  const fadeTo = (target) => {
    clearInterval(fadeTimer);
    const from = audio.volume, t0 = performance.now();
    fadeTimer = setInterval(() => {
      const t = (performance.now() - t0) / 1000;
      audio.volume = Math.max(0, Math.min(1, M.fade_volume(from, target, t)));
      if (t * 1000 >= FADE) clearInterval(fadeTimer);
    }, 30);
  };
  let current = -1;
  const play = (index, at = 0) => {
    current = index;
    audio.src = tracks[index].url;
    if (at > 0) audio.addEventListener("loadedmetadata", () => { audio.currentTime = Math.min(at, (audio.duration || at) - 1); }, { once: true });
    audio.volume = ducked ? DUCK : NORMAL;
    if (!muted) audio.play().then(paint).catch(waitForGesture);
    paint();
  };
  const next = () => { const i = queue.next(); if (i >= 0) play(i); };
  audio.addEventListener("ended", next);
  audio.addEventListener("error", () => setTimeout(next, 1500));
  audio.addEventListener("play", paint);
  audio.addEventListener("pause", paint);

  let waiting = false;
  function waitForGesture() {
    if (waiting) return;
    waiting = true;
    const go = () => {
      ["pointerdown", "keydown", "touchend"].forEach((t) => document.removeEventListener(t, go, true));
      waiting = false;
      if (!muted) audio.play().then(paint).catch(() => {});
    };
    ["pointerdown", "keydown", "touchend"].forEach((t) => document.addEventListener(t, go, true));
  }

  btn.addEventListener("click", (e) => {
    e.stopPropagation();
    muted = !muted;
    pref.set("music.muted", muted);
    if (muted) audio.pause();
    else audio.play().catch(() => {});
    paint();
  });

  // Duck under any video that plays with sound.
  const audible = () => Array.from(document.querySelectorAll("video")).some((v) => !v.paused && !v.muted && v.volume > 0);
  const reduck = () => { const d = audible(); if (d !== ducked) { ducked = d; fadeTo(d ? DUCK : NORMAL); } };
  ["play", "pause", "ended", "volumechange"].forEach((t) => document.addEventListener(t, (e) => { if (e.target && e.target.tagName === "VIDEO") reduck(); }, true));

  // Continue where the last page left off.
  let saved = null;
  try { saved = JSON.parse(sessionStorage.getItem("nyx.music.now") || "null"); } catch (_) {}
  const at = saved ? tracks.findIndex((t) => t.id === saved.id) : -1;
  if (at >= 0) { queue.start_at(at); play(at, saved.t || 0); } else next();
  window.addEventListener("pagehide", () => {
    try { sessionStorage.setItem("nyx.music.now", JSON.stringify({ id: (tracks[current] || {}).id, t: audio.currentTime })); } catch (_) {}
  });
  void level;
}
