// hype-tiktok – Oberfläche (Vanilla JS, kein Build)
const $ = (id) => document.getElementById(id);
const state = { data: null, claude: null, loginTimer: null, settingsDirty: false };
// Icon aus dem eingebetteten Sprite (web/icons.svg, Material Symbols) – Name nur aus dem Code, nie fremder Text
const ic = (name) => `<svg class="ms" aria-hidden="true"><use href="#i-${name}"/></svg>`;

async function api(path, opts = {}) {
  const init = { method: opts.method || "GET", headers: {} };
  if (opts.body !== undefined) { init.headers["Content-Type"] = "application/json"; init.body = JSON.stringify(opts.body); }
  const r = await fetch("/api" + path, init);
  const text = await r.text();
  let data; try { data = JSON.parse(text); } catch { data = text; }
  if (r.status === 401) { showLock(); throw new Error("Passwort nötig"); }
  if (!r.ok) throw new Error((data && data.error) || text || r.statusText);
  return data;
}

const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));
const safeUrl = (u) => (/^https:\/\//.test(u || "") ? u : "#");
function ago(unixOrIso) {
  const t = typeof unixOrIso === "number" ? unixOrIso * 1000 : Date.parse(unixOrIso);
  if (!t) return "";
  const s = Math.round((Date.now() - t) / 1000);
  if (s < 60) return "gerade eben";
  if (s < 3600) return `vor ${Math.round(s / 60)} Min.`;
  if (s < 86400) return `vor ${Math.round(s / 3600)} Std.`;
  return `vor ${Math.round(s / 86400)} T.`;
}
const fmtViews = (n) => (n >= 1000 ? (n / 1000).toFixed(n >= 10000 ? 0 : 1).replace(".", ",") + "k" : String(n || 0));

// ---------- Start / Passwort ----------
function showLock() { $("lock").classList.remove("hidden"); $("app").classList.add("hidden"); }

async function boot() {
  const s = await fetch("/api/session").then((r) => r.json()).catch(() => ({ unlocked: true }));
  if (!s.unlocked) return showLock();
  $("lock").classList.add("hidden");
  $("app").classList.remove("hidden");
  await Promise.all([refresh(), refreshClaude()]);
  route();
  setInterval(refresh, 5000);
  setInterval(refreshClaude, 60000);
}

$("lock-form").onsubmit = async (e) => {
  e.preventDefault();
  try { await api("/session", { method: "POST", body: { password: $("lock-pw").value } }); boot(); }
  catch (err) { $("lock-err").textContent = err.message; }
};

// ---------- Claude-Status & Login ----------
async function refreshClaude() {
  state.claude = await api("/auth/status").catch(() => ({ loggedIn: false }));
  const c = state.claude;
  $("claude-btn").textContent = c.loggedIn ? "Claude: angemeldet" : "Claude anmelden";
  $("claude-btn").title = c.loggedIn ? (c.email || "angemeldet") : "";
  $("acc-info").textContent = c.loggedIn
    ? `Angemeldet${c.email ? " als " + c.email : ""}${c.subscriptionType ? " · Abo: " + c.subscriptionType : ""}${c.tokenLogin ? " · per Token" : ""}`
    : "Nicht angemeldet.";
  $("logout").classList.toggle("hidden", !c.loggedIn);
  renderWarn();
}

$("claude-btn").onclick = () => go("#/claude");
// Auto-Modus direkt oben umschalten (gleiche Einstellung wie unter Einstellungen → TikTok)
$("auto-btn").onclick = async () => {
  const s = (state.data && state.data.settings) || {};
  const an = !s.tiktok_auto;
  if (an && !confirm(s.nur_youtube ? "Auto-Modus einschalten? Neue Treffer gehen nach Opus-Kontrolle nur zu YouTube, nicht zu TikTok."
    : s.tiktok_privat ? "Auto-Modus einschalten? Neue Treffer werden nach Opus-Kontrolle als „Nur ich“ gepostet."
    : "Auto-Modus einschalten? Neue Treffer werden nach Opus-Kontrolle ÖFFENTLICH gepostet.")) return;
  try {
    state.data = await api("/settings", { method: "PUT", body: { tiktok_auto: an } });
    renderTikTok();
  } catch (err) { alert(err.message); }
};
$("login-close").onclick = () => leave();

function hideLogin() { clearInterval(state.loginTimer); $("login").classList.add("hidden"); }

async function openLogin() {
  $("login").classList.remove("hidden");
  $("login-err").textContent = "";
  const st = await api("/auth/login").catch(() => ({ active: false }));
  renderLogin(st);
  if (st.active && st.running) watchLogin();
}

function renderLogin(st) {
  const running = st.active && st.running;
  $("login-step1").classList.toggle("hidden", !!running);
  $("login-step2").classList.toggle("hidden", !(running && st.url));
  if (st.url) $("login-url").href = st.url;
  $("login-out").textContent = st.output || "";
  $("login-wait").textContent = running && !st.url ? "Starte Claude-CLI…" : "";
}

function watchLogin() {
  clearInterval(state.loginTimer);
  state.loginTimer = setInterval(async () => {
    const st = await api("/auth/login").catch(() => null);
    if (!st) return;
    renderLogin(st);
    if (!st.active || !st.running) {
      clearInterval(state.loginTimer);
      await refreshClaude();
      if (state.claude.loggedIn) { leave(); refresh(); }
      else if (st.active) $("login-err").textContent = "Anmeldung nicht geklappt – siehe Terminal-Ausgabe. Nochmal versuchen?";
    }
  }, 1500);
}

$("login-start").onclick = async () => {
  $("login-err").textContent = "";
  try {
    renderLogin(await api("/auth/login", { method: "POST", body: { console: $("login-console").checked } }));
    watchLogin();
  } catch (e) { $("login-err").textContent = e.message; }
};

$("code-form").onsubmit = async (e) => {
  e.preventDefault();
  try {
    await api("/auth/login/input", { method: "POST", body: { text: $("code").value } });
    $("code").value = "";
    $("login-wait").textContent = "Prüfe Code…";
  } catch (err) { $("login-err").textContent = err.message; }
};

$("token-form").onsubmit = async (e) => {
  e.preventDefault();
  try {
    await api("/auth/token", { method: "POST", body: { token: $("token").value } });
    $("token").value = "";
    await refreshClaude();
    if (state.claude.loggedIn) leave();
  } catch (err) { $("login-err").textContent = err.message; }
};

$("logout").onclick = async () => {
  if (!confirm("Claude abmelden? Danach läuft keine Bewertung mehr.")) return;
  await api("/auth/logout", { method: "POST" }).catch(() => {});
  refreshClaude();
};

// ---------- Daten ----------
async function refresh() {
  try { state.data = await api("/state"); } catch { return; }
  renderStatus();
  renderHits();
  renderRecent();
  renderWarn();
  renderTikTok();
  refreshVpn();
  refreshHelfer();
  refreshNvidia();
  refreshStreamer();
  refreshGroq();
  refreshYoutube();
  refreshStatistik();
  if (!state.settingsDirty) fillSettings();
}

function renderStatus() {
  const d = state.data, rt = d.runtime || {};
  let dot = "on", text;
  const pr = d.pruefung || {};
  // Sonnet prüft neben dem Poll weiter – Zahl immer mit anzeigen
  const sonnet = pr.aktiv ? `${pr.modell || "sonnet"} prüft ${pr.aktiv} Clip${pr.aktiv === 1 ? "" : "s"}${pr.wartend ? ` · ${pr.wartend} warten` : ""}` : "";
  if (rt.running) { dot = "busy"; text = [rt.phase || "prüft…", sonnet].filter(Boolean).join(" · "); }
  else if (!d.settings.enabled) { dot = ""; text = "Pausiert"; }
  else if (!d.settings.channels.length) { dot = ""; text = "Keine Kanäle eingetragen"; }
  else {
    text = `${d.settings.channels.length} Kanal${d.settings.channels.length === 1 ? "" : "e"}`;
    if (d.last_poll) text += ` · zuletzt ${ago(d.last_poll)}`;
    if (sonnet) { dot = "busy"; text = sonnet + " · " + text; }
    if (rt.next_poll) text += ` · nächste Abfrage in ${Math.max(0, Math.round((rt.next_poll * 1000 - Date.now()) / 60000))} Min.`;
  }
  if (d.last_error && !rt.running) dot = "bad";
  $("status").innerHTML = `<span class="dot ${dot}"></span>${esc(text)}`;
  $("poll").disabled = !!rt.running;
}

function renderWarn() {
  const d = state.data; if (!d) return;
  const msgs = [];
  if (!d.twitch_configured) msgs.push("Twitch ist nicht eingerichtet: TWITCH_CLIENT_ID und TWITCH_CLIENT_SECRET in der docker-compose setzen (App auf dev.twitch.tv/console anlegen).");
  if (state.claude && !state.claude.loggedIn) msgs.push("Claude ist nicht angemeldet – Einstellungen → Claude → „Claude anmelden“.");
  else if (d.last_error) msgs.push("Letzte Prüfung: " + d.last_error);
  $("warn").innerHTML = msgs.map(esc).join("<br>");
  $("warn").classList.toggle("hidden", !msgs.length);
}

const abgelehnt = (h) => !!h.tiktok && h.tiktok.status === "abgelehnt";
function renderHits() {
  const alle = state.data.hits || [];
  // von der Endkontrolle abgelehnte Treffer haben einen eigenen Reiter
  // „Nur YouTube“: was dort schon hochgeladen ist, steht unter „Gepostet“
  const aufYt = (h) => !!h.tiktok && h.tiktok.status === "youtube" && ytLage(h.clip.id).art === "fertig";
  zeichneKarten("hits", alle.filter((h) => !abgelehnt(h) && !aufYt(h)));
  zeichneKarten("rejected", alle.filter(abgelehnt));
}
function zeichneKarten(wo, hits) {
  $(wo === "hits" ? "hit-count" : "rejected-count").textContent = hits.length ? String(hits.length) : "";
  $(wo + "-empty").classList.toggle("hidden", hits.length > 0);
  const tt = state.data.tiktok || {};
  const key = hits.map((h) => h.clip.id + ":" + (h.auch || 0) + ":" + (h.tiktok ? h.tiktok.status + h.tiktok.detail : "") + ":" + ytKey(h.clip.id)).join(",") + (tt.connected ? "+" : "-") + (ytStand.connected ? "y" : "");
  if ($(wo).dataset.key === key) return; // nichts Neues → nicht neu zeichnen (Bilder flackern sonst)
  $(wo).dataset.key = key;
  $(wo).innerHTML = hits.map((h) => {
    const c = h.clip, v2 = h.stage2 || {}, v1 = h.stage1 || {};
    const url = safeUrl(c.url);
    return `<article class="hit">
      <a class="thumb" href="${esc(url)}" target="_blank" rel="noopener">
        ${c.thumbnail_url ? `<img src="${esc(safeUrl(c.thumbnail_url))}" alt="" loading="lazy">` : ""}
        <span class="badge">${Math.round(c.duration || 0)} s · ${fmtViews(c.view_count)} Views</span>
        <span class="chan">${esc(c.broadcaster_name)}</span>
        ${v2.score ? `<span class="badge score">${esc(v2.score)}/10</span>` : ""}
      </a>
      <div class="body">
        <h3><a href="${esc(url)}" target="_blank" rel="noopener">${esc(c.title)}</a></h3>
        <div class="meta">${c.game ? esc(c.game) + " · " : ""}${ago(c.created_at)}${c.creator_name ? " · geclippt von " + esc(c.creator_name) : ""}</div>
        ${h.auch ? `<div class="meta" title="Dieselbe Szene wurde mehrfach geclippt – daraus wird nur dieses eine TikTok">${ic("group")} ${h.auch === 1 ? "1 weiterer Clip" : esc(h.auch) + " weitere Clips"} von derselben Szene (übersprungen)</div>` : ""}
        <div class="why">${esc(v2.grund)}${v2.gesehen ? ` <span class="seen" title="Das hat Sonnet vom Clip gesehen">${ic("visibility")} ${esc(v2.gesehen)}</span>` : ""}</div>
        ${v2.tiktok_idee ? `<div class="idea">${ic("lightbulb")} ${esc(v2.tiktok_idee)}</div>` : ""}
        ${cutLine(v2.schnitt)}${kurzLine(v2.kuerzen, v2.schnitt, c.duration)}${duoLine(v2.partner)}
        ${bildLine(v2.bild)}
        ${v1.grund ? `<div class="pre"><span>Vorfilter</span> ${esc(v1.grund)}</div>` : ""}
        ${ttLine(h)}${ytHit(c.id).zeile}
        <div class="foot">
          ${ttButton(h)}${ytHit(c.id).knopf}
          <button class="ghost" data-pv="${esc(c.id)}">${ic("smartphone")}Vorschau</button>
          <button class="ghost danger icon" data-del="${esc(c.id)}" title="Entfernen" aria-label="Entfernen">${ic("delete")}</button>
        </div>
      </div>
    </article>`;
  }).join("");
}

const TT_LABEL = { wartet: "wartet", laedt: "lädt Clip", schneidet: "schneidet", hochladen: "lädt hoch",
  im_postfach: "im TikTok-Postfach", hochgeladen: "hochgeladen", gepostet: "gepostet",
  gepostet_privat: "gepostet (Nur ich)", fehler: "Fehler",
  prueft: "Opus prüft", bereit: "fertig, gleich dran", abgelehnt: "abgelehnt", youtube: "ausgelassen (nur YouTube)" };
// Icon je Status (Namen aus web/icons.svg)
const TT_ICON = { wartet: "hourglass_empty", laedt: "download", schneidet: "content_cut", hochladen: "upload",
  im_postfach: "check_circle", hochgeladen: "check_circle", gepostet: "check_circle", gepostet_privat: "lock", fehler: "warning",
  prueft: "search", bereit: "inventory_2", abgelehnt: "block", youtube: "smart_display" };
const ttIcon = (st) => (TT_ICON[st] ? ic(TT_ICON[st]) + " " : "");

// eigener Schnitt aus dem Stream: der wird statt des Clips gepostet
function cutLine(c) {
  if (!c || !/^\d+$/.test(c.video_id || "")) return "";
  const len = Math.round(c.end_s - c.start_s), t = Math.floor(c.start_s);
  const ts = `${Math.floor(t / 3600)}h${Math.floor((t % 3600) / 60)}m${t % 60}s`;
  return `<div class="cut">${ic("content_cut")} Gepostet wird ein eigener Schnitt aus dem Stream (${Math.floor(len / 60)}:${String(len % 60).padStart(2, "0")}) ·
    <a href="https://www.twitch.tv/videos/${c.video_id}?t=${ts}" target="_blank" rel="noopener">im VOD ansehen</a></div>`;
}

// zweite Sicht: Mitstreamer zur selben Zeit (Kanalname ist vom Server geprüft: nur a–z, 0–9, _)
function duoLine(p) {
  if (!p || !/^[a-z0-9_]{3,25}$/.test(p.kanal || "")) return "";
  return `<div class="cut">${ic("group")} Zweite Sicht: twitch.tv/${p.kanal} kommt darunter, wenn der Ton beider Streams zusammenpasst</div>`;
}

// Sonnets Kürzung am Clip (gilt nur ohne eigenen Schnitt)
function kurzLine(k, schnitt, dauer) {
  if (!k || schnitt) return "";
  const von = Number(k.von_s), bis = Number(k.bis_s);
  if (!isFinite(von) || !isFinite(bis)) return "";
  const weg = [von >= 0.5 ? `vorn ${Math.round(von)} s` : "", isFinite(dauer) && dauer - bis >= 0.5 ? `hinten ${Math.round(dauer - bis)} s` : ""].filter(Boolean);
  return `<div class="cut">${ic("content_cut")} Gekürzt auf ${Math.round(von)}–${Math.round(bis)} s vom Clip${weg.length ? " (" + weg.join(", ") + " weg)" : ""}</div>`;
}

// Sonnets Bildaufteilung fürs Hochformat
const LAYOUT = { ganz: "Ganzes Bild", zoom: "Zoom", geteilt: "Facecam oben, Spiel unten", cam: "Nur Facecam" };
const layoutName = (l) => (LAYOUT[l.layout] || l.layout) + (l.layout === "zoom" ? ` ${Number(l.zoom).toFixed(1)}×` : "");
function bildName(b) {
  if (!b) return "Ganzes Bild (Standard)";
  const wechsel = (b.wechsel || []).map((w) => ` → ab ${Math.round(Number(w.ab_s))} s ${layoutName(w)}`).join("");
  return layoutName(b) + wechsel + (b.untertitel_im_bild ? " · Untertitel vom Stream" : "") + (b.spoiler ? " · Spoiler-Warnung davor" : "");
}
function bildLine(b) {
  if (!b) return "";
  return `<div class="cut">${ic("movie")} ${esc(bildName(b))}${b.plan ? " – " + esc(b.plan) : ""}</div>`
    + (b.hook ? `<div class="cut">${ic("chat")} „${esc(b.hook)}“</div>` : "");
}

// ---------- Video-Vorschau (ganzes Video, wie es gepostet würde) ----------
let pvId = null, pvTimer = null;
const VSTATUS = { wartet: "wartet …", laedt: "wird geladen …", schneidet: "wird ins Hochformat gebracht …" };

function stopVideo() {
  clearTimeout(pvTimer);
  const v = $("pv-video");
  v.onwaiting = v.onplaying = v.onvolumechange = v.onerror = null;
  v.pause();
  v.removeAttribute("src");
  v.load();
  v.classList.add("hidden");
  document.querySelector("#pv .phone").classList.remove("playing");
}

function showVideo(id) {
  $("pv-img").classList.add("hidden");
  $("pv-load").classList.add("hidden");
  const v = $("pv-video");
  v.muted = false;
  v.src = `/api/hits/${encodeURIComponent(id)}/preview.mp4?t=${Date.now()}`;
  v.classList.remove("hidden");
  document.querySelector("#pv .phone").classList.add("playing");
  const ok = "Genau dieses Video würde gepostet (Schnitt, Hochformat, Text, Ton).";
  const st = $("pv-vstatus");
  st.textContent = "Video lädt …";
  v.onwaiting = () => { if (!v.paused) st.textContent = "Video lädt …"; };
  v.onplaying = () => { st.textContent = v.muted ? ok + " Ton ist aus – unten im Video den Ton einschalten." : ok; };
  v.onvolumechange = () => { if (!v.paused && !v.error) v.onplaying(); };
  v.onerror = () => { if (v.getAttribute("src")) st.textContent = "Video konnte nicht geladen werden – Vorschau schließen und neu öffnen."; };
  // Browser blockiert Autoplay mit Ton (z. B. Chrome am PC) → stumm starten statt stehen bleiben
  v.play().catch(() => { v.muted = true; v.play().catch(() => { if (!v.error) st.textContent = ok + " Zum Abspielen im Video auf Wiedergabe tippen."; }); });
  $("pv-play").classList.add("hidden");
  $("pv-hint").classList.add("hidden");
}

async function pollVideo(id, start) {
  if (pvId !== id) return;
  let r;
  try {
    r = await api(`/hits/${encodeURIComponent(id)}/preview/video`, start ? { method: "POST" } : {});
  } catch (e) {
    $("pv-vstatus").textContent = "Video-Vorschau nicht möglich: " + e.message;
    $("pv-play").disabled = false;
    return;
  }
  if (pvId !== id) return;
  if (r.status === "fertig") return showVideo(id);
  if (r.status === "fehler") {
    $("pv-vstatus").textContent = "Fehler: " + (r.detail || "unbekannt");
    $("pv-play").disabled = false;
    $("pv-play").innerHTML = ic("refresh") + "Nochmal versuchen";
    return;
  }
  if (r.status === "keins") {
    $("pv-play").disabled = false;
    $("pv-vstatus").textContent = "";
    return;
  }
  $("pv-play").disabled = true;
  $("pv-vstatus").textContent = "Video " + (VSTATUS[r.status] || r.status) + (r.detail ? ` (${r.detail})` : "");
  pvTimer = setTimeout(() => pollVideo(id, false), 2000);
}

$("pv-play").onclick = () => {
  if (!pvId) return;
  $("pv-play").disabled = true;
  $("pv-vstatus").textContent = "Video wird vorbereitet …";
  pollVideo(pvId, true);
};

function closePreview() {
  pvId = null;
  stopVideo();
  $("pv").classList.add("hidden");
}

function openPreview(id) {
  const h = (state.data.hits || []).find((x) => x.clip.id === id);
  if (!h) return;
  stopVideo();
  pvId = id;
  $("pv-play").classList.remove("hidden");
  $("pv-hint").classList.remove("hidden");
  $("pv-play").disabled = false;
  $("pv-play").innerHTML = ic("play_arrow") + "Ganzes Video ansehen";
  $("pv-vstatus").textContent = "";
  // schon fertig oder läuft schon? Dann Status übernehmen
  pollVideo(id, false);
  const b = (h.stage2 || {}).bild, tt = state.data.tiktok || {}, web = tt.web || {};
  $("pv-load").textContent = "Vorschau wird erstellt …";
  $("pv-load").classList.remove("hidden");
  $("pv-img").classList.add("hidden");
  $("pv-img").onload = () => { $("pv-load").classList.add("hidden"); $("pv-img").classList.remove("hidden"); };
  $("pv-img").onerror = () => { $("pv-load").textContent = "Keine Vorschau möglich (kein Bild vom Clip)."; };
  loadPreviewImg(id, b);
  $("pv-user").textContent = "@" + (web.user || "dein-clip-konto");
  const p = h.post || {};
  $("pv-text").textContent = web.connected
    ? `${p.text || ""} ${(p.tags || []).map((t) => "#" + t).join(" ")}`
    : "(Ohne Browser-Modus kommt das Video als Entwurf ins Postfach – die Beschreibung schreibst du dann in der App.)";
  $("pv-plan").innerHTML = `<b>${esc(bildName(b))}</b>${b && b.plan ? "<br>" + esc(b.plan) : ""}${b && b.hook ? "<br>" + ic("chat") + " „" + esc(b.hook) + "“" : ""}`;
  // Thumbnail im Marker-Look (nur wenn Sonnet eins angegeben hat)
  const cv = $("pv-cover"), ci = cv.querySelector("img");
  cv.classList.add("hidden");
  ci.removeAttribute("src");
  if (b && b.cover) {
    const u = `/api/hits/${encodeURIComponent(id)}/cover?t=${Date.now()}`;
    ci.onload = () => cv.classList.remove("hidden");
    ci.onerror = () => cv.classList.add("hidden");
    ci.src = u;
    cv.href = u;
  }
  $("pv").classList.remove("hidden");
}
// Vorschaubild per fetch: Kopfzeile X-Ausschnitt sagt, ob auf dem Standbild nur der sichtbare Teil (Rest schwarz) gezeigt wird
async function loadPreviewImg(id, b) {
  const img = $("pv-img");
  if (img.src.startsWith("blob:")) URL.revokeObjectURL(img.src);
  try {
    const r = await fetch(`/api/hits/${encodeURIComponent(id)}/preview?t=${Date.now()}`);
    if (r.status === 401) { showLock(); return; }
    if (!r.ok) throw new Error(r.statusText);
    const blob = await r.blob();
    if (pvId !== id) return;
    if (r.headers.get("X-Ausschnitt") === "1") {
      $("pv-plan").innerHTML = `<b>Nur der sichtbare Teil, groß</b><br>Solange das Bild sonst fast nur schwarz ist, wird nur der Bereich mit Inhalt (z. B. die Facecam) groß gezeigt.`;
    }
    img.src = URL.createObjectURL(blob);
  } catch {
    if (pvId === id) $("pv-load").textContent = "Keine Vorschau möglich (kein Bild vom Clip).";
  }
}
$("pv-close").onclick = () => leave();
$("pv").onclick = (e) => { if (e.target.id === "pv") leave(); };
document.addEventListener("keydown", (e) => { if (e.key === "Escape" && (pvId || !$("login").classList.contains("hidden"))) leave(); });

function ttLine(h) {
  const j = h.tiktok;
  if (!j) return "";
  return `<div class="tt ${esc(j.status)}"><b>${ttIcon(j.status)}TikTok: ${esc(TT_LABEL[j.status] || j.status)}</b> ${esc(j.detail)}</div>`;
}

function ttButton(h) {
  const tt = state.data.tiktok || {};
  if (!tt.ready) return "";
  const j = h.tiktok;
  // wartet (z. B. Tageslimit) → „Jetzt posten“ zieht ihn vor, am Limit vorbei (nur Browser-Modus)
  if (j && j.status === "wartet" && !j.sofort && (tt.web || {}).connected)
    return `<button class="tt-go" data-tt="${esc(h.clip.id)}" data-sofort="1" title="Sofort posten, ohne aufs Tageslimit zu warten">${ic("bolt")}Jetzt posten</button>`;
  if (j && ["wartet", "laedt", "schneidet", "prueft", "bereit", "hochladen"].includes(j.status)) return "";
  // Endkontrolle sagte nein → trotzdem posten: ohne Kontrolle, sofort dran (am Tageslimit vorbei nur im Browser-Modus)
  if (j && j.status === "abgelehnt") {
    const web = (tt.web || {}).connected;
    return `<button class="tt-go" data-tt="${esc(h.clip.id)}"${web ? ' data-sofort="1"' : ""} title="Ohne Endkontrolle posten, kommt als Nächstes dran">${ic("bolt")}Trotzdem posten</button>`;
  }
  const label = j && j.status !== "youtube" ? (j.status === "fehler" ? ic("refresh") + "Nochmal" : ic("upload") + "Erneut posten") : ic("upload") + "Zu TikTok";
  return `<button class="tt-go" data-tt="${esc(h.clip.id)}" title="${(state.data.settings || {}).tiktok_privat ? "Zu TikTok posten (Nur ich)" : "Öffentlich auf TikTok posten"}">${label}</button>`;
}

$("hits").onclick = $("rejected").onclick = $("posted").onclick = async (e) => {
  const btn = e.target.closest("[data-pv],[data-tt],[data-yt],[data-del]");
  if (!btn) return;
  const d = btn.dataset;
  if (d.yt) {
    btn.disabled = true;
    try { await api(`/hits/${encodeURIComponent(d.yt)}/youtube`, { method: "POST" }); }
    catch (err) { alert(err.message); }
    return refreshYoutube();
  }
  if (d.pv) return go("#/vorschau/" + encodeURIComponent(d.pv));
  if (d.tt) {
    btn.disabled = true;
    try { await api(`/hits/${encodeURIComponent(d.tt)}/tiktok${d.sofort ? "?sofort=1" : ""}`, { method: "POST" }); }
    catch (err) { alert(err.message); }
    return refresh();
  }
  if (!d.del) return;
  const h = (state.data.hits || []).find((x) => x.clip.id === d.del);
  if (!confirm(`„${h ? h.clip.title : "Treffer"}“ wirklich löschen?\n\nDer Treffer kommt komplett weg – mit Vorschau, Video und Verlauf-Eintrag. Er taucht auch nicht wieder auf.`)) return;
  try { await api(`/hits/${encodeURIComponent(d.del)}`, { method: "DELETE" }); }
  catch (err) { alert(err.message); }
  refresh();
};

// ---------- TikTok ----------
function renderTikTok() {
  const tt = state.data.tiktok || {};
  const web = tt.web || {};
  const s = state.data.settings;
  // Browser-Konto (Clip-Konto)
  $("ttw-info").textContent = web.connected
    ? `Clip-Konto verbunden${web.user ? " · @" + web.user : ""} · ${tt.uploads_24h || 0} Uploads in den letzten 24 h`
    : "Verbinde dein Clip-Konto: Der Server postet dann selbst über tiktok.com (inoffiziell – TikTok kann das Konto sperren, darum ein eigenes Konto nehmen).";
  $("ttw-form").classList.toggle("hidden", !!web.connected);
  $("ttw-connect").classList.toggle("hidden", !!web.connected);
  $("ttw-logout").classList.toggle("hidden", !web.connected);
  $("ttw-shot").classList.toggle("hidden", !web.screenshot);
  // offizielle API
  let info;
  if (!tt.configured) info = "Nicht eingerichtet (TIKTOK_CLIENT_KEY / TIKTOK_CLIENT_SECRET, Redirect-URI: " + location.origin + "/api/tiktok/callback).";
  else if (tt.connected) info = `Verbunden · ${tt.uploads_24h || 0} von 5 Entwürfen in den letzten 24 h genutzt`;
  else info = "Nicht verbunden.";
  $("tt-info").textContent = info;
  $("tt-connect").classList.toggle("hidden", !tt.configured);
  $("tt-connect").textContent = tt.connected ? "Neu verbinden" : "Mit TikTok verbinden";
  $("tt-logout").classList.toggle("hidden", !tt.connected);
  // welcher Weg gerade genutzt wird
  $("tt-mode").textContent = web.connected
    ? (s.tiktok_privat ? "Videos werden direkt gepostet, aber nur für dich sichtbar („Nur ich“)." : "Videos werden direkt öffentlich gepostet – mit Sonnets Hook als Beschreibung.")
    : tt.connected ? "Videos landen als Entwurf in deinem TikTok-Postfach – posten musst du in der App." : "";
  if (document.activeElement !== $("s-tt-max")) $("s-tt-max").value = s.tiktok_max_day || 3;
  $("s-tt-auto").checked = !!s.tiktok_auto;
  $("auto-btn").innerHTML = ic("smart_toy") + `<span>${s.tiktok_auto ? "Auto an" : "Auto aus"}</span>`;
  $("auto-btn").classList.toggle("on", !!s.tiktok_auto);
  $("auto-btn").classList.toggle("on", !!s.tiktok_auto);
  $("s-tt-privat").checked = s.tiktok_privat === true;
  $("s-tt-nuryt").checked = s.nur_youtube === true;
  $("s-tt-ut").checked = s.untertitel !== false;
  if (document.activeElement !== $("s-tt-stil")) $("s-tt-stil").value = s.untertitel_stil || "marker_rot";
  $("s-tt-hook").checked = s.hook !== false;
  $("s-tt-outro").checked = s.outro !== false;
  $("s-tt-spoiler").checked = s.spoiler_intro !== false;
  $("s-tt-cover").checked = s.cover_im_video !== false;
  $("s-tt-sprecher").checked = s.sprecher_farben !== false;
  $("s-tt-duo").checked = s.zweite_sicht !== false;
  $("s-tt-zensur").checked = s.zensieren !== false;
  $("s-tt-hw").checked = s.helfer_whisper === true;
  renderLehren();
}

// was Opus bei der Endkontrolle gelernt hat (geht in künftige Prompts ein)
function renderLehren() {
  const l = state.data.lehren || [];
  $("lehren").innerHTML = l.length
    ? l.map((x, i) => `<li><span>${esc(x.text)}</span><button class="btn ghost" data-lehre="${i}" title="Vergessen" aria-label="Vergessen">${ic("close")}</button></li>`).join("")
    : `<li class="muted">Noch nichts gelernt.</li>`;
}

$("lehren").onclick = async e => {
  const b = e.target.closest("[data-lehre]");
  if (!b) return;
  if (!confirm("Diesen Hinweis vergessen?")) return;
  b.disabled = true;
  await api("/lehren/" + b.dataset.lehre, { method: "DELETE" });
  await refresh();
};

$("ttw-connect").onclick = async () => {
  const cookie = $("ttw-cookie").value.trim();
  if (!cookie) { $("ttw-cookie").focus(); return; }
  const b = $("ttw-connect");
  b.disabled = true; b.textContent = "Prüfe … (bis 1 Min.)";
  try {
    const r = await api("/tiktok/web/login", { method: "POST", body: { cookie } });
    $("ttw-cookie").value = "";
    alert("Clip-Konto verbunden" + (r.user ? " (@" + r.user + ")" : ""));
  } catch (err) {
    alert("Verbinden fehlgeschlagen: " + err.message);
  } finally {
    b.disabled = false; b.textContent = "Verbinden";
    refresh();
  }
};

// ---------- VPN (WireGuard nach Hause, nur für den TikTok-Browser) ----------
function renderVpn(v) {
  const info = $("vpn-info");
  info.classList.remove("ok", "bad");
  if (!v.configured) {
    info.textContent = "Kein VPN – der Browser geht direkt vom Server raus (Rechenzentrums-IP).";
  } else if (v.busy) {
    info.textContent = "Prüfe die Verbindung nach Hause …";
  } else if (v.ip) {
    info.textContent = `Verbunden · TikTok sieht ${v.ip}${v.endpoint ? " · über " + v.endpoint : ""}${v.checked_at ? " · geprüft " + ago(v.checked_at) : ""}`;
    info.classList.add("ok");
  } else {
    info.textContent = `Nicht erreichbar · ${v.error || "noch nicht geprüft"} – bis das klappt, wird nichts zu TikTok hochgeladen.`;
    info.classList.add("bad");
  }
  $("vpn-form").classList.toggle("hidden", !!v.configured);
  $("vpn-save").classList.toggle("hidden", !!v.configured);
  $("vpn-check").classList.toggle("hidden", !v.configured);
  $("vpn-remove").classList.toggle("hidden", !v.configured);
}

async function refreshVpn() {
  try { renderVpn(await api("/vpn")); } catch { /* nächster Durchlauf */ }
}

async function vpnAction(btn, label, fn) {
  const old = btn.textContent;
  btn.disabled = true; btn.textContent = label;
  try { renderVpn(await fn()); } catch (err) { alert(err.message); } finally { btn.disabled = false; btn.textContent = old; }
}

$("vpn-save").onclick = () => {
  const config = $("vpn-conf").value.trim();
  if (!config) { $("vpn-conf").focus(); return; }
  vpnAction($("vpn-save"), "Speichere …", async () => {
    const v = await api("/vpn", { method: "PUT", body: { config } });
    $("vpn-conf").value = "";
    return v;
  });
};
$("vpn-check").onclick = () => vpnAction($("vpn-check"), "Prüfe …", () => api("/vpn/check", { method: "POST" }));
$("vpn-remove").onclick = () => {
  if (!confirm("VPN entfernen? Der TikTok-Browser geht dann wieder direkt vom Server raus.")) return;
  vpnAction($("vpn-remove"), "…", () => api("/vpn", { method: "DELETE" }));
};

// ---------- PC-Helfer (rendert/transkribiert, solange er läuft) ----------
function renderHelfer(h) {
  const info = $("helfer-info");
  info.classList.remove("ok", "bad");
  const zahl = `${h.erledigt} erledigt${h.zurueck ? ` · ${h.zurueck}× zurück an den Server` : ""}`;
  if (h.online) {
    const arbeit = h.laeuft.length ? ` · arbeitet: ${h.laeuft.join(", ")}` : "";
    info.textContent = `Online · ${h.info || "PC"}${arbeit} · ${zahl}`;
    info.classList.add("ok");
  } else {
    const zuletzt = h.zuletzt_s != null ? ` (zuletzt vor ${Math.round(h.zuletzt_s / 60)} min)` : "";
    info.textContent = `Offline${zuletzt} – der Server rechnet selbst. ${zahl}`;
  }
  if (h.token && document.activeElement !== $("helfer-token")) $("helfer-token").value = h.token;
}

async function refreshHelfer() {
  try { renderHelfer(await api("/helfer")); } catch { /* nächster Durchlauf */ }
}

$("helfer-copy").onclick = async () => {
  const f = $("helfer-token");
  try { await navigator.clipboard.writeText(f.value); } catch { f.select(); document.execCommand("copy"); }
  $("helfer-copy").textContent = "Kopiert";
  setTimeout(() => { $("helfer-copy").textContent = "Kopieren"; }, 1500);
};
$("helfer-neu").onclick = async () => {
  if (!confirm("Neuen Schlüssel erzeugen? Der PC-Helfer braucht dann den neuen, der alte gilt nicht mehr.")) return;
  try { $("helfer-token").value = (await api("/helfer/token", { method: "POST" })).token; } catch (err) { alert(err.message); }
};

// ---------- YouTube Shorts (Browser-Modus, Cookies bleiben auf dem Server) ----------
function renderYoutube(y) {
  const info = $("yt-info");
  info.classList.remove("ok", "bad");
  if (y.connected) {
    const teile = [`Verbunden${y.user ? " (Kanal " + y.user + ")" : ""}`, `${y.heute} von ${y.max_day} heute`];
    if (y.wartend) teile.push(`${y.wartend} warten`);
    if (y.pause) teile.push("Pause: YouTube meldet Tageslimit");
    if (y.fehler) teile.push("letzter Fehler: " + y.fehler);
    info.textContent = teile.join(" · ");
    info.classList.add(y.fehler || y.pause ? "bad" : "ok");
  } else {
    info.textContent = y.fehler ? "Nicht verbunden – " + y.fehler : "Nicht verbunden – Shorts werden nicht hochgeladen.";
    if (y.fehler) info.classList.add("bad");
  }
  $("yt-form").classList.toggle("hidden", y.connected);
  $("yt-anmelden").textContent = y.connected ? "Neu anmelden" : "Bei YouTube anmelden";
  $("yt-anmelden").classList.toggle("ghost", !!y.connected);
  $("yt-logout").classList.toggle("hidden", !y.connected);
  $("yt-shot").classList.toggle("hidden", !y.screenshot);
  $("yt-auto").checked = !!y.auto;
  $("yt-privat").checked = !!y.privat;
  if (document.activeElement !== $("yt-max")) $("yt-max").value = y.max_day;
  $("yt-letzte").innerHTML = (y.letzte || []).map((p) => {
    const wann = new Date(p.at * 1000).toLocaleString("de-DE", { day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit" });
    const ziel = /^https:\/\/(youtu\.be|(www\.)?youtube\.com)\//.test(p.url || "") ? `<a href="${esc(p.url)}" target="_blank" rel="noopener">ansehen</a>` : "ohne Link";
    return `<li>${esc(wann)} · ${p.privat ? "privat" : "öffentlich"} · ${ziel}</li>`;
  }).join("");
}

async function refreshYoutube() {
  try {
    const y = await api("/youtube/web");
    ytStand = { posts: y.posts || [], wartet: y.wartet || [], hand: y.hand || {}, connected: !!y.connected, privat: !!y.privat };
    renderYoutube(y);
    if (state.data) { renderRecent(); renderHits(); }
  } catch { /* nächster Durchlauf */ }
}

async function saveYoutube() {
  try {
    renderYoutube(await api("/youtube/web/settings", { method: "POST", body: {
      auto: $("yt-auto").checked, privat: $("yt-privat").checked, max_day: Number($("yt-max").value) || 10 } }));
  } catch (err) { alert(err.message); }
}
for (const id of ["yt-auto", "yt-privat", "yt-max"]) $(id).onchange = saveYoutube;

$("yt-connect").onclick = async () => {
  const cookie = $("yt-cookie").value.trim();
  if (!cookie) { $("yt-cookie").focus(); return; }
  const b = $("yt-connect");
  b.disabled = true; b.textContent = "Prüfe … (bis 1 Min.)";
  try {
    renderYoutube(await api("/youtube/web/login", { method: "POST", body: { cookie } }));
    $("yt-cookie").value = "";
  } catch (err) {
    alert("Verbinden fehlgeschlagen: " + err.message);
    refreshYoutube();
  } finally {
    b.disabled = false; b.textContent = "Mit Cookies verbinden";
  }
};

// ---------- YouTube-Anmeldung im Browser auf dem Server (#/youtube-anmelden) ----------
// Wir zeigen nur das Bild der Seite und schicken Klicks/Tasten; Eingaben werden hier nirgends gemerkt.
const ytf = { offen: false, lauf: 0, kette: Promise.resolve(), url: "" };
$("yt-anmelden").onclick = () => go("#/youtube-anmelden");
$("ytf-fertig").onclick = () => leave();

function ytfSenden(e) {
  ytf.kette = ytf.kette.then(() => api("/youtube/web/fenster/eingabe", { method: "POST", body: e })).catch(() => {});
}

async function openYtf() {
  if (ytf.offen) return;
  ytf.offen = true;
  const lauf = ++ytf.lauf;
  $("ytf").classList.remove("hidden");
  $("ytf-info").textContent = "Starte den Browser …";
  $("ytf-info").classList.remove("ok", "bad");
  $("ytf-bild").removeAttribute("src");
  try {
    await api("/youtube/web/fenster", { method: "POST", body: {
      b: Math.round(Math.min(window.innerWidth - 24, 1100)), h: Math.round(Math.min(window.innerHeight - 300, 900)) } });
  } catch (err) {
    if (lauf !== ytf.lauf) return;
    alert("Anmelde-Fenster: " + err.message);
    ytf.offen = false;
    $("ytf").classList.add("hidden");
    return leave();
  }
  let runde = 0;
  while (ytf.offen && lauf === ytf.lauf) {
    try {
      const r = await fetch("/api/youtube/web/fenster/bild?t=" + Date.now());
      if (r.ok) {
        const url = URL.createObjectURL(await r.blob());
        $("ytf-bild").src = url;
        if (ytf.url) URL.revokeObjectURL(ytf.url);
        ytf.url = url;
      }
    } catch { /* nächste Runde */ }
    if (runde++ % 3 === 0) {
      const st = await api("/youtube/web/fenster").catch(() => null);
      if (!ytf.offen || lauf !== ytf.lauf) break;
      if (st && !st.offen) { leave(); break; } // von selbst zugegangen (Zeit abgelaufen)
      if (st) {
        const info = $("ytf-info");
        info.textContent = st.angemeldet ? "Angemeldet. Tippe auf „Fertig“, dann übernimmt der Server die Sitzung." : "Melde dich im Bild mit dem Google-Konto deines Clip-Kanals an.";
        info.classList.toggle("ok", !!st.angemeldet);
      }
    }
    await new Promise((r) => setTimeout(r, 500));
  }
}

async function closeYtf() {
  if (!ytf.offen) return;
  ytf.offen = false;
  ytf.lauf++;
  $("ytf").classList.add("hidden");
  $("ytf-text").value = "";
  $("yt-info").textContent = "Übernehme die Sitzung …";
  try { renderYoutube(await api("/youtube/web/fenster/zu", { method: "POST" })); } catch { refreshYoutube(); }
}

$("ytf-bild").onclick = (ev) => {
  const img = $("ytf-bild"), r = img.getBoundingClientRect();
  if (!img.naturalWidth || !r.width) return;
  ytfSenden({ t: "klick", x: (ev.clientX - r.left) * img.naturalWidth / r.width, y: (ev.clientY - r.top) * img.naturalHeight / r.height });
  if (window.matchMedia("(pointer: fine)").matches) $("ytf-rahmen").focus();
};
$("ytf-form").onsubmit = (ev) => {
  ev.preventDefault();
  const f = $("ytf-text");
  if (f.value) ytfSenden({ t: "text", s: f.value });
  f.value = "";
};
$("ytf").addEventListener("click", (ev) => {
  const b = ev.target.closest("[data-taste],[data-rad],[data-befehl]");
  if (!b) return;
  if (b.dataset.taste) ytfSenden({ t: "taste", k: b.dataset.taste });
  else if (b.dataset.rad) ytfSenden({ t: "rad", dy: Number(b.dataset.rad) });
  else ytfSenden({ t: b.dataset.befehl });
});
$("ytf-geheim").onchange = () => { $("ytf-text").type = $("ytf-geheim").checked ? "password" : "text"; };
// Am PC: nach einem Klick ins Bild gehen Tasten direkt an den Browser
const YTF_TASTEN = ["Enter", "Backspace", "Tab", "Escape", "Delete", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown"];
$("ytf-rahmen").addEventListener("keydown", (ev) => {
  if (ev.ctrlKey || ev.metaKey) return;
  if (ev.key === " ") ytfSenden({ t: "taste", k: "Space" });
  else if (ev.key.length === 1) ytfSenden({ t: "text", s: ev.key });
  else if (YTF_TASTEN.includes(ev.key)) ytfSenden({ t: "taste", k: ev.key });
  else return;
  ev.preventDefault();
});
$("ytf-rahmen").addEventListener("wheel", (ev) => { ev.preventDefault(); ytfSenden({ t: "rad", dy: ev.deltaY }); }, { passive: false });

$("yt-logout").onclick = async () => {
  if (!confirm("YouTube trennen? Wartende Shorts werden verworfen.")) return;
  const b = $("yt-logout");
  b.disabled = true; b.textContent = "Trenne …";
  try { renderYoutube(await api("/youtube/web/logout", { method: "POST" })); } catch (err) { alert(err.message); }
  finally { b.disabled = false; b.textContent = "Trennen"; }
};

// ---------- NVIDIA-Untertitel (gehostetes Whisper, Schlüssel bleibt auf dem Server) ----------
function renderNvidia(n) {
  const info = $("nv-info");
  info.classList.remove("ok", "bad");
  const l = n.letzte;
  const letzte = l ? ` · ${l.text} (vor ${Math.max(1, Math.round(l.vor_s / 60))} min)` : "";
  if (n.gesetzt) {
    info.textContent = n.pause_s ? `Pause wegen Anfragelimit (noch ${Math.ceil(n.pause_s / 60)} min) – solange PC-Helfer${letzte}`
      : `Eingerichtet${letzte}`;
    info.classList.add(l && !l.ok ? "bad" : "ok");
  } else {
    info.textContent = "Nicht eingerichtet – Untertitel nur über den PC-Helfer.";
  }
  $("nv-remove").classList.toggle("hidden", !n.gesetzt);
  $("nv-key").placeholder = n.gesetzt ? "gespeichert – nur zum Ändern neu eingeben" : "nvapi-…";
  if (document.activeElement !== $("nv-sprache")) $("nv-sprache").value = n.sprache || "multi";
}

async function refreshNvidia() {
  try { renderNvidia(await api("/nvidia")); } catch { /* nächster Durchlauf */ }
}

$("nv-save").onclick = async () => {
  const b = $("nv-save");
  b.disabled = true; b.textContent = "Teste …";
  try {
    renderNvidia(await api("/nvidia", { method: "POST", body: { key: $("nv-key").value.trim(), sprache: $("nv-sprache").value } }));
    $("nv-key").value = "";
  } catch (err) {
    $("nv-info").textContent = err.message;
    $("nv-info").classList.add("bad");
  } finally {
    b.disabled = false; b.textContent = "Speichern & testen";
  }
};
$("nv-remove").onclick = async () => {
  if (!confirm("NVIDIA-Schlüssel entfernen? Untertitel gibt es dann nur noch über den PC-Helfer.")) return;
  try { renderNvidia(await api("/nvidia", { method: "DELETE" })); } catch (err) { alert(err.message); }
};

// ---------- Groq-Untertitel (gehostetes Whisper, wird vor NVIDIA gefragt; Schlüssel bleibt auf dem Server) ----------
function renderGroq(n) {
  const info = $("gq-info");
  info.classList.remove("ok", "bad");
  const l = n.letzte;
  const letzte = l ? ` · ${l.text} (vor ${Math.max(1, Math.round(l.vor_s / 60))} min)` : "";
  if (n.gesetzt) {
    info.textContent = n.pause_s ? `Pause wegen Anfragelimit (noch ${Math.ceil(n.pause_s / 60)} min) – solange NVIDIA/PC-Helfer${letzte}`
      : `Eingerichtet${letzte}`;
    info.classList.add(l && !l.ok ? "bad" : "ok");
  } else {
    info.textContent = "Nicht eingerichtet.";
  }
  $("gq-remove").classList.toggle("hidden", !n.gesetzt);
  $("gq-key").placeholder = n.gesetzt ? "gespeichert – nur zum Ändern neu eingeben" : "gsk_…";
  if (document.activeElement !== $("gq-sprache")) $("gq-sprache").value = n.sprache || "multi";
}

// Streamer-Wissen: Steckbriefe je Kanal (Websuche + aus Clips gelernt)
function renderStreamer(d) {
  state.streamer = d;
  $("sw-an").checked = d.an !== false;
  const namen = Object.keys(d.streamer || {});
  $("sw-info").classList.remove("bad");
  $("sw-info").textContent = namen.length
    ? `${namen.length} Kanäle · Websuche je Kanal alle ${d.alle_tage} Tage, immer nur einer nach dem anderen`
    : "Noch nichts gesammelt – die erste Websuche startet kurz nach dem Einschalten.";
  // offene Steckbriefe beim Neuzeichnen offen lassen
  const offen = new Set([...document.querySelectorAll("#sw-liste details[open]")].map((x) => x.dataset.kanal));
  $("sw-liste").innerHTML = namen.map((k) => {
    const p = d.streamer[k];
    const f = p.fakten || [];
    const wann = p.geprueft ? "Websuche " + new Date(p.geprueft * 1000).toLocaleDateString("de-DE") : "Websuche steht an";
    return `<details class="howto" data-kanal="${esc(k)}"${offen.has(k) ? " open" : ""}>
      <summary>${esc(p.name || k)} <small>${f.length} Fakten · ${wann}</small></summary>
      ${p.bio ? `<p class="muted">Twitch-Profil: ${esc(p.bio)}</p>` : ""}
      ${p.fehler ? `<p class="muted bad">Letzte Websuche: ${esc(p.fehler)}</p>` : ""}
      <ul class="lehren">${f.length
        ? f.map((x, i) => `<li><span>${ic(x.quelle === "web" ? "public" : "movie")}${esc(x.text)}</span><button class="btn ghost" data-sw-fakt="${i}" title="Vergessen" aria-label="Vergessen">${ic("close")}</button></li>`).join("")
        : `<li class="muted">Noch keine Fakten.</li>`}</ul>
      <div class="row wrap tt-row"><button class="ghost" data-sw-neu="1">${ic("search")}Jetzt neu suchen</button></div>
    </details>`;
  }).join("");
}

async function refreshStreamer() {
  try { renderStreamer(await api("/streamer")); } catch { /* nächster Durchlauf */ }
}

$("sw-an").onchange = async () => {
  try {
    state.data = await api("/settings", { method: "PUT", body: { streamer_wissen: $("sw-an").checked } });
    await refreshStreamer();
  } catch (err) {
    $("sw-info").textContent = err.message;
    $("sw-info").classList.add("bad");
  }
};

$("sw-liste").onclick = async (e) => {
  const karte = e.target.closest("[data-kanal]");
  if (!karte) return;
  const k = encodeURIComponent(karte.dataset.kanal);
  const fakt = e.target.closest("[data-sw-fakt]");
  const neu = e.target.closest("[data-sw-neu]");
  try {
    if (fakt) {
      if (!confirm("Diesen Fakt vergessen?")) return;
      fakt.disabled = true;
      renderStreamer(await api(`/streamer/${k}/${fakt.dataset.swFakt}`, { method: "DELETE" }));
    } else if (neu) {
      neu.disabled = true;
      renderStreamer(await api(`/streamer/${k}`, { method: "POST" }));
      $("sw-info").textContent = "Websuche läuft im Hintergrund – das dauert ein, zwei Minuten.";
    }
  } catch (err) { alert(err.message); }
};

async function refreshGroq() {
  try { renderGroq(await api("/groq")); } catch { /* nächster Durchlauf */ }
}

$("gq-save").onclick = async () => {
  const b = $("gq-save");
  b.disabled = true; b.textContent = "Teste …";
  try {
    renderGroq(await api("/groq", { method: "POST", body: { key: $("gq-key").value.trim(), sprache: $("gq-sprache").value } }));
    $("gq-key").value = "";
  } catch (err) {
    $("gq-info").textContent = err.message;
    $("gq-info").classList.add("bad");
  } finally {
    b.disabled = false; b.textContent = "Speichern & testen";
  }
};
$("gq-remove").onclick = async () => {
  if (!confirm("Groq-Schlüssel entfernen?")) return;
  try { renderGroq(await api("/groq", { method: "DELETE" })); } catch (err) { alert(err.message); }
};

$("ttw-logout").onclick = async () => {
  if (!confirm("Clip-Konto trennen? Die Sitzung auf dem Server wird gelöscht.")) return;
  await api("/tiktok/web/logout", { method: "POST" }).catch(() => {});
  refresh();
};

$("tt-logout").onclick = async () => {
  if (!confirm("TikTok-Verbindung trennen?")) return;
  await api("/tiktok/logout", { method: "POST" }).catch(() => {});
  refresh();
};

// Rückmeldung nach dem Verbinden (…/?tiktok=ok oder Fehlertext)
(function tiktokReturn() {
  const msg = new URLSearchParams(location.search).get("tiktok");
  if (msg === null) return;
  history.replaceState(null, "", "/#/einstellungen");
  if (msg === "ok") alert("TikTok ist verbunden");
  else alert("TikTok: " + msg);
})();

// Modellname für die Spaltenbeschriftung ("haiku" → "Haiku").
function modelLabel(i, fallback) {
  const m = String((state.data.models || [])[i] || fallback);
  return m.charAt(0).toUpperCase() + m.slice(1);
}

function verdictCell(v, label, skipped) {
  const cap = `<small>${esc(label)}</small>`;
  if (!v) return `<span class="v skip" title="${esc(skipped || "")}">${ic("remove")}${cap}</span>`;
  return `<span class="v ${v.interessant ? "yes" : "no"}" title="${esc(v.grund)}">${ic(v.interessant ? "check" : "close")}${cap}</span>`;
}

// Knopf „Zu YouTube“ am Treffer (unabhängig von TikTok) samt Zeile, wie weit es ist
function ytLage(id) {
  const sid = String(id).replace(/[^A-Za-z0-9_-]/g, "");
  const post = ytStand.posts.find((p) => p.id === sid);
  if (post) return { art: "fertig", post };
  if (ytStand.wartet.includes(sid)) return { art: "wartet" };
  const h = (ytStand.hand || {})[sid];
  if (h) return { art: h.status === "fehler" ? "fehler" : "rendert", detail: h.detail || "" };
  return { art: "" };
}
const ytKey = (id) => { const l = ytLage(id); return l.art + (l.detail || ""); };
function ytHit(id) {
  const l = ytLage(id);
  const knopf = (text, titel) => `<button class="yt-go" data-yt="${esc(id)}" title="${esc(titel)}">${text}</button>`;
  const sicht = ytStand.privat ? "privat" : "öffentlich";
  if (l.art === "fertig") {
    const link = /^https:\/\/(youtu\.be|(www\.)?youtube\.com)\//.test(l.post.url || "") ? ` · <a href="${esc(l.post.url)}" target="_blank" rel="noopener">ansehen</a>` : "";
    return { zeile: `<div class="tt gepostet"><b>YouTube: hochgeladen${l.post.privat ? " (privat)" : ""}</b>${link}</div>`, knopf: "" };
  }
  if (l.art === "wartet") return { zeile: `<div class="tt wartet"><b>YouTube: wartet auf Upload</b></div>`, knopf: "" };
  if (l.art === "rendert") return { zeile: `<div class="tt schneidet"><b>YouTube: wird vorbereitet</b> ${esc(l.detail)}</div>`, knopf: "" };
  if (!ytStand.connected) return { zeile: "", knopf: "" };
  if (l.art === "fehler") return { zeile: `<div class="tt fehler"><b>YouTube: Fehler</b> ${esc(l.detail)}</div>`, knopf: knopf(ic("refresh") + "YouTube nochmal", "Nochmal als Short hochladen") };
  return { zeile: "", knopf: knopf(ic("smart_display") + "Zu YouTube", `Als Short auf YouTube hochladen (${sicht}), ohne TikTok`) };
}

// Stand von YouTube (Daten aus /api/youtube/web, IDs wie auf dem Server gesäubert)
let ytStand = { posts: [], wartet: [], hand: {}, connected: false, privat: false };
// Reiter „Gepostet“: TikTok-Posts (`posted`) und YouTube-Uploads zusammen, je Clip eine Zeile mit „wo“
function renderPosted() {
  const tt = state.data.posted || [];
  const titel = (id) => {
    const h = (state.data.hits || []).find((x) => x.clip.id === id) || (state.data.recent || []).find((x) => x.clip.id === id);
    return h ? { title: h.clip.title, channel: h.clip.broadcaster_name } : { title: "Clip " + id, channel: "" };
  };
  const sauber = (id) => String(id || "").replace(/[^A-Za-z0-9_-]/g, "");
  const zeilen = tt.map((p) => ({ id: p.id, title: p.title, channel: p.channel, at: p.at, tt: p, yt: (ytStand.posts || []).find((y) => y.id === sauber(p.id)) }));
  // nur auf YouTube (Knopf „Zu YouTube“ ohne TikTok)
  (ytStand.posts || []).filter((y) => !tt.some((p) => sauber(p.id) === y.id))
    .forEach((y) => zeilen.push({ id: y.id, ...titel(y.id), at: y.at, tt: null, yt: y }));
  zeilen.sort((a, b) => (b.at || 0) - (a.at || 0));
  $("posted-count").textContent = zeilen.length ? String(zeilen.length) : "";
  $("posted-empty").classList.toggle("hidden", zeilen.length > 0);
  $("posted").innerHTML = zeilen.map((z) => {
    const ytLink = z.yt && /^https:\/\/(youtu\.be|(www\.)?youtube\.com)\//.test(z.yt.url || "");
    const ytText = ic("smart_display") + "YouTube" + (z.yt && z.yt.privat ? " (privat)" : "");
    const wartet = !z.yt && (ytStand.wartet || []).includes(sauber(z.id));
    const wo = [
      z.tt && z.yt ? `<span class="beide">${ic("check")}auf beiden</span>` : `<span>${z.tt ? "nur TikTok" : "nur YouTube"}</span>`,
      z.tt ? `<span class="tt-da">${ic("music_note")}TikTok${z.tt.status === "gepostet_privat" ? " (Nur ich)" : ""}</span>` : "",
      z.yt ? (ytLink ? `<a class="yt-da" href="${esc(z.yt.url)}" target="_blank" rel="noopener">${ytText}${ic("open_in_new")}</a>` : `<span class="yt-da">${ytText}</span>`) : "",
      wartet ? `<span class="fehlt">YouTube: wartet auf Upload</span>` : "",
    ].join("");
    // Knopf für die Plattform, auf der der Clip noch fehlt
    let nach = "";
    if (z.tt && !z.yt && !wartet) {
      const l = ytLage(z.id);
      if (l.art === "rendert") nach = `<span class="fehlt">YouTube: wird vorbereitet ${esc(l.detail)}</span>`;
      else if (ytStand.connected) nach = (l.art === "fehler" ? `<span class="fehlt">YouTube: Fehler – ${esc(l.detail)}</span>` : "")
        + `<button class="yt-go" data-yt="${esc(z.id)}" title="Diesen Clip auch als Short auf YouTube hochladen (${ytStand.privat ? "privat" : "öffentlich"})">${l.art === "fehler" ? ic("refresh") + "YouTube nochmal" : ic("smart_display") + "Auch zu YouTube"}</button>`;
    } else if (!z.tt && z.yt) {
      const h = (state.data.hits || []).find((x) => sauber(x.clip.id) === z.id);
      const st = h && h.tiktok ? h.tiktok.status : "";
      if (h && (!st || st === "fehler" || st === "abgelehnt" || st === "youtube")) nach = `<button class="tt-go" data-tt="${esc(h.clip.id)}" data-sofort="1" title="Diesen Clip als Nächstes auch auf TikTok posten (ohne Endkontrolle)">${ic("music_note")}Auch zu TikTok</button>`;
      else if (h) nach = `<span class="fehlt">TikTok: ${esc(TT_LABEL[st] || st)}</span>`;
    }
    const info = [z.channel, z.tt ? (TT_LABEL[z.tt.status] || z.tt.status) : "", z.tt ? z.tt.detail : ""].filter(Boolean).map(esc).join(" · ");
    return `<div class="item posted">
      <div><b>${esc(z.title)}</b>
        ${info ? `<div class="reason">${info}</div>` : ""}<div class="wo">${wo}${nach}</div></div>
      <span class="when">${ago(z.at)}</span>
    </div>`;
  }).join("");
}

// ---------- Statistik (Aufrufe je Video, Hinweise der Plattformen) ----------
let statZeit = 0, statLaeuft = false;
const zahlDe = (n) => Number(n || 0).toLocaleString("de-DE");
async function refreshStatistik(sofort) {
  if (!sofort && Date.now() - statZeit < (statLaeuft ? 5000 : 60000)) return;
  statZeit = Date.now();
  try { renderStatistik(await api("/statistik")); } catch { /* nächster Durchlauf */ }
}

function renderStatistik(d) {
  statLaeuft = !!d.laeuft;
  const tage = d.tage || [];
  const seiten = [["tiktok", "TikTok", "music_note", "stat-tt"], ["youtube", "YouTube", "smart_display", "stat-yt"]];
  const heute = tage[tage.length - 1], davor = tage[tage.length - 2];
  let warn = "", info = [];
  $("stat-zahlen").innerHTML = seiten.map(([k, name, icon]) => {
    const s = d[k] || {}, v = s.videos || [];
    if (!d.verbunden[k] && !v.length) return `<div class="stat-zahl aus"><span>${ic(icon)}${name}</span><b>–</b><small>nicht verbunden</small></div>`;
    const sum = v.reduce((a, x) => a + (x.views || 0), 0);
    const plus = heute && davor && heute[k] != null && davor[k] != null ? heute[k] - davor[k] : null;
    return `<div class="stat-zahl"><span>${ic(icon)}${name}</span><b>${s.stand ? zahlDe(sum) : "–"}</b>
      <small>${s.stand ? `${v.length} Videos${plus != null && plus >= 0 ? ` · +${zahlDe(plus)} seit dem Vortag` : ""}` : "noch nicht gelesen"}</small></div>`;
  }).join("");
  seiten.forEach(([k, name, , box]) => {
    const s = d[k] || {}, v = s.videos || [];
    if (s.konto) warn += `<div class="stat-hinweis">${ic("warning")}<span><b>${name}-Konto:</b> ${esc(s.konto)}</span></div>`;
    v.filter((x) => x.hinweis).forEach((x) => {
      warn += `<div class="stat-hinweis">${ic("warning")}<span><b>${name}:</b> „${esc(x.text || x.id)}“ – ${esc(x.hinweis)}</span></div>`;
    });
    if (s.fehler) info.push(`${name}: ${s.fehler}`);
    else if (s.stand) info.push(`${name}: Stand ${ago(s.stand)}`);
    $(box).classList.toggle("hidden", !v.length);
    $(box).querySelector(".list").innerHTML = v.map((x) => {
      const link = /^https:\/\/(www\.tiktok\.com|youtu\.be)\//.test(x.url || "");
      const titel = esc(x.text || "Video " + x.id);
      return `<div class="item posted">
        <div>${link ? `<a href="${esc(x.url)}" target="_blank" rel="noopener">${titel}</a>` : `<b>${titel}</b>`}
          ${x.hinweis ? `<div class="reason warn">${ic("warning")}${esc(x.hinweis)}</div>` : ""}</div>
        <span class="when stat-werte"><span title="Aufrufe">${ic("visibility")}${zahlDe(x.views)}</span>${x.likes ? `<span title="Likes">${ic("favorite-fill")}${zahlDe(x.likes)}</span>` : ""}${x.kommentare ? `<span title="Kommentare">${ic("chat_bubble-fill")}${zahlDe(x.kommentare)}</span>` : ""}${x.at ? `<span>${ago(x.at)}</span>` : ""}</span>
      </div>`;
    }).join("");
  });
  const gelesen = seiten.some(([k]) => (d[k] || {}).stand);
  $("stat-warn").innerHTML = warn || (gelesen ? `<div class="stat-hinweis gut">${ic("check_circle")}<span>Keine Hinweise oder Sperren an den Videos gefunden.</span></div>` : "");
  $("stat-info").textContent = d.laeuft ? "Liest gerade die Zahlen aus dem Studio …" : info.join(" · ") || "Die Zahlen werden alle 6 Stunden aus TikTok Studio und YouTube Studio gelesen.";
  $("stat-neu").disabled = !!d.laeuft || !(d.verbunden.tiktok || d.verbunden.youtube);
}

$("stat-neu").onclick = async () => {
  $("stat-neu").disabled = true;
  try { await api("/statistik", { method: "POST" }); } catch { /* Anzeige folgt */ }
  statLaeuft = true;
  $("stat-info").textContent = "Liest gerade die Zahlen aus dem Studio …";
  setTimeout(() => refreshStatistik(true), 1500);
};

function renderRecent() {
  renderPosted();
  const list = state.data.recent || [];
  const m1 = modelLabel(0, "haiku"), m2 = modelLabel(1, "sonnet");
  $("recent").innerHTML = list.length ? list.map((e) => {
    const c = e.clip, last = e.stage2 || e.stage1 || {};
    const grund = e.doppelt_von ? `Doppelt – gleiche Szene wie der Treffer „${e.doppelt_von.title}“` : last.grund;
    return `<div class="item">
      ${verdictCell(e.stage1, m1)}${verdictCell(e.stage2, m2, e.doppelt_von ? "nicht geprüft – gleiche Szene wie ein Treffer" : "nicht geprüft – Vorfilter sagte Nein")}
      <div><a href="${esc(safeUrl(c.url))}" target="_blank" rel="noopener">${esc(c.title)}</a>
        <div class="reason">${esc(c.broadcaster_name)} · ${fmtViews(c.view_count)} Views · ${esc(grund)}</div></div>
      <span class="when">${e.tiktok && TT_LABEL[e.tiktok.status] ? `<span class="chip">${ttIcon(e.tiktok.status)}${esc(TT_LABEL[e.tiktok.status])}</span>` : ""}${ago(e.checked_at)}</span>
    </div>`;
  }).join("") : `<p class="muted">Noch nichts bewertet.</p>`;
}

// ---------- Einstellungen ----------
function fillSettings() {
  const s = state.data.settings;
  $("s-channels").value = s.channels.join("\n");
  $("s-interval").value = Math.round(s.interval_s / 60);
  $("s-backfill").value = s.backfill_h;
  $("s-parallel").value = s.parallel || 10;
  $("s-criteria").value = s.criteria;
  $("s-thumb").checked = s.thumbnail;
  $("s-enabled").checked = s.enabled;
  const [m1, m2] = state.data.models || [];
  $("s-models").textContent = `Vorfilter: ${m1} · Prüfung: ${m2} · bisher ${state.data.seen} Clips gesehen (8 Tage)`;
}
$("settings").oninput = () => { state.settingsDirty = true; };
// TikTok-Einstellungen speichern sofort
["s-tt-auto", "s-tt-nuryt", "s-tt-max", "s-tt-privat", "s-tt-ut", "s-tt-hook", "s-tt-outro", "s-tt-spoiler", "s-tt-duo", "s-tt-zensur", "s-tt-hw", "s-tt-stil"].forEach((id) => {
  $(id).onchange = async () => {
    try {
      state.data = await api("/settings", { method: "PUT", body: {
        tiktok_auto: $("s-tt-auto").checked,
        tiktok_max_day: Math.min(500, Math.max(1, Number($("s-tt-max").value) || 3)),
        tiktok_privat: $("s-tt-privat").checked,
        nur_youtube: $("s-tt-nuryt").checked,
        untertitel: $("s-tt-ut").checked,
        untertitel_stil: $("s-tt-stil").value,
        outro: $("s-tt-outro").checked,
        spoiler_intro: $("s-tt-spoiler").checked,
        cover_im_video: $("s-tt-cover").checked,
        sprecher_farben: $("s-tt-sprecher").checked,
        zweite_sicht: $("s-tt-duo").checked,
        hook: $("s-tt-hook").checked,
        zensieren: $("s-tt-zensur").checked,
        helfer_whisper: $("s-tt-hw").checked,
      } });
      $("tt-msg").textContent = "Gespeichert";
      setTimeout(() => ($("tt-msg").textContent = ""), 2500);
      renderTikTok();
    } catch (err) { $("tt-msg").textContent = err.message; }
  };
});

$("settings").onsubmit = async (e) => {
  e.preventDefault();
  try {
    state.data = await api("/settings", { method: "PUT", body: {
      channels: $("s-channels").value.split(/[\n,]+/).map((s) => s.trim()).filter(Boolean),
      interval_s: Math.max(1, Number($("s-interval").value) || 5) * 60,
      backfill_h: Math.max(0, Number($("s-backfill").value) || 0),
      parallel: Math.min(20, Math.max(1, Number($("s-parallel").value) || 10)),
      criteria: $("s-criteria").value,
      thumbnail: $("s-thumb").checked,
      enabled: $("s-enabled").checked,
    } });
    state.settingsDirty = false;
    fillSettings();
    $("s-msg").textContent = "Gespeichert";
    setTimeout(() => ($("s-msg").textContent = ""), 2500);
    refresh();
  } catch (err) { $("s-msg").textContent = err.message; }
};

$("poll").onclick = async () => { await api("/poll", { method: "POST" }).catch(() => {}); setTimeout(refresh, 600); };

// ---------- Tabs & Adresse ----------
// Jede Seite und jedes Popup hat eine eigene Adresse (#/treffer, #/verlauf, #/einstellungen,
// #/vorschau/<id>, #/claude) – Link teilen/neu laden öffnet dasselbe, Zurück schließt Popups.
const TABS = { treffer: "hits", gepostet: "posted", abgelehnt: "rejected", verlauf: "recent", einstellungen: "settings" };
const TAB_SLUG = Object.fromEntries(Object.entries(TABS).map(([k, v]) => [v, k]));
state.tab = "hits";

function setTab(tab) {
  state.tab = tab;
  document.querySelectorAll(".tabs button").forEach((x) => x.classList.toggle("active", x.dataset.tab === tab));
  document.querySelectorAll(".tab").forEach((t) => t.classList.toggle("hidden", t.id !== "tab-" + tab));
}

// Neue Adresse merken (eigener Verlaufseintrag) und anwenden
function go(hash) {
  if (location.hash !== hash) history.pushState({ app: 1 }, "", hash);
  route();
}

// Popup schließen: zurück, wenn wir den Eintrag selbst angelegt haben, sonst Adresse auf die Seite setzen
function leave() {
  if (history.state && history.state.app) return history.back();
  history.replaceState(null, "", "#/" + TAB_SLUG[state.tab]);
  route();
}

function route() {
  if ($("app").classList.contains("hidden")) return;
  const [, page = "", arg = ""] = location.hash.split("/");
  let id = "";
  try { id = decodeURIComponent(arg); } catch {}
  if (TABS[page]) setTab(TABS[page]);
  // Vorschau
  if (page === "vorschau" && id) {
    if (!state.data) return; // kommt nach dem ersten Laden nochmal
    if (!(state.data.hits || []).some((x) => x.clip.id === id)) {
      history.replaceState(null, "", "#/treffer");
      return route();
    }
    if (pvId !== id) openPreview(id);
  } else if (pvId) closePreview();
  // Claude-Anmeldung
  const loginOpen = !$("login").classList.contains("hidden");
  if (page === "claude") { if (!loginOpen) openLogin(); }
  else if (loginOpen) hideLogin();
  // YouTube-Anmeldung (Browser auf dem Server)
  if (page === "youtube-anmelden") openYtf();
  else closeYtf();
  // unbekannte/leere Adresse → aktuelle Seite eintragen (ohne neuen Verlaufseintrag)
  if (!TABS[page] && page !== "vorschau" && page !== "claude" && page !== "youtube-anmelden") history.replaceState(null, "", "#/" + TAB_SLUG[state.tab]);
}

document.querySelectorAll(".tabs button").forEach((b) => {
  b.onclick = () => go("#/" + TAB_SLUG[b.dataset.tab]);
});
window.addEventListener("popstate", route);

// Als App installieren (PWA): Service Worker anmelden, Knopf nur zeigen, wenn der Browser es anbietet
if ("serviceWorker" in navigator) navigator.serviceWorker.register("/sw.js").catch(() => {});
let pwaFrage = null;
const pwaAlsApp = () => matchMedia("(display-mode: standalone)").matches || navigator.standalone === true;
if (pwaAlsApp()) $("pwa-card").classList.add("hidden");
window.addEventListener("beforeinstallprompt", (e) => {
  e.preventDefault();
  pwaFrage = e;
  $("pwa-install").classList.remove("hidden");
  $("pwa-info").textContent = "Die Seite lässt sich als App installieren – sie liegt dann auf dem Startbildschirm und öffnet sich ohne Browser-Leiste.";
});
$("pwa-install").onclick = async () => {
  if (!pwaFrage) return;
  pwaFrage.prompt();
  await pwaFrage.userChoice.catch(() => null);
  pwaFrage = null;
  $("pwa-install").classList.add("hidden");
};
window.addEventListener("appinstalled", () => {
  $("pwa-install").classList.add("hidden");
  $("pwa-info").textContent = "Installiert.";
});

boot();
