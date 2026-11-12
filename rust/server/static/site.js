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

  // The form rules (Rust, nyxframe-forms as WebAssembly), loaded once on
  // first use. app.js uses the same loader.
  let formsP = null;
  window.nyxForms = () => (formsP ||= import("__FORMS_JS__").then(async (m) => { await m.default({ module_or_path: "__FORMS_WASM__" }); return m; }));

  // ---- custom dropdowns ----
  // Every <select> becomes a styled button and list; the select stays in
  // the form (hidden) and keeps the value, so forms and scripts work as
  // before (setting .value updates the button). Text inputs with
  // data-suggest="<datalist id>" get the same list as typed suggestions,
  // ranked by the Rust module, instead of the browser's own.
  const chevron = '<svg class="nsel-chev" viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="m6 9 6 6 6-6"/></svg>';
  let openPop = null;
  const closePop = () => { if (openPop) { const p = openPop; openPop = null; p.close(); } };
  document.addEventListener("pointerdown", (e) => { if (openPop && !openPop.owns(e.target)) closePop(); }, true);
  window.addEventListener("resize", closePop);
  document.addEventListener("scroll", (e) => { if (openPop && !(e.target.closest && e.target.closest(".nsel-pop"))) openPop.place(); }, true);
  const makePop = (anchor) => {
    const pop = document.createElement("div");
    pop.className = "nsel-pop";
    pop.setAttribute("role", "listbox");
    pop.id = `nsel-${Math.random().toString(36).slice(2, 9)}`;
    (anchor.closest("dialog") || document.body).appendChild(pop);
    const place = () => {
      const r = anchor.getBoundingClientRect();
      const below = innerHeight - r.bottom - 12, above = r.top - 12;
      const up = below < 220 && above > below;
      const max = Math.max(140, Math.min(320, up ? above : below));
      const inDialog = !!anchor.closest("dialog");
      Object.assign(pop.style, { position: inDialog ? "fixed" : "absolute", minWidth: `${r.width}px`, maxHeight: `${max}px`, left: `${Math.max(8, Math.min(r.left, innerWidth - Math.max(r.width, 200) - 8)) + (inDialog ? 0 : scrollX)}px`, top: `${(up ? r.top - 6 : r.bottom + 6) + (inDialog ? 0 : scrollY)}px`, transform: up ? "translateY(-100%)" : "" });
    };
    return { el: pop, place };
  };

  const enhanceSelect = (sel) => {
    if (sel.dataset.nsel || sel.multiple || sel.size > 1) return;
    sel.dataset.nsel = "1";
    const wrap = document.createElement("div");
    wrap.className = "nsel";
    const btn = document.createElement("button");
    btn.type = "button";
    btn.className = "nsel-btn";
    btn.setAttribute("aria-haspopup", "listbox");
    btn.setAttribute("aria-expanded", "false");
    const lab = sel.getAttribute("aria-label") || (sel.closest(".field") && sel.closest(".field").querySelector("label") ? sel.closest(".field").querySelector("label").textContent : "");
    if (lab) btn.setAttribute("aria-label", lab);
    sel.parentNode.insertBefore(wrap, sel);
    wrap.appendChild(sel);
    wrap.appendChild(btn);
    sel.classList.add("nsel-native");
    sel.tabIndex = -1;
    sel.setAttribute("aria-hidden", "true");
    const opts = () => Array.from(sel.options);
    const paint = () => {
      const o = sel.options[sel.selectedIndex];
      btn.innerHTML = `<span>${o ? o.textContent.replace(/[&<]/g, (c) => (c === "&" ? "&amp;" : "&lt;")) : ""}</span>${chevron}`;
      btn.disabled = sel.disabled;
      btn.classList.toggle("placeholder", !!o && o.value === "");
    };
    // Setting .value / .selectedIndex from code updates the button too.
    for (const prop of ["value", "selectedIndex"]) {
      const d = Object.getOwnPropertyDescriptor(HTMLSelectElement.prototype, prop);
      Object.defineProperty(sel, prop, { configurable: true, get() { return d.get.call(this); }, set(v) { d.set.call(this, v); paint(); } });
    }
    new MutationObserver(paint).observe(sel, { childList: true, subtree: true, attributes: true, attributeFilter: ["disabled", "selected"] });
    sel.addEventListener("change", paint);
    sel.form && sel.form.addEventListener("reset", () => setTimeout(paint));
    let active = -1, pop = null, typed = "", typedAt = 0;
    const choose = (i) => {
      const o = opts()[i];
      if (!o || o.disabled) return;
      const changed = sel.selectedIndex !== i;
      sel.selectedIndex = i;
      if (changed) { sel.dispatchEvent(new Event("input", { bubbles: true })); sel.dispatchEvent(new Event("change", { bubbles: true })); }
    };
    const mark = () => {
      if (!pop) return;
      Array.from(pop.el.children).forEach((li, i) => { li.classList.toggle("active", i === active); li.setAttribute("aria-selected", String(i === sel.selectedIndex)); });
      const li = pop.el.children[active];
      if (li) { li.scrollIntoView({ block: "nearest" }); btn.setAttribute("aria-activedescendant", li.id); }
    };
    const close = () => { if (!pop) return; pop.el.remove(); pop = null; wrap.classList.remove("open"); btn.setAttribute("aria-expanded", "false"); btn.removeAttribute("aria-activedescendant"); };
    const open = () => {
      if (sel.disabled) return;
      closePop();
      pop = makePop(btn);
      btn.setAttribute("aria-controls", pop.el.id);
      pop.el.innerHTML = opts().map((o, i) => `<div role="option" id="${pop.el.id}-${i}" class="nsel-opt${o.disabled ? " disabled" : ""}${i === sel.selectedIndex ? " on" : ""}" data-i="${i}">${o.textContent.replace(/[&<]/g, (c) => (c === "&" ? "&amp;" : "&lt;"))}</div>`).join("");
      pop.el.addEventListener("pointerdown", (e) => e.preventDefault());
      pop.el.addEventListener("click", (e) => { const li = e.target.closest("[data-i]"); if (li) { choose(+li.dataset.i); closePop(); btn.focus(); } });
      pop.el.addEventListener("pointermove", (e) => { const li = e.target.closest("[data-i]"); if (li && +li.dataset.i !== active) { active = +li.dataset.i; mark(); } });
      active = Math.max(0, sel.selectedIndex);
      wrap.classList.add("open");
      btn.setAttribute("aria-expanded", "true");
      pop.place();
      mark();
      openPop = { close, owns: (t) => wrap.contains(t) || (pop && pop.el.contains(t)), place: () => pop && pop.place() };
    };
    btn.addEventListener("click", () => (pop ? closePop() : open()));
    btn.addEventListener("keydown", (e) => {
      const n = sel.options.length;
      const step = (d) => { let i = active; for (let k = 0; k < n; k++) { i = (i + d + n) % n; if (!sel.options[i].disabled) break; } return i; };
      if (!pop && ["ArrowDown", "ArrowUp", "Enter", " "].includes(e.key)) { e.preventDefault(); open(); return; }
      if (!pop) {
        // Letters pick the next option starting with them, like a native select.
        if (e.key.length === 1 && !e.ctrlKey && !e.metaKey) {
          typed = Date.now() - typedAt < 700 ? typed + e.key.toLowerCase() : e.key.toLowerCase(); typedAt = Date.now();
          const i = opts().findIndex((o) => o.textContent.trim().toLowerCase().startsWith(typed));
          if (i >= 0) choose(i);
        }
        return;
      }
      if (e.key === "ArrowDown") { e.preventDefault(); active = step(1); mark(); }
      else if (e.key === "ArrowUp") { e.preventDefault(); active = step(-1); mark(); }
      else if (e.key === "Home") { e.preventDefault(); active = 0; mark(); }
      else if (e.key === "End") { e.preventDefault(); active = n - 1; mark(); }
      else if (e.key === "Enter" || e.key === " ") { e.preventDefault(); choose(active); closePop(); }
      else if (e.key === "Escape" || e.key === "Tab") { closePop(); }
      else if (e.key.length === 1) {
        typed = Date.now() - typedAt < 700 ? typed + e.key.toLowerCase() : e.key.toLowerCase(); typedAt = Date.now();
        const i = opts().findIndex((o) => o.textContent.trim().toLowerCase().startsWith(typed));
        if (i >= 0) { active = i; mark(); }
      }
    });
    // Clicking the field's label opens it, like a native select.
    const field = sel.closest(".field");
    const label = field && field.querySelector("label");
    if (label && !label.contains(sel)) label.addEventListener("click", (e) => { e.preventDefault(); btn.focus(); });
    paint();
  };

  // Suggestions for text inputs (data-suggest = datalist id).
  const suggest = (inp) => {
    let pop = null, items = [], active = -1;
    const listValues = () => { const dl = document.getElementById(inp.dataset.suggest); return dl ? Array.from(dl.options).map((o) => o.value).filter(Boolean) : []; };
    const close = () => { if (!pop) return; pop.el.remove(); pop = null; inp.setAttribute("aria-expanded", "false"); inp.removeAttribute("aria-activedescendant"); };
    const mark = () => {
      if (!pop) return;
      Array.from(pop.el.children).forEach((li, i) => li.classList.toggle("active", i === active));
      const li = pop.el.children[active];
      if (li) { li.scrollIntoView({ block: "nearest" }); inp.setAttribute("aria-activedescendant", li.id); } else inp.removeAttribute("aria-activedescendant");
    };
    const pick = (v) => {
      inp.value = v;
      inp.dispatchEvent(new Event("input", { bubbles: true }));
      inp.dispatchEvent(new Event("change", { bubbles: true }));
      closePop();
    };
    const render = async () => {
      const all = listValues();
      const F = await window.nyxForms().catch(() => null);
      if (document.activeElement !== inp) return;
      const used = inp.nyxExclude ? inp.nyxExclude() : [];
      const pool = F ? all.filter((v) => !used.some((u) => F.same_name(u, v))) : all;
      const q = inp.value;
      const idx = F ? Array.from(F.rank(q, pool, 40)) : pool.map((_, i) => i).filter((i) => pool[i].toLowerCase().includes(q.trim().toLowerCase())).slice(0, 40);
      items = idx.map((i) => pool[i]);
      const exact = F && items.length === 1 && F.same_name(items[0], q) && items[0] === q.trim();
      if (!items.length || exact) { close(); return; }
      if (!pop) {
        closePop();
        pop = makePop(inp);
        inp.setAttribute("aria-controls", pop.el.id);
        inp.setAttribute("aria-expanded", "true");
        pop.el.classList.add("suggest");
        pop.el.addEventListener("pointerdown", (e) => e.preventDefault());
        pop.el.addEventListener("click", (e) => { const li = e.target.closest("[data-i]"); if (li) pick(items[+li.dataset.i]); });
        openPop = { close, owns: (t) => t === inp || (pop && pop.el.contains(t)), place: () => pop && pop.place() };
      }
      active = -1;
      pop.el.innerHTML = items.map((v, i) => `<div role="option" id="${pop.el.id}-${i}" class="nsel-opt" data-i="${i}">${v.replace(/[&<]/g, (c) => (c === "&" ? "&amp;" : "&lt;"))}</div>`).join("");
      pop.place();
    };
    inp.setAttribute("role", "combobox");
    inp.setAttribute("aria-autocomplete", "list");
    inp.setAttribute("aria-expanded", "false");
    inp.addEventListener("input", render);
    inp.addEventListener("focus", render);
    inp.addEventListener("blur", () => setTimeout(() => { if (document.activeElement !== inp && pop) closePop(); }, 120));
    inp.addEventListener("keydown", (e) => {
      if (!pop) { if (e.key === "ArrowDown") { e.preventDefault(); render(); } return; }
      if (e.key === "ArrowDown") { e.preventDefault(); active = Math.min(items.length - 1, active + 1); mark(); }
      else if (e.key === "ArrowUp") { e.preventDefault(); active = Math.max(-1, active - 1); mark(); }
      else if (e.key === "Enter" && active >= 0) { e.preventDefault(); pick(items[active]); }
      else if (e.key === "Escape") { e.preventDefault(); closePop(); }
      else if (e.key === "Tab") closePop();
    });
  };
  const enhanceInput = (inp) => {
    if (inp.dataset.nsug) return;
    inp.dataset.nsug = "1";
    if (inp.getAttribute("list")) { inp.dataset.suggest = inp.getAttribute("list"); inp.removeAttribute("list"); }
    suggest(inp);
  };
  const enhance = (root) => {
    if (!root.querySelectorAll) return;
    if (root.matches && root.matches("select")) enhanceSelect(root);
    root.querySelectorAll("select").forEach(enhanceSelect);
    if (root.matches && root.matches("input[data-suggest], input[list]")) enhanceInput(root);
    root.querySelectorAll("input[data-suggest], input[list]").forEach(enhanceInput);
  };
  enhance(document);
  // Lists added later (rendered by scripts) get the same treatment.
  new MutationObserver((muts) => { for (const m of muts) for (const n of m.addedNodes) if (n.nodeType === 1) enhance(n); }).observe(document.body, { childList: true, subtree: true });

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
  if (document.body.dataset.previews !== "0" && document.documentElement.dataset.motion !== "reduce" && matchMedia("(hover: hover) and (pointer: fine)").matches) {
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
        // Appearance → "Start previews muted" off: try with sound (browsers
        // only allow it after the visitor has interacted), else stay silent.
        const withSound = document.body.dataset.mutedPreviews === "0" && navigator.userActivation && navigator.userActivation.hasBeenActive;
        Object.assign(video, { muted: !withSound, loop: true, playsInline: true, className: "card-preview" });
        poster.appendChild(video);
        active = { card, video, stream: null };
        const mine = active;
        import("__PLAYER_JS__").then((m) => m.attachBackground(video, card.dataset.preview)).then((st) => {
          if (active !== mine) { if (st) st.stop(); return; }
          mine.stream = st;
          video.play().catch(() => { video.muted = true; return video.play(); }).then(() => card.classList.add("previewing")).catch(() => {});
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
  const calm = matchMedia("(prefers-reduced-motion: reduce)").matches || document.documentElement.dataset.motion === "reduce" || document.body.dataset.previews === "0";
  if (hv && !calm) {
    setTimeout(() => {
      import("__PLAYER_JS__").then((m) => m.attachBackground(hv, hv.dataset.stream)).then(() => hv.play().catch(() => {})).catch(() => {});
    }, 900);
  }

  // ---- timestamps and chapters jump the player ----
  document.addEventListener("click", (e) => {
    const a = e.target.closest && e.target.closest("[data-seek]");
    if (!a || !window.nyxPlayer) return;
    e.preventDefault();
    window.nyxPlayer.seekTo(+a.dataset.seek, true);
    const stage = $(".theatre");
    if (stage && stage.getBoundingClientRect().top < -100) stage.scrollIntoView({ behavior: "smooth", block: "start" });
  });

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

  // ---- instant navigation where speculation rules aren't supported ----
  // Firefox and Safari: fetch a page when the pointer rests on its link (or a
  // finger touches it) so the click is served from the HTTP cache. The
  // server marks these replies `max-age=10` and skips counting the view.
  // Same exclusions as SPECULATION_RULES in pages/mod.rs.
  if (!(window.HTMLScriptElement && HTMLScriptElement.supports && HTMLScriptElement.supports("speculationrules"))) {
    const SKIP = /^\/(api|logout|login|upload|settings|admin|studio|messages|notifications|feed|site)(\/|$|\?)/;
    const warmed = new Set();
    let hoverTimer = 0;
    const target = (e) => {
      const a = e.target && e.target.closest ? e.target.closest("a[href]") : null;
      if (!a || a.origin !== location.origin || a.hasAttribute("download") || a.target === "_blank" || a.closest("[data-no-prefetch]")) return null;
      if (SKIP.test(a.pathname)) return null;
      const url = a.href.split("#")[0];
      return url === location.href.split("#")[0] ? null : url;
    };
    const warm = (url) => {
      if (!url || warmed.has(url) || warmed.size >= 40) return;
      warmed.add(url);
      fetch(url, { credentials: "same-origin", headers: { Purpose: "prefetch" }, priority: "low" }).catch(() => warmed.delete(url));
    };
    document.addEventListener("pointerover", (e) => {
      if (e.pointerType === "touch") return;
      const url = target(e);
      clearTimeout(hoverTimer);
      if (url) hoverTimer = setTimeout(() => warm(url), 100);
    }, { passive: true });
    document.addEventListener("pointerout", () => clearTimeout(hoverTimer), { passive: true });
    document.addEventListener("touchstart", (e) => warm(target(e)), { passive: true });
  }

  // A prefetched watch page skipped counting its view; count it now that
  // it's really open.
  const cv = $("#count-view");
  if (cv) api(`/api/media/${cv.dataset.id}/view`, { json: {} }).catch(() => {});

  // ---- quick jump (Ctrl/Cmd+K or "/") ----
  // Posts, people and pages as you type; arrows + Enter to go.
  const PAGES = [
    ["Home", "/"], ["Browse", "/browse"], ["Trending", "/trending"], ["Search", "/search"], ["People", "/users"],
    ["Library", "/library"], ["For you", "/for-you"], ["Following", "/following"], ["Liked", "/liked"], ["Collections", "/collections"],
    ["Notifications", "/notifications"], ["Messages", "/messages"], ["Friends", "/friends"], ["Upload", "/upload"], ["Studio", "/studio"],
    ["Settings", "/settings"], ["Year in review", "/year-recap"], ["Visual search", "/visual-search"], ["Status", "/status"], ["Apps", "/other-projects"], ["API", "/api-docs"],
  ];
  const escHtml = (t) => String(t == null ? "" : t).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" }[c]));
  let jump = null;
  const openJump = () => {
    if (jump) { jump.input.focus(); jump.input.select(); return; }
    const box = document.createElement("div");
    box.className = "qj";
    box.innerHTML = `<div class="qj-card" role="dialog" aria-modal="true" aria-label="Quick jump">
      <div class="qj-field"><input type="search" placeholder="Jump to a post, person or page…" autocomplete="off" spellcheck="false" role="combobox" aria-expanded="true" aria-controls="qj-list"><kbd>Esc</kbd></div>
      <div class="qj-list" id="qj-list" role="listbox"></div>
      <div class="qj-foot"><span><kbd>↑</kbd><kbd>↓</kbd> move</span><span><kbd>Enter</kbd> open</span><span><kbd>Shift</kbd>+<kbd>Enter</kbd> search all</span></div>
    </div>`;
    document.body.appendChild(box);
    const input = box.querySelector("input"), list = box.querySelector(".qj-list");
    let items = [], active = 0, seq = 0, timer = null;
    const prevFocus = document.activeElement;
    const close = () => {
      box.parentNode && box.parentNode.removeChild(box);
      jump = null;
      document.removeEventListener("keydown", onKey, true);
      if (prevFocus && prevFocus.focus) prevFocus.focus();
    };
    const go = (it, all) => {
      const q = input.value.trim();
      const href = all || !it ? (q ? `/search?q=${encodeURIComponent(q)}` : "/search") : it.href;
      close();
      location.href = href;
    };
    const paint = () => {
      if (!items.length) { list.innerHTML = `<p class="qj-empty">${input.value.trim() ? "Nothing here yet. Enter searches everything." : "Type to search."}</p>`; return; }
      let group = "";
      list.innerHTML = items.map((it, i) => {
        const head = it.group !== group ? `<div class="qj-group">${escHtml((group = it.group))}</div>` : "";
        const pic = it.img ? `<img src="${escHtml(it.img)}" alt="" loading="lazy">` : `<span class="qj-ic">${escHtml(it.title.slice(0, 1))}</span>`;
        return `${head}<a class="qj-item${i === active ? " on" : ""}" id="qj-${i}" role="option" aria-selected="${i === active}" data-i="${i}" href="${escHtml(it.href)}">${pic}<span><b>${escHtml(it.title)}</b>${it.sub ? `<small>${escHtml(it.sub)}</small>` : ""}</span></a>`;
      }).join("");
      input.setAttribute("aria-activedescendant", `qj-${active}`);
      const on = list.querySelector(".on");
      if (on) on.scrollIntoView({ block: "nearest" });
    };
    const pagesFor = (q) => PAGES.filter(([t]) => !q || t.toLowerCase().includes(q.toLowerCase())).slice(0, q ? 5 : 8).map(([t, h]) => ({ group: "Pages", title: t, href: h }));
    const run = async () => {
      const q = input.value.trim();
      const mine = ++seq;
      items = pagesFor(q);
      active = 0;
      paint();
      if (q.length < 2) return;
      const [media, users] = await Promise.all([
        api(`/api/media?q=${encodeURIComponent(q)}&limit=6`).catch(() => null),
        api(`/api/users/search?q=${encodeURIComponent(q)}&limit=4`).catch(() => null),
      ]);
      if (mine !== seq) return;
      const posts = ((media && media.media) || []).map((m) => ({ group: "Posts", title: m.title || "Untitled", sub: [m.display_name || m.username, m.category_name].filter(Boolean).join(" · "), img: m.thumb_url, href: `/media/${m.id}` }));
      const people = ((users && users.users) || []).map((u) => ({ group: "People", title: u.display_name || u.username, sub: `@${u.username}`, img: u.avatar_url, href: `/users/${encodeURIComponent(u.username)}` }));
      items = [...posts, ...people, ...pagesFor(q)];
      active = 0;
      paint();
    };
    const onKey = (e) => {
      if (e.key === "Escape") { e.preventDefault(); close(); }
      else if (e.key === "ArrowDown") { e.preventDefault(); if (items.length) { active = (active + 1) % items.length; paint(); } }
      else if (e.key === "ArrowUp") { e.preventDefault(); if (items.length) { active = (active - 1 + items.length) % items.length; paint(); } }
      else if (e.key === "Enter") { e.preventDefault(); go(items[active], e.shiftKey); }
      else if (e.key === "Tab") { e.preventDefault(); input.focus(); }
    };
    document.addEventListener("keydown", onKey, true);
    input.addEventListener("input", () => { clearTimeout(timer); timer = setTimeout(run, 120); });
    box.addEventListener("pointerdown", (e) => { if (e.target === box) close(); });
    list.addEventListener("click", (e) => { const a = e.target.closest("[data-i]"); if (a && !e.ctrlKey && !e.metaKey && e.button === 0) { e.preventDefault(); go(items[+a.dataset.i]); } });
    list.addEventListener("pointermove", (e) => { const a = e.target.closest("[data-i]"); if (a && +a.dataset.i !== active) { active = +a.dataset.i; paint(); } });
    jump = { input };
    run();
    input.focus();
  };
  document.addEventListener("keydown", (e) => {
    const typing = e.target && e.target.closest && e.target.closest("input, textarea, select, [contenteditable=true]");
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && (e.key || "").toLowerCase() === "k") { e.preventDefault(); openJump(); }
    else if (e.key === "/" && !typing && !e.ctrlKey && !e.metaKey && !e.altKey) { e.preventDefault(); openJump(); }
  });
  $$("[data-quick-jump]").forEach((b) => b.addEventListener("click", (e) => { e.preventDefault(); openJump(); }));

})();
