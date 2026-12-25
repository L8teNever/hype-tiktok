# hype-tiktok

Twitch-Clip-Scout mit Claude. Ein Rust-Backend mit Weboberfläche, das als ein Docker-Container läuft:

1. Es fragt regelmäßig die **neuen Clips** deiner Twitch-Kanäle ab (Twitch Helix API).
2. **Claude Haiku** sortiert alle neuen Clips eines Durchlaufs in einem Aufruf vor („könnte interessant sein?“).
3. Für jeden Kandidaten schaut **Claude Sonnet** genauer hin (Metadaten + der Clip selbst: 9 Standbilder über die ganze Länge und der Ton als Text) und schlägt eine TikTok-Hook vor.
   Zeigt der Clip Nacktheit oder sexuelle Inhalte (auch bei Spielfiguren), wird er immer aussortiert – das verstößt gegen die TikTok-Richtlinien.
   Sonnet legt auch fest, wie der Clip ins Hochformat kommt (ganzes Bild, Zoom auf das Wichtige oder Facecam oben/Spiel unten, optional Text im Video).
   Mit „📱 Vorschau“ siehst du auf der Seite, wie das TikTok aussähe. „▶ Ganzes Video ansehen“ rendert das fertige Video (Schnitt, Hochformat, Text, Ton) und spielt es im Handy-Rahmen ab.
4. Sagen **beide Ja**, erscheint der Clip mit Link auf der Seite.
5. Optional: Mit verbundenem **TikTok-Konto** wird der Clip heruntergeladen (yt-dlp), mit ffmpeg ins Hochformat
   (1080×1920, unscharfer Hintergrund, „twitch.tv/kanal“) gebracht und zu TikTok hochgeladen – per Knopf oder automatisch.
   Standardweg ist der **Browser-Modus** (direkt posten mit Beschreibung), alternativ die offizielle API (nur Entwürfe).
   Hängt der Browser-Upload (z. B. ein neues TikTok-Hinweisfenster liegt über dem Formular oder ein Knopf sitzt woanders),
   schaut sich **Sonnet einen Screenshot** an und wählt, was weggeklickt wird. Posten, Sichtbarkeit und Löschen darf es
   dabei nie anklicken; „Nur ich“ wird vor dem Posten erneut geprüft. Was Sonnet geklickt hat, steht beim Treffer.

Claude läuft über die **Claude-Code-CLI im Container** – du meldest dich auf der Seite per Link mit deinem
Claude-Abo (Pro/Max) an, es wird kein API-Key gebraucht.

> Haiku sieht nur Metadaten (Titel, Spiel, Dauer, Alter, Views) und ein starkes Signal: wie viele Zuschauer im selben
> Moment (±2 Min.) ebenfalls geclippt haben. Für Sonnet lädt der Server den Clip (yt-dlp), baut daraus eine Bildtafel
> (3×3 Bilder mit Zeitstempel, ffmpeg) und schreibt den Ton lokal mit whisper.cpp (Modell „base“) ab. Klappt das nicht,
> gibt es als Rückfall das Vorschaubild. Auf der Karte steht, was Sonnet gesehen hat (👁 „9 Bilder + Ton“).
>
> **Mehr ansehen + selbst schneiden:** Wirkt der Clip abgeschnitten, kann Sonnet einmal „mehr sehen“ anfordern. Dann lädt
> der Server aus dem VOD ca. 1 Min. vor bis 2 Min. nach dem Clip (16 Bilder + Ton mit Zeitmarken). Sonnet bewertet neu und
> wählt den besten Bereich (5–180 s). Dieser Schnitt steht auf der Karte (✂) und wird statt des Clips hochgeladen.
> Ohne VOD (gelöscht, Sub-only) bleibt es beim Clip.
> Sonnet läuft dabei im Ordner `work/pruefung/<clip>/` und darf nur dort lesen (Read-Tool).
> Achtung: Clips tragen oft einfach den Stream-Titel, und frische Clips haben kaum Views.

## Start

```bash
cp .env.example .env   # Twitch-Daten eintragen
docker compose up -d --build
```

Dann `http://localhost:8080` öffnen:

- **Claude anmelden** → Link öffnen, bei claude.ai anmelden, Code einfügen (Login bleibt im Volume).
- **Einstellungen** → Kanäle eintragen (Name oder Link), Intervall und Kriterien anpassen.

### Twitch-App

Auf <https://dev.twitch.tv/console> eine App anlegen (OAuth-Redirect z. B. `http://localhost`, Typ „Vertraulich“),
dann Client-ID und Secret als `TWITCH_CLIENT_ID` / `TWITCH_CLIENT_SECRET` setzen. Es wird nur ein App-Token
(Client-Credentials) genutzt, kein Twitch-Login.

### TikTok über den Browser (Standard, inoffiziell)

Der Container steuert ein echtes Chromium (Playwright, unter `xvfb`) und lädt das Video über
`tiktok.com/tiktokstudio/upload` hoch – mit Beschreibung, Hashtags und wahlweise „Nur ich“ (privat).

- Verbinden: im normalen Browser mit dem (am besten eigenen Clip-)Konto bei TikTok anmelden, den Wert des Cookies
  `sessionid` (F12 → Application → Cookies) oder einen JSON-Export der Erweiterung „Cookie-Editor“ in
  Einstellungen → TikTok einfügen. Danach im normalen Browser **nicht abmelden** (das macht die Sitzung ungültig).
- Der Cookie wird nur ins Browser-Profil `/data/tiktok-web-profil` übernommen, die Eingabe sofort gelöscht.
- Zum Start „Nur ich“ an und „automatisch“ aus lassen; nach jedem Lauf gibt es einen Screenshot (Link in den Einstellungen).
- Captcha oder abgelaufene Sitzung → klare Fehlermeldung, der automatische Upload pausiert (auch nach 2 Fehlern in Folge).
  Es wird nichts automatisch gelöst oder wiederholt.
