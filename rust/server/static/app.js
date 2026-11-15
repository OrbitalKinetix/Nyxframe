// Nyxframe app pages: notifications, messages, collections, Studio,
// Settings, Admin and the smaller interactive bits (follow, friends,
// report, collect). Pages are rendered by the server; this wires them up.
(() => {
  const $ = (s, r = document) => r.querySelector(s);
  const $$ = (s, r = document) => Array.from(r.querySelectorAll(s));
  const signedIn = !!document.body.dataset.signedIn;
  const me = Number(document.body.dataset.userId || 0);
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
  const esc = (v) => String(v == null ? "" : v).replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
  const boot = (() => { try { return JSON.parse(($("#boot") || {}).textContent || "{}"); } catch (_) { return {}; } })();
  const ago = (ts) => {
    if (!ts) return "";
    const t = Date.parse(String(ts).replace(" ", "T") + (/[zZ+]/.test(String(ts).slice(19)) ? "" : "Z"));
    const s = Math.max(0, (Date.now() - t) / 1000);
    if (s < 60) return "just now";
    if (s < 3600) return `${Math.floor(s / 60)}m ago`;
    if (s < 86400) return `${Math.floor(s / 3600)}h ago`;
    if (s < 86400 * 30) return `${Math.floor(s / 86400)}d ago`;
    return new Date(t).toLocaleDateString();
  };
  const compact = (n) => (n >= 1e6 ? `${(n / 1e6).toFixed(1)}M` : n >= 1e4 ? `${Math.floor(n / 1e3)}K` : n >= 1e3 ? `${(n / 1e3).toFixed(1)}K` : String(n || 0));
  const bytes = (n) => (n >= 2 ** 40 ? `${(n / 2 ** 40).toFixed(2)} TB` : n >= 2 ** 30 ? `${(n / 2 ** 30).toFixed(1)} GB` : n >= 2 ** 20 ? `${(n / 2 ** 20).toFixed(1)} MB` : `${Math.round((n || 0) / 1024)} KB`);
  const initials = (n) => (String(n || "?").match(/[\p{L}\p{N}]/u) || ["?"])[0].toUpperCase();
  const avatar = (u, cls = "") => u && u.avatar_url ? `<img class="avatar ${cls}" src="${esc(u.avatar_url)}" alt="" loading="lazy">` : `<span class="avatar ${cls}">${esc(initials(u && (u.display_name || u.username)))}</span>`;
  const card = (m) => {
    const img = m.thumb_url || m.preview_url;
    const who = m.display_name || m.username || "";
    return `<a class="card" href="/media/${m.id}"><div class="poster${m.locked ? " locked" : ""}">${img ? `<img src="${esc(img)}" alt="" loading="lazy">` : ""}${m.locked ? '<div class="lock">18+</div>' : ""}${m.media_kind === "video" ? '<span class="badge play">▶</span>' : ""}</div><div class="t">${esc(m.title || "Untitled")}</div><div class="s">${esc(who)} · ${compact(m.views)} views</div></a>`;
  };
  const ICONS = { check: "M5 12l5 5L20 7", x: "M6 6l12 12M18 6 6 18", plus: "M12 5v14M5 12h14" };
  const icon = (n) => ICONS[n] ? `<svg viewBox="0 0 24 24" width="16" height="16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="${ICONS[n]}"/></svg>` : "";
  const grid = (items) => (items && items.length ? `<div class="grid">${items.map(card).join("")}</div>` : '<div class="empty">Nothing found.</div>');

  // Toasts.
  const toastBox = document.createElement("div");
  toastBox.className = "toasts";
  document.body.appendChild(toastBox);
  const toast = (msg, kind = "") => {
    const t = document.createElement("div");
    t.className = `toast ${kind}`;
    t.textContent = msg;
    toastBox.appendChild(t);
    setTimeout(() => t.classList.add("out"), 3200);
    setTimeout(() => t.remove(), 3700);
  };
  const guard = (fn) => async (...a) => { try { await fn(...a); } catch (e) { toast(e.message, "bad"); } };
  const needLogin = () => { location.href = `/login?next=${encodeURIComponent(location.pathname + location.search)}`; };

  // Service worker (web push only).
  if ("serviceWorker" in navigator) navigator.serviceWorker.register("/service-worker.js").catch(() => {});

  // Site announcement banner.
  api("/api/site/announcement").then((a) => {
    const msg = a && a.announcement_active && a.announcement_message;
    if (!msg) return;
    const key = `nyx.ann.${msg.length}.${msg.slice(0, 24)}`;
    try { if (localStorage.getItem(key)) return; } catch (_) {}
    const b = document.createElement("div");
    b.className = `announce ${esc(a.announcement_level || "info")}`;
    b.innerHTML = `<span>${esc(msg)}</span><button aria-label="Dismiss">×</button>`;
    b.querySelector("button").onclick = () => { b.remove(); try { localStorage.setItem(key, "1"); } catch (_) {} };
    document.body.prepend(b);
  }).catch(() => {});

  // ---- notifications bell + unread dots ----
  const noteText = (n) => {
    if (n.kind === "playlist_import") return { text: n.preview || "Your playlist import has news.", href: n.media_id ? `/media/${n.media_id}` : "/upload/playlists" };
    const who = n.actor_display_name || n.actor_username || "Someone";
    const what = { like: "liked your post", comment: "commented on your post", reply: "replied to your comment", follow: "started following you", friend_request: "sent you a friend request", friend_accept: "accepted your friend request", message: "sent you a message", mention: "mentioned you", upload: "posted something new", saved_search: "matched one of your saved searches", reaction: "reacted to your post" }[n.kind] || "sent you an update";
    const href = n.media_id ? `/media/${n.media_id}` : n.kind === "message" ? `/messages?user=${n.actor_id}` : /^friend/.test(n.kind) ? "/friends" : n.actor_username ? `/users/${n.actor_username}` : "/notifications";
    return { text: `${who} ${what}`, href };
  };
  const bell = $(".menu.bell");
  const refreshDots = async () => {
    if (!signedIn) return;
    try {
      const c = await api("/api/notifications/unread-count");
      const d = $("#bell-dot");
      if (d) { d.hidden = !c.unread_count; d.textContent = c.unread_count > 9 ? "9+" : c.unread_count || ""; }
    } catch (_) {}
    try {
      const t = await api("/api/messages/threads");
      const n = (t.threads || []).reduce((a, x) => a + (x.unread_count || 0), 0);
      const d = $("#msg-dot");
      if (d) { d.hidden = !n; d.textContent = n > 9 ? "9+" : n || ""; }
    } catch (_) {}
  };
  if (signedIn) { refreshDots(); setInterval(() => { if (!document.hidden) refreshDots(); }, 60000); }
  if (bell) {
    const btn = $("button.iconbtn", bell);
    btn.addEventListener("click", guard(async (e) => {
      e.stopPropagation();
      $$(".menu.open").forEach((m) => m !== bell && m.classList.remove("open"));
      bell.classList.toggle("open");
      if (!bell.classList.contains("open")) return;
      const d = await api("/api/notifications?limit=12");
      const list = $("#bell-list");
      list.innerHTML = (d.notifications || []).length ? d.notifications.map((n) => { const t = noteText(n); return `<a class="note${n.read_at ? "" : " unread"}" href="${t.href}" data-note="${n.id}"><span class="avatar">${esc(initials(n.actor_display_name || n.actor_username))}</span><div><b>${esc(t.text)}</b>${n.preview ? `<p>${esc(n.preview.slice(0, 120))}</p>` : ""}<span class="dim">${ago(n.created_at)}</span></div></a>`; }).join("") : '<p class="dim">You\'re all caught up.</p>';
    }));
    $("#bell-panel").addEventListener("click", (e) => e.stopPropagation());
  }
  document.addEventListener("click", (e) => {
    const n = e.target.closest("[data-note]");
    if (n && n.classList.contains("unread")) navigator.sendBeacon ? fetch(`/api/notifications/${n.dataset.note}/read`, { method: "POST", credentials: "same-origin", keepalive: true }) : null;
  });
  $$("[data-read-all]").forEach((b) => b.addEventListener("click", guard(async () => {
    await api("/api/notifications/read-all", { json: {} });
    $$(".note.unread").forEach((n) => n.classList.remove("unread"));
    refreshDots();
  })));

  // ---- copy image link (watch page): a direct picture address for other sites ----
  document.addEventListener("click", guard(async (e) => {
    const b = e.target.closest("[data-copy-image]");
    if (!b) return;
    const link = new URL(b.dataset.copyImage, location.origin).href;
    try { await navigator.clipboard.writeText(link); } catch (_) { prompt("Copy this image link:", link); return; }
    toast("Image link copied. Paste it anywhere that takes an image URL.", "good");
  }));

  // ---- follow / friends / block (any page) ----
  document.addEventListener("click", guard(async (e) => {
    const f = e.target.closest("[data-follow]");
    if (f) {
      if (!signedIn) return needLogin();
      const on = f.dataset.on !== "true";
      const d = await api(`/api/users/${f.dataset.follow}/follow`, { json: { following: on } });
      f.dataset.on = String(d.following);
      f.textContent = d.following ? "Following" : "Follow";
      f.classList.toggle("primary", !d.following);
      const fc = $("[data-follower-count]");
      if (fc && d.follower_count != null) fc.textContent = d.follower_count;
      return;
    }
    const fr = e.target.closest("[data-friend-respond]");
    if (fr) {
      await api(`/api/friends/requests/${fr.dataset.friendRespond}`, { json: { action: fr.dataset.action } });
      toast(fr.dataset.action === "accept" ? "You're now friends." : "Done.", "good");
      setTimeout(() => location.reload(), 500);
      return;
    }
    const fq = e.target.closest("[data-friend-request]");
    if (fq) {
      const d = await api(`/api/users/${fq.dataset.friendRequest}/friend-request`, { json: {} });
      fq.textContent = d.status === "friends" ? "Friends" : "Request sent";
      fq.disabled = true;
      return;
    }
    const bl = e.target.closest("[data-block]");
    if (bl) {
      const kind = bl.dataset.kind || "block";
      const active = bl.dataset.active !== "true";
      if (active && kind === "block" && !confirm("Block this person? They won't be able to see your posts or message you.")) return;
      await api(`/api/users/${bl.dataset.block}/block`, { json: { kind, active } });
      toast(active ? (kind === "block" ? "Blocked." : "Muted.") : "Undone.", "good");
      setTimeout(() => location.reload(), 500);
    }
  }));

  // ---- watch page: collect, report, delete comment ----
  const collectBtn = $("[data-collect]");
  if (collectBtn) {
    const mid = Number(collectBtn.dataset.collect);
    const menu = collectBtn.parentElement;
    collectBtn.addEventListener("click", guard(async (e) => {
      e.stopPropagation();
      if (!signedIn) return needLogin();
      menu.classList.toggle("open");
      if (!menu.classList.contains("open")) return;
      const box = $(".panel", menu);
      const d = await api("/api/collections?mine=true");
      const own = (d.collections || []).filter((c) => !c.is_smart);
      box.innerHTML = `${own.map((c) => `<label class="check"><input type="checkbox" data-cid="${c.id}"> ${esc(c.name)}</label>`).join("") || '<p class="dim">No collections yet.</p>'}<form class="inline" id="quick-coll"><input name="name" placeholder="New collection" maxlength="100" required><button class="btn sm">Add</button></form>`;
      // Mark the ones that already contain this post.
      await Promise.all(own.map(async (c) => {
        try { const det = await api(`/api/collections/${c.id}`); if ((det.media || []).some((m) => m.id === mid)) $(`[data-cid="${c.id}"]`, box).checked = true; } catch (_) {}
      }));
      $$("input[data-cid]", box).forEach((cb) => cb.addEventListener("change", guard(async () => {
        await api(`/api/collections/${cb.dataset.cid}/items`, { json: { media_id: mid, saved: cb.checked } });
        toast(cb.checked ? "Added to collection." : "Removed.", "good");
      })));
      $("#quick-coll", box).addEventListener("submit", guard(async (ev) => {
        ev.preventDefault();
        const name = new FormData(ev.target).get("name");
        const c = await api("/api/collections", { json: { name, is_public: true } });
        await api(`/api/collections/${c.collection.id}/items`, { json: { media_id: mid, saved: true } });
        toast(`Saved to ${name}.`, "good");
        menu.classList.remove("open");
      }));
    }));
    $(".panel", menu).addEventListener("click", (e) => e.stopPropagation());
  }
  const reportBtn = $("[data-report]");
  if (reportBtn) reportBtn.addEventListener("click", guard(async () => {
    if (!signedIn) return needLogin();
    const reason = prompt("What's wrong with this post? (spam, harassment, illegal, mislabeled 18+, other)");
    if (!reason) return;
    await api(`/api/media/${reportBtn.dataset.report}/report`, { json: { reason: reason.slice(0, 40), details: reason } });
    toast("Thanks — an admin will take a look.", "good");
  }));
  $$("[data-delete-comment]").forEach((b) => b.addEventListener("click", guard(async () => {
    if (!confirm("Delete this comment?")) return;
    await api(`/api/comments/${b.dataset.deleteComment}`, { method: "DELETE" });
    b.closest(".comment").remove();
  })));
  $$("[data-delete-post]").forEach((b) => b.addEventListener("click", guard(async () => {
    if (!confirm("Delete this post? You can restore it from Studio.")) return;
    await api(`/api/media/${b.dataset.deletePost}`, { method: "DELETE" });
    location.href = "/studio";
  })));

  // ---- full-size image viewer (watch page) ----
  const stageImg = $("#stage-image");
  if (stageImg) stageImg.addEventListener("click", () => {
    // Appearance → "Open originals in a new tab".
    if (document.body.dataset.newTab === "1" && stageImg.dataset.full) { window.open(stageImg.dataset.full, "_blank", "noopener"); return; }
    const box = document.createElement("div");
    box.className = "lightbox";
    box.innerHTML = `<img alt=""><button class="lb-close" aria-label="Close">×</button><span class="lb-hint">Click to zoom · drag to move · Esc to close</span>`;
    const img = box.querySelector("img");
    img.src = stageImg.dataset.full || stageImg.src;
    img.onerror = () => { img.src = stageImg.src; };
    document.body.appendChild(box);
    document.body.style.overflow = "hidden";
    let scale = 1, x = 0, y = 0, drag = null, moved = false;
    const apply = () => { img.style.transform = `translate(${x}px, ${y}px) scale(${scale})`; box.classList.toggle("zoomed", scale > 1); };
    const zoomAt = (s, cx, cy) => {
      const r = img.getBoundingClientRect();
      const px = (cx - r.left) / scale, py = (cy - r.top) / scale;
      const base = img.offsetLeft, baseT = img.offsetTop;
      scale = Math.min(6, Math.max(1, s));
      if (scale === 1) { x = 0; y = 0; } else { x = cx - base - px * scale; y = cy - baseT - py * scale; }
      apply();
    };
    const close = () => { box.remove(); document.body.style.overflow = ""; document.removeEventListener("keydown", onKey); };
    const onKey = (e) => { if (e.key === "Escape") close(); };
    document.addEventListener("keydown", onKey);
    box.querySelector(".lb-close").onclick = (e) => { e.stopPropagation(); close(); };
    box.addEventListener("pointerdown", (e) => { if (e.target.closest(".lb-close")) return; drag = { sx: e.clientX - x, sy: e.clientY - y }; moved = false; box.setPointerCapture(e.pointerId); });
    box.addEventListener("pointermove", (e) => { if (!drag || scale === 1) return; x = e.clientX - drag.sx; y = e.clientY - drag.sy; moved = true; apply(); });
    box.addEventListener("pointerup", (e) => {
      if (e.target.closest && e.target.closest(".lb-close")) return;
      const wasDrag = moved; drag = null;
      if (wasDrag) return;
      // Pointer capture makes the backdrop the target; check the point.
      const r = img.getBoundingClientRect();
      const onImage = e.clientX >= r.left && e.clientX <= r.right && e.clientY >= r.top && e.clientY <= r.bottom;
      if (!onImage && scale === 1) { close(); return; }
      zoomAt(scale > 1 ? 1 : 2.5, e.clientX, e.clientY);
    });
    box.addEventListener("wheel", (e) => { e.preventDefault(); zoomAt(scale * (e.deltaY < 0 ? 1.2 : 1 / 1.2), e.clientX, e.clientY); }, { passive: false });
  });

  const ytMore = $("#yt-more");
  if (ytMore) ytMore.addEventListener("click", () => { $("#yt-comments").classList.add("expanded"); ytMore.remove(); });

  const page = ($("[data-page]") || {}).dataset ? $("[data-page]").dataset.page : "";

  // ---- visual search ----
  if (page === "visual") {
    const form = $("#visual"), drop = $(".drop", form), input = $("input[type=file]", form), err = $(".err", form), out = $("#visual-results");
    const run = guard(async (file) => {
      if (!file) return;
      err.textContent = "";
      $("span", drop).textContent = `Searching with ${file.name}…`;
      const fd = new FormData();
      fd.append("file", file);
      try {
        const d = await api("/api/search/visual", { body: fd });
        out.innerHTML = `<h2 class="sub">${(d.media || []).length} look-alikes</h2>${grid(d.media)}`;
      } catch (x) { err.textContent = x.message; }
      $("span", drop).textContent = "Drop another image or click to choose";
    });
    drop.addEventListener("click", () => input.click());
    input.addEventListener("change", () => run(input.files[0]));
    drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
    drop.addEventListener("dragleave", () => drop.classList.remove("over"));
    drop.addEventListener("drop", (e) => { e.preventDefault(); drop.classList.remove("over"); run(e.dataTransfer.files[0]); });
    document.addEventListener("paste", (e) => { const f = [...(e.clipboardData || {}).files || []][0]; if (f) run(f); });
  }

  // ---- messages ----
  if (page === "messages") {
    let threads = boot.threads || [], groups = boot.groups || [];
    const friends = boot.friends || [];
    let current = null, timer = null, lastId = 0;
    const listEl = $("#thread-list"), msgs = $("#msgs"), head = $("#convo-head"), composer = $("#composer"), filter = $("#thread-filter");
    const renderList = () => {
      const q = (filter.value || "").toLowerCase();
      const seen = new Set(threads.map((t) => t.user_id));
      const extra = friends.filter((f) => !seen.has(f.id)).map((f) => ({ user_id: f.id, username: f.username, display_name: f.display_name, avatar_url: f.avatar_url, last_message: "", friend: true }));
      const rows = [
        ...groups.map((g) => ({ kind: "group", id: g.id, name: g.display_name, sub: g.last_message || `${(g.members || []).length} members` })),
        ...threads.concat(extra).map((t) => ({ kind: "dm", id: t.user_id, name: t.display_name || t.username, u: t, sub: t.last_message ? `${t.last_sender_id === me ? "You: " : ""}${t.last_message}` : "Say hi", unread: t.unread_count, online: t.is_online, at: t.last_message_at })),
      ].filter((r) => !q || r.name.toLowerCase().includes(q));
      listEl.innerHTML = rows.map((r) => `<button class="thread${current && current.kind === r.kind && current.id === r.id ? " on" : ""}" data-kind="${r.kind}" data-id="${r.id}">${r.kind === "group" ? `<span class="avatar">${esc(initials(r.name))}</span>` : avatar(r.u)}${r.online ? '<i class="online"></i>' : ""}<div><b>${esc(r.name)}</b><span>${esc(String(r.sub).slice(0, 60))}</span></div>${r.unread ? `<em>${r.unread}</em>` : r.at ? `<small>${ago(r.at)}</small>` : ""}</button>`).join("") || '<p class="dim pad">No conversations yet. Make friends to message them.</p>';
    };
    const bubble = (m) => {
      const mine = m.sender_id === me;
      return `<div class="bubble${mine ? " mine" : ""}" data-mid="${m.id}">${!mine && current.kind === "group" ? `<b>${esc(m.display_name || m.username)}</b>` : ""}<p>${esc(m.body)}</p><span>${ago(m.created_at)}</span></div>`;
    };
    const load = async (scroll) => {
      if (!current) return;
      const path = current.kind === "group" ? `/api/threads/${current.id}/messages` : `/api/messages/${current.id}`;
      const d = await api(path);
      const list = d.messages || [];
      const newest = list.length ? list[list.length - 1].id : 0;
      if (newest === lastId && !scroll) return;
      lastId = newest;
      const atBottom = msgs.scrollHeight - msgs.scrollTop - msgs.clientHeight < 80;
      msgs.innerHTML = list.length ? list.map(bubble).join("") : '<div class="empty"><p>No messages yet.</p></div>';
      if (scroll || atBottom) msgs.scrollTop = msgs.scrollHeight;
    };
    const open = guard(async (kind, id) => {
      current = { kind, id: Number(id) };
      lastId = 0;
      document.querySelector(".chat").classList.add("in-convo");
      if (kind === "group") {
        const g = groups.find((x) => x.id === current.id) || { display_name: "Group", members: [] };
        head.innerHTML = `<button class="iconbtn back" aria-label="Back">‹</button><span class="avatar">${esc(initials(g.display_name))}</span><div><b>${esc(g.display_name)}</b><span class="dim">${(g.members || []).map((m) => esc(m.display_name || m.username)).join(", ")}</span></div>`;
      } else {
        const t = threads.find((x) => x.user_id === current.id) || friends.find((f) => f.id === current.id) || {};
        head.innerHTML = `<button class="iconbtn back" aria-label="Back">‹</button>${avatar(t)}<div><b>${esc(t.display_name || t.username || "Conversation")}</b><a class="dim" href="/users/${esc(t.username || "")}">@${esc(t.username || "")}${t.is_online ? " · online" : ""}</a></div>`;
        const th = threads.find((x) => x.user_id === current.id);
        if (th) th.unread_count = 0;
      }
      $(".back", head).onclick = () => { document.querySelector(".chat").classList.remove("in-convo"); };
      composer.hidden = false;
      renderList();
      await load(true);
      $("textarea", composer).focus();
      history.replaceState(null, "", kind === "group" ? `/messages?group=${id}` : `/messages?user=${id}`);
      clearInterval(timer);
      timer = setInterval(() => { if (!document.hidden) load(false).catch(() => {}); }, 4000);
      refreshDots();
    });
    listEl.addEventListener("click", (e) => { const b = e.target.closest(".thread"); if (b) open(b.dataset.kind, b.dataset.id); });
    filter.addEventListener("input", renderList);
    const ta = $("textarea", composer);
    ta.addEventListener("input", () => { ta.style.height = "auto"; ta.style.height = `${Math.min(ta.scrollHeight, 160)}px`; });
    ta.addEventListener("keydown", (e) => { if (e.key === "Enter" && !e.shiftKey) { e.preventDefault(); composer.requestSubmit(); } });
    composer.addEventListener("submit", guard(async (e) => {
      e.preventDefault();
      const body = ta.value.trim();
      if (!body || !current) return;
      ta.value = "";
      ta.style.height = "auto";
      const path = current.kind === "group" ? `/api/threads/${current.id}/messages` : `/api/messages/${current.id}`;
      await api(path, { json: { body } });
      await load(true);
      if (current.kind === "dm") { const t = await api("/api/messages/threads"); threads = t.threads || []; renderList(); }
    }));
    const dlg = $("#group-dialog");
    $("#new-group").addEventListener("click", () => {
      $("#group-members").innerHTML = friends.map((f) => `<label class="check"><input type="checkbox" value="${f.id}"> ${esc(f.display_name || f.username)}</label>`).join("") || '<p class="dim">Add friends first.</p>';
      dlg.showModal();
    });
    $("#group-form").addEventListener("submit", guard(async (e) => {
      if (e.submitter && e.submitter.value === "cancel") return;
      e.preventDefault();
      const ids = $$("#group-members input:checked").map((i) => Number(i.value));
      const name = new FormData(e.target).get("name");
      const d = await api("/api/threads", { json: { member_ids: ids, name } });
      groups = [d.thread, ...groups];
      dlg.close();
      open("group", d.thread.id);
    }));
    renderList();
    if (boot.open_group) open("group", boot.open_group);
    else if (boot.open_user) open("dm", boot.open_user);
  }

  // ---- collections ----
  if (page === "collections") {
    const dlg = $("#collection-dialog"), form = $("#collection-form");
    const smart = $("[name=is_smart]", form);
    smart.addEventListener("change", () => { $(".smart-fields", form).hidden = !smart.checked; });
    const openNew = (prefill = {}) => {
      form.reset();
      Object.entries(prefill).forEach(([k, v]) => { const el = form.elements[k]; if (el) { if (el.type === "checkbox") el.checked = !!v; else el.value = v; } });
      $(".smart-fields", form).hidden = !smart.checked;
      $(".err", form).textContent = "";
      dlg.showModal();
    };
    const nb = $("#new-collection");
    if (nb) nb.addEventListener("click", () => openNew());
    $$("[data-suggest]").forEach((b) => b.addEventListener("click", () => {
      const s = JSON.parse(b.dataset.suggest);
      const f = s.filter_json || {};
      openNew({ name: s.name || s.label || "", is_smart: true, is_public: true, q: f.q || s.q || "", sort: f.sort || "new", media_kind: f.media_kind || "", category_id: f.category_id || "" });
    }));
    form.addEventListener("submit", guard(async (e) => {
      if (e.submitter && e.submitter.value === "cancel") return;
      e.preventDefault();
      const f = new FormData(form);
      const body = { name: f.get("name"), description: f.get("description"), is_public: !!f.get("is_public"), is_smart: !!f.get("is_smart") };
      if (body.is_smart) body.filter_json = { q: f.get("q") || "", uploader: f.get("uploader") || "", media_kind: f.get("media_kind") || "", category_id: f.get("category_id") ? Number(f.get("category_id")) : null, sort: f.get("sort") || "new" };
      try {
        const d = await api("/api/collections", { json: body });
        location.href = `/collections/${d.collection.id}`;
      } catch (x) { $(".err", form).textContent = x.message; }
    }));
  }
  if (page === "collection") {
    const cid = $("[data-page=collection]").dataset.id;
    $$("[data-uncollect]").forEach((b) => b.addEventListener("click", guard(async (e) => {
      e.preventDefault();
      await api(`/api/collections/${cid}/items`, { json: { media_id: Number(b.dataset.uncollect), saved: false } });
      b.closest(".removable").remove();
    })));
  }

  // ---- playlist imports (/upload/playlists) ----
  // Placement rules (repeats, how many) are the same Rust code the server
  // checks with; the server lists the playlist and does the downloads.
  if (page === "playlists") {
    const form = $("#pl-form"), list = $("#pl-list");
    const MAXC = boot.max_categories || 7, MAXS = boot.max_subcategories || 10;
    const ORD = ["Second", "Third", "Fourth", "Fifth", "Sixth", "Seventh"];
    let editing = null, playlists = [], open = new Set(), timer = null;
    const STATUS = { done: "Posted", pending: "Waiting", downloading: "Downloading", failed: "Failed", skipped: "Skipped" };

    // Extra categories and subcategories: always-visible inputs (empty = unused).
    $("#pl-extras").innerHTML = Array.from({ length: MAXC - 1 }, (_, i) => `<div class="field"><label>${ORD[i] || "Another"} category</label><input data-pl-extra="${i}" data-suggest="pl-cat-list" autocomplete="off" placeholder="Optional"></div>`).join("");
    const renderSubs = (vals) => {
      const cur = vals || $$("input[data-pl-sub]").map((i) => i.value);
      while (cur.length && !cur[cur.length - 1].trim()) cur.pop();
      const n = Math.min(MAXS, Math.max(3, cur.length + 1));
      $("#pl-subs").innerHTML = Array.from({ length: n }, (_, i) => `<div class="field"><label>Subcategory ${i + 1}</label><input data-pl-sub="${i}" autocomplete="off" value="${esc(cur[i] || "")}" placeholder="Optional"></div>`).join("");
      $$("input[data-pl-sub]").forEach((inp) => {
        inp.addEventListener("input", check);
        inp.addEventListener("change", () => { const f = document.activeElement; renderSubs(); check(); if (f && f.dataset.plSub) { const again = $(`input[data-pl-sub="${f.dataset.plSub}"]`); if (again) again.focus(); } });
      });
    };
    const catVals = () => [form.elements.category.value, ...$$("input[data-pl-extra]").map((i) => i.value)];
    const subVals = () => $$("input[data-pl-sub]").map((i) => i.value);
    const clean = (a) => a.map((v) => v.trim()).filter(Boolean);
    const catInputs = () => [form.elements.category, ...$$("input[data-pl-extra]")];
    catInputs().forEach((inp) => {
      inp.nyxExclude = () => catInputs().filter((x) => x !== inp).map((x) => x.value.trim()).filter(Boolean);
      inp.addEventListener("input", check);
    });
    let F = null;
    window.nyxForms().then((m) => { F = m; check(); }).catch(() => {});
    function check() {
      const box = $("#pl-err");
      if (!F) return "";
      const cs = catVals(), ss = subVals();
      let msg = F.placement_error(cs, ss) || "";
      if (!msg && !cs[0].trim() && cs.slice(1).some((v) => v.trim())) msg = "Pick the main category first.";
      const rep = new Set(Array.from(F.repeated(cs, ss)));
      catInputs().forEach((el, i) => el.classList.toggle("bad", rep.has(i)));
      $$("input[data-pl-sub]").forEach((el, i) => el.classList.toggle("bad", rep.has(cs.length + i)));
      box.textContent = msg; box.hidden = !msg;
      return msg;
    }
    renderSubs([]);

    const fill = (p) => {
      const f = form.elements, cats = p ? p.category_names || [] : [];
      f.url.value = p ? p.url : "";
      f.category.value = cats[0] || "";
      $$("input[data-pl-extra]").forEach((inp, i) => { inp.value = cats[i + 1] || ""; });
      renderSubs(p ? (p.subcategory_names || []).slice() : []);
      f.tags.value = p ? p.tags || "" : "";
      f.visibility.value = p ? p.visibility || "public" : "public";
      f.import_existing.checked = p ? p.import_existing !== false : true;
      f.is_adult.checked = !!(p && p.is_adult);
      f.comments_enabled.checked = p ? p.comments_enabled !== false : true;
      f.downloads_enabled.checked = p ? p.downloads_enabled !== false : true;
      f.check_every_minutes.value = String(p ? p.check_every_minutes || 60 : 60);
      f.skip_shorts.checked = !!(p && p.skip_shorts);
      f.min_minutes.value = p && p.min_seconds ? Math.round(p.min_seconds / 60) : "";
      f.max_minutes.value = p && p.max_seconds ? Math.round(p.max_seconds / 60) : "";
      f.include_words.value = p ? (p.include_words || []).join(", ") : "";
      f.exclude_words.value = p ? (p.exclude_words || []).join(", ") : "";
      f.title_remove.value = p ? (p.title_remove || []).join(", ") : "";
      f.add_to_collection.checked = !!(p && p.add_to_collection);
      f.notify_owner.checked = p ? p.notify_owner !== false : true;
      check();
    };
    const setEditing = (p) => {
      editing = p;
      fill(p);
      form.elements.url.disabled = !!p;
      form.elements.import_existing.closest(".toggle").hidden = !!p;
      $("#pl-form-title").textContent = p ? `Edit “${p.title || "playlist"}”` : "Add a playlist";
      $("#pl-go").innerHTML = p ? `${icon("check")} Save` : `${icon("plus")} Start importing`;
      $("#pl-cancel").hidden = !p;
      $(".err", form).textContent = "";
      if (p) form.scrollIntoView({ behavior: "smooth", block: "start" });
    };
    $("#pl-cancel").onclick = () => setEditing(null);

    form.addEventListener("submit", async (e) => {
      e.preventDefault();
      const err = $(".err", form), go = $("#pl-go");
      err.textContent = "";
      const msg = check();
      if (msg) { err.textContent = msg; return; }
      const f = form.elements;
      if (!clean(catVals()).length || !f.category.value.trim()) { err.textContent = "Pick the main category the videos go in."; return; }
      const body = {
        category_names: clean(catVals()), subcategory_names: clean(subVals()), tags: f.tags.value, visibility: f.visibility.value,
        is_adult: f.is_adult.checked, comments_enabled: f.comments_enabled.checked, downloads_enabled: f.downloads_enabled.checked,
        check_every_minutes: Number(f.check_every_minutes.value) || 60,
        skip_shorts: f.skip_shorts.checked,
        min_seconds: f.min_minutes.value ? Math.round(Number(f.min_minutes.value) * 60) : null,
        max_seconds: f.max_minutes.value ? Math.round(Number(f.max_minutes.value) * 60) : null,
        include_words: f.include_words.value, exclude_words: f.exclude_words.value, title_remove: f.title_remove.value,
        add_to_collection: f.add_to_collection.checked, notify_owner: f.notify_owner.checked,
      };
      go.disabled = true;
      const label = go.innerHTML;
      go.textContent = editing ? "Saving…" : "Reading the playlist…";
      if (!editing) toast("Reading the playlist. Once it's added you can leave; the downloads run on the server.");
      try {
        if (editing) {
          const d = await api(`/api/playlists/${editing.id}`, { method: "PATCH", json: body });
          toast(d && d.applied ? `Saved. Categories updated on ${d.applied} video${d.applied === 1 ? "" : "s"} already posted.` : "Saved. New videos use these settings.");
          setEditing(null);
        } else {
          if (!f.url.value.trim()) throw new Error("Paste a YouTube playlist link.");
          const d = await api("/api/playlists", { json: { ...body, url: f.url.value.trim(), import_existing: f.import_existing.checked } });
          toast(`“${d.title || "Playlist"}” ${d.restored ? "restored" : "added"}: ${d.videos} video${d.videos === 1 ? "" : "s"} found, ${d.queued} queued. The server takes it from here, so you can leave this page.`);
          fill(null);
          if (d.playlist) open.add(d.playlist.id);
        }
        await load();
      } catch (x) { err.textContent = x.message; }
      go.disabled = false;
      if (go.textContent.endsWith("…")) go.innerHTML = label;
    });

    const counts = (p) => [["done", "posted"], ["pending", "waiting"], ["failed", "failed"], ["skipped", "skipped"]]
      .map(([k, l]) => (Number(p[`${k}_count`]) ? `<span class="pl-n pl-${k}">${Number(p[`${k}_count`])} ${l}</span>` : "")).join("");
    const EVERY = { 15: "every 15 min", 30: "every 30 min", 60: "hourly", 180: "every 3 h", 360: "every 6 h", 720: "every 12 h", 1440: "daily" };
    const until = (ts) => {
      if (!ts) return "";
      const t = Date.parse(String(ts).replace(" ", "T") + (/[zZ+]/.test(String(ts).slice(19)) ? "" : "Z")), m = Math.round((t - Date.now()) / 60000);
      return m <= 1 ? "any minute" : m < 60 ? `in ${m} min` : `in ${Math.round(m / 60)} h`;
    };
    const filterLine = (p) => [
      p.skip_shorts && "no Shorts",
      p.min_seconds && `≥ ${Math.round(p.min_seconds / 60)} min`,
      p.max_seconds && `≤ ${Math.round(p.max_seconds / 60)} min`,
      (p.include_words || []).length && `must have: ${(p.include_words || []).map(esc).join(", ")}`,
      (p.exclude_words || []).length && `skips: ${(p.exclude_words || []).map(esc).join(", ")}`,
      (p.title_remove || []).length && "title cleanup",
      p.add_to_collection && (p.collection_id ? `<a href="/collections/${p.collection_id}">collection</a>` : "collection"),
    ].filter(Boolean).join(" · ");
    const card = (p) => {
      const cats = (p.category_names || []).map(esc).join(", ");
      const subs = (p.subcategory_names || []).map(esc).join(" › ");
      const kind = p.source_kind === "channel" ? "Channel" : "Playlist";
      if (p.archived_at) {
        return `<article class="pl-card saved" data-id="${p.id}">
          <div class="pl-top"><div class="grow"><h4><a href="${esc(p.url)}" target="_blank" rel="noopener">${esc(p.title || "YouTube playlist")}</a></h4>
            <p class="dim small">${kind} · ${cats} · removed ${ago(p.archived_at)} · ${Number(p.done_count) || 0} posted</p></div></div>
          <div class="row-actions"><button class="btn sm" data-pl="restore">Restore</button><button class="btn sm danger" data-pl="forget">Delete for good</button></div>
        </article>`;
      }
      const state = !p.enabled ? '<span class="pl-state off">Paused</span>' : Number(p.pending_count) ? '<span class="pl-state on">Importing</span>' : '<span class="pl-state">Watching</span>';
      const fl = filterLine(p);
      return `<article class="pl-card" data-id="${p.id}">
        <div class="pl-top">
          <div class="grow"><h4><a href="${esc(p.url)}" target="_blank" rel="noopener">${esc(p.title || "YouTube playlist")}</a></h4>
            <p class="dim small">${kind} · ${cats}${subs ? ` › ${subs}` : ""} · ${esc(p.visibility)}</p>
            ${fl ? `<p class="dim small">${fl}</p>` : ""}</div>
          ${state}
        </div>
        <div class="pl-counts">${counts(p) || '<span class="dim small">No videos yet</span>'}</div>
        <p class="dim small">Checked ${EVERY[p.check_every_minutes] || "hourly"}${p.last_checked_at ? ` · last ${ago(p.last_checked_at)}` : " · not checked yet"}${p.enabled && p.next_check_at ? ` · next ${until(p.next_check_at)}` : ""}${p.last_error ? ` · <span class="pl-errtext">${esc(p.last_error)}</span>` : ""}</p>
        <div class="row-actions">
          <button class="btn sm" data-pl="videos">${open.has(p.id) ? "Hide videos" : "Videos"}</button>
          <button class="btn sm" data-pl="check">Check now</button>
          ${Number(p.failed_count) ? '<button class="btn sm" data-pl="retry">Retry failed</button>' : ""}
          <button class="btn sm" data-pl="edit">Edit</button>
          <button class="btn sm" data-pl="toggle">${p.enabled ? "Pause" : "Resume"}</button>
          <button class="btn sm danger" data-pl="remove">Remove</button>
        </div>
        <div class="pl-items" ${open.has(p.id) ? "" : "hidden"}></div>
      </article>`;
    };
    const loadItems = async (p, box) => {
      const d = await api(`/api/playlists/${p.id}/items`);
      box.innerHTML = d.items.length ? `<ol class="pl-videos">${d.items.map((it) => `<li class="pl-v-${esc(it.status)}">
          <span class="pl-badge">${STATUS[it.status] || esc(it.status)}</span>
          ${it.duration ? `<span class="dim small">${Math.floor(it.duration / 60)}:${String(Math.round(it.duration % 60)).padStart(2, "0")}</span>` : ""}
          ${it.media_id ? `<a href="/media/${it.media_id}">${esc(it.media_title || it.title || it.video_id)}</a>` : `<a href="https://www.youtube.com/watch?v=${esc(it.video_id)}" target="_blank" rel="noopener">${esc(it.title || it.video_id)}</a>`}
          ${it.error && it.status !== "done" ? `<small class="dim">${esc(it.error)}${it.status === "pending" && it.retry_at ? ` · retrying ${ago(it.retry_at).replace(" ago", "") === "just now" ? "soon" : "later"}` : ""}</small>` : ""}
          <span class="pl-vacts">${[
            it.status === "pending" && ["front", "Next"],
            ["pending", "failed"].includes(it.status) && ["skip", "Skip"],
            ["failed", "skipped"].includes(it.status) && ["retry", it.status === "skipped" ? "Import" : "Retry"],
          ].filter(Boolean).map(([a, l]) => `<button class="link" data-vid="${esc(it.video_id)}" data-act="${a}">${l}</button>`).join("")}</span>
        </li>`).join("")}</ol>` : '<p class="dim small">No videos yet.</p>';
    };
    async function load() {
      const d = await api("/api/playlists");
      playlists = d.playlists || [];
      const active = playlists.filter((p) => !p.archived_at), saved = playlists.filter((p) => p.archived_at);
      $("#pl-count").textContent = active.length ? String(active.length) : "";
      list.innerHTML = active.length ? active.map(card).join("") : '<div class="empty small"><p>No playlists yet. Paste a playlist or channel link to start.</p></div>';
      $("#pl-saved-wrap").hidden = !saved.length;
      $("#pl-saved-count").textContent = saved.length ? String(saved.length) : "";
      $("#pl-saved").innerHTML = saved.map(card).join("");
      await Promise.all(playlists.filter((p) => open.has(p.id)).map((p) => loadItems(p, $(`.pl-card[data-id="${p.id}"] .pl-items`)).catch(() => {})));
      // Refresh while something is importing.
      clearTimeout(timer);
      if (active.some((p) => p.enabled && (Number(p.pending_count) || !p.last_checked_at))) timer = setTimeout(() => { if (!document.hidden) load().catch(() => {}); }, 15000);
    }
    const onClick = guard(async (e) => {
      const v = e.target.closest("[data-act]");
      if (v) {
        const el = v.closest(".pl-card");
        await api(`/api/playlists/${el.dataset.id}/items/${encodeURIComponent(v.dataset.vid)}`, { json: { action: v.dataset.act } });
        toast({ front: "It's next in line.", skip: "Skipped.", retry: "Queued again." }[v.dataset.act]);
        await load();
        return;
      }
      const b = e.target.closest("[data-pl]");
      if (!b) return;
      const el = b.closest(".pl-card"), p = playlists.find((x) => String(x.id) === el.dataset.id);
      if (!p) return;
      const act = b.dataset.pl;
      if (act === "videos") {
        const box = $(".pl-items", el);
        if (open.has(p.id)) { open.delete(p.id); box.hidden = true; b.textContent = "Videos"; return; }
        open.add(p.id); box.hidden = false; b.textContent = "Hide videos"; box.innerHTML = '<p class="dim small">Loading…</p>';
        await loadItems(p, box);
        return;
      }
      if (act === "edit") { setEditing(p); return; }
      if (act === "remove") {
        if (!confirm(`Stop importing “${p.title || "this playlist"}”? It stays under Saved playlists, and videos already posted stay.`)) return;
        await api(`/api/playlists/${p.id}`, { method: "DELETE" });
        if (editing && editing.id === p.id) setEditing(null);
      }
      if (act === "restore") { await api(`/api/playlists/${p.id}`, { method: "PATCH", json: { archived: false } }); toast("Restored. It's checked for new videos now."); }
      if (act === "forget") {
        if (!confirm(`Delete “${p.title || "this playlist"}” for good? Posts already made stay.`)) return;
        await api(`/api/playlists/${p.id}?forever=1`, { method: "DELETE" });
      }
      if (act === "toggle") await api(`/api/playlists/${p.id}`, { method: "PATCH", json: { enabled: !p.enabled } });
      if (act === "check" || act === "retry") {
        await api(`/api/playlists/${p.id}/check`, { json: { retry_failed: act === "retry" } });
        toast(act === "retry" ? "Failed videos will be tried again." : "Checking the playlist now.");
      }
      await load();
    });
    list.addEventListener("click", onClick);
    $("#pl-saved").addEventListener("click", onClick);
    $("#pl-check-all").addEventListener("click", guard(async () => {
      const d = await api("/api/playlists/check-all", { json: {} });
      toast(`Checking ${d.playlists} playlist${d.playlists === 1 ? "" : "s"} now.`);
      await load();
    }));
    load().catch((x) => { list.innerHTML = `<p class="err">${esc(x.message)}</p>`; });
  }

  // ---- upload ----
  // The rules (titles from file names, repeated categories, the bulk
  // queue) are Rust (nyxframe-forms as WebAssembly, the same code the
  // server checks with); this moves values between the form and those
  // calls, and sends the files.
  if (page === "upload") {
    const form = $("#upload"), drop = $("#drop"), fileInput = $("#file");
    const cats = boot.categories || [];
    const MAXC = boot.max_categories || 7, MAXS = boot.max_subcategories || 10;
    let F = null;
    const ready = window.nyxForms().then((m) => (F = m));
    let files = [], thumbs = [], drafts = [], rowState = [], uploaded = [], batch = null, uploading = null;
    let tags = [], extras = [], thumbBlob = null, previewUrl = null;
    const human = (n) => (n >= 2 ** 30 ? `${(n / 2 ** 30).toFixed(2)} GB` : n >= 2 ** 20 ? `${(n / 2 ** 20).toFixed(1)} MB` : `${Math.max(1, Math.round(n / 1024))} KB`);
    const err = $(".up-submit .err");
    const isVideo = (f) => f.type.startsWith("video/") || /\.(mp4|mov|mkv|webm|m4v|avi)$/i.test(f.name);
    const titleFor = (f) => (F ? F.title_from_filename(f.name) : f.name.replace(/\.[^.]+$/, ""));
    const catByName = (name) => { const n = String(name || "").trim(); return n && F ? cats.find((c) => F.same_name(c.name, n)) : null; };

    // tags as chips
    const tagBox = $("#tag-input"), tagEntry = $("#tag-entry");
    const renderTags = () => {
      $$(".tchip", tagBox).forEach((c) => c.remove());
      tags.forEach((t, i) => {
        const c = document.createElement("span");
        c.className = "tchip";
        c.innerHTML = `#${esc(t)} <button type="button" aria-label="Remove">×</button>`;
        c.querySelector("button").onclick = () => { tags.splice(i, 1); renderTags(); };
        tagBox.insertBefore(c, tagEntry);
      });
      form.elements.tags.value = tags.join(", ");
      $("#clear-tags").hidden = !tags.length;
    };
    const addTags = (list) => { for (const raw of list) { const t = String(raw).trim().replace(/^#/, ""); if (t && !tags.some((x) => x.toLowerCase() === t.toLowerCase()) && tags.length < 30) tags.push(t); } renderTags(); };
    tagEntry.addEventListener("keydown", (e) => {
      if (e.key === "Enter" || e.key === ",") { e.preventDefault(); addTags(tagEntry.value.split(",")); tagEntry.value = ""; }
      else if (e.key === "Backspace" && !tagEntry.value && tags.length) { tags.pop(); renderTags(); }
    });
    tagEntry.addEventListener("blur", () => { if (tagEntry.value.trim()) { addTags(tagEntry.value.split(",")); tagEntry.value = ""; } });
    tagBox.addEventListener("click", () => tagEntry.focus());
    $("#clear-tags").onclick = () => { tags = []; renderTags(); };

    // ---- where it goes: main category, subcategories, extra categories ----
    const slotLabels = [["Series or group", "e.g. Final Fantasy"], ["Character or subject", "e.g. Cloud Strife"], ["Variant or context", "e.g. Advent Children"]];
    const subsBox = $("#sub-slots"), extraBox = $("#extra-cats");
    const currentCat = () => catByName(form.elements.category.value);
    const slotValues = () => $$("input[data-slot]", subsBox).map((i) => i.value.trim());
    const catInputs = () => [form.elements.category, ...$$("input[data-extra]", extraBox)];
    // Names already used by the other fields of the same kind (the
    // dropdown leaves them out).
    const usedBy = (el, list) => () => list().filter((x) => x !== el).map((x) => x.value.trim()).filter(Boolean);
    const renderSlots = (values) => {
      const vals = values || slotValues();
      while (vals.length && !vals[vals.length - 1]) vals.pop();
      const n = Math.max(3, vals.length + 1);
      const cat = currentCat();
      const names = cat ? (cat.subcategories || []).map((x) => x.name) : [];
      subsBox.innerHTML = Array.from({ length: Math.min(n, MAXS) }, (_, i) => {
        const [label, ph] = slotLabels[i] || [`Subcategory ${i + 1}`, ""];
        return `<div class="field"><label>${label}</label><input data-slot="${i}" data-suggest="sub-list" autocomplete="off" value="${esc(vals[i] || "")}" placeholder="${ph}"></div>`;
      }).join("") + `<datalist id="sub-list">${names.map((n) => `<option value="${esc(n)}">`).join("")}</datalist>`;
      $$("input[data-slot]", subsBox).forEach((inp) => {
        inp.nyxExclude = usedBy(inp, () => $$("input[data-slot]", subsBox));
        inp.addEventListener("input", checkPlace);
        inp.addEventListener("change", () => { renderSlots(); checkPlace(); });
      });
      checkPlace();
    };
    const renderExtras = () => {
      extraBox.innerHTML = extras.map((v, i) => `<div class="field extra-cat"><label>${["Second", "Third", "Fourth", "Fifth", "Sixth", "Seventh"][i] || "Another"} category</label><div class="with-x"><input data-extra="${i}" data-suggest="cat-list" autocomplete="off" value="${esc(v)}" placeholder="Another category it fits"><button type="button" class="iconbtn sm" data-extra-x="${i}" aria-label="Remove this category">${icon("x")}</button></div></div>`).join("");
      $$("input[data-extra]", extraBox).forEach((inp) => {
        inp.nyxExclude = usedBy(inp, catInputs);
        inp.addEventListener("input", () => { extras[+inp.dataset.extra] = inp.value; checkPlace(); });
      });
      $$("[data-extra-x]", extraBox).forEach((b) => b.onclick = () => { extras.splice(+b.dataset.extraX, 1); renderExtras(); });
      $("#add-cat").hidden = extras.length >= MAXC - 1;
      $("#extra-hint").hidden = !extras.length;
      checkPlace();
    };
    $("#add-cat").onclick = () => {
      if (extras.length >= MAXC - 1) return;
      extras.push(""); renderExtras();
      const last = $$("input[data-extra]", extraBox).pop();
      if (last) last.focus();
    };
    form.elements.category.nyxExclude = usedBy(form.elements.category, catInputs);
    form.elements.category.addEventListener("input", () => checkPlace());
    form.elements.category.addEventListener("change", () => renderSlots());
    // Marks repeated names and says what's wrong; "" when it's fine.
    function checkPlace() {
      const box = $("#place-err");
      const cs = catInputs(), subs = $$("input[data-slot]", subsBox);
      const catVals = cs.map((x) => x.value), subVals = subs.map((x) => x.value);
      $("#clear-place").hidden = !(catVals.some((v) => v.trim()) || subVals.some((v) => v.trim()));
      if (!F) return "";
      let msg = F.placement_error(catVals, subVals);
      if (!msg && !catVals[0].trim() && catVals.slice(1).some((v) => v.trim())) msg = "Pick the main category first.";
      const rep = new Set(Array.from(F.repeated(catVals, subVals)));
      cs.forEach((el, i) => el.classList.toggle("bad", rep.has(i)));
      subs.forEach((el, i) => el.classList.toggle("bad", rep.has(cs.length + i)));
      box.textContent = msg; box.hidden = !msg;
      return msg;
    }
    const setPlacement = (category, extraNames, subNames) => {
      form.elements.category.value = category || "";
      extras = (extraNames || []).slice(0, MAXC - 1);
      renderExtras();
      renderSlots((subNames || []).slice());
    };
    $("#clear-place").onclick = () => setPlacement("", [], []);

    // ---- one file's form, saved and restored ----
    const TOGGLES = ["auto_ai", "is_adult", "comments_enabled", "downloads_enabled", "pinned", "check_site_duplicates"];
    const snapshot = () => {
      const f = form.elements, d = { title: f.title.value, description: f.description.value, source_url: f.source_url.value, tags: tags.slice(), category: f.category.value, extras: extras.slice(), subs: slotValues(), visibility: f.visibility.value, publish_at: f.publish_at.value, expires_in_hours: f.expires_in_hours.value };
      TOGGLES.forEach((k) => { d[k] = f[k].checked; });
      return d;
    };
    const restore = (d) => {
      const f = form.elements;
      f.title.value = d.title || ""; f.description.value = d.description || ""; f.source_url.value = d.source_url || "";
      tags = (d.tags || []).slice(); renderTags();
      f.visibility.value = d.visibility || "public"; f.publish_at.value = d.publish_at || ""; f.expires_in_hours.value = d.expires_in_hours || "";
      TOGGLES.forEach((k) => { if (k in d) f[k].checked = !!d[k]; });
      setPlacement(d.category, d.extras, d.subs);
    };
    // A fresh form for a file: everything back to the defaults, the title
    // from its name.
    const DEFAULTS = { visibility: "public", publish_at: "", expires_in_hours: "", auto_ai: true, is_adult: false, comments_enabled: true, downloads_enabled: true, pinned: false, check_site_duplicates: true };
    const freshFor = (i) => ({ ...DEFAULTS, title: titleFor(files[i]), description: "", source_url: "", tags: [], category: "", extras: [], subs: [] });
    const problem = (d) => {
      if (!d.auto_ai && !F.clean_text(d.title)) return "Add a title, or turn on AI metadata.";
      if (!d.auto_ai && !F.clean_text(d.category)) return "Pick a category, or turn on AI metadata.";
      const cs = [d.category, ...d.extras];
      if (!F.clean_text(d.category) && d.extras.some((x) => F.clean_text(x))) return "Pick the main category first.";
      return F.placement_error(cs, d.subs);
    };

    // ---- picking files ----
    const preview = $(".drop-preview", drop);
    const showThumb = (blob) => {
      thumbBlob = blob;
      if (batch) thumbs[batch.current()] = blob;
      $("#thumb-box").innerHTML = blob ? `<img src="${URL.createObjectURL(blob)}" alt="">` : '<span class="dim">Automatic</span>';
      $("#thumb-clear").hidden = !blob;
    };
    const showMedia = (f) => {
      if (previewUrl) URL.revokeObjectURL(previewUrl);
      previewUrl = URL.createObjectURL(f);
      const video = isVideo(f);
      $(".drop-empty", drop).hidden = true;
      preview.hidden = false;
      preview.innerHTML = video ? `<video src="${previewUrl}" controls muted playsinline preload="metadata"></video>` : `<img src="${previewUrl}" alt="">`;
      const info = $("#file-info");
      info.hidden = false;
      info.innerHTML = `<b>${esc(f.name)}</b><span class="dim"> · ${human(f.size)}</span><span class="dim" id="dims"></span><button class="link" type="button" id="file-change">${files.length > 1 ? "Change files" : "Change"}</button>`;
      $("#file-change").onclick = (e) => { e.preventDefault(); fileInput.click(); };
      const media = $("video, img", preview);
      media.addEventListener(video ? "loadedmetadata" : "load", () => {
        const w = video ? media.videoWidth : media.naturalWidth, h = video ? media.videoHeight : media.naturalHeight;
        const d = $("#dims");
        if (d) d.textContent = ` · ${w}×${h}${video ? ` · ${Math.floor(media.duration / 60)}:${String(Math.floor(media.duration % 60)).padStart(2, "0")}` : ""}`;
      }, { once: true });
      $("#thumb-chooser").hidden = !video;
      $("#ai-panel").hidden = false;
      $("#ai-result").innerHTML = "";
    };
    const renderQueue = () => {
      const many = files.length > 1;
      $("#queue").hidden = !many;
      $("#up-steps").hidden = !many;
      if (!batch) return;
      const cur = batch.current();
      if (many) {
        $("#queue-count").textContent = `${batch.filled_count()} of ${files.length} ready`;
        $("#up-steps").innerHTML = files.map((_, i) => `<span class="${i === cur ? "on" : batch.is_filled(i) ? "done" : ""}"></span>`).join("") + `<b>File ${cur + 1} of ${files.length}</b>`;
      }
      $("#queue-list").innerHTML = files.map((f, i) => {
        const st = rowState[i] || (batch.is_filled(i) ? '<span class="ok">Ready</span>' : i === cur ? "Filling in" : '<span class="dim">Needs details</span>');
        return `<li class="${i === cur ? "on" : ""}"><button type="button" class="q-pick" data-pick-file="${i}"><span class="n">${i + 1}</span><b>${esc(f.name)}</b><span class="dim">${human(f.size)}</span><span class="grow"></span><span class="st">${st}</span></button>${uploading ? "" : `<button type="button" class="iconbtn sm" data-remove-file="${i}" aria-label="Remove ${esc(f.name)}">${icon("x")}</button>`}</li>`;
      }).join("");
      $$("[data-pick-file]", $("#queue-list")).forEach((b) => b.onclick = () => { if (!uploading) go(+b.dataset.pickFile); });
      $$("[data-remove-file]", $("#queue-list")).forEach((b) => b.onclick = () => removeFile(+b.dataset.removeFile));
      updateButtons();
    };
    const updateButtons = () => {
      const btn = $("#up-go"), n = files.length;
      if (!batch || n <= 1) { btn.innerHTML = `${ICON_UP} Upload`; $("#up-prev").hidden = true; return; }
      const cur = batch.current();
      let othersDone = true;
      for (let i = 0; i < n; i++) if (i !== cur && !batch.is_filled(i)) othersDone = false;
      btn.innerHTML = othersDone ? `${ICON_UP} Save and upload all ${n}` : "Save and go to the next file →";
      $("#up-prev").hidden = cur === 0;
    };
    const ICON_UP = $("#up-go svg") ? $("#up-go svg").outerHTML : "";
    // Show file i: its saved details, or a cleared form.
    const show = (i) => {
      batch.select(i);
      const saved = batch.details(i);
      restore(saved ? JSON.parse(saved) : drafts[i] || freshFor(i));
      showMedia(files[i]);
      showThumb(thumbs[i] || null);
      err.textContent = "";
      renderQueue();
    };
    // Leave the current file: keep what's typed (as its details when it's
    // complete, else as a draft).
    const stash = () => {
      if (!batch) return;
      const i = batch.current(), d = snapshot();
      if (problem(d)) { batch.clear(i); drafts[i] = d; }
      else { batch.save(i, JSON.stringify(d)); drafts[i] = null; }
    };
    const go = (i) => {
      if (i === batch.current()) return;
      stash(); show(i);
      form.scrollIntoView({ behavior: "smooth", block: "start" });
    };
    const removeFile = (i) => {
      if (uploading || !batch) return;
      const cur = batch.current();
      if (i === cur) { batch.clear(i); } else stash();
      batch.remove(i);
      [files, thumbs, drafts, rowState, uploaded].forEach((a) => a.splice(i, 1));
      if (!files.length) { location.reload(); return; }
      show(batch.current());
    };
    const setFiles = async (list) => {
      if (uploading) return;
      const picked = Array.from(list || []).filter((f) => /^(image|video)\//.test(f.type) || /\.(mp4|mov|mkv|webm|m4v|avi|jpe?g|png|gif|webp|heic|avif)$/i.test(f.name));
      if (!picked.length) return;
      if (batch && batch.filled_count() > 0 && !confirm("Replace the files you've already filled in?")) return;
      await ready;
      files = picked;
      thumbs = files.map(() => null); drafts = files.map(() => null); rowState = files.map(() => ""); uploaded = files.map(() => null);
      if (batch) batch.free();
      batch = new F.Batch(files.length);
      show(0);
    };
    fileInput.addEventListener("change", () => { setFiles(fileInput.files); fileInput.value = ""; });
    drop.addEventListener("dragover", (e) => { e.preventDefault(); drop.classList.add("over"); });
    drop.addEventListener("dragleave", () => drop.classList.remove("over"));
    drop.addEventListener("drop", (e) => { e.preventDefault(); drop.classList.remove("over"); setFiles(e.dataTransfer.files); });
    drop.addEventListener("click", (e) => { if (e.target.closest("video")) e.preventDefault(); });
    $("#up-prev").onclick = () => { if (batch && !uploading) go(Math.max(0, batch.current() - 1)); };

    // ---- thumbnail ----
    const toJpeg = (src, w, h) => new Promise((res, rej) => {
      const scale = Math.min(1, 1280 / Math.max(w, h));
      const c = document.createElement("canvas");
      c.width = Math.max(1, Math.round(w * scale)); c.height = Math.max(1, Math.round(h * scale));
      c.getContext("2d").drawImage(src, 0, 0, c.width, c.height);
      c.toBlob((b) => (b ? res(b) : rej(new Error("Couldn't capture that frame."))), "image/jpeg", 0.9);
    });
    $("#thumb-capture").onclick = guard(async () => { const v = $("video", preview); if (!v || !v.videoWidth) throw new Error("Let the preview load first."); showThumb(await toJpeg(v, v.videoWidth, v.videoHeight)); });
    $("#thumb-file").onchange = guard(async (e) => { const f = e.target.files[0]; if (!f) return; const bmp = await createImageBitmap(f); showThumb(await toJpeg(bmp, bmp.width, bmp.height)); e.target.value = ""; });
    $("#thumb-clear").onclick = () => showThumb(null);
    // The source link page's own thumbnail (the server fetches it; age-gated sites too).
    const sourceThumb = async (quiet) => {
      const url = (form.elements.source_url.value || "").trim();
      if (!url) { if (!quiet) throw new Error("Add a source link first."); return; }
      const btn = $("#thumb-source");
      btn.disabled = true; btn.classList.add("busy");
      try {
        const r = await fetch("/api/media/source-thumbnail", { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ url }) });
        if (!r.ok) { let d = null; try { d = await r.json(); } catch (_) {} throw new Error((d && d.detail) || `Couldn't get a thumbnail (${r.status}).`); }
        const blob = await r.blob();
        if (quiet && (form.elements.source_url.value || "").trim() !== url) return;
        showThumb(blob);
        toast("Thumbnail taken from the source link.", "good");
      } catch (e) { if (!quiet) throw e; }
      finally { btn.disabled = false; btn.classList.remove("busy"); }
    };
    $("#thumb-source").onclick = guard(() => sourceThumb(false));
    // Pasting a link on a video with an automatic thumbnail fills it in.
    form.elements.source_url.addEventListener("change", () => {
      if (!batch || $("#thumb-chooser").hidden || thumbs[batch.current()]) return;
      sourceThumb(true);
    });

    // ---- AI analyze (the file on screen) ----
    $("#analyze").onclick = guard(async () => {
      if (!batch) return;
      const f = files[batch.current()];
      const out = $("#ai-result");
      if (f.size > 90 * 2 ** 20) { out.innerHTML = '<p class="dim">Too large to analyze here. AI metadata still runs after upload.</p>'; return; }
      const btn = $("#analyze"); btn.disabled = true; out.innerHTML = '<p class="dim">Looking at it…</p>';
      try {
        const fd = new FormData();
        fd.append("file", f); fd.append("title", form.elements.title.value); fd.append("description", form.elements.description.value); fd.append("tags", tags.join(", "));
        if (form.elements.source_url.value) fd.append("source_url", form.elements.source_url.value);
        const d = await api("/api/media/analyze", { body: fd });
        const a = d.analysis || {};
        if (!form.elements.title.value.trim() || form.elements.title.value === titleFor(f)) form.elements.title.value = a.title ? F.clean_text(a.title) : form.elements.title.value;
        if (!form.elements.category.value && a.category_name) form.elements.category.value = a.category_name;
        const cur = slotValues();
        // Only suggestions that aren't already used.
        const fresh = (a.subcategory_names || []).filter((n) => !cur.some((v) => F.same_name(v, n)));
        renderSlots(cur.map((v) => v || fresh.shift() || "").concat(fresh));
        if (!tags.length) addTags(a.tags || []);
        if (a.is_adult) form.elements.is_adult.checked = true;
        const dups = d.possible_duplicates || [], siteDups = d.possible_site_duplicates || [];
        const row = (list) => `<div class="dup-row">${list.slice(0, 6).map((m) => `<a href="/media/${m.id}" target="_blank"><img src="${esc(m.thumb_url || "")}" alt=""></a>`).join("")}</div>`;
        out.innerHTML = `<p class="ok">${icon("check")} Filled in ${[a.title && "title", a.category_name && "category", (a.subcategory_names || []).length && "subcategories", (a.tags || []).length && `${a.tags.length} tags`].filter(Boolean).join(", ") || "nothing new"}.</p>` +
          (dups.length ? `<div class="dup-warn"><b>Looks like ${dups.length} post${dups.length === 1 ? "" : "s"} you already have:</b>${row(dups)}</div>` : "") +
          (siteDups.length ? `<div class="dup-warn"><b>Already on Nyxframe (${siteDups.length} similar post${siteDups.length === 1 ? "" : "s"}):</b>${row(siteDups)}</div>` : "");
      } catch (x) { out.innerHTML = `<p class="bad">${esc(x.message)}</p>`; }
      btn.disabled = false;
    });

    // ---- reuse tags, or categories and subcategories, from one of my posts ----
    const dlg = $("#picker-dialog"), grid = $("#picker-grid");
    let pickFor = "tags";
    const placeLine = (m) => [m.category_name, ...(m.extra_category_names || [])].filter(Boolean).map(esc).join(", ") + ((m.subcategory_names || []).length ? ` › ${(m.subcategory_names || []).map(esc).join(" › ")}` : "");
    const loadPicker = async () => {
      const q = encodeURIComponent($("#picker-q").value.trim());
      const d = await api(`/api/me/media/picker?q=${q}&limit=36${pickFor === "place" ? "&for=placement" : ""}`);
      const items = (d.items || []).filter((m) => (pickFor === "place" ? !!m.category_name : (m.tags || []).length));
      grid.innerHTML = items.map((m) => `<button type="button" class="pick" data-pick="${m.id}">${m.thumb_url ? `<img src="${esc(m.thumb_url)}" alt="">` : '<span class="ph"></span>'}<b>${esc(m.title || `Post #${m.id}`)}</b><span class="dim">${pickFor === "place" ? placeLine(m) : `${(m.tags || []).slice(0, 6).map((t) => `#${esc(t)}`).join(" ")}${m.tags.length > 6 ? " …" : ""}`}</span></button>`).join("") || `<p class="dim">${pickFor === "place" ? "No posts found." : "No posts with tags found."}</p>`;
      $$("[data-pick]", grid).forEach((b) => b.onclick = () => {
        const m = items.find((x) => String(x.id) === b.dataset.pick);
        if (pickFor === "place") {
          setPlacement(m.category_name, m.extra_category_names || [], m.subcategory_names || []);
          toast(`Categories and subcategories copied from “${m.title || "that post"}”.`, "good");
        } else {
          const mode = (document.querySelector("input[name=picker-mode]:checked") || {}).value || "add";
          const before = tags.length;
          if (mode === "replace") tags = [];
          addTags(m.tags || []);
          toast(mode === "replace" ? `Tags replaced with ${tags.length} from “${m.title || "that post"}”.` : `Added ${tags.length - before} tag${tags.length - before === 1 ? "" : "s"}.`, "good");
        }
        dlg.close();
      });
    };
    const openPicker = guard(async (kind) => {
      pickFor = kind;
      $("#picker-title").textContent = kind === "place" ? "Reuse categories & subcategories" : "Reuse tags from a post";
      $("#picker-modes").hidden = kind === "place";
      $("#picker-q").value = "";
      grid.innerHTML = '<p class="dim">Loading…</p>';
      dlg.showModal();
      await loadPicker();
    });
    $("#reuse-tags").onclick = () => openPicker("tags");
    $("#reuse-place").onclick = () => openPicker("place");
    $("#picker-close").onclick = () => dlg.close();
    $("#picker-q").addEventListener("input", () => { clearTimeout(loadPicker.t); loadPicker.t = setTimeout(() => loadPicker().catch(() => {}), 250); });

    // ---- sending ----
    const xhr = (url, body, onProgress) => new Promise((res, rej) => {
      const x = new XMLHttpRequest();
      x.open("POST", url);
      x.withCredentials = true;
      x.upload.onprogress = (e) => onProgress && onProgress(e.loaded);
      x.onload = () => { let d = null; try { d = JSON.parse(x.responseText); } catch (_) {} if (x.status >= 200 && x.status < 300) res(d); else { const e = new Error((d && d.detail) || `Upload failed (${x.status})`); e.status = x.status; e.payload = d; rej(e); } };
      x.onerror = () => rej(new Error("Network error"));
      x.onabort = () => { const e = new Error("Cancelled"); e.cancelled = true; rej(e); };
      x.send(body);
      if (uploading) uploading.xhrs.add(x);
    });
    const retry = async (fn) => { for (let i = 0; ; i++) { try { return await fn(); } catch (e) { if (e.cancelled || i >= 4 || (e.status && e.status < 500 && e.status !== 429 && e.status !== 408)) throw e; await new Promise((r) => setTimeout(r, 800 * (i + 1))); } } };
    // One file's saved details as the upload fields. Subcategories and
    // extra categories go by name, in order (the server finds or creates
    // each one).
    const fieldsOf = (d) => {
      const cat = catByName(d.category);
      const out = {
        title: F.clean_text(d.title), description: (d.description || "").trim(),
        category_id: cat ? String(cat.id) : "", category_name: cat ? "" : F.clean_text(d.category),
        subcategory_names_json: JSON.stringify(d.subs.map((s) => F.clean_text(s)).filter(Boolean)),
        extra_category_names_json: JSON.stringify(d.extras.map((s) => F.clean_text(s)).filter(Boolean)),
        tags: d.tags.join(", "), visibility: d.visibility,
      };
      TOGGLES.forEach((k) => { out[k] = String(!!d[k]); });
      if ((d.source_url || "").trim()) out.source_url = d.source_url.trim();
      if (d.publish_at) out.publish_at = new Date(d.publish_at).toISOString();
      if (d.expires_in_hours) out.expires_in_hours = d.expires_in_hours;
      return out;
    };
    const sendFile = async (file, extra, onBytes) => {
      const init = await retry(() => api("/api/media/upload/init", { json: { total_size: file.size, filename: file.name } }));
      const size = init.chunk_size || boot.chunk || 4194304, total = Math.ceil(file.size / size) || 1;
      const parallel = !!init.parallel, inFlight = new Map();
      let done = 0;
      const report = () => onBytes(done + [...inFlight.values()].reduce((a, b) => a + b, 0));
      const sendChunk = async (i) => {
        const piece = file.slice(i * size, Math.min((i + 1) * size, file.size));
        await retry(() => { inFlight.set(i, 0); return xhr(`/api/media/upload/chunk?session_id=${encodeURIComponent(init.session_id)}&index=${i}${parallel ? `&offset=${i * size}` : ""}`, piece, (n) => { inFlight.set(i, n); report(); }); });
        inFlight.delete(i); done += piece.size; report();
      };
      const sendFrom = async (from) => {
        let next = from, fail = null;
        await Promise.all(Array.from({ length: Math.min(parallel ? 3 : 1, total - from) }, async () => { while (!fail && next < total) { const i = next++; try { await sendChunk(i); } catch (e) { fail = fail || e; } } }));
        if (fail) throw fail;
      };
      await sendFrom(0);
      const payload = { ...extra, session_id: init.session_id, total_size: file.size };
      let job;
      try { job = await api("/api/media/upload/finish", { json: payload }); }
      catch (e) {
        const missing = Number(e.payload && e.payload.missing_from);
        if (!Number.isFinite(missing)) throw e;
        done = missing; await sendFrom(Math.floor(missing / size));
        job = await api("/api/media/upload/finish", { json: payload });
      }
      if (job.media) return job;
      for (;;) {
        await new Promise((r) => setTimeout(r, 1200));
        if (uploading && uploading.cancelled) throw Object.assign(new Error("Cancelled"), { cancelled: true });
        const s = await api(`/api/media/upload/job/${encodeURIComponent(job.job_id)}`);
        if (s.status === "done") return s;
        if (s.status === "error" && !s.retrying) throw new Error(s.detail || "Processing failed.");
        $("#up-status").textContent = `Processing… ${s.stage || ""}`;
      }
    };

    // Uploads every file, in the order they were picked.
    const uploadAll = async () => {
      uploading = { xhrs: new Set(), cancelled: false };
      form.classList.add("sending");
      $("#up-go").disabled = true; $("#up-prev").hidden = true; $("#up-cancel").hidden = false; $("#up-progress").hidden = false;
      const bar = $("#up-progress div"), status = $("#up-status");
      // Files that already went up (an earlier try) are skipped.
      const order = Array.from(batch.order()).filter((i) => !uploaded[i]);
      const totalBytes = order.reduce((a, i) => a + files[i].size, 0);
      let finished = 0; const t0 = performance.now();
      const progress = (sent) => {
        const all = finished + sent, secs = (performance.now() - t0) / 1000, bps = all / Math.max(secs, 0.1);
        bar.style.width = `${Math.min(99, (all / totalBytes) * 100)}%`;
        status.textContent = `Uploading ${human(all)} of ${human(totalBytes)} · ${human(bps)}/s · ${Math.max(0, Math.ceil((totalBytes - all) / Math.max(bps, 1)))}s left`;
      };
      const results = [], failed = [];
      renderQueue();
      try {
        for (const i of order) {
          const f = files[i];
          rowState[i] = "Uploading…"; renderQueue();
          const extra = fieldsOf(JSON.parse(batch.details(i)));
          try {
            if (thumbs[i]) { const fd = new FormData(); fd.append("file", thumbs[i], "thumb.jpg"); extra.thumbnail_token = (await api("/api/media/upload/thumbnail", { body: fd })).thumbnail_token || ""; }
            const r = await sendFile(f, extra, progress);
            results.push(r);
            uploaded[i] = r.media.id;
            rowState[i] = `<a class="ok" href="/media/${r.media.id}" target="_blank">Done</a>`;
            const dups = (r.possible_duplicates || []).length + (r.possible_site_duplicates || []).length;
            if (dups) toast(`${f.name}: ${dups} similar post${dups === 1 ? "" : "s"} already exist.`, "");
          } catch (x) {
            if (x.cancelled) throw x;
            if (order.length === 1) throw x;
            rowState[i] = `<span class="bad">${esc(x.message)}</span>`;
            failed.push(f.name);
          }
          renderQueue();
          finished += f.size;
        }
        bar.style.width = "100%";
        if (failed.length) {
          status.textContent = `${uploaded.filter(Boolean).length} uploaded, ${failed.length} failed.`;
          err.textContent = `Couldn't upload: ${failed.join(", ")}. Fix it and press the button again; the others are done.`;
          return;
        }
        const ids = uploaded.filter(Boolean);
        status.textContent = ids.length > 1 ? `${ids.length} posts uploaded.` : "Uploaded.";
        // Done: drop the "upload in progress" guard first so the browser
        // doesn't ask "Leave site?", then head home with a link to the post(s).
        uploading = null; batch.free(); batch = null;
        location.href = `/?uploaded=${ids.join(",")}`;
      } catch (x) {
        err.textContent = x.cancelled ? "Upload cancelled." : x.message;
        order.forEach((i) => { if (rowState[i] === "Uploading…") rowState[i] = ""; });
      } finally {
        form.classList.remove("sending");
        $("#up-go").disabled = false; $("#up-cancel").hidden = true;
        uploading = null;
        if (batch) renderQueue();
      }
    };

    form.addEventListener("submit", guard(async (e) => {
      e.preventDefault();
      err.textContent = "";
      if (uploading) return;
      if (!files.length || !batch) { err.textContent = "Choose a file first."; return; }
      await ready;
      const d = snapshot(), msg = problem(d);
      if (msg) { err.textContent = msg; checkPlace(); return; }
      const cur = batch.current();
      const next = batch.advance(JSON.stringify(d));
      drafts[cur] = null;
      if (next >= 0) {
        // On to the next file, with a cleared form.
        show(next);
        form.scrollIntoView({ behavior: "smooth", block: "start" });
        toast(`Saved. Now file ${next + 1} of ${files.length}.`, "good");
        return;
      }
      await uploadAll();
    }));
    $("#up-cancel").onclick = () => { if (!uploading) return; uploading.cancelled = true; uploading.xhrs.forEach((x) => x.abort()); };
    window.addEventListener("beforeunload", (e) => { if (uploading || (batch && files.length > 1 && batch.filled_count() > 0)) { e.preventDefault(); e.returnValue = ""; } });
    ready.then(() => { renderSlots([]); renderExtras(); }).catch(() => { err.textContent = "The upload form couldn't load. Reload the page."; });
  }

  // ---- studio ----
  if (page === "studio") {
    const byId = new Map((boot.media || []).map((m) => [m.id, m]));
    const filter = $("#studio-filter"), status = $("#studio-status"), kind = $("#studio-kind");
    const rows = $$(".tr[data-row]");
    const apply = () => {
      const q = filter.value.trim().toLowerCase(), st = status.value, k = kind.value;
      rows.forEach((r) => { r.hidden = (q && !r.dataset.text.includes(q)) || (st && r.dataset.vis !== st) || (k && r.dataset.kind !== k); });
    };
    [filter, status, kind].forEach((el) => el.addEventListener("input", apply));
    const selected = () => $$("[data-select]:checked").filter((c) => !c.closest(".tr").hidden).map((c) => Number(c.dataset.select));
    const bar = $("#bulkbar");
    const sync = () => { const n = selected().length; bar.hidden = !n; $("#bulk-count").textContent = `${n} selected`; };
    document.addEventListener("change", (e) => { if (e.target.matches("[data-select]")) sync(); });
    $("#select-all").addEventListener("change", (e) => { rows.forEach((r) => { if (!r.hidden) $("[data-select]", r).checked = e.target.checked; }); sync(); });
    $("#bulk-clear").addEventListener("click", () => { $$("[data-select]").forEach((c) => { c.checked = false; }); $("#select-all").checked = false; sync(); });
    const bulkReport = (d) => { const bad = (d.results || []).filter((r) => !r.ok); toast(bad.length ? `${bad.length} couldn't be changed.` : "Done.", bad.length ? "bad" : "good"); setTimeout(() => location.reload(), 600); };
    $("#bulk-vis").addEventListener("change", guard(async (e) => {
      if (!e.target.value) return;
      bulkReport(await api("/api/media/bulk", { json: { ids: selected(), patch: { visibility: e.target.value } } }));
    }));
    $("#bulk-tag").addEventListener("click", guard(async () => {
      const tag = prompt("Tag to add to the selected posts:");
      if (!tag) return;
      bulkReport(await api("/api/media/bulk", { json: { ids: selected(), patch: { add_tag: tag } } }));
    }));
    $("#bulk-delete").addEventListener("click", guard(async () => {
      const ids = selected();
      if (!confirm(`Delete ${ids.length} posts? You can restore them later.`)) return;
      bulkReport(await api("/api/media/bulk-delete", { json: { ids } }));
    }));
    $("#bulk-download").addEventListener("click", guard(async () => {
      const r = await fetch("/api/media/download-batch", { method: "POST", credentials: "same-origin", headers: { "Content-Type": "application/json" }, body: JSON.stringify({ media_ids: selected() }) });
      if (!r.ok) throw new Error(((await r.json().catch(() => ({}))).detail) || "Download failed.");
      const u = URL.createObjectURL(await r.blob());
      const a = document.createElement("a"); a.href = u; a.download = "nyxframe-posts.zip"; a.click();
      setTimeout(() => URL.revokeObjectURL(u), 10000);
    }));
    $$("[data-restore]").forEach((b) => b.addEventListener("click", guard(async () => { await api(`/api/media/${b.dataset.restore}/restore`, { json: {} }); toast("Restored.", "good"); setTimeout(() => location.reload(), 500); })));

    const dlg = $("#edit-dialog"), form = $("#edit-form");
    let editing = null;
    const toLocal = (v) => { if (!v) return ""; const d = new Date(String(v).replace(" ", "T") + (/[zZ+]/.test(String(v).slice(19)) ? "" : "Z")); if (isNaN(d)) return ""; const p = (n) => String(n).padStart(2, "0"); return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`; };
    const tagList = (t) => (Array.isArray(t) ? t : (() => { try { return JSON.parse(t || "[]"); } catch (_) { return []; } })());
    // Extra-category selects get the main select's options once.
    const extraSelects = () => $$("select[data-extra-cat]", form);
    {
      const opts = Array.from(form.elements.category_id.options).map((o) => `<option value="${esc(o.value)}">${esc(o.textContent)}</option>`).join("");
      extraSelects().forEach((sel) => sel.insertAdjacentHTML("beforeend", opts));
    }
    const openEditor = (m) => {
      editing = m;
      const f = form.elements;
      f.title.value = m.title || "";
      f.description.value = m.description || "";
      f.tags.value = tagList(m.tags).join(", ");
      f.category_id.value = m.category_id || "";
      const extra = Array.isArray(m.extra_category_ids) ? m.extra_category_ids : [];
      extraSelects().forEach((sel, i) => { sel.value = extra[i] || ""; });
      checkEditPlace();
      f.visibility.value = m.visibility || "public";
      f.publish_at.value = toLocal(m.publish_at);
      f.source_url.value = m.source_url || "";
      f.comments_enabled.checked = m.comments_enabled !== false;
      f.downloads_enabled.checked = !!m.downloads_enabled;
      f.pinned.checked = !!m.pinned;
      f.is_adult.checked = !!m.is_adult;
      $("#edit-thumb").src = m.thumb_url || "";
      $(".err", form).textContent = "";
      $("#edit-history").innerHTML = '<p class="dim">Loading…</p>';
      $("details.history", form).open = false;
      dlg.showModal();
    };
    $$("[data-edit]").forEach((b) => b.addEventListener("click", () => {
      const m = byId.get(Number(b.dataset.edit));
      if (m) openEditor(m);
    }));
    // "Edit" on a post page links to /studio?edit=<id>: open that post's editor straight away.
    const wantEdit = Number(new URLSearchParams(location.search).get("edit"));
    if (wantEdit) {
      history.replaceState(null, "", location.pathname);
      const m = byId.get(wantEdit);
      if (m) openEditor(m);
      else api(`/api/media/${wantEdit}`).then((d) => { const x = d.media || d; if (x && x.id) openEditor({ ...x, pinned: x.pinned ?? !!x.pinned_at }); }).catch(() => toast("Couldn't open that post for editing.", "bad"));
    }
    $("details.history", form).addEventListener("toggle", guard(async (e) => {
      if (!e.target.open || !editing) return;
      const d = await api(`/api/media/${editing.id}/history`);
      $("#edit-history").innerHTML = (d.history || []).map((h) => `<div class="li"><b>${esc(h.display_name || h.username || "Someone")}</b><span class="dim"> · ${ago(h.created_at)}</span><p class="dim">${esc(Object.keys(typeof h.changes === "string" ? JSON.parse(h.changes || "{}") : h.changes || {}).join(", ") || "edited")}</p></div>`).join("") || '<p class="dim">No edits yet.</p>';
    }));
    $("#edit-thumb-file").addEventListener("change", guard(async (e) => {
      const file = e.target.files[0];
      if (!file || !editing) return;
      const fd = new FormData(); fd.append("file", file);
      const d = await api(`/api/media/${editing.id}/thumbnail`, { body: fd });
      if (d.media && d.media.thumb_url) $("#edit-thumb").src = d.media.thumb_url;
      toast("Thumbnail updated.", "good");
    }));
    $("#edit-thumb-source").addEventListener("click", guard(async (e) => {
      if (!editing) return;
      const url = (form.elements.source_url.value || "").trim();
      if (!url) throw new Error("Add a source link first.");
      if (url !== (editing.source_url || "")) throw new Error("Save the new source link first.");
      const btn = e.currentTarget;
      btn.disabled = true;
      try {
        const d = await api(`/api/media/${editing.id}/thumbnail/source`, { method: "POST" });
        if (d.media && d.media.thumb_url) $("#edit-thumb").src = d.media.thumb_url;
        toast("Thumbnail taken from the source link.", "good");
      } finally { btn.disabled = false; }
    }));
    $("#edit-delete").addEventListener("click", guard(async () => {
      if (!editing || !confirm("Delete this post? You can restore it later.")) return;
      await api(`/api/media/${editing.id}`, { method: "DELETE" });
      dlg.close();
      location.reload();
    }));
    // The same category twice is refused (Rust rule, as on upload).
    const selName = (sel) => (sel.value ? sel.options[sel.selectedIndex].textContent : "");
    function checkEditPlace() {
      const f = form.elements, box = $("#edit-place-err");
      const names = [f.category_id, ...extraSelects()].map(selName);
      return window.nyxForms().then((F) => { const msg = F.placement_error(names, []); box.textContent = msg; box.hidden = !msg; return msg; });
    }
    [form.elements.category_id, ...extraSelects()].forEach((el) => el.addEventListener("change", checkEditPlace));
    form.addEventListener("submit", guard(async (e) => {
      if (e.submitter && e.submitter.value === "cancel") return;
      e.preventDefault();
      const f = form.elements;
      if (await checkEditPlace()) return;
      const body = {
        title: f.title.value, description: f.description.value,
        tags: f.tags.value.split(",").map((t) => t.trim()).filter(Boolean),
        category_id: f.category_id.value ? Number(f.category_id.value) : null,
        visibility: f.visibility.value, source_url: f.source_url.value || null,
        publish_at: f.publish_at.value ? new Date(f.publish_at.value).toISOString() : null,
        comments_enabled: f.comments_enabled.checked, downloads_enabled: f.downloads_enabled.checked,
        pinned: f.pinned.checked, is_adult: f.is_adult.checked,
        extra_category_ids: extraSelects().map((sel) => sel.value).filter(Boolean).map(Number),
      };
      try {
        await api(`/api/media/${editing.id}`, { method: "PATCH", json: body });
        dlg.close();
        toast("Saved.", "good");
        setTimeout(() => location.reload(), 400);
      } catch (x) { $(".err", form).textContent = x.message; }
    }));
  }

  // ---- settings ----
  if (page === "settings") {
    const done = (form, msg = "Saved.") => { const e = $(".err", form); if (e) e.textContent = ""; toast(msg, "good"); };
    const fail = (form, x) => { const e = $(".err", form); if (e) e.textContent = x.message; else toast(x.message, "bad"); };
    const handlers = {
      profile: (f, form) => api("/api/me/profile", { method: "PATCH", json: {
        display_name: f.get("display_name"), profile_headline: f.get("profile_headline"), bio: f.get("bio"), profile_quote: f.get("profile_quote"),
        website_url: f.get("website_url"), location_label: f.get("location_label"), profile_color: f.get("profile_color"),
        featured_tags: String(f.get("featured_tags") || "").split(",").map((t) => t.trim()).filter(Boolean),
        public_profile: !!f.get("public_profile"), show_liked_count: !!f.get("show_liked_count"), show_collections: !!f.get("show_collections"),
        show_recent_uploads: !!f.get("show_recent_uploads"), show_friends: !!f.get("show_friends"),
      } }).then(() => done(form)),
      prefs: (f, form) => {
        const body = {};
        $$("input", form).forEach((el) => { body[el.name] = el.type === "checkbox" ? el.checked : el.value; });
        return api("/api/me/settings", { method: "PATCH", json: body }).then(() => done(form));
      },
      age: (f, form) => api("/api/me/age-verification", { json: { birthdate: f.get("birthdate"), confirm_over_18: !!f.get("confirm_over_18") } }).then(() => { done(form, "Verified."); setTimeout(() => location.reload(), 600); }),
      password: (f, form) => api("/api/me/password", { json: { old_password: f.get("old_password"), new_password: f.get("new_password") } }).then(() => { form.reset(); done(form, "Password changed."); }),
      "totp-confirm": (f, form) => api("/api/me/2fa/confirm", { json: { code: f.get("code") } }).then((d) => {
        const pre = $("#totp-codes");
        pre.hidden = false;
        pre.textContent = `Two-factor is on. Save these recovery codes somewhere safe — each works once:\n\n${(d.recovery_codes || []).join("\n")}`;
        $("#totp-enroll").hidden = true;
        done(form, "Two-factor is on.");
      }),
      "totp-disable": (f, form) => api("/api/me/2fa/disable", { json: { password: f.get("password") } }).then(() => { done(form, "Two-factor is off."); setTimeout(() => location.reload(), 600); }),
      "discord-confirm": (f, form) => api("/api/me/discord/verify/confirm", { json: { code: f.get("code") } }).then(() => { done(form, "Discord verified."); setTimeout(() => location.reload(), 600); }),
      "api-key": (f, form) => api("/api/me/api-keys", { json: { label: f.get("label") || "API key" } }).then((d) => {
        const pre = $("#new-key");
        pre.hidden = false;
        pre.textContent = `New key (shown once — copy it now):\n${d.key}`;
        form.reset();
        done(form, "Key created.");
      }),
    };
    // ---- Appearance / Channel look / Playback: live preview + autosave ----
    // The look itself (which attributes and CSS variables a set of choices
    // means) comes from Rust: nyxframe_forms::look via WebAssembly — the same
    // code the server renders pages with. This only moves values around.
    const SITE_ATTRS = ["data-theme", "data-density", "data-layout", "data-gap", "data-ratio", "data-hover", "data-info", "data-border", "data-font", "data-motion", "data-blur-video", "data-tint"];
    const CH_ATTRS = ["data-playout", "data-banner", "data-card", "data-stats", "data-focus", "data-align", "data-avatar", "data-media", "data-surface", "data-social", "data-featured", "data-name", "data-header", "data-backdrop"];
    const fieldsOf = (form) => {
      const body = {};
      $$("input[name], select[name], textarea[name]", form).forEach((el) => {
        if (el.type === "radio") { if (el.checked) body[el.name] = el.value; return; }
        if (el.type === "checkbox") { body[el.name] = el.checked; return; }
        if (el.type === "color") { body[el.name] = el.dataset.empty ? "" : el.value; return; }
        if (el.type === "range" || el.type === "number") { body[el.name] = Number(el.value); return; }
        body[el.name] = el.value;
      });
      return body;
    };
    const asLines = (b) => Object.entries(b).map(([k, v]) => `${k}=${String(v).replace(/\n/g, " ")}`).join("\n");
    const applyLook = (el, encoded, attrs) => {
      attrs.forEach((a) => el.removeAttribute(a));
      const vars = [];
      encoded.split("\n").forEach((line) => {
        const i = line.indexOf("=");
        if (i < 1) return;
        const k = line.slice(0, i), v = line.slice(i + 1);
        if (k.startsWith("--")) vars.push(`${k}:${v}`); else el.setAttribute(k, v);
      });
      return vars.join(";");
    };
    const styleTag = (id) => { let t = document.getElementById(id); if (!t) { t = document.createElement("style"); t.id = id; document.head.appendChild(t); } return t; };
    const preview = async (form) => {
      const b = fieldsOf(form);
      $$("output[data-for]", form).forEach((o) => { const el = form.elements[o.dataset.for]; if (el) o.textContent = `${+(+el.value).toFixed(2)}${o.dataset.unit || ""}`; });
      $$("[data-clear-color]", form).forEach((x) => { const el = form.elements[x.dataset.clearColor]; const lab = x.parentElement.querySelector(".color-val"); if (el && lab) lab.textContent = el.dataset.empty ? x.title : el.value; });
      $$("[data-swatch]", form).forEach((sw) => sw.classList.toggle("on", !!form.elements.accent_color && sw.dataset.swatch === form.elements.accent_color.value));
      let m;
      try { m = await window.nyxForms(); } catch (_) { return; }
      if (form.dataset.look === "site") {
        const vars = applyLook(document.documentElement, m.site_look(asLines(b)), SITE_ATTRS);
        styleTag("look").textContent = vars ? `:root{${vars}}` : "";
        styleTag("own-css").textContent = String(b.custom_css || "").replace(/<\//g, "<\\/");
        const meta = $('meta[name="theme-color"]');
        if (meta) meta.content = getComputedStyle(document.documentElement).getPropertyValue("--bg").trim() || meta.content;
      } else if (form.dataset.look === "channel") {
        const mini = $(".ch-mini", form);
        if (mini) mini.setAttribute("style", applyLook(mini, m.channel_look(asLines(b)), CH_ATTRS));
      }
    };
    const saveTimers = new WeakMap();
    const save = (form) => {
      clearTimeout(saveTimers.get(form));
      const st = $(".look-state", form), er = $(".err", form);
      if (st) st.textContent = "Saving…";
      saveTimers.set(form, setTimeout(async () => {
        try {
          await api("/api/me/settings", { method: "PATCH", json: fieldsOf(form) });
          if (er) er.textContent = "";
          if (st) { st.textContent = "Saved"; setTimeout(() => { if (st.textContent === "Saved") st.textContent = ""; }, 1800); }
        } catch (x) { if (st) st.textContent = ""; if (er) er.textContent = x.message; }
      }, 450));
    };
    const setField = (form, k, v) => {
      $$(`[name="${k}"]`, form).forEach((el) => {
        if (el.type === "radio") el.checked = el.value === String(v);
        else if (el.type === "checkbox") el.checked = !!v;
        else if (el.type === "color") { if (v) { el.value = v; delete el.dataset.empty; } else el.dataset.empty = "1"; }
        else el.value = v == null ? "" : v;
      });
    };
    const typed = (el) => el.type === "url" || el.type === "text" || el.tagName === "TEXTAREA";
    $$("form[data-autosave]").forEach((form) => {
      form.addEventListener("submit", (e) => e.preventDefault());
      form.addEventListener("input", (e) => {
        if (e.target.type === "color") delete e.target.dataset.empty;
        preview(form);
        if (!typed(e.target)) save(form);
      });
      form.addEventListener("change", (e) => { if (typed(e.target)) save(form); });
      form.addEventListener("click", (e) => {
        const sw = e.target.closest("[data-swatch]");
        if (sw) { setField(form, "accent_color", sw.dataset.swatch); preview(form); save(form); return; }
        const cl = e.target.closest("[data-clear-color]");
        if (cl) { setField(form, cl.dataset.clearColor, ""); preview(form); save(form); return; }
        const pr = e.target.closest("[data-preset]");
        if (pr) {
          let patch = {};
          try { patch = JSON.parse(pr.dataset.preset); } catch (_) {}
          Object.entries(patch).forEach(([k, v]) => setField(form, k, v));
          $$("[data-preset]", form).forEach((x) => x.classList.toggle("on", x === pr));
          preview(form); save(form); return;
        }
        if (e.target.closest("[data-look-reset]")) {
          const d = boot.defaults || {};
          Object.keys(fieldsOf(form)).forEach((k) => { if (k in d) setField(form, k, d[k]); });
          preview(form); save(form);
        }
      });
      if (form.dataset.look === "channel") preview(form);
    });

    $$("form[data-form]:not([data-autosave])").forEach((form) => form.addEventListener("submit", async (e) => {
      e.preventDefault();
      const h = handlers[form.dataset.form];
      if (!h) return;
      const b = $("button:not([type=button])", form);
      if (b) b.disabled = true;
      try { await h(new FormData(form), form); } catch (x) { fail(form, x); }
      if (b) b.disabled = false;
    }));
    const av = $("#avatar-file");
    if (av) av.addEventListener("change", guard(async () => {
      const fd = new FormData(); fd.append("file", av.files[0]);
      const d = await api("/api/me/avatar", { body: fd });
      $$(".avatar-row .avatar, .top .avatar").forEach((el) => { if (el.tagName === "IMG") el.src = `${d.user.avatar_url}?t=${Date.now()}`; });
      toast("Photo updated.", "good");
      setTimeout(() => location.reload(), 600);
    }));
    const ts = $("#totp-start");
    if (ts) ts.addEventListener("click", guard(async () => {
      const d = await api("/api/me/2fa/enroll", { json: {} });
      $("#totp-enroll").hidden = false;
      $("#totp-secret").value = d.secret;
      $("#totp-uri").href = d.uri;
      ts.hidden = true;
    }));
    $$("[data-discord-start]").forEach((b) => b.addEventListener("click", guard(async () => {
      const id = $("#discord-id");
      await api("/api/me/discord/verify/start", { json: { method: b.dataset.discordStart, discord_user_id: id ? id.value.trim() : undefined } });
      $("form[data-form=discord-confirm]").hidden = false;
      toast("Code sent — it's valid for 10 minutes.", "good");
    })));
    const du = $("#discord-unlink");
    if (du) du.addEventListener("click", guard(async () => { await api("/api/me/discord/unlink", { json: {} }); location.reload(); }));
    $$("[data-unblock]").forEach((b) => b.addEventListener("click", guard(async () => { await api(`/api/users/${b.dataset.unblock}/block`, { json: { kind: b.dataset.kind, active: false } }); b.closest(".person").remove(); })));
    $$("[data-saved-mute]").forEach((b) => b.addEventListener("click", guard(async () => {
      const muted = b.dataset.muted !== "true";
      await api(`/api/saved-searches/${b.dataset.savedMute}/mute`, { method: "PATCH", json: { muted } });
      b.dataset.muted = String(muted); b.textContent = muted ? "Unmute" : "Mute";
    })));
    $$("[data-saved-delete]").forEach((b) => b.addEventListener("click", guard(async () => { await api(`/api/saved-searches/${b.dataset.savedDelete}`, { method: "DELETE" }); b.closest(".li").remove(); })));
    $$("[data-revoke-key]").forEach((b) => b.addEventListener("click", guard(async () => { if (!confirm("Revoke this key? Scripts using it stop working.")) return; await api(`/api/me/api-keys/${b.dataset.revokeKey}`, { method: "DELETE" }); b.closest(".li").remove(); })));

    // Web push on this device.
    const pt = $("#push-toggle"), ps = $("#push-state");
    const pushOk = "serviceWorker" in navigator && "PushManager" in window && "Notification" in window;
    const b64 = (s) => { const p = "=".repeat((4 - (s.length % 4)) % 4); const raw = atob((s + p).replace(/-/g, "+").replace(/_/g, "/")); return Uint8Array.from(raw, (c) => c.charCodeAt(0)); };
    const pushState = async () => {
      if (!pushOk) { pt.disabled = true; ps.textContent = "This browser doesn't support push."; return null; }
      const reg = await navigator.serviceWorker.ready;
      const sub = await reg.pushManager.getSubscription();
      pt.lastChild.textContent = sub ? "Turn off push on this device" : "Enable push on this device";
      ps.textContent = sub ? "On for this device." : "";
      return sub;
    };
    if (pt) {
      pushState().catch(() => {});
      pt.addEventListener("click", guard(async () => {
        const reg = await navigator.serviceWorker.ready;
        const sub = await reg.pushManager.getSubscription();
        if (sub) { await api("/api/push/unsubscribe", { json: { endpoint: sub.endpoint } }); await sub.unsubscribe(); }
        else {
          if ((await Notification.requestPermission()) !== "granted") throw new Error("Notifications are blocked for this site.");
          const k = await api("/api/push/vapid-public-key");
          if (!k.key) throw new Error("Push isn't set up on this server.");
          const s = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: b64(k.key) });
          await api("/api/push/subscribe", { json: s.toJSON() });
        }
        await pushState();
      }));
    }
    // Highlight the section in view.
    const links = $$(".set-nav a");
    const io = new IntersectionObserver((es) => es.forEach((en) => { if (en.isIntersecting) links.forEach((l) => l.classList.toggle("on", l.getAttribute("href") === `#${en.target.id}`)); }), { rootMargin: "-40% 0px -55% 0px" });
    $$(".set-card").forEach((c) => io.observe(c));
  }

  // ---- admin ----
  if (page === "admin") {
    const loaded = new Set();
    const show = (tab) => {
      $$("[data-tab]").forEach((b) => b.classList.toggle("on", b.dataset.tab === tab));
      $$("[data-panel]").forEach((p) => { p.hidden = p.dataset.panel !== tab; });
      if (!loaded.has(tab) && loaders[tab]) { loaded.add(tab); loaders[tab]().catch((e) => toast(e.message, "bad")); }
      history.replaceState(null, "", `#${tab}`);
    };
    const table = (cols, rows) => `<div class="table simple"><div class="tr th">${cols.map((c) => `<span>${c}</span>`).join("")}</div>${rows.join("") || '<div class="empty small">Nothing here.</div>'}</div>`;
    let userOffset = 0;
    const loadUsers = async (reset) => {
      if (reset) userOffset = 0;
      const q = encodeURIComponent($("#admin-user-q").value.trim());
      const d = await api(`/api/admin/users?q=${q}&sort=${$("#admin-user-sort").value}&limit=40&offset=${userOffset}`);
      const html = (d.users || []).map((u) => `<div class="tr urow" data-uid="${u.id}">${avatar(u)}<span><b>${esc(u.display_name || u.username)}</b><br><a class="dim" href="/users/${esc(u.username)}">@${esc(u.username)}</a></span><span>${u.banned || u.banned_at ? '<span class="pill bad">Banned</span>' : ""}${u.site_owner ? '<span class="pill">Owner</span>' : ""}</span><span class="num">${u.post_count || 0} posts</span><span class="num">${bytes(u.storage_bytes || 0)}</span><span class="dim">${ago(u.last_seen_at) || "never"}</span><span class="rowacts"><button class="btn sm" data-user-open="${u.id}">Manage</button></span></div>`).join("");
      const box = $("#admin-users");
      if (reset) box.innerHTML = `<p class="dim">${d.total_users || 0} users</p><div class="table simple" id="admin-user-rows">${html}</div>`;
      else $("#admin-user-rows").insertAdjacentHTML("beforeend", html);
      userOffset += 40;
      $("#admin-users-more").hidden = !d.has_more;
    };
    let reportStatus = "open";
    const loaders = {
      overview: async () => {
        const rows = (boot.request_stats || []).slice(0, 15).map((v) => ({ k: v.route, n: v.count, avg: v.avg_ms, p95: v.p95_ms, err: v.error_count }));
        $("#endpoint-table").innerHTML = table(["Endpoint", "Requests", "Avg", "p95", "Errors"], rows.map((r) => `<div class="tr"><code>${esc(r.k)}</code><span class="num">${compact(r.n)}</span><span class="num">${r.avg || 0} ms</span><span class="num">${r.p95 || 0} ms</span><span class="num">${r.err || 0}</span></div>`));
      },
      users: () => loadUsers(true),
      reports: async () => {
        const d = await api(`/api/admin/reports?status=${reportStatus}&limit=60`);
        $("#admin-reports").innerHTML = (d.reports || []).map((r) => `<div class="report">${r.media_thumb_url ? `<img src="${esc(r.media_thumb_url)}" alt="">` : ""}<div><b><a href="/media/${r.media_id}">${esc(r.media_title || "Untitled")}</a></b><span class="dim"> by @${esc(r.media_owner_username || "")}</span><p><span class="pill">${esc(r.reason || "")}</span> ${esc(r.details || "")}</p><span class="dim">Reported by @${esc(r.reporter_username || "")} · ${ago(r.created_at)}</span></div>${r.status === "open" ? `<div class="acts"><button class="btn sm" data-report-resolve="${r.id}" data-status="dismissed">Dismiss</button><button class="btn sm" data-report-resolve="${r.id}" data-status="reviewed">Mark reviewed</button><button class="btn sm danger" data-report-resolve="${r.id}" data-status="reviewed" data-delete="1">Delete post</button></div>` : ""}</div>`).join("") || '<div class="empty small">No reports.</div>';
      },
      flagged: async () => {
        const d = await api("/api/admin/flagged-media");
        $("#admin-flagged").innerHTML = (d.media || []).length ? `<div class="grid">${d.media.map((m) => `<div class="removable">${card(m)}<div class="acts"><button class="btn sm" data-flag="${m.id}" data-decision="clear">Fine</button><button class="btn sm danger" data-flag="${m.id}" data-decision="adult">Mark 18+</button></div></div>`).join("")}</div>` : '<div class="empty small">Nothing flagged.</div>';
      },
      music: async () => {
        const d = await api("/api/admin/background-music");
        $("#admin-music").innerHTML = `<p class="dim">${(d.tracks || []).length} of ${d.max_tracks} tracks</p>` + ((d.tracks || []).map((t) => `<div class="li"><b>${esc(t.title)}</b><audio controls preload="none" src="/api/background-music/${t.id}/file"></audio><span class="grow"></span><button class="iconbtn" data-music-delete="${t.id}" aria-label="Delete">✕</button></div>`).join("") || "");
      },
      storage: async () => {
        const d = await api("/api/admin/storage");
        $("#admin-storage").innerHTML = `<div class="kpis"><div class="kpi"><span>Originals</span><b>${bytes(d.total_bytes)}</b></div><div class="kpi"><span>Posts</span><b>${compact(d.total_items)}</b></div><div class="kpi"><span>Caches</span><b>${bytes(d.cache_total_bytes)}</b></div><div class="kpi"><span>Orphaned</span><b>${bytes(d.orphan_bytes)}</b></div></div>${d.orphan_count ? `<button class="btn" id="purge-orphans">Delete ${d.orphan_count} orphaned files</button>` : ""}<h3>Largest accounts</h3>` + table(["Account", "Posts", "Size"], (d.by_user || []).map((u) => `<div class="tr"><a href="/users/${esc(u.username)}">${esc(u.display_name)}</a><span class="num">${u.item_count}</span><span class="num">${bytes(u.total_bytes)}</span></div>`));
        const p = $("#purge-orphans");
        if (p) p.onclick = guard(async () => { if (!confirm("Delete orphaned cache files?")) return; const r = await api("/api/admin/storage/purge-orphans", { json: {} }); toast(`Freed ${bytes(r.freed_bytes)}.`, "good"); loaders.storage(); });
        // Storage doctor (server/src/cleanup.rs): every file on every drive vs the database.
        const doc = document.createElement("div");
        doc.id = "storage-doctor";
        $("#admin-storage").prepend(doc);
        const renderDoctor = (r, running) => {
          const head = `<h3>Storage doctor</h3><p class="dim">Checks every file on both drives against the database every 6 hours: temp leftovers, unreferenced originals (quarantined 30 days, never deleted outright), copies on two drives, missing files, caches of deleted posts, dead renditions, stuck encode slots, empty folders.</p><div class="row"><button class="btn sm" id="doctor-dry">Check only</button><button class="btn sm" id="doctor-run">Clean up now</button>${running ? '<span class="dim">A pass is running…</span>' : ""}</div>`;
          if (!r) { doc.innerHTML = head + '<div class="empty small">No pass has run yet.</div>'; return; }
          const when = new Date(r.ran_at * 1000).toISOString();
          const kp = `<div class="kpis"><div class="kpi"><span>${r.dry_run ? "Dry run" : "Last pass"}</span><b>${ago(when) || "just now"}</b></div><div class="kpi"><span>Found</span><b>${compact(r.found)}</b></div><div class="kpi"><span>Fixed</span><b>${compact(r.fixed)}</b></div><div class="kpi"><span>Freed</span><b>${bytes(r.freed_bytes || 0)}</b></div><div class="kpi"><span>Missing files</span><b>${compact(r.missing || 0)}</b></div></div>`;
          const err = r.db_error ? `<p class="pill bad">Database: ${esc(r.db_error)}</p>` : "";
          const rows = (r.checks || []).map((c) => {
            const more = (c.notes || []).concat(c.samples || []);
            return `<div class="tr"><span>${esc(c.label)}${more.length ? `<details><summary class="dim">details</summary><pre class="small">${esc(more.join("\n"))}</pre></details>` : ""}</span><span class="num">${c.found}</span><span class="num">${c.fixed}</span><span class="num">${bytes(c.bytes || 0)}</span></div>`;
          });
          doc.innerHTML = head + kp + err + table(["Check", "Found", "Fixed", "Size"], rows);
        };
        const wireDoctor = () => {
          const go = (dry) => guard(async () => {
            if (!dry && !confirm("Clean up now? Unreferenced originals are quarantined, not deleted.")) return;
            doc.querySelectorAll("button").forEach((b) => { b.disabled = true; });
            const r = await api("/api/admin/cleanup/run", { json: { dry_run: dry } });
            renderDoctor(r.report, false); wireDoctor();
            toast(dry ? `Found ${r.report.found} item(s).` : `Fixed ${r.report.fixed}, freed ${bytes(r.report.freed_bytes || 0)}.`, "good");
          });
          $("#doctor-dry").onclick = go(true);
          $("#doctor-run").onclick = go(false);
        };
        const dr = await api("/api/admin/cleanup");
        renderDoctor(dr.report, dr.running); wireDoctor();
      },
      audit: async () => {
        const d = await api("/api/admin/audit-log?limit=100");
        $("#admin-audit").innerHTML = table(["When", "Who", "Action", "Target", "Detail"], (d.entries || []).map((e) => `<div class="tr"><span class="dim">${ago(e.created_at)}</span><span>${esc(e.actor_username || "system")}</span><code>${esc(e.action)}</code><span>${esc(e.target_type || "")} ${e.target_id || ""}</span><span class="dim">${esc(String(e.detail || "").slice(0, 120))}</span></div>`));
      },
    };
    $$("[data-tab]").forEach((b) => b.addEventListener("click", () => show(b.dataset.tab)));
    $("#admin-user-q").addEventListener("input", () => { clearTimeout(loadUsers.t); loadUsers.t = setTimeout(() => loadUsers(true).catch(() => {}), 250); });
    $("#admin-user-sort").addEventListener("change", () => loadUsers(true));
    $("#admin-users-more").addEventListener("click", () => loadUsers(false));
    $$("[data-report-status]").forEach((b) => b.addEventListener("click", () => { reportStatus = b.dataset.reportStatus; $$("[data-report-status]").forEach((x) => x.classList.toggle("on", x === b)); loaders.reports(); }));
    document.addEventListener("click", guard(async (e) => {
      const rr = e.target.closest("[data-report-resolve]");
      if (rr) { await api(`/api/admin/reports/${rr.dataset.reportResolve}/resolve`, { json: { status: rr.dataset.status, delete_media: !!rr.dataset.delete } }); toast("Done.", "good"); return loaders.reports(); }
      const fl = e.target.closest("[data-flag]");
      if (fl) { e.preventDefault(); await api(`/api/admin/flagged-media/${fl.dataset.flag}/resolve`, { json: { decision: fl.dataset.decision } }); fl.closest(".removable").remove(); return; }
      const md = e.target.closest("[data-music-delete]");
      if (md) { if (!confirm("Remove this track?")) return; await api(`/api/admin/background-music/${md.dataset.musicDelete}`, { method: "DELETE" }); return loaders.music(); }
      const ri = e.target.closest("[data-resolve-incident]");
      if (ri) { await api(`/api/admin/incidents/${ri.dataset.resolveIncident}/resolve`, { json: {} }); location.reload(); return; }
      const uo = e.target.closest("[data-user-open]");
      if (uo) {
        const d = await api(`/api/admin/users/${uo.dataset.userOpen}`);
        const u = d.user || {}, c = d.counts || {};
        const banned = !!(u.banned || u.banned_at);
        const dlg = document.createElement("dialog");
        dlg.className = "drawer";
        dlg.innerHTML = `<form method="dialog"><div class="drawer-head"><h2>${esc(u.display_name || u.username)}</h2><button class="iconbtn" value="close">✕</button></div><p class="dim">@${esc(u.username)} · ${esc(u.email || "no email")} · joined ${ago(u.created_at)}</p><div class="kpis">${Object.entries(c).slice(0, 8).map(([k, v]) => `<div class="kpi"><span>${esc(k.replace(/_/g, " "))}</span><b>${typeof v === "number" ? compact(v) : esc(v)}</b></div>`).join("")}</div>${banned ? `<p class="bad">Banned${u.ban_reason ? `: ${esc(u.ban_reason)}` : ""}</p><button class="btn" type="button" data-act="unban">Unban</button>` : `<div class="field"><label>Ban reason</label><input name="reason"></div><div class="field"><label>Until (blank = forever)</label><input type="date" name="until"></div><button class="btn" type="button" data-act="ban">Ban</button>`}<hr><div class="field"><label>Type the username to delete this account and everything it posted</label><input name="confirm"></div><button class="btn danger" type="button" data-act="delete">Delete account</button></form>`;
        document.body.appendChild(dlg);
        dlg.addEventListener("close", () => dlg.remove());
        dlg.addEventListener("click", guard(async (ev) => {
          const act = ev.target.closest("[data-act]");
          if (!act) return;
          const f = $("form", dlg).elements;
          if (act.dataset.act === "ban") await api(`/api/admin/users/${u.id}/ban`, { json: { reason: f.reason.value || null, until: f.until.value || null } });
          if (act.dataset.act === "unban") await api(`/api/admin/users/${u.id}/unban`, { json: {} });
          if (act.dataset.act === "delete") { if (!confirm(`Permanently delete @${u.username}?`)) return; await api(`/api/admin/users/${u.id}/delete`, { json: { confirm_username: f.confirm.value } }); }
          toast("Done.", "good");
          dlg.close();
          loadUsers(true);
        }));
        dlg.showModal();
      }
    }));
    const forms = {
      site: (f) => api("/api/admin/site-settings", { method: "PATCH", json: { announcement_message: f.get("announcement_message"), announcement_level: f.get("announcement_level"), announcement_active: !!f.get("announcement_active"), maintenance_message: f.get("maintenance_message"), maintenance_mode: !!f.get("maintenance_mode") } }),
      incident: (f) => api("/api/admin/incidents", { json: { title: f.get("title"), severity: f.get("severity"), description: f.get("description") } }).then(() => location.reload()),
      "music-import": (f) => api("/api/admin/background-music/import-playlist", { json: { url: f.get("url") } }).then(() => loaders.music()),
      "tag-rename": (f) => api("/api/admin/tags/rename", { json: { from: f.get("from"), to: f.get("to") } }).then((d) => toast(`Updated ${d.affected} posts.`, "good")),
    };
    $$("form[data-form]").forEach((form) => form.addEventListener("submit", async (e) => {
      e.preventDefault();
      const err = $(".err", form);
      if (err) err.textContent = "";
      try { await forms[form.dataset.form](new FormData(form)); toast("Saved.", "good"); } catch (x) { if (err) err.textContent = x.message; else toast(x.message, "bad"); }
    }));
    const tagFrom = $("form[data-form=tag-rename] [name=from]");
    tagFrom.addEventListener("change", guard(async () => { const t = tagFrom.value.trim(); if (!t) return; const d = await api(`/api/admin/tags/${encodeURIComponent(t)}/usage`); $("#tag-usage").textContent = `${d.count} posts use #${t}`; }));
    $("#music-file").addEventListener("change", guard(async (e) => {
      const file = e.target.files[0];
      if (!file) return;
      const fd = new FormData(); fd.append("file", file); fd.append("title", file.name.replace(/\.[^.]+$/, ""));
      await api("/api/admin/background-music", { body: fd });
      toast("Track added.", "good");
      loaders.music();
    }));
    show((location.hash || "#overview").slice(1));
  }
})();
