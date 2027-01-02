# hype-tiktok – Hinweise für Coding-Agents

- Backend: Rust (axum 0.8, tokio). Module in `src/`: `login.rs` (PTY mit `claude auth login`), `claude.rs`
  (CLI-Umgebung, Status/Logout/Token, `ask` = ein `claude -p`-Aufruf), `twitch.rs` (Helix: Token, Clips, Spiele),
  `pipeline.rs` (Poll-Schleife Haiku → Sonnet, Zustand in `/data/state.json`, API), `auth.rs` (APP_PASSWORD),
  Parallel: Haiku-Pakete gleichzeitig; Sonnet läuft NEBEN der Poll-Schleife (`App.pruef`, `pumpen`): Poll holt Clips
  (neueste zuerst, ohne `unterwegs`/pausierte), Haiku, legt Szenen-Gruppen in die Schlange und ist fertig. Je Gruppe ein Task,
  Clips einer Szene darin nacheinander (sonst doppelte Treffer), neueste Szene zuerst, gleichzeitig höchstens Einstellung
  `parallel` (1–20, Standard 10). Clip mit gleicher Szene wie ein `unterwegs`-Clip → zurückstellen (nächster Poll, dann
  `als_doppelt`). Schlange max. `MAX_SCHLANGE`; Fehler → Pause (`VERSUCH_PAUSE_S`×n), nach `MAX_VERSUCHE` gilt er als gesehen.
  Clips aus alten Streams (`alte_streams_raus`: Beginn der Aufzeichnung per Helix `/videos` + `vod_offset` liegt > `ALT_STREAM_S` = 24 h vor der
  Erstellzeit) kommen direkt nach `seen` – kein Haiku, kein Verlauf; ohne Aufzeichnung/bei Twitch-Fehler bleibt der Clip.
  `Platz` (Drop) gibt den Platz immer frei. Oberfläche: `pruefung{aktiv,wartend}` in `/api/state`. Whisper (Prüfung und Untertitel)
  zusätzlich über `App.rechnen` (2 gleichzeitig, CPU); Untertitel/Zensur beim Posten NUR über NVIDIA (gehostet, `nvidia.rs`) oder den PC-Helfer, in dieser Reihenfolge (Server rechnet Whisper nie selbst; beides weg → Video ohne Untertitel und ohne Piep). Stream-Ausschnitt zum Ansehen: Zeitlimit 150 s (`VOD_ANSEHEN_S`).
  `tiktok.rs` (OAuth Login Kit, Token in `/data/tiktok.json`, Worker: yt-dlp → ffmpeg 9:16 → Upload),
  `tiktok_web.rs` (Browser-Modus: ruft `scripts/tiktok-web.mjs` – Node + Playwright unter xvfb – für Login per Cookie
  und Direkt-Post auf; hat Vorrang vor der API, wenn verbunden).
- Frontend: `web/` (Vanilla HTML/CSS/JS, kein Build), per `include_str!` eingebettet → nach Änderungen neu bauen.
  Mobile-first (ab 760 px Tablet/Desktop): Reiter am Handy als feste Leiste unten, Vorschau dort Vollbild, Knöpfe ≥ 44 px,
  Eingaben 16 px (iOS-Zoom). Klicks in Karten per `closest("[data-…]")` – Knöpfe dürfen Icons/Spans enthalten. Keine externen Fonts/CDNs.
  Adressen per Hash (`route()` in app.js): `#/treffer`, `#/gepostet` (TikTok-`posted` + YouTube-Posts je Clip mit „nur TikTok/nur YouTube/auf beiden“, `renderPosted`),
  `#/abgelehnt` (Treffer mit Job-Status `abgelehnt`, erscheinen nicht mehr unter Treffer), `#/verlauf`, `#/einstellungen`, `#/vorschau/<id>`, `#/claude` –
  Seiten/Popups über `go(hash)` öffnen, über `leave()` schließen (Zurück-Taste schließt Popups), nie direkt ein-/ausblenden.
  Aussehen: Material Design 3 (Android, dunkel; Farbrollen als CSS-Variablen oben in `style.css`): am Handy Navigationsleiste unten, ab 760 px
  Schiene links, Knöpfe als Pillen (gefüllt / `.ghost` getönt / `.danger` Umriss), `label.check` = Schalter. KEINE Emojis oder Symbol-Zeichen
  (✓ ⚡ ▶ …) in der Oberfläche – nur Material Symbols aus dem lokalen Sprite `web/icons.svg` (`web.rs` setzt es bei `<!--ICONS-->` in die Seite):
  im HTML `<svg class="ms"><use href="#i-name"/></svg>`, in JS `ic("name")` (Namen nur aus dem Code; Knopftexte mit Icon per `innerHTML`).
  Neues Icon: Pfad aus `@material-symbols/svg-400` (outlined) als `<symbol id="i-…" viewBox="0 -960 960 960">` ergänzen.
  PWA: `web/manifest.webmanifest` (Link mit `crossorigin="use-credentials"` wegen Cloudflare Access), `web/sw.js` (nur Hülle, Netz zuerst, nie `/api`),
  Icons `icon-192.png`/`icon-512.png`, Karte „App“ in den Einstellungen (`beforeinstallprompt`). Neue Hüllen-Datei → auch Route in `web.rs`.
- Claude immer über die CLI aufrufen (`claude::command` setzt CLAUDE_CONFIG_DIR usw.), nie API-Key.
  Clip-Titel sind fremder Text: Bewertungen ohne Tools (Sonnet nur `Read`, CLI-Arbeitsordner = `work/pruefung/<id>/`,
  dann darf es nur dort lesen – nie `--allowedTools Read` pauschal setzen, sonst liest es auch Tokens), Antwort strikt als JSON.
