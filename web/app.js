// hype-tiktok – Oberfläche (Vanilla JS, kein Build)
const $ = (id) => document.getElementById(id);
const state = { data: null, claude: null, loginTimer: null, settingsDirty: false };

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
  $("claude-btn").textContent = c.loggedIn ? "Claude ✓" : "Claude anmelden";
  $("claude-btn").title = c.loggedIn ? (c.email || "angemeldet") : "";
  $("acc-info").textContent = c.loggedIn
    ? `Angemeldet${c.email ? " als " + c.email : ""}${c.subscriptionType ? " · Abo: " + c.subscriptionType : ""}${c.tokenLogin ? " · per Token" : ""}`
    : "Nicht angemeldet.";
  $("logout").classList.toggle("hidden", !c.loggedIn);
  renderWarn();
}

$("claude-btn").onclick = () => openLogin();
$("login-close").onclick = () => { clearInterval(state.loginTimer); $("login").classList.add("hidden"); };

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
      if (state.claude.loggedIn) { $("login").classList.add("hidden"); refresh(); }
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
    if (state.claude.loggedIn) $("login").classList.add("hidden");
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
  if (!state.settingsDirty) fillSettings();
}

function renderStatus() {
  const d = state.data, rt = d.runtime || {};
  let dot = "on", text;
  if (rt.running) { dot = "busy"; text = rt.phase || "prüft…"; }
  else if (!d.settings.enabled) { dot = ""; text = "Pausiert"; }
  else if (!d.settings.channels.length) { dot = ""; text = "Keine Kanäle eingetragen"; }
  else {
    text = `${d.settings.channels.length} Kanal${d.settings.channels.length === 1 ? "" : "e"}`;
    if (d.last_poll) text += ` · zuletzt ${ago(d.last_poll)}`;
    if (rt.next_poll) text += ` · nächste Prüfung in ${Math.max(0, Math.round((rt.next_poll * 1000 - Date.now()) / 60000))} Min.`;
  }
  if (d.last_error && !rt.running) dot = "bad";
  $("status").innerHTML = `<span class="dot ${dot}"></span>${esc(text)}`;
  $("poll").disabled = !!rt.running;
}

function renderWarn() {
  const d = state.data; if (!d) return;
  const msgs = [];
  if (!d.twitch_configured) msgs.push("Twitch ist nicht eingerichtet: TWITCH_CLIENT_ID und TWITCH_CLIENT_SECRET in der docker-compose setzen (App auf dev.twitch.tv/console anlegen).");
  if (state.claude && !state.claude.loggedIn) msgs.push("Claude ist nicht angemeldet – oben rechts auf „Claude anmelden“.");
  else if (d.last_error) msgs.push("Letzte Prüfung: " + d.last_error);
  $("warn").innerHTML = msgs.map(esc).join("<br>");
  $("warn").classList.toggle("hidden", !msgs.length);
}

