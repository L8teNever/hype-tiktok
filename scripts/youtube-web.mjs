#!/usr/bin/env node
// YouTube-Upload (Shorts) über den Browser (studio.youtube.com) mit eigenem Clip-Kanal – wird vom Rust-Backend aufgerufen.
// Inoffiziell: Google kann die Seite jederzeit umbauen oder die Sitzung ablehnen. Bei jedem Fehler ein Screenshot.
//
//   node youtube-web.mjs login  <cookie-datei> <profil-ordner> <screenshot.png>
//   node youtube-web.mjs upload <auftrag.json> <profil-ordner> <screenshot.png>
//      auftrag.json: {"video": "...mp4", "titel": "Text", "text": "Beschreibung", "privat": true}
//   node youtube-web.mjs stats  <profil-ordner> <screenshot.png>   (nur lesen: Aufrufe und Einschränkungen je Short)
//   node youtube-web.mjs fenster <profil-ordner> <bild.jpg> <breite> <hoehe>
//      Anmelde-Fenster: der Nutzer bedient den Browser über die Weboberfläche und meldet sich selbst bei Google an.
//      Befehle zeilenweise auf stdin ({"t": "klick"|"text"|"taste"|"rad"|"zurueck"|"neu"|"ende", …}), das Bild der Seite
//      landet laufend in <bild.jpg>, Zwischenstand als {"stand": {"angemeldet": bool}}. Eingaben (Passwort!) nie ausgeben.
//
// Ausgabe: genau eine JSON-Zeile auf stdout ({"ok": true, ...} oder {"ok": false, "code": "...", "fehler": "..."}).
// YT_HEADLESS=1 → ohne Bildschirm (Tests); sonst sichtbares Fenster, im Container unter xvfb-run.
// YT_BASE_URL → andere Adresse statt https://studio.youtube.com (lokaler Nachbau für Tests).
// Regeln wie bei TikTok: Cookie nie ausgeben, bei „privat“ abbrechen statt öffentlich posten, Erfolg nur bei eindeutigem
// Signal, keine Bot-Prüfung lösen, keine Wiederholungsschleifen.

import { chromium } from "playwright";
import fs from "node:fs/promises";
import readline from "node:readline";

const ECHT = "https://studio.youtube.com";
const BASE = (process.env.YT_BASE_URL || ECHT).replace(/\/$/, "");
const TEST = BASE !== ECHT;

class Fehler extends Error {
  constructor(code, msg) {
    super(msg);
    this.code = code;
  }
}