- `video.rs`: Clip für Sonnet aufbereiten (yt-dlp → Bildtafel 4×4 per ffmpeg → Ton per whisper.cpp mit Zeiten), Rückfall Vorschaubild,
  Ordner `work/pruefung/<id>/` wird danach gelöscht. Testen: `WHISPER_BIN`/`WHISPER_MODEL` setzen, `YTDLP_BIN`-Stub.
  Kürzen (1. Blick, nur mit Tafel/Transkript): Sonnet setzt `kuerzen{von_s,bis_s}` (Sekunden ab Clip-Beginn, Regeln
  `SCHNITT_REGELN`: Kern schnell, 1–3 s Anlauf, Ende 1–2 s nach der Pointe) → `parse_kuerzen` (≥ 5 s lang, ≥ 1,5 s weg, sonst None)
  → `Verdict.kuerzen`. `tiktok::fetch_source` schneidet die geladene Clip-Datei exakt neu (`kuerzen_datei`, Re-Encode), ab da zählen
  alle Zeiten (Wechsel, Hook, Whisper, Ausschnitt) ab dem neuen Anfang; Wechsel werden in `pipeline` um `von_s` verschoben.
  Nicht bei VOD-Schnitt; Fehler → ungekürzt, nur Start-Layout. Verlängern geht nur über den 2. Blick.
  2. Blick: Sonnet darf `mehr_sehen` (nur einmal) → `inspect_vod` lädt VOD-Fenster (−60 s/+120 s um `vod_offset`,
  Offset nur ±30 s genau), Antwort `schnitt{von_s,bis_s}` relativ zum Fenster → `parse_cut` prüft (5–180 s, im Fenster)
  → `Verdict.schnitt` (absolute VOD-Sekunden). Worker lädt dann den Abschnitt (`download_vod`), Rückfall Clip.
  `schnitt`/`gesehen` vom Modell werden verworfen, nur Code setzt sie. video_id nur Ziffern.
- Strenge Auswahl (Wunsch des Nutzers: lieber wenige, richtig gute Videos): Prompt-Block `STRENG` im Sonnet-System (beide Blicke) – Treffer nur,
  wenn ein Fremder den Clip ohne Stream-Kontext versteht, es eine klare Pointe gibt und er ihn zu Ende schauen würde; Zweifel = nein.
  Zusätzlich im Code: `zu_schwach` macht aus jedem Ja mit `score` < `MIN_SCORE` (8) ein Nein („Aussortiert: nicht stark genug …“, kein 2. Blick).
  Die Einstellung `criteria` (vom Nutzer änderbar) bleibt daneben bestehen.
- Nacktheit (auch Spielfiguren/Avatare) verstößt gegen TikTok-Richtlinien: Sonnet meldet `nacktheit` (Prompt `NUDITY`),
  `reject_nudity` macht daraus immer „kein Treffer“ (kein 2. Blick, kein Schnitt; im VOD-Ausschnitt → ganz verwerfen).
  Haiku sortiert eindeutige Titel schon vorher aus.
  Glücksspiel genauso (TikTok hat das Konto dafür eingeschränkt, Wunsch des Nutzers): Roulette, Slots, Wetten, Casino – auch im Casino eines
  Spiels und mit Spielgeld. Sonnet meldet `gluecksspiel` (im selben Prompt-Block), `reject_nudity` behandelt es wie Nacktheit
  („Aussortiert: Glücksspiel …“), Haiku sortiert eindeutige Titel/Kategorien aus, Opus wertet es in der Endkontrolle (Bild und Transkript)
  immer als `verstoss`. „Jetzt posten“/„Trotzdem posten“ gehen an Opus vorbei.
- `bild.rs`: Sonnet wählt das Hochformat (`bild`: ganz / zoom x,y,zoom / geteilt mit Facecam-Rechteck, plan). Kein Clip-Titel im Video (Wunsch des Nutzers).
  Hook (Einstellung `hook`, Standard an): Sonnet schreibt `bild.hook` (kurz, neugierig machend, nie der Clip-Titel) → `bild::hook_saeubern`
  (nur Buchstaben/Ziffern/harmlose Zeichen, ≤ `HOOK_MAX`) → `untertitel::ass` (Stil H, schwarz auf weißem Kasten, erste `HOOK_S` s,
  Lage per `\pos`: geteilt auf der Naht y 720, sonst y 360). Die ASS-Datei (Untertitel + Hook) schreibt erst `tiktok::render`, also
  auch ohne PC-Helfer; Opus-Vorschlag ohne Hook behält den alten.
  Layout „cam“ = nur Facecam groß (`aus_filter` aufs cam-Rechteck). Wechsel im Video: `bild.wechsel[{ab_s, layout, x, y, zoom}]`
  (max. `WECHSEL_MAX` = 2, je Abschnitt ≥ `WECHSEL_MIN_S`, nie während des Hooks; Prüfung in `parse`/`wechsel_ordnen`, Kaputtes fällt weg)
  → `mit_wechseln`: jedes Layout ein Zweig mit eigenem Label-Suffix, spätere per `overlay=enable='gte(t,…)'` darüber. Zeiten gelten
  für die gerenderte Quelle: 2. Blick mit Schnitt → `wechsel_verschieben(start − Fenster)`, sonst/ohne neue Antwort → nur Start-Layout;
  Schnitt gewollt, aber Clip geladen (`Quelle.zeiten_ok`) → nur Start-Layout. Standbild-Vorschau nimmt `bild.bei(Clip-Mitte − kuerzen.von_s)`.
  Test: `WECHSEL=1 scripts/test/e2e-untertitel.sh` (auch Kürzen).
  „geteilt“ (Cam 1080×720 oben, Spiel 1080×1200 unten, wie Twitchs Hochkant-Clips) ist laut Prompt Standard bei Spiel-Clips mit fester Facecam.
  Bei „geteilt“ darf Sonnet unten zusätzlich heranzoomen (`zoom` > 1 mit x/y, z. B. gezeigtes TikTok/Hochkant-Video): der Spiel-Ausschnitt
  wird um den Faktor kleiner (gleiches Seitenverhältnis); `zoom` < 1,05 = keiner, `y` dann neutral 0,5. Gilt auch in `wechsel` und per Opus-Vorschlag.
  Wie `schnitt`: Modellwert wird in `parse_verdict` entfernt, nur `bild::parse` setzt ihn (Prozent → 0..1, geklemmt, Unsinn → „ganz“).
  Ein Filter (`bild::filter`, nur aus Zahlen gebaut) für Upload und Vorschau.
  Kein Kanal-Hinweis mehr im Video (`twitch.tv/<Kanal>` steht in der Beschreibung, Wunsch des Nutzers; `filter` baut kein `drawtext` mehr,
  auch bei der zweiten Sicht). Bei ganz/zoom/Ausschnitt rückt das Bild per `fg_y` nach oben, bis es über der Untertitel-Zeile (`TEXT_Y` 1484)
  endet (nie über `OBEN_MIN`; zu hohe Bilder liegen mittig). Untertitel stehen dort, wo früher der Kanal stand: Unterkante `UT_UNTEN` (1540,
  `force_style=MarginV`), Marker-Streifen ab `MARKER_Y` 1216 (Schrift endet dann auf `UT_UNTEN`; ändert sich die Schriftgröße, neu ausmessen).
  Vorschau `GET /api/hits/{id}/preview`: Standbild der Clip-Mitte (`work/vorschau/<id>.src.jpg`, sonst Twitch-Vorschaubild) → JPEG.
  Ganzes Video: `POST /api/hits/{id}/preview/video` startet `tiktok::fetch_and_render` (gleicher Weg wie der Upload, inkl. Schnitt)
  im Hintergrund (eins gleichzeitig, Status per GET), Ergebnis `work/vorschau/<id>.mp4` (max. 4, älteste weg), `GET .../preview.mp4` mit Range
  (offene Range „bytes=N-“ wird auf 2 MB gekürzt, sonst brechen Proxys große Videos ab; Autoplay blockiert → stumm starten).
