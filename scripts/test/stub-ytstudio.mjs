// Kleiner Nachbau des Upload-Fensters von YouTube Studio für Tests von youtube-web.mjs (YT_BASE_URL=http://127.0.0.1:9912).
// Angemeldet ist, wer den Cookie SID=gut hat. Was veröffentlicht wurde, steht unter /log.
// STUB_LIMIT=1 → nach der Dateiwahl „Daily upload limit reached“. STUB_LIMIT=2 → Felder gesperrt, die Meldung kommt erst nach 4,5 s (wie im echten Studio). STUB_LIMIT=3 → nur „Verarbeitung abgebrochen“ (gilt auch als Limit).
// STUB_SPRUNG=1 → wie das echte Studio: beim ersten Tippen in die Beschreibung setzt es den Titel auf den Dateinamen zurück
// und holt den Cursor an dessen Anfang (der Rest der Beschreibung landete sonst im Titel).
import http from "node:http";

const PORT = Number(process.env.STUB_PORT || 9912);
const log = [];
const radio = (name, text) => `<div role="radio" name="${name}" aria-checked="false" tabindex="0" style="display:block;padding:6px">${text}</div>`;

const page = `<!doctype html><html><body>
<ytcp-uploads-dialog id="dlg" style="display:block">
  <ytcp-uploads-file-picker><input type="file" name="Filedata" id="f"></ytcp-uploads-file-picker>
  <div id="form" hidden>
    <a class="ytcp-video-info" href="https://youtu.be/stub12345">https://youtu.be/stub12345</a>
    <p id="prog">Uploading 40% ...</p>
    <section data-s="0">
      <div id="title-textarea"><div id="textbox" contenteditable="true" style="border:1px solid #999;min-height:24px">sample.tiktok</div></div>
      <div id="description-textarea"><div id="textbox" contenteditable="true" style="border:1px solid #999;min-height:60px"></div></div>
      ${radio("VIDEO_MADE_FOR_KIDS_MFK", "Yes, it's made for kids")}${radio("VIDEO_MADE_FOR_KIDS_NOT_MFK", "No, it's not made for kids")}
    </section>
    <section data-s="1" hidden>Video elements</section>
    <section data-s="2" hidden>Checks</section>
    <section data-s="3" hidden>${radio("PRIVATE", "Private")}${radio("UNLISTED", "Unlisted")}${radio("PUBLIC", "Public")}</section>
    <button id="next-button">Next</button>
    <button id="done-button" aria-disabled="true">Publish</button>
  </div>
</ytcp-uploads-dialog>
<script>
let s = 0, fertig = false, titel = '', text = '';
const q = (x) => document.querySelector(x);
q('#f').onchange = () => {
  q('#form').hidden = false;
  ${process.env.STUB_LIMIT === "1" ? "q('#prog').textContent = 'Daily upload limit reached'; return;" : ""}
  ${process.env.STUB_LIMIT === "3" ? "q('#prog').textContent = 'Verarbeitung abgebrochen'; return;" : ""}
  ${process.env.STUB_LIMIT === "2" ? "document.querySelectorAll('#textbox').forEach((t) => { t.contentEditable = 'false'; }); setTimeout(() => { q('#prog').textContent = 'Tägliches Upload-Limit erreicht'; }, 4500); return;" : ""}
  setTimeout(() => { q('#prog').textContent = 'Upload complete ... Processing will begin shortly'; fertig = true; q('#done-button').setAttribute('aria-disabled', 'false'); }, 3000);
};
${process.env.STUB_SPRUNG === "1" ? `{
  const t = document.querySelectorAll('#textbox'); let war = false;
  t[0].addEventListener('keydown', (e) => { if (e.key === 'Enter') e.preventDefault(); });
  t[1].addEventListener('input', () => {
    if (war) return; war = true;
    t[0].textContent = 'sample.tiktok'; t[0].focus();
    const r = document.createRange(); r.selectNodeContents(t[0]); r.collapse(true);
    const sel = getSelection(); sel.removeAllRanges(); sel.addRange(r);
  });
}` : ""}
document.querySelectorAll('[role=radio]').forEach(r => r.onclick = () => {
  r.parentElement.querySelectorAll('[role=radio]').forEach(o => o.setAttribute('aria-checked', 'false'));
  r.setAttribute('aria-checked', 'true');
});
q('#next-button').onclick = () => {
  if (s >= 3) return;
  // Texte lesen, solange die Felder sichtbar sind (innerText kennt Umbrüche nur mit Layout)
  if (s === 0) { const t = document.querySelectorAll('#textbox'); titel = t[0].innerText; text = t[1].innerText; }
  q('[data-s="' + s + '"]').hidden = true; s++; q('[data-s="' + s + '"]').hidden = false;
};
q('#done-button').onclick = async () => {
  if (!fertig) return;
  const on = (n) => q('[name=' + n + ']').getAttribute('aria-checked') === 'true';
  await fetch('/post', { method: 'POST', body: JSON.stringify({
    titel, text,
    kinder: on('VIDEO_MADE_FOR_KIDS_MFK'), nicht_kinder: on('VIDEO_MADE_FOR_KIDS_NOT_MFK'),
    sicht: on('PUBLIC') ? 'PUBLIC' : on('PRIVATE') ? 'PRIVATE' : on('UNLISTED') ? 'UNLISTED' : '', datei: q('#f').files[0]?.size || 0 }) });
  q('#dlg').remove();
  document.body.insertAdjacentHTML('beforeend', '<ytcp-video-share-dialog style="display:block">Video published</ytcp-video-share-dialog>');
};
</script></body></html>`;