function out(o) {
  process.stdout.write(JSON.stringify(o) + "\n");
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function openProfile(profile, fenster) {
  return chromium.launchPersistentContext(profile, {
    headless: process.env.YT_HEADLESS === "1",
    locale: "en-US",
    timezoneId: "Europe/Berlin",
    viewport: fenster || { width: 1366, height: 900 },
    // Anmelde-Fenster: ohne den Automations-Schalter, sonst lehnt Google die Anmeldung eher ab
    ...(fenster ? { ignoreDefaultArgs: ["--enable-automation"] } : {}),
    // YT_PROXY (socks5://127.0.0.1:…) = WireGuard-Tunnel nach Hause; WebRTC darf dann nicht am Proxy vorbei
    ...(process.env.YT_PROXY ? { proxy: { server: process.env.YT_PROXY } } : {}),
    args: [
      "--disable-blink-features=AutomationControlled",
      "--disable-dev-shm-usage",
      "--no-first-run",
      ...(process.env.YT_PROXY ? ["--force-webrtc-ip-handling-policy=disable_non_proxied_udp"] : []),
    ],
  });
}

// ---------- Cookies ----------

function sameSite(v) {
  const s = String(v || "").toLowerCase();
  if (s === "strict") return "Strict";
  if (s === "lax") return "Lax";
  return "None";
}

// Cookies ohne Ablaufdatum wären Sitzungs-Cookies und würden beim Schließen des Browsers aus dem Profil verschwinden
const LATER = Math.floor(Date.now() / 1000) + 180 * 24 * 3600;
const SITZUNG = /^(SID|__Secure-1PSID|__Secure-3PSID)$/;
const erlaubt = (d) => /(^|\.)(youtube\.com|google\.com)$/.test(String(d).replace(/^\./, ""));

/// Nimmt an: JSON-Export (z. B. Erweiterung „Cookie-Editor“), cookies.txt (Netscape) oder Header-Form „a=b; c=d“.
export function parseCookies(raw) {
  raw = String(raw || "").trim();
  let list = [];
  const eins = (name, value, domain, path, exp, httpOnly, ss) => ({
    name: String(name),
    value: String(value),
    domain: domain || ".youtube.com",
    path: path || "/",
    expires: typeof exp === "number" && exp > 0 ? Math.floor(exp) : LATER,
    httpOnly: !!httpOnly,
    secure: true,
    sameSite: sameSite(ss),
  });
  if (raw.startsWith("[") || raw.startsWith("{")) {
    let a;
    try {
      a = JSON.parse(raw);
    } catch {
      // Fehlermeldung von JSON.parse enthält Teile der Eingabe – nicht weitergeben
      throw new Fehler("cookie", "Cookie-Export ist kein gültiges JSON – bitte komplett kopieren.");
    }
    if (!Array.isArray(a)) a = a.cookies || [];
    list = a.filter((c) => c && c.name && c.value != null).map((c) => eins(c.name, c.value, c.domain, c.path, c.expirationDate ?? c.expires, c.httpOnly, c.sameSite));
  } else if (/\t/.test(raw)) {
    // cookies.txt: domain, flag, path, secure, expires, name, value (mit Tabs); „#HttpOnly_“ vor der Domain
    for (let line of raw.split(/\r?\n/)) {
      let http = false;
      if (line.startsWith("#HttpOnly_")) {
        http = true;
        line = line.slice(10);
      } else if (line.startsWith("#")) continue;
      const p = line.split("\t");
      if (p.length < 7 || !p[5]) continue;
      list.push(eins(p[5], p[6], p[0], p[2], Number(p[4]), http, "None"));
    }
  } else {
    list = raw
      .split(";")
      .map((s) => s.trim())
      .filter((s) => s.includes("="))
      .map((s) => eins(s.slice(0, s.indexOf("=")).trim(), s.slice(s.indexOf("=") + 1).trim(), ".youtube.com", "/", 0, true, "None"));
  }
  list = list.filter((c) => c.name && c.value && erlaubt(c.domain));
  if (!list.some((c) => SITZUNG.test(c.name))) {
    throw new Fehler("cookie", "Im Cookie-Export fehlt die Google-Sitzung (SID / __Secure-3PSID) – bitte alle Cookies von youtube.com exportieren, während du im Clip-Kanal angemeldet bist.");
  }
  if (TEST) {
    // Testbetrieb gegen einen lokalen Nachbau
    const host = new URL(BASE).hostname;
    return list.map((c) => ({ ...c, domain: host, secure: false, sameSite: "Lax" }));
  }
  // „__Host-“-Cookies dürfen keine Domain tragen → per Adresse setzen
  return list.map((c) => {
    if (!c.name.startsWith("__Host-")) return c;
    const { domain, path, ...rest } = c;
    return { ...rest, url: `https://${domain.replace(/^\./, "")}/` };
  });
}

/// Cookies setzen; lehnt der Browser einzelne ab, die übrigen trotzdem übernehmen
async function setCookies(ctx, cookies) {
  try {
    await ctx.addCookies(cookies);
  } catch {
    for (const c of cookies) await ctx.addCookies([c]).catch(() => {});
  }
}

// ---------- Seite ----------

async function first(page, selectors, { visible = true } = {}) {
  for (const s of selectors) {
    const l = page.locator(s);
    const n = await l.count().catch(() => 0);
    for (let i = 0; i < n; i++) {
      const e = l.nth(i);
      if (!visible || (await e.isVisible().catch(() => false))) return e;
    }
  }
  return null;
}

/// Google will eine Anmeldung/Bestätigung („Verify it's you“) → nicht angemeldet
function abgemeldet(page) {
  return /accounts\.google\.com|\/ServiceLogin|\/signin|\/login/.test(page.url());
}

async function waitFirst(page, selectors, ms, opts) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const e = await first(page, selectors, opts);
    if (e) return e;
    if (abgemeldet(page)) throw new Fehler("nicht_angemeldet", "Google verlangt eine neue Anmeldung – bitte Cookies frisch exportieren und neu verbinden.");
    await sleep(1000);
  }
  return null;
}

async function enabled(el) {
  if (!(await el.isEnabled().catch(() => false))) return false;
  const aria = await el.getAttribute("aria-disabled").catch(() => null);
  return aria !== "true" && (await el.getAttribute("disabled").catch(() => null)) === null;
}