- Fast schwarzes Bild (nur Facecam o. Ä. sichtbar): `bild::content_box` (ffmpeg cropdetect je Bild, 10/s, `reset=1`;
  Standbild ohne fps) läuft beim Rendern auf der echten Quelle (Upload/Video-Vorschau und Standbild-Vorschau).
  `parse_cropdetect` bildet Abschnitte (kleiner Inhalt ≤ 45 % Fläche, schwarze Bilder neutral, Lücken < 1 s überbrückt,
  mind. 3 s, Grenzen eine Messung nach innen) mit EINEM Rechteck → `Ausschnitt{rect, zeiten}` (leer = immer).
  `filter(.., Some(&a), ..)`: immer → nur Ausschnitt groß; sonst Sonnets Layout als `[basis]`, Ausschnitt per
  `overlay=enable='between(t,…)'` darüber; Text danach. Nie vom Modell gesetzt. Vorschau meldet per `X-Ausschnitt`;
  gerenderte Vorschauen werden beim Start verworfen.
- Untertitel (`untertitel.rs`, Einstellung `untertitel`, Standard an): Twitch liefert keine, daher whisper.cpp auf der
  gerenderten Quelle (`-l auto -ml 1 -sow -osrt` → ein Wort je SRT-Zeile) → max. 3 Wörter/22 Zeichen je Einblendung → ASS
  (DejaVu Sans, Unterkante per `bild::UT_UNTEN`; `Einbl{von, bis, worte}` behält die Wortzeiten: je Wort eine `Dialogue`-Zeile mit
  demselben Text, das gerade gesprochene Wort gelb per `\\c` (`WORT_FARBE`) – Marken kommen nur aus dem Code) → `subtitles=filename=` in `bild::filter` (nur Upload/Video-Vorschau, nicht Standbild).
  Transkript ist fremder Text: gesäubert (nur Buchstaben/Zahlen/Satzzeichen), Whisper-Halluzinationen (`ERFUNDEN`) fliegen raus,
  in die Filterkette kommt nur der Pfad (`pfad_ok`). Fehler/weder NVIDIA noch PC-Helfer → Video ohne Untertitel, nie Abbruch.
  Hat der Stream eigene eingebrannte Untertitel, setzt Sonnet `bild.untertitel_im_bild` (nur echtes true, auch per Opus-Vorschlag)
  → `render` lässt unsere weg (Piepen bleibt). Test: `UT=0|1 scripts/test/e2e-untertitel.sh` (Fake-Whisper mit „fuck“).
  Zensur (Einstellung `zensieren`, Standard an, gleicher Whisper-Lauf → `Ton{ass, piep}`): `schlimm` (Listen `SCHIMPF_TEIL`
  = Teilwort, `SCHIMPF_GANZ` = ganzes Wort) → `piep_zeiten` → `ton_filter` (Ton dort stumm + 1-kHz-Sinus, nur Zahlen, `[a]`),
  in den Untertiteln „F***“. Ohne Whisper (also ohne NVIDIA/PC-Helfer) keine Zensur.
  Aussehen (Einstellung `untertitel_stil`: `marker_rot` Standard / `marker_tuerkis` / `klassisch` = ASS wie oben): Marker = gemalte Schrift aus
  dem Paket des Nutzers (`scripts/marker/clip_untertitel.py` + `marker_stil.py`, im Image `/opt/hype/marker`, Aufruf `MARKER_CMD`, braucht pip
  `pillow`/`cairocffi` + `libcairo2`; Stil nie mit Schrift/ASS/drawtext nachbauen). Unser Zusatz im Skript: `--bild BxH --dauer --band` → nur der
  durchsichtige Streifen 1080×520 als `.mov` (qtrle). Schriftgröße per `--groesse` (`MARKER_GROESSE` 68, klassisch ASS 52 – kleiner auf Wunsch des Nutzers). `untertitel::marker` schreibt `Ton.woerter` als `worte.json` (gesäubert, zensiert: „F#%&“, die
  Schrift kennt kein `*`), ein Lauf gleichzeitig (~1 s je Wort); `tiktok::Render.marker` legt den Streifen als LETZTEN Eingang per `overlay` ab
  `bild::MARKER_Y` über den Hauptteil (vor Warnung/Outro), ASS enthält dann nur noch den Hook. Fehler/kein Skript → klassische ASS-Untertitel.
  Hook im selben Stil (`untertitel::marker_hook`, nicht bei `klassisch`): gleiches Skript mit unserem Zusatz `--ein-happen` (alle Wörter stehen zusammen
  und sind von Anfang an ALLE zugleich markiert, dann geht alles weg – nicht Wort für Wort, Wunsch des Nutzers; `HOOK_GROESSE` 84, `--breite 0.88`) → eigener Streifen `hook.mov` (`HOOK_S` lang, endet von selbst), `Render.hook` =
  Eingang nach dem Untertitel-Streifen, Oberkante = Naht 720 bzw. 360 minus `HOOK_MITTE` (ausgemessen); Fehler → ASS-Hook wie bisher.
  PC-Helfer kennt `ut.mov`/`hook.mov` erst ab der neuen exe (alte lehnt ab → Server rendert). Test: `MARKER=1 GROQ=gut scripts/test/e2e-untertitel.sh`.
  Einstellung `helfer_whisper` (Standard aus, Wunsch des Nutzers): aus = der PC-Helfer rendert nur, Untertitel/Zensur kommen dann nur über NVIDIA.
