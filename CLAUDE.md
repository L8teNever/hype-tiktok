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
- Testen ohne Login/Twitch: `CLAUDE_BIN` auf ein Fake-Skript, `TWITCH_API_URL`/`TWITCH_AUTH_URL` auf einen lokalen Stub;
  TikTok: `TIKTOK_API_URL`/`TIKTOK_AUTH_URL` auf einen Stub, `YTDLP_BIN` auf ein Skript, das eine Beispiel-MP4 kopiert.
- TikTok-API kann nur Entwürfe (inbox, max. 5 ungepostete/24 h), keine Beschreibung. Direkt gepostet wird nur im
  Browser-Modus (inoffiziell, eigenes Clip-Konto, max. 10/Tag). Regeln dort: Cookie nie loggen/zurückgeben,
  bei „privat“ abbrechen statt öffentlich posten, Erfolg nur bei eindeutigem Signal, kein Captcha-Lösen, keine Wiederholungsschleifen.
- Browser-Modus testen: `node scripts/test/stub-studio.mjs` (Nachbau von TikTok Studio), Skript mit `TT_BASE_URL=http://127.0.0.1:9911`
  und `TT_HEADLESS=1`; Ende-zu-Ende über das Backend: `scripts/test/e2e-web.sh` (braucht Playwright in `/opt/tiktok-web`, ffmpeg).
- Texte und Kommentare auf Deutsch.
- Prüfen: `cargo build --locked` ohne Warnungen, `cargo test`; Oberfläche im Browser testen.
