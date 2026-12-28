#!/usr/bin/env node
// TikTok-Upload über den Browser (tiktok.com/tiktokstudio) mit eigenem Clip-Konto – wird vom Rust-Backend aufgerufen.
// Inoffiziell: TikTok kann die Seite jederzeit umbauen. Darum viele Ausweich-Selektoren und bei jedem Fehler ein Screenshot.
//
//   node tiktok-web.mjs login  <cookie-datei> <profil-ordner> <screenshot.png>
//   node tiktok-web.mjs upload <auftrag.json> <profil-ordner> <screenshot.png>
//      auftrag.json: {"video": "...mp4", "caption": "Text", "tags": ["twitch"], "privat": true}
//   node tiktok-web.mjs stats  <profil-ordner> <screenshot.png>   (nur lesen: Aufrufe je Video)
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

// ---------- Sonnet-Hilfe, wenn ein Schritt hängt ----------
// Nur mit TT_HILFE_DIR (setzt das Backend beim Upload): Screenshot dorthin, Liste klickbarer Elemente als
// {"hilfe": …}-Zeile auf stdout, Antwort {"klick": nr|null, "grund": "…"} als Zeile auf stdin.
// Sonnet darf nur VORBEREITEN (Hinweis schließen o. Ä.) – danach läuft der normale Schritt noch einmal und prüft selbst.
// Gesperrt: Posten, Sichtbarkeit, Datei, Löschen/Verwerfen, Abmelden, Links, Einschalten. Captcha → kein Eingriff.

const HILFE_DIR = process.env.TT_HILFE_DIR || "";
const MAX_HILFE = 3;
const hilfeLog = [];
// Knopftexte, die nie per Hilfe geklickt werden (Teilstring, ohne \b – sonst greifen Umlaute nicht)
const GESPERRT = /(post|publish|veröffentlich|everyone|public|öffentlich|friends|freunde|only me|nur ich|privat|discard|verwerf|delete|lösch|remove|entfern|leave|verlass|log ?out|abmeld|sign ?out|replace|ersetz|schedule|zeitplan|captcha|verif|turn on|einschalt|aktivier|enable|upload|hochlad|edit video|bearbeit|draft|entwurf|save|speicher)/i;

let stdinLines = null;
function nextLine(ms) {
  if (!stdinLines) {
    stdinLines = { buf: "", queue: [], waiters: [], ended: false };
    const s = stdinLines;
    process.stdin.setEncoding("utf8");
    process.stdin.on("data", (d) => {
      s.buf += d;
      let i;
      while ((i = s.buf.indexOf("\n")) >= 0) {
        const line = s.buf.slice(0, i);
        s.buf = s.buf.slice(i + 1);
        const w = s.waiters.shift();
        if (w) w(line);
        else s.queue.push(line);
      }
    });
    process.stdin.on("end", () => {
      s.ended = true;
      for (const w of s.waiters.splice(0)) w(null);
    });
    process.stdin.on("error", () => {});
  }
  const s = stdinLines;
  if (s.queue.length) return Promise.resolve(s.queue.shift());
  if (s.ended) return Promise.resolve(null);
  return new Promise((resolve) => {
    let done = false;
    const w = (l) => { if (!done) { done = true; clearTimeout(t); resolve(l); } };
    const t = setTimeout(() => { done = true; s.waiters = s.waiters.filter((x) => x !== w); resolve(null); }, ms);
    s.waiters.push(w);
  });
}

