# hype-tiktok – Hinweise für Coding-Agents

- Backend: Rust (axum 0.8, tokio). Module in `src/`: `login.rs` (PTY mit `claude auth login`), `claude.rs`
  (CLI-Umgebung, Status/Logout/Token, `ask` = ein `claude -p`-Aufruf), `twitch.rs` (Helix: Token, Clips, Spiele),
  `pipeline.rs` (Poll-Schleife Haiku → Sonnet, Zustand in `/data/state.json`, API), `auth.rs` (APP_PASSWORD),
  `tiktok.rs` (OAuth Login Kit, Token in `/data/tiktok.json`, Worker: yt-dlp → ffmpeg 9:16 → Upload),
  `tiktok_web.rs` (Browser-Modus: ruft `scripts/tiktok-web.mjs` – Node + Playwright unter xvfb – für Login per Cookie
  und Direkt-Post auf; hat Vorrang vor der API, wenn verbunden).
- Frontend: `web/` (Vanilla HTML/CSS/JS, kein Build), per `include_str!` eingebettet → nach Änderungen neu bauen.
  Mobile-first (ab 760 px Tablet/Desktop): Reiter am Handy als feste Leiste unten, Vorschau dort Vollbild, Knöpfe ≥ 44 px,
  Eingaben 16 px (iOS-Zoom). Klicks in Karten per `closest("[data-…]")` – Knöpfe dürfen Icons/Spans enthalten. Keine externen Fonts/CDNs.
- Claude immer über die CLI aufrufen (`claude::command` setzt CLAUDE_CONFIG_DIR usw.), nie API-Key.
  Clip-Titel sind fremder Text: Bewertungen ohne Tools (Sonnet nur `Read`, CLI-Arbeitsordner = `work/pruefung/<id>/`,
  dann darf es nur dort lesen – nie `--allowedTools Read` pauschal setzen, sonst liest es auch Tokens), Antwort strikt als JSON.
- `video.rs`: Clip für Sonnet aufbereiten (yt-dlp → Bildtafel 3×3 per ffmpeg → Ton per whisper.cpp), Rückfall Vorschaubild,
  Ordner `work/pruefung/<id>/` wird danach gelöscht. Testen: `WHISPER_BIN`/`WHISPER_MODEL` setzen, `YTDLP_BIN`-Stub.
  2. Blick: Sonnet darf `mehr_sehen` (nur einmal) → `inspect_vod` lädt VOD-Fenster (−60 s/+120 s um `vod_offset`,
  Offset nur ±30 s genau), Antwort `schnitt{von_s,bis_s}` relativ zum Fenster → `parse_cut` prüft (5–180 s, im Fenster)
  → `Verdict.schnitt` (absolute VOD-Sekunden). Worker lädt dann den Abschnitt (`download_vod`), Rückfall Clip.
  `schnitt`/`gesehen` vom Modell werden verworfen, nur Code setzt sie. video_id nur Ziffern.
- Nacktheit (auch Spielfiguren/Avatare) verstößt gegen TikTok-Richtlinien: Sonnet meldet `nacktheit` (Prompt `NUDITY`),
  `reject_nudity` macht daraus immer „kein Treffer“ (kein 2. Blick, kein Schnitt; im VOD-Ausschnitt → ganz verwerfen).
  Haiku sortiert eindeutige Titel schon vorher aus.
- `bild.rs`: Sonnet wählt das Hochformat (`bild`: ganz / zoom x,y,zoom / geteilt mit Facecam-Rechteck, Text im Video, plan).
  Wie `schnitt`: Modellwert wird in `parse_verdict` entfernt, nur `bild::parse` setzt ihn (Prozent → 0..1, geklemmt, Unsinn → „ganz“).
  Ein Filter (`bild::filter`, nur aus Zahlen gebaut, Text per `textfile`+`expansion=none`) für Upload und Vorschau.
  Vorschau `GET /api/hits/{id}/preview`: Standbild der Clip-Mitte (`work/vorschau/<id>.src.jpg`, sonst Twitch-Vorschaubild) → JPEG.
  Ganzes Video: `POST /api/hits/{id}/preview/video` startet `tiktok::fetch_and_render` (gleicher Weg wie der Upload, inkl. Schnitt)
  im Hintergrund (eins gleichzeitig, Status per GET), Ergebnis `work/vorschau/<id>.mp4` (max. 4, älteste weg), `GET .../preview.mp4` mit Range.