- Thumbnail (`cover.rs`): Sonnet setzt `bild.cover{text, zeit_s, x, laune}` → `bild::cover_lesen` (Text über `cover_text` ≤ `COVER_MAX`, `laune` nur aus
  `LAUNEN`, sonst „schock“; ohne brauchbaren Text kein Cover; Opus-Vorschlag und zweite Sicht behalten es). Gemalt wird NUR mit dem Cover-Maler aus
  dem Paket des Nutzers (`scripts/marker/marker_stil.py`, Aufruf `COVER_CMD`, leer = keins; jeder Wert als `--name=wert`, Kanalname nur a–z/0–9/_,
  Figur rot/türkis wie `untertitel_stil`). `cover::aus_video` läuft vor dem Rendern (`fetch_and_render`, `endkontrolle`): Standbild der Quelle bei
  `zeit_s` (wandert in `wechsel_verschieben` mit; `Bild::nur_start` bzw. Zeit außerhalb → Mitte) → `work/vorschau/<id>.cover.jpg` (bleibt 7 Tage).
  `GET /api/hits/{id}/cover` liefert es bzw. malt es aus dem Standbild der Clip-Mitte; die Vorschau zeigt es klein (`pv-cover`). Als Cover wird es nicht hochgeladen,
  sondern steht (Einstellung `cover_im_video`, Standard an) die ersten `tiktok::COVER_S` (0,1 s) als allererstes Bild im Video: `Render.cover` =
  allerletzter Eingang, `overlay=enable='lt(t,…)'` über das fertige Bild (auch über die Spoiler-Warnung; Ton/Zeiten unverändert). Dafür malt
  `aus_video` VOR dem Rendern und gibt nur eine frisch gemalte Datei zurück. PC-Helfer: `cover.jpg` kennt erst die neue exe (alte lehnt ab →
  Server rendert). Endkontrolle: Tafel beginnt hinter dem Thumbnail. Ob TikTok/YouTube das erste Bild wirklich als Cover nehmen, ist ungeprüft. Fehler → kein Thumbnail, nie Abbruch. Test: `MARKER=1 GROQ=gut scripts/test/e2e-untertitel.sh` (`/tmp/e2e-cover.jpg`).
- Bereiche abdecken (`bild.zensur`, kein Schalter): Sonnet darf bis `ZENSUR_MAX` (4) Rechtecke im ORIGINALBILD nennen (Prozent x/y/b/h,
  optional `von_s`/`bis_s`; laut Prompt nur private Daten, kurz gezeigte anstößige Bilder, hasserfüllte Schrift – meist leer) → `bild::zensur_lesen`
  (nur Zahlen, + `ZENSUR_RAND`, geklemmt; Zeit nur wenn beide Werte passen, sonst ganzes Video) → `bild::filter` setzt per `zensiert` ein
  Verpixel-Stück (`zensur_graph`: je Bereich Ausschnitt auf `ZENSUR_KLOTZ` = 32 px klein/grob groß rechnen, per `overlay` darüber; kein `pixelize`, das kennt ffmpeg 5 nicht) VOR alle Zweige: `[0:v]` kommt dann nur noch einmal vor, die Zweige lesen `[zq0]…` (split).
  Zeiten wandern in `wechsel_verschieben` mit, `nur_start` → ohne Zeit (ganzes Video), `bei(t)` → nur was zu `t` gilt (Standbilder).
  Thumbnail: `cover::abgedeckt` deckt das Standbild vor dem Malen ab (misslingt das → kein Thumbnail). Zweite Sicht: `duo::mischen` deckt die
  eigene Sicht vor dem Zuschneiden ab (ohne Zeiten). Opus-Vorschlag behält Sonnets Bereiche und darf weitere nennen; `quelle.jpg` der
  Endkontrolle bleibt unabgedeckt (Prompt: nur das fertige Video zählt). Test: `ZENSUR=1 MARKER=1 GROQ=gut scripts/test/e2e-untertitel.sh`
  (`/tmp/e2e-zensur.jpg`).
- Sprecher-Farben (`sprecher.rs`, Einstellung `sprecher_farben`, Standard an): nach dem Whisper-Lauf läuft `scripts/sprecher.py` (im Image
  `/opt/hype/sprecher.py`, Aufruf `SPRECHER_CMD`, leer = aus; pip `sherpa-onnx`, Modelle `segmentierung.onnx`/`stimme.onnx` in
  `SPRECHER_MODELLE` = `/opt/hype/sprecher`, im Dockerfile mit SHA-256 von GitHub geladen) auf derselben WAV, auf der Server-CPU (ein Lauf
  gleichzeitig, 180 s Grenze) → JSON `[{von, bis, sprecher}]` → `sprecher::lesen` (nur Zahlen) → `zuordnen` setzt `Wort.sprecher`: Rang nach
  Redezeit (meiste = 0), wer < `MIN_REDE_S` redet zählt nicht, höchstens `MAX_SPRECHER` (3), einzelne Ausreißer-Wörter werden geglättet.
  Sprecherwechsel beginnt eine neue Einblendung. Farben nur aus dem Code: klassisch gelb/türkis/rosa (`wort_farbe`), Marker kennt nur rot/türkis
  (`worte.json` bekommt je Wort `farbe`, Sprecher 1 = die jeweils andere Farbe, Sprecher 2 wieder die Grundfarbe; unser Zusatz in
  `clip_untertitel.py`). Jeder Fehler/kein Skript/nur ein Sprecher → einfarbig wie bisher. An echtem Stream-Ton (Spielsound, Musik) ungeprüft.
  Test: `SPRECHER=1 [MARKER=1] GROQ=gut scripts/test/e2e-untertitel.sh` (Stub statt Modell, Bilder `/tmp/e2e-sprecher-*.jpg`).
