#!/usr/bin/env node
// TikTok-Upload über den Browser (tiktok.com/tiktokstudio) mit eigenem Clip-Konto – wird vom Rust-Backend aufgerufen.
// Inoffiziell: TikTok kann die Seite jederzeit umbauen. Darum viele Ausweich-Selektoren und bei jedem Fehler ein Screenshot.
//
//   node tiktok-web.mjs login  <cookie-datei> <profil-ordner> <screenshot.png>
//   node tiktok-web.mjs upload <auftrag.json> <profil-ordner> <screenshot.png>
//      auftrag.json: {"video": "...mp4", "caption": "Text", "tags": ["twitch"], "privat": true}
//
// Ausgabe: genau eine JSON-Zeile auf stdout ({"ok": true, ...} oder {"ok": false, "code": "...", "fehler": "..."}).
// TT_HEADLESS=1 → ohne Bildschirm (Tests); sonst sichtbares Fenster, im Container unter xvfb-run.
// TT_BASE_URL → andere Adresse statt https://www.tiktok.com (lokaler Nachbau für Tests).

import { chromium } from "playwright";
import fs from "node:fs/promises";

const BASE = (process.env.TT_BASE_URL || "https://www.tiktok.com").replace(/\/$/, "");
const STUDIO = `${BASE}/tiktokstudio/upload?lang=en`;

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
    headless: process.env.TT_HEADLESS === "1",
    locale: "en-US",
    timezoneId: "Europe/Berlin",
    viewport: { width: 1366, height: 900 },
    // TT_PROXY (socks5://127.0.0.1:…) = WireGuard-Tunnel nach Hause; WebRTC darf dann nicht am Proxy vorbei
    ...(process.env.TT_PROXY ? { proxy: { server: process.env.TT_PROXY } } : {}),
    args: [
      "--disable-blink-features=AutomationControlled",
      "--disable-dev-shm-usage",
      "--no-first-run",
      ...(process.env.TT_PROXY ? ["--force-webrtc-ip-handling-policy=disable_non_proxied_udp"] : []),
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

/// Nimmt an: JSON-Export (z. B. Erweiterung „Cookie-Editor“), Header-Form „a=b; c=d“ oder nur den sessionid-Wert.
export function parseCookies(raw) {
  raw = String(raw || "").trim();
  let list = [];
  if (raw.startsWith("[") || raw.startsWith("{")) {
    let a;
    try {
      a = JSON.parse(raw);
    } catch {
      // Fehlermeldung von JSON.parse enthält Teile der Eingabe – nicht weitergeben
      throw new Fehler("cookie", "Cookie-Export ist kein gültiges JSON – bitte komplett kopieren.");
    }
    if (!Array.isArray(a)) a = a.cookies || [];
    list = a
      .filter((c) => c && c.name && c.value != null)
      .map((c) => {
        const exp = c.expirationDate ?? c.expires;
        return {
          name: String(c.name),
          value: String(c.value),
          domain: c.domain || ".tiktok.com",
          path: c.path || "/",
          expires: typeof exp === "number" && exp > 0 ? Math.floor(exp) : LATER,
          httpOnly: !!c.httpOnly,
          secure: true,
          sameSite: sameSite(c.sameSite),
        };
      })
      .filter((c) => c.domain.replace(/^\./, "").endsWith("tiktok.com"));
  } else {
    const pairs = raw.includes("=")
      ? raw.split(";").map((s) => s.trim()).filter(Boolean).map((s) => [s.slice(0, s.indexOf("=")).trim(), s.slice(s.indexOf("=") + 1).trim()])
      : [["sessionid", raw]];
    list = pairs
      .filter(([k, v]) => k && v)
      .map(([name, value]) => ({ name, value, domain: ".tiktok.com", path: "/", expires: LATER, httpOnly: true, secure: true, sameSite: "None" }));
    // nur die sessionid? TikTok liest sie auch unter diesen Namen
    const sid = list.find((c) => c.name === "sessionid");
    for (const alt of ["sessionid_ss", "sid_tt"]) {
      if (sid && !list.some((c) => c.name === alt)) list.push({ ...sid, name: alt });
    }
  }
  if (!list.some((c) => /^(sessionid|sessionid_ss|sid_tt)$/.test(c.name))) {
    throw new Fehler("cookie", "Im Cookie fehlt „sessionid“ – bitte den Wert des Cookies sessionid (oder den ganzen Cookie-Export) einfügen.");
  }
  if (BASE !== "https://www.tiktok.com") {
    // Testbetrieb gegen einen lokalen Nachbau
    const host = new URL(BASE).hostname;
    list = list.map((c) => ({ ...c, domain: host, secure: false, sameSite: "Lax" }));
  }
  return list;
}

// ---------- Seite durchsuchen (auch in iframes) ----------

/// Erstes sichtbares Element: `finders` sind Funktionen frame → Locator.
async function find(page, finders, { visible = true } = {}) {
  for (const f of page.frames()) {
    for (const mk of finders) {
      const l = mk(f);
      const n = await l.count().catch(() => 0);
      for (let i = 0; i < n; i++) {
        const e = l.nth(i);
        if (!visible || (await e.isVisible().catch(() => false))) return e;
      }
    }
  }
  return null;
}

async function captcha(page) {
  const e = await find(page, [
    (f) => f.locator("#captcha-verify-container, #captcha_container, .captcha-verify-container, [class*='captcha_verify'], [id*='secsdk-captcha'], iframe[src*='captcha']"),
  ]);
  return !!e;
}

async function waitFind(page, finders, ms, opts) {
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const e = await find(page, finders, opts);
    if (e) return e;
    if (await captcha(page)) {
      throw new Fehler("captcha", "TikTok zeigt ein Captcha (Bot-Prüfung). Melde dich im normalen Browser mit dem Clip-Konto an, löse es dort und verbinde dann neu.");
    }
    await sleep(1000);
  }
  return null;
}

