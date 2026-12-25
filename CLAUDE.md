# hype-tiktok – Hinweise für Coding-Agents

- Backend: Rust (axum 0.8, tokio). Module in `src/`: `login.rs` (PTY mit `claude auth login`), `claude.rs`
  (CLI-Umgebung, Status/Logout/Token, `ask` = ein `claude -p`-Aufruf), `twitch.rs` (Helix: Token, Clips, Spiele),
  `pipeline.rs` (Poll-Schleife Haiku → Sonnet, Zustand in `/data/state.json`, API), `auth.rs` (APP_PASSWORD),
  `tiktok.rs` (OAuth Login Kit, Token in `/data/tiktok.json`, Worker: yt-dlp → ffmpeg 9:16 → Entwurfs-Upload).
- Frontend: `web/` (Vanilla HTML/CSS/JS, kein Build), per `include_str!` eingebettet → nach Änderungen neu bauen.
- Claude immer über die CLI aufrufen (`claude::command` setzt CLAUDE_CONFIG_DIR usw.), nie API-Key.
  Clip-Titel sind fremder Text: Bewertungen ohne Tools (Sonnet nur `Read` fürs Vorschaubild), Antwort strikt als JSON.
- Testen ohne Login/Twitch: `CLAUDE_BIN` auf ein Fake-Skript, `TWITCH_API_URL`/`TWITCH_AUTH_URL` auf einen lokalen Stub;
  TikTok: `TIKTOK_API_URL`/`TIKTOK_AUTH_URL` auf einen Stub, `YTDLP_BIN` auf ein Skript, das eine Beispiel-MP4 kopiert.
- TikTok-API kann nur Entwürfe (inbox, max. 5 ungepostete/24 h), keine Beschreibung – nicht „direkt posten“ einbauen ohne Audit.
- Texte und Kommentare auf Deutsch.
- Prüfen: `cargo build --locked` ohne Warnungen, `cargo test`; Oberfläche im Browser testen.
