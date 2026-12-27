#!/usr/bin/env node
// YouTube-Upload (Shorts) über den Browser (studio.youtube.com) mit eigenem Clip-Kanal – wird vom Rust-Backend aufgerufen.
// Inoffiziell: Google kann die Seite jederzeit umbauen oder die Sitzung ablehnen. Bei jedem Fehler ein Screenshot.
//
//   node youtube-web.mjs login  <cookie-datei> <profil-ordner> <screenshot.png>
//   node youtube-web.mjs upload <auftrag.json> <profil-ordner> <screenshot.png>
//      auftrag.json: {"video": "...mp4", "titel": "Text", "text": "Beschreibung", "privat": true}
//
// Ausgabe: genau eine JSON-Zeile auf stdout ({"ok": true, ...} oder {"ok": false, "code": "...", "fehler": "..."}).
// YT_HEADLESS=1 → ohne Bildschirm (Tests); sonst sichtbares Fenster, im Container unter xvfb-run.
// YT_BASE_URL → andere Adresse statt https://studio.youtube.com (lokaler Nachbau für Tests).
// Regeln wie bei TikTok: Cookie nie ausgeben, bei „privat“ abbrechen statt öffentlich posten, Erfolg nur bei eindeutigem
// Signal, keine Bot-Prüfung lösen, keine Wiederholungsschleifen.

import { chromium } from "playwright";
import fs from "node:fs/promises";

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

async function openProfile(profile) {
  return chromium.launchPersistentContext(profile, {
    headless: process.env.YT_HEADLESS === "1",
    locale: "en-US",
    timezoneId: "Europe/Berlin",
    viewport: { width: 1366, height: 900 },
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

/// Text in ein Eingabefeld von Studio (contenteditable) schreiben – vorhandenen Inhalt (Dateiname) ersetzen
async function fill(page, selectors, text, was) {
  const box = await waitFirst(page, selectors, 30000);
  if (!box) throw new Fehler("seite", `Feld „${was}“ nicht gefunden.`);
  await box.click({ timeout: 10000 });
  await page.keyboard.press("Control+A");
  await page.keyboard.press("Delete");
  // Zeilen einzeln: eingefügte Umbrüche schluckt das Feld, die Eingabetaste nicht
  const zeilen = String(text || "").split("\n");
  for (let i = 0; i < zeilen.length; i++) {
    if (i) await page.keyboard.press("Enter");
    if (zeilen[i]) await page.keyboard.insertText(zeilen[i]);
  }
  await sleep(500);
}

const FEHLER_TEXT = /(Daily upload limit reached|Tägliches Upload-Limit erreicht|Processing abandoned|Verarbeitung abgebrochen|Upload failed|Upload fehlgeschlagen|Invalid file format|Ungültiges Dateiformat)/i;

async function meldung(page) {
  const e = page.getByText(FEHLER_TEXT).first();
  if (!(await e.isVisible().catch(() => false))) return;
  const t = (await e.innerText().catch(() => "")).slice(0, 160);
  throw new Fehler(/limit/i.test(t) ? "limit" : "hochladen", "YouTube meldet: " + t);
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

    step = "titel";
    await fill(page, ["#title-textarea #textbox", "ytcp-social-suggestions-textbox#title-textarea [contenteditable='true']", "#title"], String(job.titel || "").slice(0, 100), "Titel");
    await meldung(page);
    step = "beschreibung";
    await fill(page, ["#description-textarea #textbox", "ytcp-social-suggestions-textbox#description-textarea [contenteditable='true']", "#description"], String(job.text || "").slice(0, 4500), "Beschreibung");

    // Pflichtangabe: nicht speziell für Kinder
    step = "kinder";
    await waehle(page, "VIDEO_MADE_FOR_KIDS_NOT_MFK", "Nicht für Kinder");

    // Details → Videoelemente → Prüfungen → Sichtbarkeit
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
    await page.screenshot({ path: shot }).catch(() => {});
    if (!e.code) e.code = step;
    throw e;
  } finally {
    await ctx.close().catch(() => {});
  }
}

// ---------- Start ----------

const [cmd, a, b, c] = process.argv.slice(2);
try {
  let res;
  if (cmd === "login" && a && b && c) res = await login(a, b, c);
  else if (cmd === "upload" && a && b && c) res = await upload(a, b, c);
  else throw new Fehler("aufruf", "Aufruf: login <cookie-datei> <profil> <shot> | upload <auftrag.json> <profil> <shot>");
  out(res);
  process.exit(0);
} catch (e) {
  out({ ok: false, code: e.code || "fehler", fehler: String(e.message || e).slice(0, 400) });
  process.exit(1);
}