/// Cookie-Banner wegklicken (falls da)
async function dismissBanners(page) {
  const b = await find(page, [(f) => f.getByRole("button", { name: /^(Decline optional cookies|Allow all|Accept all|Alle zulassen|Alle akzeptieren|Optionale Cookies ablehnen)$/i })]);
  if (b) await b.click({ timeout: 3000 }).catch(() => {});
}

/// Hinweis-Fenster von TikTok Studio schließen, die über dem Formular liegen und Klicks abfangen:
/// „Turn on automatic content checks?“ → Cancel (Kontoeinstellungen nicht ungefragt ändern), „New editing features“ → Got it.
/// Nur Knöpfe INNERHALB dieser Fenster – nie ein allgemeines „Cancel“/„Discard“ des Uploads.
const POPUPS = [
  [/Turn on automatic content checks|automatische Inhaltsprüfung/i, /^(Cancel|Abbrechen|Not now|Nicht jetzt)$/i],
  [/New editing features|Neue Bearbeitungsfunktionen/i, /^(Got it|Verstanden|OK)$/i],
];

async function dismissPopups(page) {
  for (let round = 0; round < 3; round++) {
    let hit = false;
    for (const f of page.frames()) {
      for (const [text, btnName] of POPUPS) {
        // innerstes Element mit dem Text und dem passenden Knopf
        const box = f.locator("div").filter({ hasText: text }).filter({ has: f.getByRole("button", { name: btnName }) }).last();
        if (!(await box.isVisible().catch(() => false))) continue;
        // zu weit gegriffen (ganzes Formular erwischt)? Dann lieber nichts klicken
        const tooWide = await box.locator("[data-e2e='post_video_button'], .public-DraftEditor-content, input[type='file']").count().catch(() => 1);
        if (tooWide) continue;
        const btn = box.getByRole("button", { name: btnName }).first();
        if (await btn.click({ timeout: 3000 }).then(() => true, () => false)) {
          hit = true;
          await sleep(700);
        }
      }
    }
    if (!hit) return;
  }
}

async function gotoStudio(page) {
  await page.goto(STUDIO, { waitUntil: "domcontentloaded", timeout: 60000 });
  await sleep(4000);
  if (/\/login/.test(page.url())) {
    throw new Fehler("nicht_angemeldet", "Nicht (mehr) bei TikTok angemeldet – Cookie ungültig oder abgelaufen. Bitte neu verbinden.");
  }
  if (await captcha(page)) {
    throw new Fehler("captcha", "TikTok zeigt ein Captcha (Bot-Prüfung). Melde dich im normalen Browser mit dem Clip-Konto an, löse es dort und verbinde dann neu.");
  }
  await dismissBanners(page);
}

async function username(ctx) {
  try {
    const r = await ctx.request.get(`${BASE}/passport/web/account/info/?aid=1459`, { timeout: 15000 });
    const j = await r.json();
    return String(j?.data?.username || j?.data?.screen_name || "");
  } catch {
    return "";
  }
}

// ---------- Befehle ----------