/// Klickbare, sichtbare Elemente in allen Frames nummerieren (data-hilfe-nr); Gesperrtes kommt gar nicht erst in die Liste
async function collectClickables(page) {
  // Sichtbarkeitsbereich sperren (dort entscheidet nur setVisibility)
  const box = await visBox(page, 0);
  if (box) await box.evaluate((el) => el.setAttribute("data-hilfe-sperre", "1")).catch(() => {});
  // ebenso die Knopfleiste um „Posten“ (dort liegen „Save draft“, „Discard“ …)
  const post = await find(page, POST_BTN);
  if (post) await post.evaluate((el) => (el.parentElement || el).setAttribute("data-hilfe-sperre", "1")).catch(() => {});
  const list = [];
  let nr = 1;
  for (const f of page.frames()) {
    const part = await f
      .evaluate(
        ({ start, gesperrt }) => {
          const re = new RegExp(gesperrt, "i");
          document.querySelectorAll("[data-hilfe-nr]").forEach((e) => e.removeAttribute("data-hilfe-nr"));
          // keine Schalter/Tabs/Checkboxen: oft ohne Text (Sperrliste greift nicht) und räumen nie etwas weg
          const sel = "button, [role='button'], [role='menuitem'], [aria-label*='close' i], [aria-label*='schließen' i], [class*='close' i]";
          const cand = [];
          for (const el of document.querySelectorAll(sel)) {
            if (cand.length >= 300) break;
            const r = el.getBoundingClientRect();
            const st = getComputedStyle(el);
            if (r.width < 4 || r.height < 4 || st.visibility === "hidden" || st.display === "none" || Number(st.opacity) === 0) continue;
            if (r.bottom < 0 || r.right < 0 || r.top > innerHeight || r.left > innerWidth) continue;
            if (el.closest("a[href], [data-hilfe-sperre], [data-e2e='post_video_button'], [role='listbox'], [role='option'], select, [contenteditable='true'], [class*='captcha' i], [id*='captcha' i]")) continue;
            if (el.matches("input[type='file']") || el.querySelector("input[type='file'], [data-e2e='post_video_button']")) continue;
            // sichtbarer Text, dazu aria-label/title (Symbolknöpfe wie „✕“ sind sonst nicht unterscheidbar)
            const inner = (el.innerText || "").replace(/\s+/g, " ").trim();
            const label = (el.getAttribute("aria-label") || el.getAttribute("title") || "").replace(/\s+/g, " ").trim();
            const text = (inner && label && label !== inner ? `${inner} [${label}]` : inner || label).slice(0, 80);
            if (re.test(text)) continue;
            // liegt es oben (nicht verdeckt)?
            const top = document.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
            const oben = !!top && (top === el || el.contains(top));
            // umgebender Hinweis-/Dialogtext als Kontext
            const dlg = el.closest("[role='dialog'], [role='alertdialog'], [class*='modal' i], [class*='popup' i], [class*='popover' i], [class*='tooltip' i], [class*='guide' i]");
            const kontext = dlg ? (dlg.innerText || "").replace(/\s+/g, " ").trim().slice(0, 160) : "";
            cand.push({ el, text, oben, dialog: !!dlg, rolle: el.getAttribute("role") || el.tagName.toLowerCase(),
              box: { x: Math.round(r.left), y: Math.round(r.top), b: Math.round(r.width), h: Math.round(r.height) }, kontext });
          }
          // Hinweisfenster hängen meist am Ende der Seite → erst sortieren (oben, im Dialog), dann kürzen und nummerieren
          cand.sort((a, b) => Number(b.oben) * 2 + Number(b.dialog) - (Number(a.oben) * 2 + Number(a.dialog)));
          const out = [];
          let n = start;
          for (const c of cand.slice(0, 40)) {
            c.el.setAttribute("data-hilfe-nr", String(n));
            out.push({ nr: n++, text: c.text, rolle: c.rolle, oben: c.oben, kontext: c.kontext, box: c.box });
          }
          return out;
        },
        { start: nr, gesperrt: GESPERRT.source },
      )
      .catch(() => []);
    list.push(...part);
    nr += part.length;
  }
  // oben liegende zuerst (über alle Frames)
  return list.sort((a, b) => Number(b.oben) - Number(a.oben)).slice(0, 40);
}

