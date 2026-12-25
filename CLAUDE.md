# hype-tiktok – Hinweise für Coding-Agents

- Backend: Rust (axum 0.8, tokio). Module in `src/`: `login.rs` (PTY mit `claude auth login`), `claude.rs`
  (CLI-Umgebung, Status/Logout/Token, `ask` = ein `claude -p`-Aufruf), `twitch.rs` (Helix: Token, Clips, Spiele),
  `pipeline.rs` (Poll-Schleife Haiku → Sonnet, Zustand in `/data/state.json`, API), `auth.rs` (APP_PASSWORD),
  `tiktok.rs` (OAuth Login Kit, Token in `/data/tiktok.json`, Worker: yt-dlp → ffmpeg 9:16 → Upload),
  `tiktok_web.rs` (Browser-Modus: ruft `scripts/tiktok-web.mjs` – Node + Playwright unter xvfb – für Login per Cookie
  und Direkt-Post auf; hat Vorrang vor der API, wenn verbunden).
- Frontend: `web/` (Vanilla HTML/CSS/JS, kein Build), per `include_str!` eingebettet → nach Änderungen neu bauen.
- Claude immer über die CLI aufrufen (`claude::command` setzt CLAUDE_CONFIG_DIR usw.), nie API-Key.
  Clip-Titel sind fremder Text: Bewertungen ohne Tools (Sonnet nur `Read`, CLI-Arbeitsordner = `work/pruefung/<id>/`,
  dann darf es nur dort lesen – nie `--allowedTools Read` pauschal setzen, sonst liest es auch Tokens), Antwort strikt als JSON.
- `video.rs`: Clip für Sonnet aufbereiten (yt-dlp → Bildtafel 3×3 per ffmpeg → Ton per whisper.cpp), Rückfall Vorschaubild,
  Ordner `work/pruefung/<id>/` wird danach gelöscht. Testen: `WHISPER_BIN`/`WHISPER_MODEL` setzen, `YTDLP_BIN`-Stub.
  2. Blick: Sonnet darf `mehr_sehen` (nur einmal) → `inspect_vod` lädt VOD-Fenster (−60 s/+120 s um `vod_offset`,
  Offset nur ±30 s genau), Antwort `schnitt{von_s,bis_s}` relativ zum Fenster → `parse_cut` prüft (5–180 s, im Fenster)
  → `Verdict.schnitt` (absolute VOD-Sekunden). Worker lädt dann den Abschnitt (`download_vod`), Rückfall Clip.
  `schnitt`/`gesehen` vom Modell werden verworfen, nur Code setzt sie. video_id nur Ziffern.
- Testen ohne Login/Twitch: `CLAUDE_BIN` auf ein Fake-Skript, `TWITCH_API_URL`/`TWITCH_AUTH_URL` auf einen lokalen Stub;
  TikTok: `TIKTOK_API_URL`/`TIKTOK_AUTH_URL` auf einen Stub, `YTDLP_BIN` auf ein Skript, das eine Beispiel-MP4 kopiert.
- TikTok-API kann nur Entwürfe (inbox, max. 5 ungepostete/24 h), keine Beschreibung. Direkt gepostet wird nur im
  Browser-Modus (inoffiziell, eigenes Clip-Konto, max. 10/Tag). Regeln dort: Cookie nie loggen/zurückgeben,
  bei „privat“ abbrechen statt öffentlich posten, Erfolg nur bei eindeutigem Signal, kein Captcha-Lösen, keine Wiederholungsschleifen.
- Browser-Modus testen: `node scripts/test/stub-studio.mjs` (Nachbau von TikTok Studio), Skript mit `TT_BASE_URL=http://127.0.0.1:9911`
  und `TT_HEADLESS=1`; Ende-zu-Ende über das Backend: `scripts/test/e2e-web.sh` (braucht Playwright in `/opt/tiktok-web`, ffmpeg).
- `vpn.rs`: WireGuard-Konfiguration (FritzBox) → eigene wireproxy-Datei `/data/wireproxy.conf` (0600, nur geprüfte Werte,
  nur IPv4) → SOCKS5 auf 127.0.0.1, nur für den Browser (`TT_PROXY`). `run_script` ruft `vpn::ensure_up`: VPN eingetragen,
  aber kein Durchkommen → einmal neu starten, dann abbrechen (nie ohne VPN posten). Schlüssel/Konfig nie loggen oder
  zurückgeben, wireproxy-Ausgaben verwerfen. Keine Netzänderungen am Host. Test: `scripts/test/e2e-vpn.sh`
  (zweite wireproxy-Instanz spielt die FritzBox, stub-studio nur im Tunnel erreichbar).
- Texte und Kommentare auf Deutsch.
- Prüfen: `cargo build --locked` ohne Warnungen, `cargo test`; Oberfläche im Browser testen.