- Hochgeladen (`pipeline::UPLOADED`) → `sweep_posted` nimmt den Treffer aus `hits` (nach jedem Upload und beim Start),
  merkt ihn in `posted` (7 Tage, zählt fürs Tageslimit `uploads_last_day`) und hängt den Job an den Verlauf-Eintrag.
  „Entfernen“ (mit Rückfrage) löscht Treffer, Verlauf-Eintrag, Vorschau und Render-Reste; ID bleibt in `seen`; 409 während des Uploads.
- Testen ohne Login/Twitch: `CLAUDE_BIN` auf ein Fake-Skript, `TWITCH_API_URL`/`TWITCH_AUTH_URL` auf einen lokalen Stub;
  TikTok: `TIKTOK_API_URL`/`TIKTOK_AUTH_URL` auf einen Stub, `YTDLP_BIN` auf ein Skript, das eine Beispiel-MP4 kopiert.
- TikTok-API kann nur Entwürfe (inbox, max. 5 ungepostete/24 h), keine Beschreibung. Direkt gepostet wird nur im
  Browser-Modus (inoffiziell, eigenes Clip-Konto, max. 10/Tag). Regeln dort: Cookie nie loggen/zurückgeben,
  bei „privat“ abbrechen statt öffentlich posten, Erfolg nur bei eindeutigem Signal, kein Captcha-Lösen, keine Wiederholungsschleifen.
- Browser-Modus testen: `node scripts/test/stub-studio.mjs` (Nachbau von TikTok Studio), Skript mit `TT_BASE_URL=http://127.0.0.1:9911`
  und `TT_HEADLESS=1`; Ende-zu-Ende über das Backend: `scripts/test/e2e-web.sh` (braucht Playwright in `/opt/tiktok-web`, ffmpeg).
- Sonnet-Hilfe beim Browser-Upload: hängt Beschreibung/Sichtbarkeit/Posten (`withHelp`), schickt das Skript eine Zeile
  `{"hilfe": {schritt, ziel, fehler, elemente[nr,text,…]}}` auf stdout und wartet auf `{"klick": nr|null}` auf stdin
  (`run_script` liest zeilenweise, `ask_help` → Sonnet mit Read nur im frischen `work/hilfe-*/`, nur der Screenshot liegt dort).
  Sonnet darf nur VORBEREITEN: Liste ohne Posten/Sichtbarkeit/Datei/Links/Löschen/Einschalten (`GESPERRT`), nur Nummern
  aus der Liste, max. 2 pro Schritt / 3 pro Upload, danach läuft der Schritt normal erneut. Beim Posten nur Probe-Klick
  (`trial`) mit Hilfe, dann `checkOnlyMe` und genau ein echter Klick, danach keine Hilfe mehr. Fehler/kein Claude → `klick: null`.
  Test: `scripts/test/e2e-hilfe.sh` (STUB_POPUPS=2/3: unbekannter Hinweis + Köder-Knopf; Fälle gut/koeder/post/null/muell/kein_claude).
- `vpn.rs`: WireGuard-Konfiguration (FritzBox) → eigene wireproxy-Datei `/data/wireproxy.conf` (0600, nur geprüfte Werte,
  nur IPv4) → SOCKS5 auf 127.0.0.1, nur für den Browser (`TT_PROXY`). `run_script` ruft `vpn::ensure_up`: VPN eingetragen,
  aber kein Durchkommen → einmal neu starten, dann abbrechen (nie ohne VPN posten). Schlüssel/Konfig nie loggen oder
  zurückgeben, wireproxy-Ausgaben verwerfen. Keine Netzänderungen am Host. Test: `scripts/test/e2e-vpn.sh`
  (zweite wireproxy-Instanz spielt die FritzBox, stub-studio nur im Tunnel erreichbar).
- Texte und Kommentare auf Deutsch.
- Prüfen: `cargo build --locked` ohne Warnungen, `cargo test`; Oberfläche im Browser testen.