/// Sonnet einmal fragen und ggf. klicken → true, wenn geklickt wurde
async function askHelp(page, step, ziel, err) {
  if (!HILFE_DIR || hilfeLog.length >= MAX_HILFE) return false;
  if (await captcha(page)) return false;
  const elemente = await collectClickables(page);
  if (!elemente.length) return false;
  await page.screenshot({ path: `${HILFE_DIR}/seite.png` }).catch(() => {});
  out({ hilfe: { schritt: step, ziel, fehler: String(err.message || err).slice(0, 300), bild: "seite.png", elemente } });
  const line = await nextLine(150000);
  let ans = null;
  try { ans = JSON.parse(line || "null"); } catch { ans = null; }
  const n = Number(ans?.klick);
  const el = elemente.find((e) => e.nr === n);
  if (!el) return false;
  // erneut prüfen, bevor geklickt wird
  if (GESPERRT.test(el.text)) return false;
  let target = null;
  for (const f of page.frames()) {
    const l = f.locator(`[data-hilfe-nr="${n}"]`);
    if (await l.count().catch(() => 0)) { target = l.first(); break; }
  }
  if (!target) return false;
  const ok = await target.click({ timeout: 5000 }).then(() => true, () => false);
  hilfeLog.push({ schritt: step, knopf: el.text || el.rolle, grund: String(ans.grund || "").slice(0, 160), ok });
  await sleep(1000);
  if (!/\/tiktokstudio\/upload/.test(page.url())) {
    throw new Fehler("hilfe", "Nach dem Hilfe-Klick ist die Upload-Seite weg – abgebrochen.");
  }
  return ok;
}

