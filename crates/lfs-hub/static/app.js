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
