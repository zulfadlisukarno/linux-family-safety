// Keep the dashboard fresh without a full page reload.
(function () {
  const live = document.querySelector("[data-live]");
  if (!live) return;
  async function refresh() {
    // Don't replace the form while a parent is typing a custom time.
    if (live.contains(document.activeElement) && document.activeElement.tagName === "INPUT") return;
    try {
      const res = await fetch(live.dataset.live, { credentials: "same-origin", cache: "no-store" });
      if (res.redirected || res.status === 401) { location.reload(); return; }
      if (!res.ok) return;
      const html = await res.text();
      if (html !== live.innerHTML) live.innerHTML = html;
    } catch (_) { /* hub unreachable: try again next time */ }
  }
  setInterval(refresh, 3000);
  document.addEventListener("visibilitychange", () => { if (!document.hidden) refresh(); });
})();

// Phone and browser notifications (see /sw.js).
(function () {
  const card = document.getElementById("push");
  if (!card) return;
  const status = card.querySelector("[data-push-status]");
  const on = card.querySelector("[data-push-on]");
  const test = card.querySelector("[data-push-test]");
  const off = card.querySelector("[data-push-off]");
  const say = (t) => { status.textContent = t; };
  const show = (el, yes) => { el.hidden = !yes; };
  const ios = /iPhone|iPad|iPod/.test(navigator.userAgent);
  const standalone = window.matchMedia("(display-mode: standalone)").matches || navigator.standalone;

  if (!("serviceWorker" in navigator) || !("PushManager" in window)) {
    if (ios && !standalone) {
      card.hidden = false;
      show(on, false);
      say("On iPhone and iPad: tap Share, then Add to Home Screen. Open Family Safety from there to turn on notifications.");
    }
    return;
  }
  card.hidden = false;

  function key(b64) {
    const pad = "=".repeat((4 - (b64.length % 4)) % 4);
    const raw = atob((b64 + pad).replace(/-/g, "+").replace(/_/g, "/"));
    return Uint8Array.from(raw, (c) => c.charCodeAt(0));
  }
  function deviceLabel() {
    const ua = navigator.userAgent;
    if (/Android/.test(ua)) return "Android";
    if (/iPhone|iPad|iPod/.test(ua)) return "iPhone";
    if (/Linux/.test(ua)) return "Linux";
    return "Browser";
  }
  async function post(url, body) {
    const res = await fetch(url, {
      method: "POST",
      credentials: "same-origin",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(body || {}),
    });
    if (!res.ok) throw new Error("the hub said " + res.status);
    return res;
  }
  function showState(subscribed) {
    show(on, !subscribed);
    show(test, subscribed);
    show(off, subscribed);
    say(subscribed
      ? "On: this device gets a notification when a child asks for time."
      : "Get a notification on this device when a child asks for time.");
  }

  let reg;
  (async () => {
    try {
      reg = await navigator.serviceWorker.register("/sw.js");
      showState(!!(await reg.pushManager.getSubscription()));
    } catch (e) {
      show(on, false);
      say("Notifications can't start here (" + e.message + "). Is the hub's certificate installed on this device?");
    }
  })();

  on.addEventListener("click", async () => {
    try {
      if ((await Notification.requestPermission()) !== "granted") {
        say("Notifications are blocked for this site. Allow them in the browser's site settings, then try again.");
        return;
      }
      const res = await fetch("/push/key", { credentials: "same-origin" });
      const { key: k } = await res.json();
      if (!k) { say("This hub can't send notifications right now."); return; }
      const sub = await reg.pushManager.subscribe({ userVisibleOnly: true, applicationServerKey: key(k) });
      await post("/push/subscribe", Object.assign(sub.toJSON(), { label: deviceLabel() }));
      showState(true);
    } catch (e) {
      say("Couldn't turn notifications on: " + e.message);
    }
  });
  test.addEventListener("click", async () => {
    try {
      const { sent } = await (await post("/push/test")).json();
      say(sent ? "Test sent. It should arrive in a few seconds." : "Nothing was sent: is this hub connected to the internet?");
    } catch (e) {
      say("Couldn't send a test: " + e.message);
    }
  });
  off.addEventListener("click", async () => {
    const sub = await reg.pushManager.getSubscription();
    if (sub) {
      try { await post("/push/unsubscribe", { endpoint: sub.endpoint }); } catch (_) { /* gone anyway below */ }
      await sub.unsubscribe();
    }
    showState(false);
  });
})();