- NVIDIA-Untertitel (`nvidia.rs`, Einstellungen „NVIDIA-Untertitel“): gehostetes Whisper large-v3 auf build.nvidia.com (Riva gRPC
  `grpc.nvcf.nvidia.com:443`, `function-id` per `NVIDIA_ASR_FUNCTION`, Standard ungeprüft). `scripts/nvidia-asr.py` (pip `nvidia-riva-client`,
  Aufruf `NVIDIA_ASR_CMD`) schickt FLAC 16 kHz mono, schreibt SRT ein Wort je Block; Exit 2 = Limit → `PAUSE_S` (600 s) nur Helfer,
  3 = keine Wortzeiten → Helfer. Schlüssel in `/data/nvidia.json` (0600), nur per Env an das Skript, nie loggen/zurückgeben;
  `POST /api/nvidia` speichert erst nach Probe (1 s Stille). Ton geht dabei an NVIDIA. Test: `NVIDIA=gut|ohne_zeiten|limit
  HELFER=0|1 scripts/test/e2e-untertitel.sh` (Stub `scripts/test/stub-riva.py`, braucht pip `nvidia-riva-client`).
- Groq-Untertitel (`groq.rs`, Einstellungen „Groq-Untertitel“): gehostetes Whisper large-v3 über Groqs OpenAI-artige HTTP-Schnittstelle
  (`GROQ_API_URL`, Modell `GROQ_ASR_MODEL`; multipart von Hand gebaut, kein Skript, `verbose_json` mit Wortzeiten → SRT ein Wort je Block).
  Ist ein Groq-Schlüssel eingetragen (`groq::eingerichtet`), gilt in `untertitel::versuch` nur noch Groq → PC-Helfer (als Rückfall, auch ohne
  `helfer_whisper`) → keine Untertitel; NVIDIA wird dann nie gefragt (Wunsch des Nutzers). Ohne Groq: NVIDIA → PC-Helfer (nur mit `helfer_whisper`).
  429 → Pause laut `retry-after` (30–3600 s, sonst 600 s), Text ohne Wortzeiten → nächster Weg. Schlüssel in `/data/groq.json` (0600),
  nur als Bearer an Groq, nie loggen/zurückgeben; `POST /api/groq` speichert erst nach Probe (1 s Stille). Ton geht dabei an Groq.
  Test: `GROQ=gut|ohne_zeiten|limit scripts/test/e2e-untertitel.sh` (Stub `scripts/test/stub-groq.py`, Port 9933).
- Gleiche Szene, mehrere Clips (`moment.rs`): gleicher Kanal + Zeitspannen überdecken sich ≥ 50 % der kürzeren (VOD-Sekunden
  bei gleicher Aufzeichnung, sonst Erstellzeit ≈ Clip-Ende; andere Aufzeichnung = nie gleich). `beste_zuerst` ordnet je Szene
  nach Views/Länge; jeder Treffer kommt in `momente` (2 Tage, mit Sonnets Schnitt als Spanne, alte Zustände per
  `momente_nachtragen`). Spätere Clips derselben Szene: nach Haiku-Ja kein Sonnet, `doppelt_von` im Verlauf, `auch` += 1 am Treffer.
  Nur gegen Treffer (Nein-Szenen werden nicht blockiert), vorhandene Treffer werden nie ersetzt. Sonnet bekommt nur die Zahl/Dauern
  der Geschwister (keine fremden Titel) und im 2. Blick ihre Lage im Fenster.
  Nachbarn (Lücke ≤ `NACHBAR_S` = 90 s, aber nicht `gleich`, z. B. zwei Stücke desselben Songs): laufen in derselben Gruppe
  (meiste Views zuerst) bzw. werden wie `unterwegs`-Szenen zurückgestellt; Sonnet bekommt die Nachbar-Treffer nummeriert (Abstand,
  Länge, deren eigenes `grund`, gesäubert per `clean_lehre`, nie Titel) und darf `gleiche_szene_wie: Nr` sagen → `parse_gleich`
  (nur Nummer aus der Liste) → `doppelt_merken`. Test: `scripts/test/e2e-moment.sh`.
