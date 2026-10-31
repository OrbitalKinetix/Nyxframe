// Nyxframe service worker: web push only. Pages are always fetched from the
// network; caches left by older versions of the site are deleted.
self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (event) => {
  event.waitUntil(caches.keys().then((keys) => Promise.all(keys.map((k) => caches.delete(k)))).then(() => self.clients.claim()));
});

self.addEventListener("push", (event) => {
  let data = { title: "Nyxframe", body: "You have a new notification.", url: "/" };
  try { if (event.data) data = { ...data, ...event.data.json() }; } catch (_) {}
  event.waitUntil(self.registration.showNotification(data.title, { body: data.body, icon: "/pwa-192.png", badge: "/pwa-192.png", data: { url: data.url || "/" } }));
});

self.addEventListener("notificationclick", (event) => {
  event.notification.close();
  const url = (event.notification.data && event.notification.data.url) || "/";
  event.waitUntil(self.clients.matchAll({ type: "window", includeUncontrolled: true }).then((list) => {
    for (const c of list) { if ("navigate" in c && "focus" in c) return c.navigate(url).then((w) => (w || c).focus()); }
    if (self.clients.openWindow) return self.clients.openWindow(url);
  }));
});

self.addEventListener("pushsubscriptionchange", (event) => {
  event.waitUntil((async () => {
    try {
      const sub = await self.registration.pushManager.subscribe(event.oldSubscription ? event.oldSubscription.options : {});
      await fetch("/api/push/subscribe", { method: "POST", headers: { "Content-Type": "application/json" }, body: JSON.stringify(sub.toJSON()), credentials: "include" });
    } catch (_) {}
  })());
});
