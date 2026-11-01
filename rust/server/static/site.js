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

  // ---- no right-click, no developer-tools shortcuts ----
  // Text fields keep their menu (paste on phones needs it).
  const editable = (t) => t && t.closest && t.closest("input, textarea, [contenteditable=true]");
  document.addEventListener("contextmenu", (e) => { if (!editable(e.target)) e.preventDefault(); }, true);
  document.addEventListener("dragstart", (e) => { if (e.target && (e.target.tagName === "IMG" || e.target.tagName === "VIDEO")) e.preventDefault(); }, true);
  document.addEventListener("keydown", (e) => {
    const k = (e.key || "").toLowerCase(), code = e.code || "";
    const mod = e.ctrlKey || e.metaKey;
    const block =
      k === "f12" || code === "F12" ||
      // Chrome / Chromium / Edge / Opera / Brave / Vivaldi / Firefox: Ctrl+Shift+I J C K E M Z (Cmd+Opt on Mac)
      (mod && (e.shiftKey || e.altKey) && ["i", "j", "c", "k", "e", "m", "z"].includes(k)) ||
      (mod && (e.shiftKey || e.altKey) && ["KeyI", "KeyJ", "KeyC", "KeyK", "KeyE", "KeyM", "KeyZ"].includes(code)) ||
      // View source (Ctrl+U, Cmd+U, Cmd+Opt+U) and save page (Ctrl/Cmd+S)
      (mod && (k === "u" || code === "KeyU" || k === "s" || code === "KeyS")) ||
      // Firefox tool panes: Shift+F5 / F7 / F9 / F12
      (e.shiftKey && ["F5", "F7", "F9", "F12"].includes(code));
    if (block) { e.preventDefault(); e.stopPropagation(); }
  }, true);

  // After an upload: a banner on the home page linking to the new post(s).
  const upl = new URLSearchParams(location.search).get("uploaded");
  if (upl && /^[0-9,]+$/.test(upl)) {
    const ids = upl.split(",").filter(Boolean);
    const bar = document.createElement("div");
    bar.className = "announce success";
    bar.innerHTML = `<span>${ids.length > 1 ? `${ids.length} posts uploaded.` : "Upload complete."} ${ids.slice(0, 5).map((id, i) => `<a href="/media/${id}" style="text-decoration:underline;margin-left:6px">${ids.length > 1 ? `Post ${i + 1}` : "View post"}</a>`).join("")}</span><button aria-label="Dismiss">×</button>`;
    bar.querySelector("button").onclick = () => bar.remove();
    document.body.prepend(bar);
    history.replaceState(null, "", location.pathname);
  }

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

  // Background music: starts once the page is idle.
  const idle = window.requestIdleCallback || ((f) => setTimeout(f, 600));
  idle(() => { import("__PLAYER_JS__").then((m) => m.startMusic()).catch(() => {}); });

  // Hover previews: rest on a video card and it plays a silent preview.
  if (document.body.dataset.previews !== "0" && matchMedia("(hover: hover) and (pointer: fine)").matches) {
    let timer = null, active = null;
    const stop = () => {
      clearTimeout(timer);
      if (active) { if (active.stream) active.stream.stop(); active.video.remove(); active.card.classList.remove("previewing"); active = null; }
    };
    document.addEventListener("pointerover", (e) => {
      const card = e.target.closest && e.target.closest(".card[data-preview]");
      if (!card || (active && active.card === card)) return;
      stop();
      timer = setTimeout(() => {
        const poster = card.querySelector(".poster");
        if (!poster) return;
        const video = document.createElement("video");
        Object.assign(video, { muted: true, loop: true, playsInline: true, className: "card-preview" });
        poster.appendChild(video);
        active = { card, video, stream: null };
        const mine = active;
        import("__PLAYER_JS__").then((m) => m.attachBackground(video, card.dataset.preview)).then((st) => {
          if (active !== mine) { if (st) st.stop(); return; }
          mine.stream = st;
          video.play().then(() => card.classList.add("previewing")).catch(() => {});
        }).catch(() => {});
      }, 450);
    });
    document.addEventListener("pointerout", (e) => {
      const card = e.target.closest && e.target.closest(".card[data-preview]");
      if (card && !card.contains(e.relatedTarget)) { clearTimeout(timer); if (active && active.card === card) stop(); }
    });
  }

  // Hero trailer: muted loop of the featured video once the page is idle,
  // streamed by the player engine.
  const hv = $(".hero video[data-stream]");
  if (hv && !matchMedia("(prefers-reduced-motion: reduce)").matches) {
    setTimeout(() => {
      import("__PLAYER_JS__").then((m) => m.attachBackground(hv, hv.dataset.stream)).then(() => hv.play().catch(() => {})).catch(() => {});
    }, 900);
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

})();