- Zweite Sicht (`duo.rs`, Einstellung `zweite_sicht`, Standard an): Sonnet bekommt den Stream-Titel (fremder Text, nur Daten) und darf
  `mitstreamer: "kanalname"` nennen → `duo::parse_name` (3–25 Zeichen a–z/0–9/_, nie der eigene Kanal) → `duo::suchen` (Helix `/videos`:
  eigene Startzeit + `vod_offset` → Aufzeichnung des anderen, die da lief) → `Verdict.partner{kanal, video_id, versatz_s}` (nur Code setzt
  es, Modellwert `partner` wird entfernt; nur bei Clips mit Aufzeichnung). Beim Rendern (`tiktok::fetch_source` → `duo::mischen`, nach
  Schnitt/Kürzen): Fenster der fremden Aufzeichnung laden (Clip: ± halbe Länge + 30 s, eigener Schnitt: ± 20 s), Ton beider Dateien
  abgleichen (8 kHz, je 10 ms 16 Tonhöhen-Bänder, normierte Korrelation; nur bei Güte ≥ `MIN_R` und zweitbester Stelle ≤ 75 % davon),
  dann `src` durch ein fertiges 1080×1920 ersetzen (oben eigene Sicht als 9:8-Streifen um Sonnets x, unten der andere, Ton vom eigenen).
  Danach `Quelle.duo`: Layout fest „ganz“ (Sonnets/Opus' Bild gilt dafür nicht, Hook/`untertitel_im_bild` bleiben), kein `content_box`,
  kein Kanal-Hinweis. Jeder Fehler (keine Aufzeichnung, Ton passt nicht, Schnitt nicht ladbar) → Video wie ohne. Die Standbild-Vorschau
  zeigt nur die eigene Sicht. An echten Streams ungeprüft. Test: `DUO=gut|fremd|kein_vod scripts/test/e2e-duo.sh`.
- Streamer-Wissen (`streamer.rs`, Einstellung `streamer_wissen`, Standard an): Steckbrief je Kanal in `/data/streamer.json` (0600, nicht in
  `state.json`): `name`, `bio` (Twitch-Beschreibung), `fakten[{text, quelle: web|clip, at}]`, `geprueft`. Zwei Quellen: (1) Arbeiter
  `run_worker` recherchiert nur die Kanäle aus den Einstellungen, einen nach dem anderen (`PAUSE_S` 600 s dazwischen, je Kanal alle `ALT_S`
  = 14 Tage; „Jetzt neu suchen“ setzt `geprueft` auf 0) über `claude::ask_web` – Stage-2-Modell, NUR `WebSearch` (kein Read/WebFetch),
  frischer leerer Ordner `work/streamer-<kanal>/`; neue Netz-Fakten (max. `WEB_MAX` 8) ersetzen die alten, Fehler → `fehler` + trotzdem
  `geprueft` (keine Schleife). Prompt verbietet Privates (bürgerlicher Name, Wohnort, Familie, Gerüchte …). (2) Sonnet darf bei der Prüfung
  `streamer_notiz` schreiben (max. `CLIP_MAX` 10, nie bei Nacktheit). Alles ist fremder/Modell-Text: jede Zeile durch `clean_lehre`, Kanalname
  nur über `kanal_ok` (a–z/0–9/_), geht nur als „nur Daten“-Block (`streamer::text`) in Sonnets Prompt (beide Blicke) für Verständnis und
  Hook/Caption – nie in Filter, Pfade oder Befehle. Achtung: `streamer::text`/`notiz_merken` nehmen die Zustands-Sperre – nie im selben
  Ausdruck wie ein anderes `app.state.lock()` aufrufen (Deadlock). API `GET /api/streamer`, `POST /api/streamer/{kanal}`,
  `DELETE /api/streamer/{kanal}/{nr}`. Test: `scripts/test/e2e-streamer.sh`.
- TikTok-Worker (`tiktok::run_worker`): `VORBEREITER` (3) Schleifen bereiten gleichzeitig vor (`naechster` markiert unter dem Lock als
  `laedt` → `vorbereiten`: laden, kürzen, rendern, Endkontrolle → Status `bereit`), EIN `hochlader` postet nacheinander (nie zwei Uploads
  gleichzeitig). Auto-Modus: neue Treffer werden immer eingereiht (auch bei vollem Limit, der Worker wartet dann), und `naechster` holt
  Treffer ohne Auftrag nach (abgelehnte bleiben abgelehnt). Höchstens `BEREIT_MAX` (2) fertige Videos auf Vorrat; Tageslimit zählt Hochgeladenes + alles in Arbeit; „Jetzt posten“
  geht an beidem vorbei. Dateien je Clip `work/render/<id>.src.mp4`/`.tiktok.mp4`; nach Neustart alles Angefangene zurück auf `wartet`.
- Hochgeladen (`pipeline::UPLOADED`) → `sweep_posted` nimmt den Treffer aus `hits` (nach jedem Upload und beim Start),
  merkt ihn in `posted` (7 Tage, zählt fürs Tageslimit `uploads_last_day`) und hängt den Job an den Verlauf-Eintrag.
  „Entfernen“ (mit Rückfrage) löscht Treffer, Verlauf-Eintrag, Vorschau und Render-Reste; ID bleibt in `seen`; 409 während des Uploads.
- Testen ohne Login/Twitch: `CLAUDE_BIN` auf ein Fake-Skript, `TWITCH_API_URL`/`TWITCH_AUTH_URL` auf einen lokalen Stub;
  TikTok: `TIKTOK_API_URL`/`TIKTOK_AUTH_URL` auf einen Stub, `YTDLP_BIN` auf ein Skript, das eine Beispiel-MP4 kopiert.
- Auto-Modus mit Endkontrolle (`abnahme.rs`): nur automatisch eingereihte Jobs (`TikTokJob.auto`) – nach dem Rendern
  schaut `REVIEW_MODEL` (Standard opus, nur Read in frischem `work/abnahme-<id>/`: tafel.jpg/mitte.jpg vom Render, quelle.jpg
  vom Original) drauf. Gepostet wird nur bei `"posten": true` (echtes bool); sonst darf es einmal ein neues `bild` vorschlagen
  (über `bild::parse`, landet in `stage2.bild`, `bild::vorschau_veraltet`) → neu rendern → zweite Runde nur ja/nein.
  Opus sieht nur Bilder: laut Prompt nie ablehnen, nur weil der Clip ohne Ton/Untertitel nicht verständlich wäre (Wunsch des Nutzers).
  Opus prüft dabei auch jedes Bild auf Verstöße gegen die TikTok-/YouTube-Richtlinien (Nacktheit, echte Gewalt, Hass-Symbole, private Daten …):
  `"verstoss": true` (nur echtes bool) → `parse_urteil` macht daraus immer nicht posten, ohne neues `bild`, Grund beginnt mit „Richtlinien:“.
  Opus bekommt dazu das Transkript des Whisper-Laufs (`Ton.gesagt`, Überpieptes als „[Piep]“; fremder Text → `gesagt_sauber`, ≤ 3000 Zeichen,
  nur als Daten-Block) und prüft auch das Gesagte (Hassrede, Drohungen, Belästigung …; Fluchen allein zählt nicht). Ohne Whisper kein Transkript.
  Nein/Fehler → Status `abgelehnt` (kein Fehler, zählt nicht für FAILS, Knopf „⚡ Trotzdem posten“ = `?sofort=1`, postet ohne Kontrolle als Nächstes).
  `lehre` = Modelltext: `clean_lehre` (eine Zeile, ≤ 160 Zeichen, keine Klammern), max. 20 in `state.lehren`, geht als
  „Gestaltungshinweise“ in Sonnet- und Opus-Prompts, in den Einstellungen sichtbar/löschbar (`DELETE /api/lehren/{nr}`). Test: `scripts/test/e2e-abnahme.sh`.
- „⚡ Jetzt posten“ an wartenden Treffern: `POST /api/hits/{id}/tiktok?sofort=1` → `TikTokJob.sofort` (auto aus, also ohne
  Endkontrolle wie der Knopf): Worker nimmt ihn zuerst und ignoriert das Tageslimit (nur Browser-Modus; API-Grenze ist TikToks).
- Einstellung `tiktok_privat` (Standard aus): aus = der TikTok-Knopf postet öffentlich, an = „Nur ich“. `tiktok_auto` bleibt aus.
- Einstellung `nur_youtube` (Standard aus, Schalter „Nur auf YouTube posten“, Wunsch des Nutzers für die Zeit einer TikTok-Sperre): automatische
  Aufträge (`TikTokJob.auto`) laufen wie sonst durch Vorbereiten und Endkontrolle, der `hochlader` gibt das fertige Video dann aber über
  `youtube_web::uebergeben` (Auftrag mit `hand: true`) an den YouTube-Worker statt an TikTok → Job-Status `youtube` (nicht in `UPLOADED`, zählt
  nicht fürs TikTok-Limit; Treffer bleibt stehen, damit „Auch zu TikTok“ später geht; die Oberfläche zeigt ihn nach dem Upload nur noch unter
  „Gepostet“). `naechster` fragt dafür `youtube_web::platz` (verbunden, keine Limit-Pause, Tageslimit, höchstens `VORRAT` 3 in der Schlange)
  statt TikToks Tagesgrenze; kein Platz → Auftrag wartet mit dem Grund. Die TikTok-Knöpfe (nicht `auto`) posten weiter zu TikTok.
- Outro (Einstellung `outro`, Standard an): `assets/outro.mp4` liegt im Image als `/opt/hype/outro.mp4` (`OUTRO_FILE`, leer = keins).
  `tiktok::render` hängt es per `concat` an (beide Teile 1080×1920/30 fps/yuv420p, Ton 44,1 kHz Stereo; ohne Ton im Clip
  bzw. Outro → Stille), Hauptteil dann auf 180 s minus Outro gekürzt. Die Endkontrolle (`abnahme.rs`) schaut nur den Hauptteil an.
- Spoiler-Warnung (Einstellung `spoiler_intro`, Standard an): Sonnet setzt `bild.spoiler` (nur echtes true UND benanntes Werk in
  `spoiler_werk`, sonst verwirft `bild::parse` es – Wunsch des Nutzers: nur bei echten Handlungs-Spoilern aus Serie/Film/Anime/Story-Spiel,
  nie bei normalem Gameplay; Opus-Vorschlag und zweite Sicht behalten den Wert) → `tiktok::intro` → `assets/intro-spoiler.mp4` (im Image
  `/opt/hype/intro-spoiler.mp4`, `SPOILER_FILE`, leer = keine) steht per `concat` VOR dem Hauptteil (`Render.intro`, Eingang 1, Outro dann 2).
  Hook/Untertitel/Wechsel/Piep zählen weiter ab Clip-Beginn; Hauptteil auf 180 s minus Warnung minus Outro gekürzt. Mit Warnung rendert
  der Server selbst (Positivliste des PC-Helfers kennt den dritten Eingang nicht). Endkontrolle überspringt die Warnung
  (`video::contact_sheet_ab`). Test: `SPOILER=1 UT=1 scripts/test/e2e-untertitel.sh` (Bild `/tmp/e2e-spoiler.jpg`).
- TikTok-API kann nur Entwürfe (inbox, max. 5 ungepostete/24 h), keine Beschreibung. Direkt gepostet wird nur im
  Browser-Modus (inoffiziell, eigenes Clip-Konto, Grenze = Einstellung `tiktok_max_day`, 1–500, gilt auch für den Knopf). Regeln dort: Cookie nie loggen/zurückgeben,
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
- PC-Helfer (`helfer.rs` Server, `helfer/` eigene Crate → `hype-helfer.exe`, gebaut von `.github/workflows/helfer.yml`
  ins Release „helfer“): der PC holt per Long-Poll (`GET /api/helfer/auftrag`, 25 s) Aufträge, der Server ruft nie den PC.
  Online = in den letzten 35 s gesehen. Nur Rechnen wandert: Whisper (`helfer::whisper`; Untertitel/Zensur gibt es NUR darüber) und ffmpeg-Render (`tiktok::render`
  baut über `Render::args` dieselben Argumente, aber mit festen Namen src.mp4/ut.ass/font.ttf/outro.mp4 → out.mp4,
  `bild::filter` mit relativem Untertitelpfad setzt `fontsdir=.`). Laden, Claude, Abnahme und TikTok-Upload bleiben auf dem Server.
  Jeder Fehler/Timeout/fehlendes Lebenszeichen (45 s) → `false` → lokal wie bisher (außer Untertitel: dann keine), nie Abbruch. Schlüssel in `/data/helfer.json`
  (0600, Bearer, Vergleich per SHA-256), `/api/helfer/auftrag*` sind vom Seitenschutz ausgenommen und prüfen nur den Schlüssel;
  der Helfer gibt nur Dateien des abgeholten Auftrags heraus. Whisper-Modell holt der Helfer vom Server (`GET /api/helfer/auftrag/modell`,
  Bearer; Hugging Face ist beim Nutzer per DNS blockiert), Rückfall Hugging Face bzw. `ggml-base.bin` neben der exe. Der Helfer selbst prüft jede Argumentliste gegen eine Positivliste
  (`pruefe_render`/`pruefe_graph`/`pruefe_whisper`: keine Pfade, kein movie/sendcmd usw.) und tauscht nur den Encoder (NVENC/QSV/AMF).
  Oberfläche: Einstellungen „PC-Helfer“ (`GET /api/helfer` inkl. Schlüssel, `POST /api/helfer/token`). Standard-Adresse
  `http://10.7.0.1:8464` (Cloudflare-WARP-Route, ohne Access). Test: `HELFER=1|weg scripts/test/e2e-untertitel.sh`
  (braucht `cargo build` in `helfer/`). Windows-Build lokal: `cargo build --release --target x86_64-pc-windows-gnu` (mingw).
- YouTube Shorts (`youtube_web.rs`, Skript `scripts/youtube-web.mjs`, Aufruf `YOUTUBE_WEB_CMD`): Browser-Modus wie bei TikTok (inoffiziell,
  eigener Clip-Kanal, Profil `/data/youtube-web-profil`, über dasselbe VPN, ohne Sonnet-Hilfe). Login über das Anmelde-Fenster (Cookie-Export
  von youtube.com als JSON/cookies.txt nur noch als eingeklappter Rückfall): Skript-Befehl `fenster <profil> <bild.jpg> <b> <h>` öffnet das
  Profil sichtbar unter xvfb, schreibt alle ~450 ms ein JPEG der Seite und liest Eingaben als JSON-Zeilen von stdin (`klick`/`text`/`taste`/
  `rad`/`zurueck`/`neu`/`ende`). Backend (`fenster_auf`/`fenster_lauf`) hält den Prozess und die Sperre `LAUF` (kein Upload gleichzeitig, sonst
  409), `eingabe_zeile` lässt nur bekannte Befehle, geklemmte Zahlen und Tasten aus `TASTEN` durch; Ende nach `FENSTER_RUHE_S` (600 s) ohne
  Eingabe bzw. `FENSTER_MAX_S` (1800 s). API `/api/youtube/web/fenster` (GET Stand, POST öffnen), `.../eingabe`, `.../bild`, `.../zu`
  („Fertig“: meldet das Skript `angemeldet`, gilt der Kanal als verbunden). Seite `#/youtube-anmelden` (Overlay `#ytf`, `openYtf` in app.js),
  Kurzadresse `/youtube`. Was der Nutzer dort tippt (Passwort, Codes), geht nur über stdin ans Skript – nie loggen, speichern oder
  zurückgeben (das Skript schluckt dabei alle Fehlertexte). Ob Google die Anmeldung in diesem Browser zulässt, ist ungeprüft (die echte
  Anmeldeseite lädt). Test: `YT_FENSTER=1 scripts/test/e2e-youtube.sh`. Nach jedem direkten TikTok-Post (`hochlader`, Status `gepostet*`) kopiert `einreihen` das fertige Video nach
  `work/youtube/<id>.mp4` + `.json` (Titel ≤ 100 Zeichen, Beschreibung + Hashtags + `#shorts`); ein eigener Worker lädt nacheinander hoch –
  TikTok wartet nie darauf. Zustand und Einstellungen (auto/privat/max_day 1–100, Posts 7 Tage, letzter Fehler) in `/data/youtube-web.json`
  (0600), nicht in `state.json`; API `/api/youtube/web*`. `GET /api/youtube/web` liefert auch `posts`/`wartet` je Clip-ID →
  Reiter „Gepostet“ zeigt je Eintrag, ob er auch auf YouTube ist (Link) bzw. „wartet“ (`renderPosted` in app.js). Max. 2 Versuche je Video, Schlange max. 20, älter als 24 h → weg,
  „Tageslimit“ von YouTube → 6 h Pause (Video bleibt liegen; das Studio sperrt dabei das ganze Fenster und zeigt die Meldung teils erst später – das Skript schaut deshalb vor dem Titel und bei JEDEM Fehler noch einmal nach der Meldung, „Verarbeitung abgebrochen“ zählt genauso als Limit, weil das Studio das beim Limit zuerst zeigt und jeder weitere Versuch das Limit neu auslöst; Test `STUB_LIMIT=1|2|3`), Sitzung weg → getrennt (Videos bleiben liegen). Knopf „▶ Zu YouTube“ am Treffer (`POST /api/hits/{id}/youtube`, `ytHit` in app.js): ohne TikTok – nimmt die fertige Video-Vorschau oder rendert über `fetch_and_render` (teilt sich `bild::VIDEO_SLOT`), legt den Auftrag mit `hand: true` in die Schlange (läuft auch bei „automatisch“ aus; Tageslimit/Sichtbarkeit wie sonst), Stand in `hand{id: {status, detail}}`; der Treffer bleibt stehen. Dieselbe Route bedient im Reiter „Gepostet“ den Knopf „▶ Auch zu YouTube“ an Zeilen „nur TikTok“: der Treffer ist dann schon weg, Clip/Bild kommen über `PipelineState::eintrag` (Treffer, sonst Verlauf-Eintrag mit `hit`) – rendert neu; „♪ Auch zu TikTok“ an „nur YouTube“ = `?sofort=1` am noch vorhandenen Treffer. Test: `YT_KNOPF=1 scripts/test/e2e-youtube.sh`. „Trennen“ bricht einen laufenden Upload ab (`ABBRUCH`, Skript läuft in eigener Prozessgruppe, `Gruppe` beendet sie). Regeln wie bei TikTok: Cookies nie loggen/zurückgeben,
  bei „privat“ abbrechen statt öffentlich, Erfolg nur bei eindeutigem Signal. Die Selektoren fürs echte Studio sind ungeprüft
  (nur gegen `scripts/test/stub-ytstudio.mjs` getestet). Test: `[YT_PRIVAT=1] scripts/test/e2e-youtube.sh`.
  Titel/Beschreibung: `fill` wartet, bis Studio den Titel vorbelegt hat (`ruhig`), setzt den Cursor per Skript ins Feld, liest nach dem Schreiben
  zurück und `texteStimmen` prüft beide Felder noch zweimal (Studio setzt den Titel sonst auf den Dateinamen zurück und zieht den Fokus dorthin →
  Hashtags landeten im Titel); stimmt es nicht → Abbruch statt Post. Test: `STUB_SPRUNG=1 scripts/test/e2e-youtube.sh`.
- Statistik (`statistik.rs`, Karte „Aufrufe“ oben im Reiter „Gepostet“, `renderStatistik` in app.js): beide Browser-Skripte kennen den
  Befehl `stats <profil> <shot>` (nur lesen, gleiche Sitzung/VPN/Sperre wie der Upload, ohne Sonnet-Hilfe, kein Captcha-Lösen, keine
  Wiederholung). TikTok: `/tiktokstudio/content`, Zahlen aus den JSON-Antworten der Seite (`videosAus` sucht Einträge mit ID + Aufrufen,
  Rückfall Seiten-Zeilen bzw. eigenes Profil), Hinweis = nur Feldnamen wie `takeDown`. YouTube: Studio-Liste `/videos/short`
  (`ytcp-video-row`, Spalte „Restrictions“), Kanal-Hinweis von der Übersicht. Der Arbeiter liest alle `ALT_S` (6 h) bzw. per Knopf
  (`POST /api/statistik`), merkt alles in `/data/statistik.json` (0600; je Tag die Summe für „seit dem Vortag“). Skript-Ausgabe ist fremder
  Text: `lesen` lässt nur IDs aus festen Zeichen und Zahlen durch, Texte über `sauber`, Links baut nur der Code. Fehler/nichts gefunden →
  alte Zahlen bleiben, Meldung in der Karte. Gegen die echten Studios ungeprüft (nur Nachbauten `stub-studio`/`stub-ytstudio`).
- Texte und Kommentare auf Deutsch.
- Prüfen: `cargo build --locked` ohne Warnungen, `cargo test`; Oberfläche im Browser testen.