/// Schritt ausführen; hängt er, darf Sonnet bis zu zweimal etwas aus dem Weg klicken, danach läuft der Schritt erneut
async function withHelp(page, step, ziel, fn) {
  for (let round = 0; ; round++) {
    try {
      return await fn();
    } catch (e) {
      // der neueste Fehler zählt (z. B. „nicht mehr auf Nur ich“ nach einem Hilfe-Klick)
      if (["captcha", "nicht_angemeldet", "hilfe"].includes(e.code) || round >= 2) throw e;
      if (!(await askHelp(page, step, ziel, e).catch((x) => { if (x.code === "hilfe") throw x; return false; }))) throw e;
    }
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

/// Bereich „Wer kann das sehen“ (Label → nächster Vorfahr mit Auswahl)
async function visBox(page, ms) {
  const finders = [(f) => f.getByText(/Who can (watch|view|see) this (video|post)|Wer kann (dieses Video|diesen Beitrag) (ansehen|sehen)/i)];
  const label = ms ? await waitFind(page, finders, ms) : await find(page, finders);
  if (!label) return null;
  return label.locator("xpath=ancestor::*[.//*[@role='combobox'] or .//button or .//select][1]");
}

/// Auslöser des eigenen Dropdowns (nicht das Beschreibungsfeld, das ebenfalls role=combobox haben kann)
const visTrigger = (box) => box.locator("[role='combobox']:not([contenteditable]), button:not([contenteditable])").first();

/// aktuell gewählte Sichtbarkeit (nur die gewählte Option – innerText der Box enthielte alle)
async function currentVis(box) {
  const select = box.locator("select");
  if (await select.count()) return select.first().evaluate((s) => (s.options[s.selectedIndex] || {}).text || "").catch(() => "");
  return visTrigger(box).innerText().catch(() => "");
}

/// Steht es wirklich auf „Nur ich“? Sonst abbrechen – direkt vor dem Posten noch einmal (auch nach Hilfe-Klicks)
async function checkOnlyMe(page, ms = 5000) {
  const box = await visBox(page, ms);
  if (!box) throw new Fehler("sichtbarkeit", "Einstellung „Wer kann das sehen“ nicht gefunden – privat posten nicht sicher möglich, abgebrochen.");
  const txt = String(await currentVis(box)).trim();
  if (!txt.split("\n").some((l) => ONLY_ME.test(l.trim()))) {
    throw new Fehler("sichtbarkeit", "Konnte nicht auf „Nur ich“ stellen – abgebrochen, damit nichts öffentlich gepostet wird.");
  }
}

/// Sichtbarkeit einstellen. Bei „privat“ wird abgebrochen, wenn es nicht sicher klappt – lieber kein Post als ein öffentlicher.
async function setVisibility(page, privat) {
  const box = await visBox(page, 15000);
  if (!box) {
    if (privat) throw new Fehler("sichtbarkeit", "Einstellung „Wer kann das sehen“ nicht gefunden – privat posten nicht sicher möglich, abgebrochen.");
    return;
  }
  const want = privat ? ONLY_ME : EVERYONE;
  const select = box.locator("select");
  if (await select.count()) {
    const opts = await select.first().locator("option").allInnerTexts();
    const pick = opts.find((o) => want.test(o.trim()));
    if (pick) await select.first().selectOption({ label: pick });
  } else {
    const trigger = visTrigger(box);
    await trigger.click({ timeout: 5000 }).catch(() => {});
    const opt = await waitFind(page, [(f) => f.getByRole("option", { name: want }), (f) => f.getByText(want)], 8000);
    if (opt) await opt.click({ timeout: 5000 }).catch(() => {});
  }
  await sleep(800);
  if (privat) await checkOnlyMe(page);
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

    const privat = job.privat !== false;
    step = "beschreibung";
    await withHelp(page, step, "Beschreibungsfeld anklicken und Text eintragen", () => setCaption(page, job.caption || "", job.tags || []));

    step = "sichtbarkeit";
    await dismissPopups(page);
    await withHelp(page, step, "Auswahl „Wer kann das sehen“ öffnen", () => setVisibility(page, privat));

    step = "posten";
    await dismissPopups(page);
    let btn2 = null;
    await withHelp(page, step, "Posten-Knopf freilegen (nicht selbst posten)", async () => {
      const b = await find(page, POST_BTN);
      if (!b || !(await enabled(b))) throw new Fehler("posten", "Posten-Knopf nicht mehr aktiv.");
      // nur Probe (trial): ist er klickbar oder liegt etwas darüber? Der echte Klick kommt danach genau einmal.
      await b.click({ trial: true, timeout: 10000 });
      btn2 = b;
    });
    // Hilfe-Klicks könnten die Sichtbarkeit verstellt haben → unmittelbar vorher erneut prüfen
    if (privat) await checkOnlyMe(page);
    await btn2.click({ timeout: 10000 });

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
    return { ok: true, privat, user: await username(ctx), hilfe: hilfeLog };
  } catch (e) {
    await page.screenshot({ path: shot }).catch(() => {});
    if (!e.code) e.code = step;
    throw e;
  } finally {
    await ctx.close().catch(() => {});
  }
}

// ---------- Statistik (nur lesen) ----------

// Zahl aus allem, was TikTok liefert (Zahl, "1234", "1.2K")
function zahl(v) {
  if (typeof v === "number" && isFinite(v)) return Math.max(0, Math.floor(v));
  const m = String(v ?? "").replace(/\s/g, "").match(/^([\d.,]+)([KMB]?)$/i);
  if (!m) return 0;
  const f = { "": 1, K: 1e3, M: 1e6, B: 1e9 }[m[2].toUpperCase()];
  const n = f === 1 ? Number(m[1].replace(/[.,]/g, "")) : Number(m[1].replace(",", "."));
  return isFinite(n) ? Math.floor(n * f) : 0;
}

const erstes = (o, namen) => {
  for (const n of namen) if (o && o[n] != null && typeof o[n] !== "object") return o[n];
  return undefined;
};

// Hinweis-Felder am Video (gesperrt, in Prüfung, Verstoß …): nur der Feldname, nie fremder Text
function hinweisAus(o) {
  const treffer = [];
  for (const [k, v] of Object.entries(o || {})) {
    if (!/take_?down|violat|review|removed|restrict|warn|punish|banned/i.test(k)) continue;
    const an = v === true || (typeof v === "number" && v !== 0) || (typeof v === "string" && v && v !== "0" && v !== "false");
    if (an) treffer.push(k.replace(/[^A-Za-z_]/g, "").slice(0, 30));
  }
  return treffer.slice(0, 3).join(", ");
}

// Video-Einträge in einer beliebigen JSON-Antwort finden (Aufbau der Studio-Antworten ist nicht dokumentiert)
function videosAus(json, gefunden, tiefe = 0) {
  if (!json || typeof json !== "object" || tiefe > 8) return;
  if (Array.isArray(json)) {
    for (const x of json.slice(0, 200)) videosAus(x, gefunden, tiefe + 1);
    return;
  }
  const id = String(erstes(json, ["item_id", "aweme_id", "video_id", "id"]) ?? "");
  const st = json.stats || json.statistics || json.statsV2 || json;
  const views = erstes(st, ["playCount", "play_count", "vv", "view_count", "views", "video_views"]);
  if (/^\d{15,22}$/.test(id) && views != null) {
    gefunden.set(id, {
      id,
      text: String(erstes(json, ["desc", "title", "caption", "text"]) ?? "").slice(0, 200),
      at: zahl(erstes(json, ["createTime", "create_time", "post_time", "publish_time"])),
      views: zahl(views),
      likes: zahl(erstes(st, ["diggCount", "digg_count", "like_count", "likes"])),
      kommentare: zahl(erstes(st, ["commentCount", "comment_count", "comments"])),
      hinweis: hinweisAus(json),
    });
    return;
  }
  for (const v of Object.values(json)) if (v && typeof v === "object") videosAus(v, gefunden, tiefe + 1);
}

// Rückfall: Zeilen der Beitragsliste aus der Seite lesen (erste Zahl der Zeile = Aufrufe)
async function videosAusSeite(page, gefunden) {
  const zeilen = await page
    .evaluate(() =>
      [...document.querySelectorAll("a[href*='/video/']")].slice(0, 100).map((a) => {
        const z = a.closest("tr, [role='row'], li, [class*='row' i], [class*='item' i]") || a.parentElement;
        return { href: a.getAttribute("href") || "", titel: (a.textContent || "").trim().slice(0, 200), text: (z?.innerText || "").slice(0, 600) };
      })
    )
    .catch(() => []);
  for (const z of zeilen) {
    const id = (z.href.match(/\/video\/(\d{15,22})/) || [])[1];
    if (!id || gefunden.has(id)) continue;
    const rest = z.text.replace(z.titel, " ");
    const n = [...rest.matchAll(/(?:^|\s)(\d[\d.,]*[KMB]?)(?=\s|$)/gi)].map((m) => zahl(m[1]));
    if (!n.length) continue;
    gefunden.set(id, { id, text: z.titel, at: 0, views: n[0], likes: n[1] || 0, kommentare: n[2] || 0, hinweis: "" });
  }
}

async function stats(profile, shot) {
  const ctx = await openProfile(profile);
  const page = ctx.pages()[0] || (await ctx.newPage());
  const gefunden = new Map();
  page.on("response", async (r) => {
    try {
      if (!/list|post|item|content/i.test(new URL(r.url()).pathname)) return;
      if (!/json/i.test(r.headers()["content-type"] || "")) return;
      videosAus(await r.json(), gefunden);
    } catch {
      /* keine JSON-Antwort */
    }
  });
  const warte = async (ms) => {
    const end = Date.now() + ms;
    while (Date.now() < end && !gefunden.size) await sleep(500);
    if (gefunden.size) await sleep(2500);
  };
  try {
    await page.goto(`${BASE}/tiktokstudio/content?lang=en`, { waitUntil: "domcontentloaded", timeout: 60000 });
    await sleep(4000);
    if (/\/login/.test(page.url())) throw new Fehler("nicht_angemeldet", "Nicht (mehr) bei TikTok angemeldet.");
    if (await captcha(page)) throw new Fehler("captcha", "TikTok zeigt ein Captcha (Bot-Prüfung).");
    await warte(15000);
    if (!gefunden.size) await videosAusSeite(page, gefunden);
    const user = await username(ctx);
    // Rückfall: eigenes Profil (lädt die Beitragsliste samt Zahlen)
    if (!gefunden.size && /^[\w.]{2,30}$/.test(user)) {
      await page.goto(`${BASE}/@${user}?lang=en`, { waitUntil: "domcontentloaded", timeout: 60000 }).catch(() => {});
      if (await captcha(page)) throw new Fehler("captcha", "TikTok zeigt ein Captcha (Bot-Prüfung).");
      await warte(15000);
    }
    await page.screenshot({ path: shot }).catch(() => {});
    const videos = [...gefunden.values()].sort((a, b) => b.at - a.at || (b.id > a.id ? 1 : -1)).slice(0, 60);
    return { ok: true, user, videos };
  } catch (e) {
    await page.screenshot({ path: shot }).catch(() => {});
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
  else if (cmd === "stats" && a && b) res = await stats(a, b);
  else throw new Fehler("aufruf", "Aufruf: login <cookie-datei> <profil> <shot> | upload <auftrag.json> <profil> <shot> | stats <profil> <shot>");
  out(res);
  process.exit(0);
} catch (e) {
  out({ ok: false, code: e.code || "fehler", fehler: String(e.message || e).slice(0, 400), hilfe: hilfeLog });
  process.exit(1);
}
