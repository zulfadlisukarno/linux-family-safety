// Family Safety service worker: shows notifications pushed by the hub and
// answers requests from them. No caching: the hub is only useful when reachable.

self.addEventListener("install", () => self.skipWaiting());
self.addEventListener("activate", (e) => e.waitUntil(self.clients.claim()));

function label(minutes) {
  if (minutes === 60) return "1 hour";
  if (minutes % 60 === 0) return minutes / 60 + " hours";
  return minutes + " min";
}

self.addEventListener("push", (e) => {
  let m;
  try {
    m = e.data.json();
  } catch (_) {
    m = { title: "Family Safety", body: e.data ? e.data.text() : "" };
  }
  const opts = {
    body: m.body,
    tag: m.tag || "family-safety",
    renotify: true,
    data: m,
    icon: "/static/icon.svg",
    badge: "/static/icon.svg",
  };
  if (m.request_id) {
    // Keep it up until a parent acts on it (where the system allows that).
    opts.requireInteraction = true;
    opts.actions = [
      { action: "approve", title: "Give " + label(m.minutes) },
      { action: "deny", title: "Not now" },
    ];
  }
  e.waitUntil(self.registration.showNotification(m.title, opts));
});

async function openHub() {
  const wins = await self.clients.matchAll({ type: "window", includeUncontrolled: true });
  for (const w of wins) {
    if ("focus" in w) return w.focus();
  }
  return self.clients.openWindow("/");
}

async function answer(m, action) {
  const body = new URLSearchParams();
  if (action === "approve") body.set("minutes", String(m.minutes));
  const res = await fetch(`/requests/${m.request_id}/${action}`, {
    method: "POST",
    body,
    credentials: "same-origin",
  });
  // Not signed in on this device any more: the hub sends us to the sign-in page.
  if (!res.ok || new URL(res.url).pathname === "/login") throw new Error("not signed in");
}

self.addEventListener("notificationclick", (e) => {
  const n = e.notification;
  const m = n.data || {};
  n.close();
  e.waitUntil(
    (async () => {
      if (m.request_id && (e.action === "approve" || e.action === "deny")) {
        try {
          await answer(m, e.action);
          const done =
            e.action === "approve" ? `Gave ${label(m.minutes)}.` : "You said not now.";
          await self.registration.showNotification(m.title, {
            body: done,
            tag: m.tag,
            silent: true,
            icon: "/static/icon.svg",
          });
          return;
        } catch (_) {
          // Fall through: open the hub so the parent can answer there.
        }
      }
      await openHub();
    })()
  );
});