/// Upload-Fenster öffnen: youtube.com/upload leitet ins Studio des angemeldeten Kanals mit offenem Dialog
async function gotoUpload(page) {
  const url = TEST ? `${BASE}/upload` : "https://www.youtube.com/upload";
  await page.goto(url, { waitUntil: "domcontentloaded", timeout: 60000 });
  await sleep(4000);
  if (abgemeldet(page)) {
    throw new Fehler("nicht_angemeldet", "Nicht (mehr) bei YouTube angemeldet – Cookies ungültig oder abgelaufen. Bitte neu verbinden.");
  }
  // Einwilligungs-Seite von Google (falls da)
  const c = await first(page, ["button[aria-label*='Accept all']", "button[aria-label*='Alle akzeptieren']"]);
  if (c) await c.click({ timeout: 3000 }).catch(() => {});
}

const FILE = ["ytcp-uploads-file-picker input[type='file']", "input[type='file'][name='Filedata']", "input[type='file']"];

async function kanal(page) {
  const m = page.url().match(/\/channel\/(UC[\w-]{10,})/);
  return m ? m[1] : "";
}

// ---------- Befehle ----------

async function login(cookieFile, profile, shot) {
  const cookies = parseCookies(await fs.readFile(cookieFile, "utf8"));
  const ctx = await openProfile(profile);
  const page = ctx.pages()[0] || (await ctx.newPage());
  try {
    await ctx.clearCookies();
    await setCookies(ctx, cookies);
    await gotoUpload(page);
    const input = await waitFirst(page, FILE, 40000, { visible: false });
    if (!input) throw new Fehler("seite", "Angemeldet, aber das Upload-Fenster von YouTube Studio erscheint nicht (Screenshot in den Einstellungen). Hat das Konto schon einen Kanal?");
    await page.screenshot({ path: shot }).catch(() => {});
    return { ok: true, user: await kanal(page) };
  } catch (e) {
    await page.screenshot({ path: shot }).catch(() => {});
    if (e.code === "nicht_angemeldet") e.message = "Google hat die Cookies nicht angenommen (Weiterleitung zur Anmeldung). Bitte in einem privaten Fenster anmelden, Cookies exportieren und das Fenster schließen, ohne dich abzumelden.";
    throw e;
  } finally {
    await ctx.close().catch(() => {});
  }
}

const TITEL = ["#title-textarea #textbox", "ytcp-social-suggestions-textbox#title-textarea [contenteditable='true']", "#title"];
const BESCHREIBUNG = ["#description-textarea #textbox", "ytcp-social-suggestions-textbox#description-textarea [contenteditable='true']", "#description"];

/// Vergleich ohne Rücksicht auf Leerraum (das Feld zeigt Umbrüche je nach Aufbau anders)
const glatt = (t) => String(t || "").replace(/\s+/g, " ").trim();
const inhalt = (box) => box.evaluate((el) => el.innerText ?? el.value ?? "").catch(() => "");

/// Cursor ins Feld setzen: alles markieren (zum Ersetzen) oder ans Ende. Bleibt im Feld, auch wenn Studio den Fokus woanders hat.
async function hinein(box, alles) {
  await box.evaluate((el, alles) => {
    el.focus();
    if (typeof el.select === "function") {
      if (alles) el.select();
      else el.setSelectionRange(el.value.length, el.value.length);
      return;
    }
    const r = document.createRange();
    r.selectNodeContents(el);
    if (!alles) r.collapse(false);
    const sel = window.getSelection();
    sel.removeAllRanges();
    sel.addRange(r);
  }, alles);
}

const imFeld = (box) => box.evaluate((el) => { const a = el.getRootNode().activeElement; return !!a && (a === el || el.contains(a)); }).catch(() => false);

/// Warten, bis Studio das Feld fertig vorbelegt hat (Dateiname als Titel) – sonst überschreibt es unseren Text wieder
async function ruhig(box, ms) {
  let alt = null, seit = Date.now();
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const t = await inhalt(box);
    if (t !== alt) { alt = t; seit = Date.now(); }
    else if (glatt(t) && Date.now() - seit >= 2000) return;
    await sleep(400);
  }
}