async function login(cookieFile, profile, shot) {
  const cookies = parseCookies(await fs.readFile(cookieFile, "utf8"));
  const ctx = await openProfile(profile);
  const page = ctx.pages()[0] || (await ctx.newPage());
  try {
    await ctx.clearCookies();
    await ctx.addCookies(cookies);
    await gotoStudio(page);
    const fileInput = await waitFind(page, [(f) => f.locator("input[type='file']")], 30000, { visible: false });
    if (!fileInput) throw new Fehler("seite", "Angemeldet, aber die Upload-Seite sieht anders aus als erwartet (Screenshot in den Einstellungen).");
    await page.screenshot({ path: shot }).catch(() => {});
    return { ok: true, user: await username(ctx) };
  } catch (e) {
    await page.screenshot({ path: shot }).catch(() => {});
    if (e.code === "nicht_angemeldet") e.message = "TikTok hat den Cookie nicht angenommen (Weiterleitung zum Login). Bitte sessionid frisch kopieren.";
    throw e;
  } finally {
    await ctx.close().catch(() => {});
  }
}

const POST_BTN = [
  (f) => f.locator("button[data-e2e='post_video_button']"),
  (f) => f.locator("div.button-group button").filter({ hasText: /^\s*(Post|Posten|Veröffentlichen)\s*$/i }),
  (f) => f.getByRole("button", { name: /^(Post|Posten|Veröffentlichen)$/i }),
];

async function enabled(btn) {
  if (!(await btn.isEnabled().catch(() => false))) return false;
  const aria = await btn.getAttribute("aria-disabled").catch(() => null);
  const data = await btn.getAttribute("data-disabled").catch(() => null);
  return aria !== "true" && data !== "true";
}

async function setCaption(page, caption, tags) {
  const editor = await waitFind(
    page,
    [(f) => f.locator("div.public-DraftEditor-content"), (f) => f.locator("[contenteditable='true'][role='combobox']"), (f) => f.locator("[contenteditable='true']")],
    30000,
  );
  if (!editor) throw new Fehler("beschreibung", "Beschreibungsfeld nicht gefunden.");
  await dismissPopups(page);
  // liegt noch etwas darüber: Hinweise erneut schließen und einmal nachfassen
  if (!(await editor.click({ timeout: 10000 }).then(() => true, () => false))) {
    await dismissPopups(page);
    await page.keyboard.press("Escape").catch(() => {});
    await sleep(500);
    await editor.click({ timeout: 10000 }).catch(() => {
      throw new Fehler("beschreibung", "Beschreibungsfeld ist von einem TikTok-Hinweis verdeckt (Screenshot in den Einstellungen).");
    });
  }
  await page.keyboard.press("Control+A");
  await page.keyboard.press("Delete");
  await sleep(500);
  await page.keyboard.insertText(caption);
  if (tags.length) await page.keyboard.insertText(" ");
  for (const t of tags) {
    // Hashtags tippen, damit TikTok sie als Tag erkennt; Leertaste schließt die Vorschlagsliste
    await page.keyboard.type("#" + t, { delay: 60 });
    await sleep(1500);
    await page.keyboard.press("Space");
    await sleep(300);
  }
  const text = (await editor.innerText().catch(() => "")).replace(/\s+/g, " ");
  const probe = caption.replace(/\s+/g, " ").trim().slice(0, 20);
  if (probe && !text.includes(probe)) throw new Fehler("beschreibung", "Beschreibung ließ sich nicht eintragen.");
}

const ONLY_ME = /^(Only me|Only you|Nur ich|Nur du|Privat|Private)$/i;
const EVERYONE = /^(Everyone|Public|Alle|Öffentlich|Jeder)$/i;

/// Sichtbarkeit einstellen. Bei „privat“ wird abgebrochen, wenn es nicht sicher klappt – lieber kein Post als ein öffentlicher.
async function setVisibility(page, privat) {
  const label = await waitFind(page, [(f) => f.getByText(/Who can (watch|view|see) this (video|post)|Wer kann (dieses Video|diesen Beitrag) (ansehen|sehen)/i)], 15000);
  if (!label) {
    if (privat) throw new Fehler("sichtbarkeit", "Einstellung „Wer kann das sehen“ nicht gefunden – privat posten nicht sicher möglich, abgebrochen.");
    return;
  }
  const box = label.locator("xpath=ancestor::*[.//*[@role='combobox'] or .//button or .//select][1]");
  const want = privat ? ONLY_ME : EVERYONE;
  const select = box.locator("select");
  let current;
  if (await select.count()) {
    const opts = await select.first().locator("option").allInnerTexts();
    const pick = opts.find((o) => want.test(o.trim()));
    if (pick) await select.first().selectOption({ label: pick });
    await sleep(800);
    // nur die gewählte Option zählt (innerText der Box enthielte alle Optionen)
    current = async () => select.first().evaluate((s) => (s.options[s.selectedIndex] || {}).text || "").catch(() => "");
  } else {
    // nicht das Beschreibungsfeld erwischen (kann ebenfalls role=combobox haben)
    const trigger = box.locator("[role='combobox']:not([contenteditable]), button:not([contenteditable])").first();
    await trigger.click({ timeout: 5000 }).catch(() => {});
    const opt = await waitFind(page, [(f) => f.getByRole("option", { name: want }), (f) => f.getByText(want)], 8000);
    if (opt) await opt.click({ timeout: 5000 }).catch(() => {});
    await sleep(800);
    // der Auslöser zeigt den aktuellen Wert
    current = async () => trigger.innerText().catch(() => "");
  }
  const txt = String(await current()).trim();
  const ok = privat ? txt.split("\n").some((l) => ONLY_ME.test(l.trim())) : true;
  if (!ok) throw new Fehler("sichtbarkeit", "Konnte nicht auf „Nur ich“ stellen – abgebrochen, damit nichts öffentlich gepostet wird.");
}