- **Risiko:** verstößt gegen die TikTok-Nutzungsbedingungen, kann das Konto sperren und bei Änderungen der Seite kaputtgehen.
  Höchstens 10 Videos am Tag.

### VPN nach Hause (optional, WireGuard z. B. aus der FritzBox)

Damit TikTok nicht die Rechenzentrums-IP des Servers sieht, kann **nur der TikTok-Browser** über den eigenen Anschluss laufen:
in der FritzBox unter Internet → Freigaben → VPN (WireGuard) eine Verbindung für ein **Einzelgerät** anlegen
(„Gesamten Internetverkehr über VPN senden“), die `.conf` herunterladen und unter Einstellungen → TikTok → „VPN nach Hause“ einfügen.

- Im Container baut `wireproxy` den Tunnel im Userspace (kein `NET_ADMIN`, keine Änderung am Host-Netz) und bietet
  einen SOCKS5-Proxy auf `127.0.0.1`. Nur Chromium geht darüber (WebRTC ohne Proxy gesperrt); Clips laden und Claude laufen direkt.
- Übernommen werden nur geprüfte Werte, nur IPv4 (`AllowedIPs` muss `0.0.0.0/0` enthalten). Die Datei liegt als
  `/data/wireproxy.conf` (0600), der Schlüssel wird nie angezeigt oder geloggt.
- Vor jedem Login/Upload wird durch den Tunnel die öffentliche IP abgefragt. Klappt das nicht, einmal neu starten
  (z. B. neue IP der FritzBox nach der Zwangstrennung), sonst **abbrechen** – mit eingetragenem VPN wird nie direkt gepostet.
- Die FritzBox muss per IPv4 erreichbar sein (bei DS-Lite ohne öffentliche IPv4 klappt es nicht, die Seite sagt das).

### TikTok-App (optional, offizielle API)

Auf <https://developers.tiktok.com> eine App mit **Login Kit** und **Content Posting API** (Scope `video.upload`)
anlegen, Redirect-URI `https://<deine-domain>/api/tiktok/callback` eintragen, dann `TIKTOK_CLIENT_KEY` /
`TIKTOK_CLIENT_SECRET` setzen und auf der Seite unter Einstellungen „TikTok verbinden“ klicken.

- TikTok erlaubt über die API nur **Entwürfe**: Posten (und Beschreibung) machst du in der TikTok-App.
- Höchstens **5 ungepostete Entwürfe pro 24 h** – das Tageslimit auf der Seite lässt sich auf 1–5 stellen.
- Achtung: Fremde Clips hochzuladen kann Urheberrechte der Streamer berühren.

## Umgebungsvariablen

| Variable | Standard | Bedeutung |
|---|---|---|
| `TWITCH_CLIENT_ID`, `TWITCH_CLIENT_SECRET` | – | Twitch-App (Pflicht für die Clip-Suche) |
| `TWITCH_CHANNELS` | – | Startliste der Kanäle (danach auf der Seite) |
| `POLL_INTERVAL_S` | `300` | Start-Intervall in Sekunden |
| `STAGE1_MODEL` / `STAGE2_MODEL` | `haiku` / `sonnet` | Modelle der beiden Stufen |
| `APP_PASSWORD` | – | Passwort für die Seite; ohne Passwort unbedingt z. B. Cloudflare Access davor |
| `RUN_TIMEOUT_S` | `300` | Höchstdauer eines Claude-Aufrufs |
| `DATA_DIR` | `/data` | Volume (Login, `state.json`, `tiktok.json`, `tiktok-web.json`, `tiktok-web-profil/`) |
| `TIKTOK_CLIENT_KEY`, `TIKTOK_CLIENT_SECRET` | – | TikTok-App (nur für den Upload) |
| `TIKTOK_REDIRECT_URI` | aus Host-Header | feste Callback-URL, z. B. `https://tiktok.example.com/api/tiktok/callback` |
| `WHISPER_BIN` | `whisper-cli` | whisper.cpp fürs Transkript |
| `WHISPER_MODEL` | `/opt/whisper/ggml-base.bin` | Whisper-Modell (im Image enthalten) |
| `WHISPER_THREADS` | `4` | CPU-Threads für Whisper |
| `TIKTOK_WEB_CMD` | `xvfb-run -a node /opt/tiktok-web/tiktok-web.mjs` | Browser-Upload-Skript (Befehl, an Leerzeichen getrennt) |
| `WIREPROXY_BIN` | `wireproxy` | WireGuard → SOCKS5 für das VPN (im Image enthalten) |
| `VPN_SOCKS_PORT` | `25344` | lokaler SOCKS5-Port des Tunnels |
| `VPN_CHECK_URL` | `https://api.ipify.org` | liefert die öffentliche IP als Text (Prüfung durch den Tunnel) |
| `YTDLP_BIN` / `FFMPEG_BIN` | `yt-dlp` / `ffmpeg` | Programme für Download und Schnitt (yt-dlp aktualisiert sich nach `/data/bin`) |

## Hinweise

- Beim Hinzufügen eines Kanals werden nur Clips ab jetzt bewertet (rückwirkend über „Neue Kanäle rückwirkend … Stunden“).
- Pro Durchlauf höchstens 60 neue Clips, Haiku bekommt sie in Paketen zu 20 – das schont das Abo-Limit.
- Schlägt ein Claude-Aufruf fehl, werden die Clips beim nächsten Durchlauf erneut versucht.

## Entwicklung

```bash
cargo build && cargo test
DATA_DIR=./data cargo run
```