function renderHits() {
  const hits = state.data.hits || [];
  $("hit-count").textContent = hits.length ? String(hits.length) : "";
  $("hits-empty").classList.toggle("hidden", hits.length > 0);
  const tt = state.data.tiktok || {};
  const key = hits.map((h) => h.clip.id + ":" + (h.tiktok ? h.tiktok.status + h.tiktok.detail : "")).join(",") + (tt.connected ? "+" : "-");
  if ($("hits").dataset.key === key) return; // nichts Neues → nicht neu zeichnen (Bilder flackern sonst)
  $("hits").dataset.key = key;
  $("hits").innerHTML = hits.map((h) => {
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
        <div class="why">${esc(v2.grund)}${v2.gesehen ? ` <span class="seen" title="Das hat Sonnet vom Clip gesehen">👁 ${esc(v2.gesehen)}</span>` : ""}</div>
        ${v2.tiktok_idee ? `<div class="idea">💡 ${esc(v2.tiktok_idee)}</div>` : ""}
        ${cutLine(v2.schnitt)}
        ${bildLine(v2.bild)}
        ${v1.grund ? `<div class="pre"><span>Vorfilter</span> ${esc(v1.grund)}</div>` : ""}
        ${ttLine(h)}
        <div class="foot">
          ${ttButton(h)}
          <button class="ghost" data-pv="${esc(c.id)}">📱 Vorschau</button>
          <button class="ghost danger icon" data-del="${esc(c.id)}" title="Entfernen" aria-label="Entfernen">🗑</button>
        </div>
      </div>
    </article>`;
  }).join("");
}

const TT_LABEL = { wartet: "⏳ wartet", laedt: "⬇️ lädt Clip", schneidet: "✂️ schneidet", hochladen: "⬆️ lädt hoch",
  im_postfach: "✅ im TikTok-Postfach", hochgeladen: "✅ hochgeladen", gepostet: "✅ gepostet",
  gepostet_privat: "🔒 gepostet (Nur ich)", fehler: "⚠️ Fehler" };

// eigener Schnitt aus dem Stream: der wird statt des Clips gepostet
function cutLine(c) {
  if (!c || !/^\d+$/.test(c.video_id || "")) return "";
  const len = Math.round(c.end_s - c.start_s), t = Math.floor(c.start_s);
  const ts = `${Math.floor(t / 3600)}h${Math.floor((t % 3600) / 60)}m${t % 60}s`;
  return `<div class="cut">✂ Gepostet wird ein eigener Schnitt aus dem Stream (${Math.floor(len / 60)}:${String(len % 60).padStart(2, "0")}) ·
    <a href="https://www.twitch.tv/videos/${c.video_id}?t=${ts}" target="_blank" rel="noopener">im VOD ansehen</a></div>`;
}

// Sonnets Bildaufteilung fürs Hochformat
const LAYOUT = { ganz: "Ganzes Bild", zoom: "Zoom", geteilt: "Facecam oben, Spiel unten" };
function bildName(b) {
  if (!b) return "Ganzes Bild (Standard)";
  return (LAYOUT[b.layout] || b.layout) + (b.layout === "zoom" ? ` ${Number(b.zoom).toFixed(1)}×` : "");
}
function bildLine(b) {
  if (!b) return "";
  return `<div class="cut">🎬 ${esc(bildName(b))}${b.plan ? " – " + esc(b.plan) : ""}</div>`;
}

// ---------- Video-Vorschau (ganzes Video, wie es gepostet würde) ----------
let pvId = null, pvTimer = null;
const VSTATUS = { wartet: "wartet …", laedt: "wird geladen …", schneidet: "wird ins Hochformat gebracht …" };

function stopVideo() {
  clearTimeout(pvTimer);
  const v = $("pv-video");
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
  v.src = `/api/hits/${encodeURIComponent(id)}/preview.mp4?t=${Date.now()}`;
  v.classList.remove("hidden");
  document.querySelector("#pv .phone").classList.add("playing");
  v.play().catch(() => {});
  $("pv-play").classList.add("hidden");
  $("pv-hint").classList.add("hidden");
  $("pv-vstatus").textContent = "Genau dieses Video würde gepostet (Schnitt, Hochformat, Text, Ton).";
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
    $("pv-play").textContent = "▶ Nochmal versuchen";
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
  $("pv-play").textContent = "▶ Ganzes Video ansehen";
  $("pv-vstatus").textContent = "";
  // schon fertig oder läuft schon? Dann Status übernehmen
  pollVideo(id, false);
  const b = (h.stage2 || {}).bild, tt = state.data.tiktok || {}, web = tt.web || {};
  $("pv-load").textContent = "Vorschau wird erstellt …";
  $("pv-load").classList.remove("hidden");
  $("pv-img").classList.add("hidden");
  $("pv-img").onload = () => { $("pv-load").classList.add("hidden"); $("pv-img").classList.remove("hidden"); };
  $("pv-img").onerror = () => { $("pv-load").textContent = "Keine Vorschau möglich (kein Bild vom Clip)."; };
  $("pv-img").src = `/api/hits/${encodeURIComponent(id)}/preview?t=${Date.now()}`;
  $("pv-user").textContent = "@" + (web.user || "dein-clip-konto");
  const p = h.post || {};
  $("pv-text").textContent = web.connected
    ? `${p.text || ""} ${(p.tags || []).map((t) => "#" + t).join(" ")}`
    : "(Ohne Browser-Modus kommt das Video als Entwurf ins Postfach – die Beschreibung schreibst du dann in der App.)";
  $("pv-plan").innerHTML = `<b>${esc(bildName(b))}</b>${b && b.plan ? "<br>" + esc(b.plan) : ""}${b && b.text ? `<br>Text im Video: „${esc(b.text.replace(/\n/g, " "))}“` : ""}`;
  $("pv").classList.remove("hidden");
}
$("pv-close").onclick = closePreview;
$("pv").onclick = (e) => { if (e.target.id === "pv") closePreview(); };
document.addEventListener("keydown", (e) => { if (e.key === "Escape" && pvId) closePreview(); });

function ttLine(h) {
  const j = h.tiktok;
  if (!j) return "";
  return `<div class="tt ${esc(j.status)}"><b>TikTok: ${esc(TT_LABEL[j.status] || j.status)}</b> ${esc(j.detail)}</div>`;
}

function ttButton(h) {
  const tt = state.data.tiktok || {};
  if (!tt.ready) return "";
  const j = h.tiktok;
  if (j && ["wartet", "laedt", "schneidet", "hochladen"].includes(j.status)) return "";
  const label = j ? (j.status === "fehler" ? "↻ Nochmal" : "⬆ Erneut posten") : "⬆ Zu TikTok";
  return `<button class="tt-go" data-tt="${esc(h.clip.id)}" title="Zu TikTok hochladen">${label}</button>`;
}

$("hits").onclick = async (e) => {
  const btn = e.target.closest("[data-pv],[data-tt],[data-del]");
  if (!btn) return;
  const d = btn.dataset;
  if (d.pv) return openPreview(d.pv);
  if (d.tt) {
    btn.disabled = true;
    try { await api(`/hits/${encodeURIComponent(d.tt)}/tiktok`, { method: "POST" }); }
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
    ? `Clip-Konto verbunden ✓${web.user ? " · @" + web.user : ""} · ${tt.uploads_24h || 0} Uploads in den letzten 24 h`
    : "Verbinde dein Clip-Konto: Der Server postet dann selbst über tiktok.com (inoffiziell – TikTok kann das Konto sperren, darum ein eigenes Konto nehmen).";
  $("ttw-form").classList.toggle("hidden", !!web.connected);
  $("ttw-connect").classList.toggle("hidden", !!web.connected);
  $("ttw-logout").classList.toggle("hidden", !web.connected);
  $("ttw-shot").classList.toggle("hidden", !web.screenshot);
  // offizielle API
  let info;
  if (!tt.configured) info = "Nicht eingerichtet (TIKTOK_CLIENT_KEY / TIKTOK_CLIENT_SECRET, Redirect-URI: " + location.origin + "/api/tiktok/callback).";
  else if (tt.connected) info = `Verbunden ✓ · ${tt.uploads_24h || 0} von 5 Entwürfen in den letzten 24 h genutzt`;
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
  $("s-tt-privat").checked = s.tiktok_privat !== false;
}

$("ttw-connect").onclick = async () => {
  const cookie = $("ttw-cookie").value.trim();
  if (!cookie) { $("ttw-cookie").focus(); return; }
  const b = $("ttw-connect");
  b.disabled = true; b.textContent = "Prüfe … (bis 1 Min.)";
  try {
    const r = await api("/tiktok/web/login", { method: "POST", body: { cookie } });
    $("ttw-cookie").value = "";
    alert("Clip-Konto verbunden ✓" + (r.user ? " (@" + r.user + ")" : ""));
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
    info.textContent = `Verbunden ✓ · TikTok sieht ${v.ip}${v.endpoint ? " · über " + v.endpoint : ""}${v.checked_at ? " · geprüft " + ago(v.checked_at) : ""}`;
    info.classList.add("ok");
  } else {
    info.textContent = `Nicht erreichbar ✗ · ${v.error || "noch nicht geprüft"} – bis das klappt, wird nichts zu TikTok hochgeladen.`;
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
  history.replaceState(null, "", "/");
  if (msg === "ok") alert("TikTok ist verbunden ✓");
  else alert("TikTok: " + msg);
})();

// Modellname für die Spaltenbeschriftung ("haiku" → "Haiku").
function modelLabel(i, fallback) {
  const m = String((state.data.models || [])[i] || fallback);
  return m.charAt(0).toUpperCase() + m.slice(1);
}

function verdictCell(v, label, skipped) {
  const cap = `<small>${esc(label)}</small>`;
  if (!v) return `<span class="v skip" title="${skipped ? "nicht geprüft – Vorfilter sagte Nein" : ""}">·${cap}</span>`;
  return `<span class="v ${v.interessant ? "yes" : "no"}" title="${esc(v.grund)}">${v.interessant ? "✓" : "✗"}${cap}</span>`;
}

function renderRecent() {
  const posted = state.data.posted || [];
  $("posted-box").classList.toggle("hidden", !posted.length);
  $("posted").innerHTML = posted.map((p) => `<div class="item posted">
      <div><b>${esc(p.title)}</b>
        <div class="reason">${esc(p.channel)} · ${esc(TT_LABEL[p.status] || p.status)} · ${esc(p.detail)}</div></div>
      <span class="when">${ago(p.at)}</span>
    </div>`).join("");
  const list = state.data.recent || [];
  const m1 = modelLabel(0, "haiku"), m2 = modelLabel(1, "sonnet");
  $("recent").innerHTML = list.length ? list.map((e) => {
    const c = e.clip, last = e.stage2 || e.stage1 || {};
    return `<div class="item">
      ${verdictCell(e.stage1, m1)}${verdictCell(e.stage2, m2, true)}
      <div><a href="${esc(safeUrl(c.url))}" target="_blank" rel="noopener">${esc(c.title)}</a>
        <div class="reason">${esc(c.broadcaster_name)} · ${fmtViews(c.view_count)} Views · ${esc(last.grund)}</div></div>
      <span class="when">${e.tiktok && TT_LABEL[e.tiktok.status] ? `<span class="chip">${esc(TT_LABEL[e.tiktok.status])}</span>` : ""}${ago(e.checked_at)}</span>
    </div>`;
  }).join("") : `<p class="muted">Noch nichts bewertet.</p>`;
}

// ---------- Einstellungen ----------
function fillSettings() {
  const s = state.data.settings;
  $("s-channels").value = s.channels.join("\n");
  $("s-interval").value = Math.round(s.interval_s / 60);
  $("s-backfill").value = s.backfill_h;
  $("s-criteria").value = s.criteria;
  $("s-thumb").checked = s.thumbnail;
  $("s-enabled").checked = s.enabled;
  const [m1, m2] = state.data.models || [];
  $("s-models").textContent = `Vorfilter: ${m1} · Prüfung: ${m2} · bisher ${state.data.seen} Clips gesehen (8 Tage)`;
}
$("settings").oninput = () => { state.settingsDirty = true; };
// TikTok-Einstellungen speichern sofort
["s-tt-auto", "s-tt-max", "s-tt-privat"].forEach((id) => {
  $(id).onchange = async () => {
    try {
      state.data = await api("/settings", { method: "PUT", body: {
        tiktok_auto: $("s-tt-auto").checked,
        tiktok_max_day: Math.min(10, Math.max(1, Number($("s-tt-max").value) || 3)),
        tiktok_privat: $("s-tt-privat").checked,
      } });
      $("tt-msg").textContent = "Gespeichert ✓";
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
      criteria: $("s-criteria").value,
      thumbnail: $("s-thumb").checked,
      enabled: $("s-enabled").checked,
    } });
    state.settingsDirty = false;
    fillSettings();
    $("s-msg").textContent = "Gespeichert ✓";
    setTimeout(() => ($("s-msg").textContent = ""), 2500);
    refresh();
  } catch (err) { $("s-msg").textContent = err.message; }
};

$("poll").onclick = async () => { await api("/poll", { method: "POST" }).catch(() => {}); setTimeout(refresh, 600); };

// ---------- Tabs ----------
document.querySelectorAll(".tabs button").forEach((b) => {
  b.onclick = () => {
    document.querySelectorAll(".tabs button").forEach((x) => x.classList.toggle("active", x === b));
    document.querySelectorAll(".tab").forEach((t) => t.classList.toggle("hidden", t.id !== "tab-" + b.dataset.tab));
  };
});

boot();
