// Nyxframe site behaviour: player, rows, menus, likes/bookmarks, comments,
// sign-in/register and chunked uploads. Pages work without it; this adds
// the interactive parts.
(() => {
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));
  const api = async (path, opts = {}) => {
    const init = { method: opts.method || "GET", headers: {}, credentials: "same-origin" };
    if (opts.json !== undefined) { init.method = opts.method || "POST"; init.headers["Content-Type"] = "application/json"; init.body = JSON.stringify(opts.json); }
    if (opts.body !== undefined) { init.method = opts.method || "POST"; init.body = opts.body; }
    const r = await fetch(path, init);
    let data = null;
    try { data = await r.json(); } catch (_) {}
    if (!r.ok) throw new Error((data && data.detail) || `Request failed (${r.status})`);
    return data;
  };

  // Top bar turns solid once you scroll past the hero.
  const top = $(".top");
  const onScroll = () => top && top.classList.toggle("solid", window.scrollY > 40 || !$(".hero"));
  window.addEventListener("scroll", onScroll, { passive: true });
  onScroll();

  // Account menu.
  $$(".menu:not(.bell):not(.collect) > .avatar, .menu:not(.bell):not(.collect) > button").forEach((b) => b.addEventListener("click", (e) => { e.stopPropagation(); b.parentElement.classList.toggle("open"); }));
  document.addEventListener("click", () => $$(".menu.open").forEach((m) => m.classList.remove("open")));
  $$("[data-logout]").forEach((b) => b.addEventListener("click", async () => { try { await api("/api/auth/logout", { json: {} }); } catch (_) {} location.href = "/"; }));

  // Row arrows.
  $$(".strip").forEach((s) => {
    const t = $(".track", s);
    $$(".arrow", s).forEach((a) => a.addEventListener("click", () => t.scrollBy({ left: (a.classList.contains("l") ? -1 : 1) * t.clientWidth * 0.85, behavior: "smooth" })));
  });

  // Hero trailer: muted loop of the featured video once the page is idle.
  const hv = $(".hero video[data-src]");
  if (hv && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
    setTimeout(() => attachHls(hv, hv.dataset.src, false), 900);
  }

  // ---- player ----
  let hlsLib = null;
  function loadHls() {
    if (hlsLib) return hlsLib;
    hlsLib = new Promise((res, rej) => {
      const s = document.createElement("script");
      s.src = "https://cdnjs.cloudflare.com/ajax/libs/hls.js/1.5.13/hls.min.js";
      s.onload = () => res(window.Hls);
      s.onerror = rej;
      document.head.appendChild(s);
    });
    return hlsLib;
  }
  async function attachHls(video, src, keepTime) {
    const at = keepTime ? video.currentTime : 0;
    const playing = keepTime && !video.paused;
    if (video._hls) { video._hls.destroy(); video._hls = null; }
    if (video.canPlayType("application/vnd.apple.mpegurl") || !src.includes(".m3u8")) {
      video.src = src;
    } else {
      const Hls = await loadHls();
      if (!Hls || !Hls.isSupported()) { video.src = src; return; }
      const h = new Hls({ capLevelToPlayerSize: true, maxBufferLength: 30 });
      h.loadSource(src);
      h.attachMedia(video);
      video._hls = h;
    }
    if (at) video.addEventListener("loadedmetadata", () => { video.currentTime = at; }, { once: true });
    if (playing || video.dataset.autoplay) video.play().catch(() => {});
  }
  const player = $("video#player");
  if (player) {
    const id = player.dataset.id;
    const qs = player.dataset.qs || "";
    const resume = parseFloat(player.dataset.resume || "0");
    const pick = $("#quality");
    const srcFor = (q) => (q === "auto" ? `/api/media/${id}/hls/master.m3u8${qs}` : q === "direct" ? player.dataset.direct : `/api/media/${id}/hls/${q}/playlist.m3u8${qs}`);
    const saved = localStorage.getItem("nyx.quality") || "auto";
    if (pick && [...pick.options].some((o) => o.value === saved)) pick.value = saved;
    attachHls(player, srcFor(pick ? pick.value : "auto"), false);
    if (resume > 5) player.addEventListener("loadedmetadata", () => { if (player.currentTime < 1) player.currentTime = resume; }, { once: true });
    if (pick) pick.addEventListener("change", () => { try { localStorage.setItem("nyx.quality", pick.value); } catch (_) {} attachHls(player, srcFor(pick.value), true); });
    if (document.body.dataset.signedIn) {
      let last = 0;
      const save = () => {
        if (!player.duration || Math.abs(player.currentTime - last) < 4) return;
        last = player.currentTime;
        api(`/api/media/${id}/watch-progress`, { json: { position_seconds: player.currentTime, duration_seconds: player.duration } }).catch(() => {});
      };
      setInterval(() => { if (!player.paused) save(); }, 10000);
      player.addEventListener("pause", save);
      window.addEventListener("pagehide", save);
    }
    setInterval(() => { if (!player.paused) api(`/api/media/${id}/viewing`, { json: {} }).catch(() => {}); }, 20000);
  }

  // ---- like / bookmark ----
  $$("[data-toggle]").forEach((b) => b.addEventListener("click", async () => {
    if (!document.body.dataset.signedIn) { location.href = `/login?next=${encodeURIComponent(location.pathname)}`; return; }
    const kind = b.dataset.toggle, on = !b.classList.contains("on");
    const key = kind === "like" ? "liked" : "bookmarked";
    b.classList.toggle("on", on);
    try {
      const d = await api(`/api/media/${b.dataset.id}/${kind}`, { json: { [key]: on } });
      const n = $("[data-count]", b);
      if (n && d && d.media && kind === "like") n.textContent = d.media.like_count;
    } catch (e) { b.classList.toggle("on", !on); alert(e.message); }
  }));

  // ---- comments ----
  const cf = $("#comment-form");
  if (cf) cf.addEventListener("submit", async (e) => {
    e.preventDefault();
    const ta = $("textarea", cf), body = ta.value.trim();
    if (!body) return;
    try { await api(`/api/media/${cf.dataset.id}/comments`, { json: { body } }); location.reload(); }
    catch (err) { alert(err.message); }
  });

  // ---- sign in / register ----
  const auth = $("#auth");
  if (auth) {
    const err = $(".err", auth);
    const next = new URLSearchParams(location.search).get("next") || "/";
    const done = () => { location.href = next.startsWith("/") ? next : "/"; };
    $$(".tabs button", auth).forEach((t) => t.addEventListener("click", () => {
      $$(".tabs button", auth).forEach((x) => x.classList.toggle("on", x === t));
      $$("form", auth).forEach((f) => { f.hidden = f.id !== t.dataset.form; });
      err.textContent = "";
    }));
    let pending = null;
    $("#login-form").addEventListener("submit", async (e) => {
      e.preventDefault();
      const f = new FormData(e.target);
      err.textContent = "";
      try {
        if (pending) { await api("/api/auth/2fa/verify", { json: { pending_token: pending, code: f.get("code") } }); return done(); }
        const d = await api("/api/auth/login", { json: { username: f.get("username"), password: f.get("password") } });
        if (d.needs_2fa) { pending = d.pending_token; $("#code-field").hidden = false; $("#code-field input").focus(); err.textContent = "Enter the code from your authenticator app."; return; }
        done();
      } catch (x) { err.textContent = x.message; }
    });
    $("#register-form").addEventListener("submit", async (e) => {
      e.preventDefault();
      const f = new FormData(e.target);
      err.textContent = "";
      try { await api("/api/auth/register", { json: Object.fromEntries(f) }); done(); }
      catch (x) { err.textContent = x.message; }
    });
  }

  // ---- upload ----
  const up = $("#upload");
  if (up) {
    const drop = $(".drop", up), input = $("input[type=file]", up), bar = $(".progress div", up), status = $(".err", up);
    let file = null;
    const pickFile = (f) => { file = f; drop.textContent = f ? `${f.name} — ${(f.size / 1048576).toFixed(1)} MB` : "Drop a file or click to choose"; const t = $("[name=title]", up); if (f && t && !t.value) t.value = f.name.replace(/\.[^.]+$/, "").replace(/[_-]+/g, " "); };
    drop.addEventListener("click", () => input.click());
    input.addEventListener("change", () => pickFile(input.files[0]));
    drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
    drop.addEventListener("dragleave", () => drop.classList.remove("over"));
    drop.addEventListener("drop", (e) => { e.preventDefault(); drop.classList.remove("over"); pickFile(e.dataTransfer.files[0]); });
    up.addEventListener("submit", async (e) => {
      e.preventDefault();
      if (!file) { status.textContent = "Choose a file first."; return; }
      const btn = $("button[type=submit]", up);
      btn.disabled = true;
      status.textContent = "Uploading…";
      try {
        const init = await api("/api/media/upload/init", { json: { total_size: file.size, filename: file.name } });
        const size = init.chunk_size || 4194304;
        const n = Math.ceil(file.size / size);
        for (let i = 0; i < n; i++) {
          const chunk = file.slice(i * size, (i + 1) * size);
          for (let attempt = 0; ; attempt++) {
            try { await api(`/api/media/upload/chunk?session_id=${init.session_id}&index=${i}`, { body: chunk }); break; }
            catch (x) { if (attempt >= 3) throw x; await new Promise((r) => setTimeout(r, 1000 * (attempt + 1))); }
          }
          bar.style.width = `${Math.round(((i + 1) / n) * 90)}%`;
        }
        const form = Object.fromEntries(new FormData(up));
        delete form.file;
        form.session_id = init.session_id;
        form.auto_ai = form.auto_ai === "on";
        form.is_adult = form.is_adult === "on";
        const job = await api("/api/media/upload/finish", { json: form });
        status.textContent = "Processing…";
        for (;;) {
          await new Promise((r) => setTimeout(r, 1000));
          const s = await api(`/api/media/upload/job/${job.job_id}`);
          if (s.status === "done") { bar.style.width = "100%"; location.href = `/media/${s.media.id}`; return; }
          if (s.status === "error" && !s.retrying) throw new Error(s.detail || "Upload failed.");
          status.textContent = `Processing… ${s.stage || ""}`;
        }
      } catch (x) { status.textContent = x.message; btn.disabled = false; }
    });
  }
})();