http.createServer((req, res) => {
  const url = new URL(req.url, "http://x");
  if (url.pathname === "/log") return res.end(JSON.stringify(log));
  if (url.pathname === "/post" && req.method === "POST") {
    let b = "";
    req.on("data", (c) => (b += c));
    return req.on("end", () => { try { log.push(JSON.parse(b)); } catch { /* egal */ } res.end("ok"); });
  }
  // Anmeldeseite (für das Anmelde-Fenster): Passwort „richtig“ setzt die Sitzung
  if (url.pathname === "/login" && req.method === "POST") {
    let b = "";
    req.on("data", (c) => (b += c));
    return req.on("end", () => {
      const gut = new URLSearchParams(b).get("pw") === "richtig";
      res.writeHead(302, gut ? { location: "/upload", "set-cookie": "SID=gut; Path=/; Max-Age=86400" } : { location: "/login" });
      res.end();
    });
  }
  if (url.pathname === "/login") {
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    return res.end(`<html><body style="margin:0;font:20px sans-serif"><h1>Sign in</h1>
      <form method="post" action="/login"><input name="pw" type="password" autofocus style="display:block;width:300px;height:60px;font-size:20px">
      <button style="display:block;width:300px;height:60px;margin-top:20px">Next</button></form></body></html>`);
  }
  // Inhalts-Liste (Statistik)
  if (url.pathname === "/videos") {
    if (!/(^|;\s*)SID=gut(;|$)/.test(req.headers.cookie || "")) { res.writeHead(302, { location: "/login" }); return res.end(); }
    const zeile = (id, titel, views, hinweis) => `<ytcp-video-row style="display:block"><a id="video-title" href="/video/${id}/edit">${titel}</a>
      <div class="tablecell-visibility">Public</div><div class="tablecell-restrictions">${hinweis}</div>
      <div class="tablecell-views">${views}</div><div class="tablecell-comments">2</div></ytcp-video-row>`;
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    return res.end(`<html><body>${zeile("abcDEF12345", "Er fällt einfach um", "1,234", "None")}${zeile("zzzYYY98765", "Mit Musik", "56", "Copyright")}</body></html>`);
  }
  if (url.pathname === "/upload") {
    if (!/(^|;\s*)SID=gut(;|$)/.test(req.headers.cookie || "")) { res.writeHead(302, { location: "/login" }); return res.end(); }
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    return res.end(page);
  }
  res.writeHead(404); res.end("nix");
}).listen(PORT, "127.0.0.1");