/// Text in ein Eingabefeld von Studio (contenteditable) schreiben – vorhandenen Inhalt (Dateiname) ersetzen.
/// Danach nachlesen: steht nicht genau unser Text im Feld, noch einmal; sonst Abbruch (nie mit falschen Texten posten).
async function fill(page, selectors, text, was) {
  const box = await waitFirst(page, selectors, 30000);
  if (!box) throw new Fehler("seite", `Feld „${was}“ nicht gefunden.`);
  // Zeilen einzeln: eingefügte Umbrüche schluckt das Feld, die Eingabetaste nicht
  const zeilen = String(text || "").split("\n");
  for (let versuch = 0; versuch < 3; versuch++) {
    await box.click({ timeout: 10000 }).catch(() => {});
    await hinein(box, true);
    await page.keyboard.press("Delete");
    for (let i = 0; i < zeilen.length; i++) {
      // Studio holt den Fokus manchmal ins Titelfeld zurück → vor jedem Stück prüfen
      if (!(await imFeld(box))) await hinein(box, false);
      if (i) await page.keyboard.press("Enter");
      if (zeilen[i]) await page.keyboard.insertText(zeilen[i]);
    }
    await sleep(700);
    if (glatt(await inhalt(box)) === glatt(text)) return;
  }
  throw new Fehler("seite", `Feld „${was}“ nimmt den Text nicht an (Inhalt stimmt nach dem Schreiben nicht).`);
}

/// Stehen Titel und Beschreibung noch richtig da? Studio setzt den Titel teils nachträglich auf den Dateinamen zurück.
async function texteStimmen(page, titel, text) {
  for (let runde = 0; runde < 2; runde++) {
    const t = await first(page, TITEL), b = await first(page, BESCHREIBUNG);
    if (!t || !b) throw new Fehler("seite", "Titel/Beschreibung nicht mehr gefunden.");
    const tOk = glatt(await inhalt(t)) === glatt(titel), bOk = glatt(await inhalt(b)) === glatt(text);
    if (tOk && bOk) return;
    if (runde) break;
    if (!tOk) await fill(page, TITEL, titel, "Titel");
    if (!bOk) await fill(page, BESCHREIBUNG, text, "Beschreibung");
    await sleep(1500);
  }
  throw new Fehler("seite", "Titel und Beschreibung bleiben nicht wie eingetragen – nicht gepostet.");
}

const FEHLER_TEXT = /(Daily upload limit reached|Tägliches Upload-Limit erreicht|Processing abandoned|Verarbeitung abgebrochen|Upload failed|Upload fehlgeschlagen|Invalid file format|Ungültiges Dateiformat)/i;

async function meldung(page) {
  const e = page.getByText(FEHLER_TEXT).first();
  if (!(await e.isVisible().catch(() => false))) return;
  const t = (await e.innerText().catch(() => "")).slice(0, 160);
  // „Verarbeitung abgebrochen“ zeigt das Studio auch beim Tageslimit (die Limit-Meldung kommt teils erst viel später):
  // wie das Limit behandeln – Pause statt sofort das nächste Video, sonst lösen die Versuche das Limit immer neu aus.
  throw new Fehler(/limit|abandoned|abgebrochen/i.test(t) ? "limit" : "hochladen", "YouTube meldet: " + t);
}

async function gewaehlt(radio) {
  const a = await radio.getAttribute("aria-checked").catch(() => null);
  if (a !== null) return a === "true";
  return (await radio.isChecked().catch(() => false)) === true;
}

async function waehle(page, name, was) {
  const r = await waitFirst(page, [`tp-yt-paper-radio-button[name='${name}']`, `[role='radio'][name='${name}']`, `input[type='radio'][name='${name}']`], 20000);
  if (!r) throw new Fehler("seite", `Auswahl „${was}“ nicht gefunden.`);
  await r.scrollIntoViewIfNeeded().catch(() => {});
  if (!(await gewaehlt(r))) await r.click({ timeout: 10000 });
  await sleep(500);
  if (!(await gewaehlt(r))) throw new Fehler("sichtbarkeit", `Auswahl „${was}“ ließ sich nicht setzen – abgebrochen.`);
  return r;
}

