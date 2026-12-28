// hype-tiktok – Service Worker (nur damit die Seite als App installierbar ist und ohne Netz wenigstens die Hülle zeigt).
// Immer zuerst das Netz, der Speicher ist nur Rückfall. /api wird nie angefasst und nie gespeichert.
const SPEICHER = "hype-huelle-v1";
const HUELLE = ["/", "/style.css", "/app.js", "/icon-192.png"];

self.addEventListener("install", (e) => {
  e.waitUntil(caches.open(SPEICHER).then((c) => c.addAll(HUELLE)).catch(() => {}).then(() => self.skipWaiting()));
});

self.addEventListener("activate", (e) => {
  e.waitUntil(caches.keys()
    .then((namen) => Promise.all(namen.filter((n) => n !== SPEICHER).map((n) => caches.delete(n))))
    .then(() => self.clients.claim()));
});

self.addEventListener("fetch", (e) => {
  const r = e.request, u = new URL(r.url);
  if (r.method !== "GET" || u.origin !== self.location.origin || u.pathname.startsWith("/api/")) return;
  if (!HUELLE.includes(u.pathname)) return;
  e.respondWith(fetch(r).then((antwort) => {
    // nur echte, eigene Antworten merken (keine Weiterleitung zur Anmeldung)
    if (antwort.ok && antwort.type === "basic" && !antwort.redirected) {
      const kopie = antwort.clone();
      caches.open(SPEICHER).then((c) => c.put(u.pathname, kopie)).catch(() => {});
    }
    return antwort;
  }).catch(() => caches.match(u.pathname).then((alt) => alt || Response.error())));
});