async function upload(jobFile, profile, shot) {
  const job = JSON.parse(await fs.readFile(jobFile, "utf8"));
  const ctx = await openProfile(profile);
  const page = ctx.pages()[0] || (await ctx.newPage());
  let step = "start";
  try {
    step = "seite";
    await gotoStudio(page);

    step = "datei";
    const input = await waitFind(page, [(f) => f.locator("input[type='file'][accept*='video']"), (f) => f.locator("input[type='file']")], 60000, { visible: false });
    if (!input) throw new Fehler("seite", "Kein Datei-Feld auf der Upload-Seite gefunden.");
    await input.setInputFiles(job.video);

    // warten, bis TikTok das Video verarbeitet hat (Posten-Knopf wird aktiv)
    step = "hochladen";
    const end = Date.now() + 10 * 60 * 1000;
    let btn = null;
    while (Date.now() < end) {
      const err = await find(page, [(f) => f.getByText(/(Couldn't upload|Upload failed|Hochladen fehlgeschlagen|not supported)/i)]);
      if (err) throw new Fehler("hochladen", "TikTok meldet: " + (await err.innerText()).slice(0, 160));
      if (await captcha(page)) throw new Fehler("captcha", "TikTok zeigt ein Captcha (Bot-Prüfung) – abgebrochen.");
      btn = await find(page, POST_BTN);
      if (btn && (await enabled(btn))) break;
      btn = null;
      await sleep(2000);
    }
    if (!btn) throw new Fehler("hochladen", "Video wurde nach 10 Minuten nicht fertig verarbeitet.");

    step = "beschreibung";
    await setCaption(page, job.caption || "", job.tags || []);

    step = "sichtbarkeit";
    await dismissPopups(page);
    await setVisibility(page, job.privat !== false);

    step = "posten";
    await dismissPopups(page);
    btn = await find(page, POST_BTN);
    if (!btn || !(await enabled(btn))) throw new Fehler("posten", "Posten-Knopf nicht mehr aktiv.");
    await btn.click();

    // Rückfragen („Jetzt posten?“ bei laufender Inhaltsprüfung) bestätigen, dann auf ein klares Erfolgssignal warten
    const done = Date.now() + 120000;
    while (Date.now() < done) {
      if (/\/tiktokstudio\/content/.test(page.url())) break;
      const okText = await find(page, [(f) => f.getByText(/(Your video (has been|was) (uploaded|posted|published)|Video (published|posted)|Dein Video wurde (gepostet|veröffentlicht|hochgeladen))/i)]);
      if (okText) break;
      const errText = await find(page, [(f) => f.getByText(/(Couldn't post|Post failed|Something went wrong|Etwas ist schiefgelaufen|konnte nicht gepostet)/i)]);
      if (errText) throw new Fehler("posten", "TikTok meldet: " + (await errText.innerText()).slice(0, 160));
      if (await captcha(page)) throw new Fehler("captcha", "TikTok zeigt nach dem Posten ein Captcha – unklar, ob gepostet. Bitte im Konto nachsehen.");
      const confirm = await find(page, [(f) => f.getByRole("button", { name: /^(Post now|Jetzt posten|Post anyway|Trotzdem posten|Continue|Weiter)$/i })]);
      if (confirm) await confirm.click({ timeout: 3000 }).catch(() => {});
      await sleep(1500);
    }
    if (Date.now() >= done) throw new Fehler("posten", "Nach dem Klick auf „Posten“ kam keine Bestätigung – bitte im Konto nachsehen.");
    await sleep(2000);
    await page.screenshot({ path: shot }).catch(() => {});
    return { ok: true, privat: job.privat !== false, user: await username(ctx) };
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
