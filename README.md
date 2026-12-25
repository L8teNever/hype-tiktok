# hype-tiktok

Twitch-Clip-Scout mit Claude. Ein Rust-Backend mit Weboberfläche, das als ein Docker-Container läuft:

1. Es fragt regelmäßig die **neuen Clips** deiner Twitch-Kanäle ab (Twitch Helix API).
2. **Claude Haiku** sortiert alle neuen Clips eines Durchlaufs in einem Aufruf vor („könnte interessant sein?“).
3. Für jeden Kandidaten schaut **Claude Sonnet** genauer hin (Metadaten + Vorschaubild) und schlägt eine TikTok-Hook vor.
4. Sagen **beide Ja**, erscheint der Clip mit Link auf der Seite.
5. Optional: Mit verbundenem **TikTok-Konto** wird der Clip heruntergeladen (yt-dlp), mit ffmpeg ins Hochformat
   (1080×1920, unscharfer Hintergrund, „twitch.tv/kanal“) gebracht und als **Entwurf** in dein TikTok-Postfach geladen –
   per Knopf oder automatisch.

Claude läuft über die **Claude-Code-CLI im Container** – du meldest dich auf der Seite per Link mit deinem
Claude-Abo (Pro/Max) an, es wird kein API-Key gebraucht.

> Die Agenten sehen kein Video. Sie urteilen über Titel, Spiel, Dauer, Alter, Views und (Sonnet) das Vorschaubild,
> dazu ein starkes Signal: wie viele Zuschauer im selben Moment (±2 Min.) ebenfalls geclippt haben.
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

### TikTok-App (optional)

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
| `DATA_DIR` | `/data` | Volume (Login, `state.json`, `tiktok.json`) |
| `TIKTOK_CLIENT_KEY`, `TIKTOK_CLIENT_SECRET` | – | TikTok-App (nur für den Upload) |
| `TIKTOK_REDIRECT_URI` | aus Host-Header | feste Callback-URL, z. B. `https://tiktok.example.com/api/tiktok/callback` |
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