async function upload(jobFile, profile, shot) {
  const job = JSON.parse(await fs.readFile(jobFile, "utf8"));
  const privat = job.privat !== false;
  const ctx = await openProfile(profile);
  const page = ctx.pages()[0] || (await ctx.newPage());
  let step = "start";
  try {
    step = "seite";
    await gotoUpload(page);

    step = "datei";
    const input = await waitFirst(page, FILE, 60000, { visible: false });
    if (!input) throw new Fehler("seite", "Kein Datei-Feld im Upload-Fenster gefunden.");
    await input.setInputFiles(job.video);

    const titel = String(job.titel || "").slice(0, 100), text = String(job.text || "").slice(0, 4500);
    step = "titel";
    const tBox = await waitFirst(page, TITEL, 30000);
    if (tBox) await ruhig(tBox, 15000);
    // Tageslimit: YouTube sperrt dann das ganze Fenster – vor dem Schreiben nachsehen, sonst sieht es wie ein kaputtes Titelfeld aus
    await meldung(page);
    await fill(page, TITEL, titel, "Titel");
    await meldung(page);
    step = "beschreibung";
    await fill(page, BESCHREIBUNG, text, "Beschreibung");
    step = "texte";
    await texteStimmen(page, titel, text);

    // Pflichtangabe: nicht speziell für Kinder
    step = "kinder";
    await waehle(page, "VIDEO_MADE_FOR_KIDS_NOT_MFK", "Nicht für Kinder");

    // Details → Videoelemente → Prüfungen → Sichtbarkeit
    step = "texte";
    await texteStimmen(page, titel, text);

    step = "weiter";
    const SICHT = ["tp-yt-paper-radio-button[name='PRIVATE']", "[role='radio'][name='PRIVATE']", "input[type='radio'][name='PRIVATE']"];
    for (let i = 0; i < 6 && !(await first(page, SICHT)); i++) {
      await meldung(page);
      const next = await waitFirst(page, ["#next-button"], 20000);
      if (!next) throw new Fehler("seite", "Knopf „Weiter“ nicht gefunden.");
      await next.click({ timeout: 10000 });
      await sleep(1500);
    }

    step = "sichtbarkeit";
    const name = privat ? "PRIVATE" : "PUBLIC";
    const radio = await waehle(page, name, privat ? "Privat" : "Öffentlich");

    // warten, bis die Datei ganz bei YouTube ist (Verarbeitung/Prüfungen dürfen weiterlaufen)
    step = "hochladen";
    const end = Date.now() + 15 * 60 * 1000;
    let done = null;
    while (Date.now() < end) {
      await meldung(page);
      if (abgemeldet(page)) throw new Fehler("nicht_angemeldet", "Google verlangt mitten im Upload eine neue Anmeldung – abgebrochen.");
      const laedt = await page.getByText(/(Uploading|Wird hochgeladen|\d+\s?% uploaded|\d+\s?% hochgeladen)/i).first().isVisible().catch(() => false);
      const b = await first(page, ["#done-button"]);
      if (!laedt && b && (await enabled(b))) {
        done = b;
        break;
      }
      await sleep(2000);
    }
    if (!done) throw new Fehler("hochladen", "Video war nach 15 Minuten nicht fertig hochgeladen.");

    // Link zum Video (steht schon im Fenster)
    const link = await first(page, ["a.ytcp-video-info", ".video-url-fadeable a", "a[href*='youtu.be/']", "a[href*='/shorts/']"]);
    const url = link ? String((await link.getAttribute("href").catch(() => "")) || "").slice(0, 200) : "";

    step = "posten";
    // unmittelbar vorher erneut prüfen – nie öffentlich, wenn privat verlangt ist
    if (!(await gewaehlt(radio))) throw new Fehler("sichtbarkeit", "Sichtbarkeit hat sich verstellt – abgebrochen, nichts veröffentlicht.");
    if (privat) {
      const pub = await first(page, ["tp-yt-paper-radio-button[name='PUBLIC']", "[role='radio'][name='PUBLIC']", "input[type='radio'][name='PUBLIC']"]);
      if (pub && (await gewaehlt(pub))) throw new Fehler("sichtbarkeit", "„Öffentlich“ ist noch gewählt – abgebrochen, nichts veröffentlicht.");
    }
    await done.click({ timeout: 10000 });

    // eindeutiges Signal: Teilen-/Verarbeitungs-Hinweis oder das Upload-Fenster ist zu
    const bis = Date.now() + 120000;
    let ok = false;
    while (Date.now() < bis) {
      await meldung(page);
      if (await first(page, ["ytcp-video-share-dialog", "ytcp-uploads-still-processing-dialog", "#yt-fertig"])) {
        ok = true;
        break;
      }
      if (!(await first(page, ["ytcp-uploads-dialog", "#done-button"]))) {
        ok = true;
        break;
      }
      await sleep(1500);
    }
    if (!ok) throw new Fehler("posten", "Nach dem Klick auf „Veröffentlichen“ kam keine Bestätigung – bitte im Kanal nachsehen.");
    await sleep(2000);
    await page.screenshot({ path: shot }).catch(() => {});
    return { ok: true, privat, url: /^https:\/\/(youtu\.be|(www\.)?youtube\.com)\//.test(url) ? url : "", user: await kanal(page) };
  } catch (e) {
    // Steht (inzwischen) YouTubes Limit-Meldung da, ist sie der wahre Grund – egal, woran der Schritt gescheitert ist.
    // Der Server pausiert dann und behält das Video, statt es nach zwei Versuchen zu verwerfen.
    let grund = e;
    if (e.code !== "limit" && step !== "start" && step !== "seite") {
      for (let i = 0; i < 3 && grund === e; i++) {
        await meldung(page).catch((m) => { if (m.code === "limit") grund = m; });
        if (grund === e) await sleep(1000);
      }
    }
    await page.screenshot({ path: shot }).catch(() => {});
    if (!grund.code) grund.code = step;
    throw grund;
  } finally {
    await ctx.close().catch(() => {});
  }
}

// ---------- Statistik (nur lesen) ----------

function zahl(v) {
  const m = String(v ?? "").replace(/\s/g, "").match(/^([\d.,]+)([KMB]?)/i);
  if (!m) return 0;
  const f = { "": 1, K: 1e3, M: 1e6, B: 1e9 }[m[2].toUpperCase()];
  const n = f === 1 ? Number(m[1].replace(/[.,]/g, "")) : Number(m[1].replace(",", "."));
  return isFinite(n) ? Math.floor(n * f) : 0;
}

// Zeilen der Inhalts-Liste im Studio (Reiter Shorts)
async function zeilen(page) {
  return page
    .evaluate(() =>
      [...document.querySelectorAll("ytcp-video-row")].slice(0, 60).map((r) => {
        const t = (sel) => (r.querySelector(sel)?.textContent || "").replace(/\s+/g, " ").trim().slice(0, 200);
        const a = r.querySelector("a#video-title, a[href*='/video/']");
        return {
          href: a?.getAttribute("href") || "",
          titel: (a?.textContent || "").replace(/\s+/g, " ").trim().slice(0, 200),
          views: t(".tablecell-views"),
          kommentare: t(".tablecell-comments"),
          sicht: t(".tablecell-visibility"),
          hinweis: t(".tablecell-restrictions"),
        };
      })
    )
    .catch(() => []);
}

async function stats(profile, shot) {
  const ctx = await openProfile(profile);
  const page = ctx.pages()[0] || (await ctx.newPage());
  try {
    await page.goto(TEST ? `${BASE}/videos` : `${ECHT}/`, { waitUntil: "domcontentloaded", timeout: 60000 });
    await sleep(5000);
    if (abgemeldet(page)) throw new Fehler("nicht_angemeldet", "Nicht (mehr) bei YouTube angemeldet.");
    const id = await kanal(page);
    // Hinweis-Karte auf der Übersicht (Verwarnungen des Kanals), falls YouTube eine zeigt
    const konto = await page
      .evaluate(() => {
        const e = document.querySelector("ytcd-channel-violations-item, ytcd-channel-violations, [id*='violation' i], [class*='violation' i]");
        return (e?.textContent || "").replace(/\s+/g, " ").trim().slice(0, 200);
      })
      .catch(() => "");
    if (!TEST) {
      if (!id) throw new Fehler("seite", "YouTube Studio zeigt keinen Kanal.");
      await page.goto(`${ECHT}/channel/${id}/videos/short`, { waitUntil: "domcontentloaded", timeout: 60000 });
      if (abgemeldet(page)) throw new Fehler("nicht_angemeldet", "Nicht (mehr) bei YouTube angemeldet.");
    }
    await waitFirst(page, ["ytcp-video-row"], 25000);
    await sleep(2000);
    const videos = [];
    for (const z of await zeilen(page)) {
      const vid = (z.href.match(/\/video\/([\w-]{6,20})/) || [])[1];
      if (!vid) continue;
      // „None“/„Keine“ = keine Einschränkung
      const h = /^(none|keine|–|-)?$/i.test(z.hinweis) ? "" : z.hinweis;
      videos.push({ id: vid, text: z.titel, views: zahl(z.views), kommentare: zahl(z.kommentare), sicht: z.sicht, hinweis: h });
    }
    await page.screenshot({ path: shot }).catch(() => {});
    return { ok: true, user: id, videos, konto };
  } catch (e) {
    await page.screenshot({ path: shot }).catch(() => {});
    throw e;
  } finally {
    await ctx.close().catch(() => {});
  }
}

// ---------- Anmelde-Fenster ----------

const TASTEN = ["Enter", "Backspace", "Tab", "Escape", "Delete", "ArrowLeft", "ArrowRight", "ArrowUp", "ArrowDown", "Space"];
const klemme = (v, min, max, sonst) => (Number.isFinite(Number(v)) ? Math.min(max, Math.max(min, Math.round(Number(v)))) : sonst);

async function fenster(profile, bild, b, h) {
  const ctx = await openProfile(profile, { width: klemme(b, 360, 1366, 1100), height: klemme(h, 480, 1000, 760) });
  let page = ctx.pages()[0] || (await ctx.newPage());
  // Google öffnet manches in einem neuen Tab → immer der neueste zählt
  ctx.on("page", (p) => {
    page = p;
    p.on("close", () => { const rest = ctx.pages(); if (rest.length) page = rest[rest.length - 1]; });
  });
  const start = TEST ? `${BASE}/upload` : ECHT;
  const drin = () => !abgemeldet(page) && (TEST ? /\/upload/.test(page.url()) : /^https:\/\/studio\.youtube\.com\//.test(page.url()));
  await page.goto(start, { waitUntil: "domcontentloaded", timeout: 60000 }).catch(() => {});
  let ende = false;
  let letzter = null;
  const bilder = (async () => {
    while (!ende) {
      try {
        const buf = await page.screenshot({ type: "jpeg", quality: 55, timeout: 5000 });
        await fs.writeFile(bild + ".tmp", buf, { mode: 0o600 });
        await fs.rename(bild + ".tmp", bild);
      } catch { /* Seite lädt gerade */ }
      const s = drin();
      if (s !== letzter) { letzter = s; out({ stand: { angemeldet: s } }); }
      await sleep(450);
    }
  })();
  for await (const zeile of readline.createInterface({ input: process.stdin })) {
    let k;
    try { k = JSON.parse(zeile); } catch { continue; }
    if (!k || k.t === "ende") break;
    // Fehler hier nie ausgeben: in den Befehlen steht, was der Nutzer tippt
    try {
      if (k.t === "klick") await page.mouse.click(klemme(k.x, 0, 2000, 0), klemme(k.y, 0, 2000, 0));
      else if (k.t === "text") await page.keyboard.type(String(k.s || "").slice(0, 300), { delay: 25 });
      else if (k.t === "taste" && TASTEN.includes(k.k)) await page.keyboard.press(k.k);
      else if (k.t === "rad") await page.mouse.wheel(0, klemme(k.dy, -2000, 2000, 0));
      else if (k.t === "zurueck") await page.goBack({ timeout: 15000 });
      else if (k.t === "neu") await page.goto(start, { waitUntil: "domcontentloaded", timeout: 60000 });
    } catch { /* weiter */ }
  }
  ende = true;
  await bilder;
  const ok = drin();
  const user = ok ? await kanal(page) : "";
  await ctx.close().catch(() => {});
  await fs.rm(bild, { force: true }).catch(() => {});
  return { ok: true, angemeldet: ok, user };
}

// ---------- Start ----------

const [cmd, a, b, c] = process.argv.slice(2);
try {
  let res;
  if (cmd === "login" && a && b && c) res = await login(a, b, c);
  else if (cmd === "upload" && a && b && c) res = await upload(a, b, c);
  else if (cmd === "stats" && a && b) res = await stats(a, b);
  else if (cmd === "fenster" && a && b) res = await fenster(a, b, c, process.argv[6]);
  else throw new Fehler("aufruf", "Aufruf: login <cookie-datei> <profil> <shot> | upload <auftrag.json> <profil> <shot> | stats <profil> <shot> | fenster <profil> <bild> <b> <h>");
  out(res);
  process.exit(0);
} catch (e) {
  out({ ok: false, code: e.code || "fehler", fehler: String(e.message || e).slice(0, 400) });
  process.exit(1);
}
