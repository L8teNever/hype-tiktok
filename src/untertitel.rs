//! Untertitel fürs Hochformat: Twitch liefert für Clips keine, also schreibt whisper.cpp den Ton Wort für Wort ab
//! (`-ml 1 -sow` → eine SRT-Zeile je Wort mit Zeit). Daraus werden kurze Häppchen (wenige Wörter, TikTok-Stil),
//! die als ASS-Datei per ffmpeg `subtitles` eingebrannt werden. Der Text ist fremd (gesprochen im Stream):
//! nur Buchstaben/Zahlen/Satzzeichen bleiben, nichts davon landet in der Filterkette – dort steht nur der Dateipfad.
//! Fehlt Whisper oder geht etwas schief → Video ohne Untertitel.

use crate::App;
use std::path::Path;

/// höchstens so viele Wörter / Zeichen je Einblendung
const WORTE_MAX: usize = 3;
/// Schriftgröße der gemalten Untertitel (Skript-Standard 104 war dem Nutzer zu groß)
const MARKER_GROESSE: &str = "68";
const ZEICHEN_MAX: usize = 22;
/// Einblendung höchstens so lange; Pause dazwischen → neue Einblendung
const DAUER_MAX: f64 = 2.5;
const PAUSE_NEU: f64 = 0.6;
/// nach dem letzten Wort noch so lange stehen lassen (wenn danach nichts kommt)
const NACHLAUF: f64 = 0.4;
/// Obergrenze für die Datei (180-s-Video ≈ 200 Einblendungen)
const EINBLENDUNGEN_MAX: usize = 400;
/// Unterkante der Untertitel (px im 1920er-Rahmen): über dem Titelblock (bild::TEXT_Y), unter der Facecam bei „geteilt“
pub const UNTERKANTE: i64 = 1190;

#[derive(Debug, Clone, PartialEq)]
pub struct Wort {
    pub von: f64,
    pub bis: f64,
    pub text: String,
    /// wer spricht (0 = Hauptsprecher; nur `sprecher::zuordnen` setzt mehr) → Farbe des Untertitels
    pub sprecher: u8,
}

/// „Satz“-Grenze für `ohne_erfundenes`, auch ohne Satzzeichen: Pause (s) bzw. Wortzahl
const SATZ_PAUSE: f64 = 0.8;
const SATZ_MAX: usize = 15;

/// Typische Whisper-Erfindungen bei Stille/Musik – ganze Sätze damit fliegen raus
const ERFUNDEN: &[&str] = &[
    "untertitel",
    "amara",
    "zdf",
    "swr",
    "copyright",
    "vielen dank fürs zuschauen",
    "danke fürs zuschauen",
    "thanks for watching",
    "thank you for watching",
    "subtitles by",
];

/// Wort säubern: nur Buchstaben, Ziffern und harmlose Satzzeichen (kein ASS-Steuerzeichen wie { } \)
fn saeubern(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || " .,!?'’-:%&".contains(*c))
        .collect::<String>()
        .trim()
        .to_string()
}

/// SRT aus `whisper -ml 1 -sow` → Wörter (Füller wie [Musik], (lacht), ♪ und Erfundenes raus)
#[cfg(test)]
pub fn woerter(srt: &str) -> Vec<Wort> {
    ohne_erfundenes(alle_woerter(srt))
}

/// alle erkannten Wörter (auch aus „erfundenen“ Sätzen – fürs Piepen ist ein Wort zu viel egal)
fn alle_woerter(srt: &str) -> Vec<Wort> {
    let mut alle = Vec::new();
    for block in srt.replace('\r', "").split("\n\n") {
        let mut lines = block.lines().map(str::trim).filter(|l| !l.is_empty());
        let Some(mut first) = lines.next() else { continue };
        if first.chars().all(|c| c.is_ascii_digit()) {
            let Some(t) = lines.next() else { continue };
            first = t;
        }
        let Some((a, b)) = first.split_once("-->") else { continue };
        let (Some(von), Some(bis)) = (crate::video::parse_srt_time(a.trim()), crate::video::parse_srt_time(b.trim())) else { continue };
        let roh = lines.collect::<Vec<_>>().join(" ");
        let roh = roh.trim();
        if roh.is_empty() || roh.starts_with('[') || roh.starts_with('(') || roh.starts_with('*') || roh.contains('♪') {
            continue;
        }
        let text = saeubern(roh);
        if text.is_empty() || !(von.is_finite() && bis.is_finite()) || bis < von {
            continue;
        }
        alle.push(Wort { von, bis, text, sprecher: 0 });
    }
    alle
}

fn ohne_erfundenes(alle: Vec<Wort>) -> Vec<Wort> {
    // Sätze (bis . ! ?) mit erfundenen Floskeln ganz entfernen
    let mut out = Vec::new();
    let mut satz: Vec<Wort> = Vec::new();
    let fertig = |satz: &mut Vec<Wort>, out: &mut Vec<Wort>| {
        let text = satz.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ").to_lowercase();
        if !ERFUNDEN.iter().any(|e| text.contains(e)) {
            out.append(satz);
        }
        satz.clear();
    };
    for w in alle {
        // ohne Satzzeichen (z. B. andere Spracherkennung) auch an Pausen und nach vielen Wörtern trennen,
        // sonst risse eine einzige Floskel den ganzen Clip mit
        if satz.last().is_some_and(|l| w.von - l.bis > SATZ_PAUSE) || satz.len() >= SATZ_MAX {
            fertig(&mut satz, &mut out);
        }
        let ende = w.text.ends_with(['.', '!', '?']);
        satz.push(w);
        if ende {
            fertig(&mut satz, &mut out);
        }
    }
    fertig(&mut satz, &mut out);
    out
}

/// Eine Einblendung: bis zu drei Wörter, die zusammen stehen; `worte` = jedes Wort mit seinem Beginn
/// (für die Hervorhebung des gerade gesprochenen Worts)
#[derive(Debug, Clone, PartialEq)]
pub struct Einbl {
    pub von: f64,
    pub bis: f64,
    pub worte: Vec<(f64, String)>,
    /// Sprecher dieser Einblendung (eine Einblendung = ein Sprecher)
    pub sprecher: u8,
}

#[cfg(test)]
impl Einbl {
    pub fn text(&self) -> String {
        self.worte.iter().map(|(_, w)| w.as_str()).collect::<Vec<_>>().join(" ")
    }
}

/// Wörter → Einblendungen; jede endet spätestens, wenn die nächste beginnt
pub fn einblendungen(woerter: &[Wort]) -> Vec<Einbl> {
    let mut out: Vec<Einbl> = Vec::new();
    let mut akt: Vec<&Wort> = Vec::new();
    let flush = |akt: &mut Vec<&Wort>, out: &mut Vec<Einbl>| {
        if let (Some(a), Some(b)) = (akt.first(), akt.last()) {
            // ein „Wort“ kann aus mehreren bestehen (Whisper-Block): fürs Hervorheben zählt der Block als eins
            let worte = akt.iter().map(|w| (w.von, w.text.clone())).collect();
            out.push(Einbl { von: a.von, bis: b.bis + NACHLAUF, worte, sprecher: a.sprecher });
        }
        akt.clear();
    };
    for w in woerter {
        if let (Some(a), Some(b)) = (akt.first(), akt.last()) {
            let laenge: usize = akt.iter().map(|x| x.text.chars().count() + 1).sum::<usize>() + w.text.chars().count();
            let satzende = b.text.ends_with(['.', '!', '?', ',']);
            if akt.len() >= WORTE_MAX || laenge > ZEICHEN_MAX || w.von - b.bis > PAUSE_NEU || w.bis - a.von > DAUER_MAX || satzende || w.sprecher != b.sprecher {
                flush(&mut akt, &mut out);
            }
        }
        akt.push(w);
    }
    flush(&mut akt, &mut out);
    // Überlappungen kappen
    for i in 1..out.len() {
        let next = out[i].von;
        if out[i - 1].bis > next {
            out[i - 1].bis = next;
        }
    }
    out.retain(|e| e.bis - e.von >= 0.05);
    out.truncate(EINBLENDUNGEN_MAX);
    out
}

fn ass_zeit(t: f64) -> String {
    let cs = (t.max(0.0) * 100.0).round() as u64;
    format!("{}:{:02}:{:02}.{:02}", cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100)
}

/// so lange steht der Hook oben im Video (Sekunden ab Start)
pub const HOOK_S: f64 = 4.0;

/// Farbe des gerade gesprochenen Worts (ASS: BGR) – Gelb wie bei TikTok-Untertiteln
const WORT_FARBE: &str = "&H00F6FF&";
/// … bei weiteren Sprechern Türkis bzw. Rosa (Index = Sprecher − 1; nur feste Werte)
const SPRECHER_FARBEN: [&str; 2] = ["&HB8CC29&", "&HC878FF&"];

fn wort_farbe(sprecher: u8) -> &'static str {
    match sprecher {
        0 => WORT_FARBE,
        n => SPRECHER_FARBEN[(n as usize - 1) % SPRECHER_FARBEN.len()],
    }
}

/// ASS-Datei (1080×1920): Untertitel fett, weiß mit schwarzem Rand, mittig über dem Titelblock; das gerade gesprochene
/// Wort ist gelb (je Wort eine Zeile mit denselben Wörtern, nur die Farbe wandert – der Text springt dabei nicht). Hook (schon per
/// `bild::hook_saeubern` gesäubert) schwarz auf weißem Kasten wie bei TikTok – Lage per `\pos` (`force_style` ändert nur MarginV)
pub fn ass(einbl: &[Einbl], hook: &str, geteilt: bool) -> String {
    let mut s = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: 1080\nPlayResY: 1920\nWrapStyle: 0\nScaledBorderAndShadow: yes\n\n\
[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
Style: U,DejaVu Sans,52,&H00FFFFFF,&H00FFFFFF,&H00000000,&H80000000,-1,0,0,0,100,100,0,0,1,6,2,2,60,60,{},1\n\
Style: H,DejaVu Sans,66,&H00000000,&H00000000,&H00FFFFFF,&H00FFFFFF,-1,0,0,0,100,100,0,0,3,14,0,5,90,90,0,1\n\n\
[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        1920 - UNTERKANTE
    );
    for e in einbl {
        // Text ist schon gesäubert (keine { } \ und keine Zeilenumbrüche); die Farb-Marken kommen nur von hier
        for i in 0..e.worte.len() {
            let von = if i == 0 { e.von } else { e.worte[i].0.clamp(e.von, e.bis) };
            let bis = e.worte.get(i + 1).map(|w| w.0.clamp(e.von, e.bis)).unwrap_or(e.bis);
            if bis - von < 0.01 {
                continue;
            }
            let text: Vec<String> = e
                .worte
                .iter()
                .enumerate()
                .map(|(j, (_, w))| if j == i { format!("{{\\c{}}}{w}{{\\c&HFFFFFF&}}", wort_farbe(e.sprecher)) } else { w.clone() })
                .collect();
            s.push_str(&format!("Dialogue: 0,{},{},U,,0,0,0,,{}\n", ass_zeit(von), ass_zeit(bis), text.join(" ")));
        }
    }
    if !hook.is_empty() {
        // geteilt: auf der Naht zwischen Cam (oben 720 px) und Spiel, sonst oben – ca. 1 cm unter TikToks Leiste (Wunsch des Nutzers)
        let pos = if geteilt { "\\an5\\pos(540,720)" } else { "\\an8\\pos(540,360)" };
        let hook: String = hook.chars().filter(|c| !matches!(c, '{' | '}' | '\\' | '\n' | '\r')).collect();
        s.push_str(&format!("Dialogue: 1,{},{},H,,0,0,0,,{{{pos}}}{hook}\n", ass_zeit(0.0), ass_zeit(HOOK_S)));
    }
    s
}

/// Pfad taugt für die Filterkette (nur Zeichen ohne Sonderbedeutung in ffmpeg-Filtern)
pub fn pfad_ok(p: &Path) -> bool {
    p.to_str().is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)))
}

/// Ergebnis der Spracherkennung fürs Rendern
#[derive(Debug, Default)]
pub struct Ton {
    /// Untertitel-Einblendungen (leer = keine; die ASS-Datei schreibt erst `tiktok::render`, zusammen mit dem Hook)
    pub einbl: Vec<Einbl>,
    /// dieselben Wörter einzeln mit Zeiten (gesäubert, zensiert) – für die gemalten Marker-Untertitel
    pub woerter: Vec<Wort>,
    /// alles Gesagte als ein Text (gesäubert, Überpieptes als „[Piep]“) – nur als Daten für die Endkontrolle
    pub gesagt: String,
    /// Zeitspannen (Sekunden in der Quelle), die überpiept werden
    pub piep: Vec<(f64, f64)>,
}

/// Wörter, die zensiert werden: Teilwort-Treffer (eindeutig, auch in Zusammensetzungen) …
const SCHIMPF_TEIL: &[&str] = &[
    "fuck", "fick", "motherf", "dildo", "porn", "pussy", "cunt", "fotze", "hurensohn", "wichs", "wixx", "wix",
    "nigg", "negger", "faggot", "schwuchtel", "spast", "retard", "bitch", "slut", "vagina", "penis", "titten",
];
/// … und nur als ganzes Wort (sonst zu viele harmlose Wörter, z. B. „Schwanzflosse“, „Cocktail“)
const SCHIMPF_GANZ: &[&str] = &[
    "shit", "bullshit", "cock", "cocks", "dick", "dicks", "hure", "huren", "nutte", "schlampe", "schwanz", "kys", "whore",
    "sex", "arsch", "arschloch", "asshole", "behindert", "missgeburt",
];

/// Ist das (Teil-)Wort zu zensieren? Groß/klein und Satzzeichen egal.
pub fn schlimm(wort: &str) -> bool {
    let w: String = wort.chars().filter(|c| c.is_alphabetic()).flat_map(char::to_lowercase).collect();
    !w.is_empty() && (SCHIMPF_TEIL.iter().any(|s| w.contains(s)) || SCHIMPF_GANZ.contains(&w.as_str()))
}

/// Wort für die Untertitel unkenntlich machen: erster Buchstabe bleibt, Rest Sternchen (Satzzeichen bleiben)
fn ausixen(wort: &str) -> String {
    let mut erster = true;
    wort.chars()
        .map(|c| {
            if !c.is_alphanumeric() {
                c
            } else if erster {
                erster = false;
                c
            } else {
                '*'
            }
        })
        .collect()
}

/// Zeitspannen zum Piepen (leicht gepolstert, Nahes zusammengefasst, begrenzt)
pub fn piep_zeiten(woerter: &[Wort]) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for w in woerter.iter().filter(|w| w.text.split_whitespace().any(schlimm)) {
        let (von, bis) = ((w.von - PIEP_RAND).max(0.0), w.bis + PIEP_RAND);
        match out.last_mut() {
            Some(l) if von <= l.1 + 0.1 => l.1 = l.1.max(bis),
            _ => out.push((von, bis)),
        }
    }
    out.truncate(PIEP_MAX);
    out
}

const PIEP_RAND: f64 = 0.08;
const PIEP_MAX: usize = 60;

/// Ton-Filter: in den Spannen Originalton stumm, dafür 1-kHz-Piep. Nur aus Zahlen gebaut. Eingang [0:a], Ausgang [a].
pub fn ton_filter(piep: &[(f64, f64)]) -> Option<String> {
    if piep.is_empty() {
        return None;
    }
    let an = piep.iter().map(|(a, b)| format!("between(t,{a:.2},{b:.2})")).collect::<Vec<_>>().join("+");
    Some(format!(
        "[0:a]aresample=44100,volume='if({an},0,1)':eval=frame[aut];\
sine=frequency=1000:sample_rate=44100,volume='if({an},0.3,0)':eval=frame[apiep];\
[aut][apiep]amix=inputs=2:duration=first:normalize=0[a]"
    ))
}

/// Whisper einmal laufen lassen → Untertitel (falls `mit_ut`) und Piep-Zeiten (falls `zensieren`). Fehler → leer, nie Abbruch.
pub async fn erstellen(app: &App, src: &Path, out: &Path, mit_ut: bool, zensieren: bool) -> Ton {
    if !mit_ut && !zensieren {
        return Ton::default();
    }
    match versuch(app, src, out, mit_ut, zensieren).await {
        Ok(t) => t,
        Err(e) => {
            tracing::warn!("Untertitel/Zensur nicht möglich: {e}");
            Ton::default()
        }
    }
}

async fn versuch(app: &App, src: &Path, out: &Path, mit_ut: bool, zensieren: bool) -> anyhow::Result<Ton> {
    // Mit Groq-Schlüssel: nur Groq, als Rückfall Whisper am PC-Helfer (NVIDIA bleibt dann aus, Wunsch des Nutzers).
    // Ohne Groq: NVIDIA → PC-Helfer (nur mit Einstellung `helfer_whisper`) → keine Untertitel.
    // Whisper auf dem Server selbst nie – der ist mit den Prüfungen schon voll (Wunsch des Nutzers).
    let nur_groq = crate::groq::eingerichtet(app);
    let groq = crate::groq::bereit(app);
    let nvidia = !nur_groq && crate::nvidia::bereit(app);
    let pc = nur_groq || app.state.lock().unwrap().settings.helfer_whisper;
    if !groq && !nvidia && !(pc && crate::helfer::online(app)) {
        anyhow::bail!("weder Groq/NVIDIA noch PC-Helfer da – Untertitel/Zensur nur über sie");
    }
    let wav = out.with_extension("ut.wav");
    let base = out.with_extension("ut");
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-i"])
        .arg(src)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-t", "180", "-c:a", "pcm_s16le"])
        .arg(&wav);
    crate::tiktok::run_cmd(cmd, "ffmpeg (Ton)", 120).await?;
    let srt_pfad = base.with_extension("ut.srt");
    let ok = (groq && crate::groq::transkribieren(app, &wav, &srt_pfad).await)
        || (nvidia && crate::nvidia::transkribieren(app, &wav, &srt_pfad).await)
        || (pc && crate::helfer::online(app) && crate::helfer::whisper(app, &wav, &["-ml", "1", "-sow", "-osrt"], &srt_pfad, true).await);
    if !ok {
        let _ = tokio::fs::remove_file(&wav).await;
        let _ = tokio::fs::remove_file(&srt_pfad).await;
        anyhow::bail!("weder Groq/NVIDIA noch PC-Helfer haben Untertitel geliefert");
    }
    let srt = tokio::fs::read_to_string(&srt_pfad).await;
    let _ = tokio::fs::remove_file(&srt_pfad).await;
    let res = aus_srt(app, srt, &wav, mit_ut, zensieren).await;
    let _ = tokio::fs::remove_file(&wav).await;
    res
}

/// Wortliste → Piep-Zeiten, Transkript, Sprecher-Farben und Einblendungen (`wav` = derselbe Ton, liegt noch da)
async fn aus_srt(app: &App, srt: std::io::Result<String>, wav: &Path, mit_ut: bool, zensieren: bool) -> anyhow::Result<Ton> {
    let alle = alle_woerter(&srt?);
    let mut ton = Ton::default();
    if zensieren {
        ton.piep = piep_zeiten(&alle);
        if !ton.piep.is_empty() {
            tracing::info!("Zensur: {} Stellen werden überpiept", ton.piep.len());
        }
    }
    let mut ws = ohne_erfundenes(alle);
    // für die Endkontrolle (Richtlinien): das Gesagte als Text, Überpieptes nur als Marke
    ton.gesagt = ws
        .iter()
        .map(|w| if zensieren && w.text.split_whitespace().any(schlimm) { "[Piep]" } else { w.text.as_str() })
        .collect::<Vec<_>>()
        .join(" ");
    if !mit_ut {
        return Ok(ton);
    }
    if zensieren {
        for w in ws.iter_mut() {
            w.text = w.text.split(' ').map(|t| if schlimm(t) { ausixen(t) } else { t.to_string() }).collect::<Vec<_>>().join(" ");
        }
    }
    // wer spricht? (eigene kleine Modelle auf dem Server) – mehrere Sprecher bekommen verschiedene Farben
    if app.state.lock().unwrap().settings.sprecher_farben {
        crate::sprecher::einfaerben(app, wav, &mut ws).await;
    }
    let einbl = einblendungen(&ws);
    if einbl.is_empty() {
        tracing::info!("Untertitel: nichts Gesprochenes erkannt");
        return Ok(ton);
    }
    tracing::info!("Untertitel: {} Einblendungen", einbl.len());
    ton.einbl = einbl;
    ton.woerter = ws;
    Ok(ton)
}

/// nur ein Marker-Lauf gleichzeitig
static MALEN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// höchstens so viele Wörter gehen an das Marker-Skript
const MARKER_WORTE_MAX: usize = 1500;

/// Wort für die gemalte Schrift: sie kennt kein Sternchen, Zensiertes wird zu „F#%&“
fn marker_wort(w: &str) -> String {
    let ersatz = ['#', '%', '&'];
    let mut n = 0;
    w.chars()
        .map(|c| {
            if c == '*' {
                n += 1;
                ersatz[(n - 1) % ersatz.len()]
            } else {
                c
            }
        })
        .collect()
}

/// Wortliste für `clip_untertitel.py` (`[{word, start, end}]`); der Text ist schon gesäubert und geht nur als Datei hinein
/// `farbe` (unser Zusatz im Skript, nur „rot“/„tuerkis“): das Paket kennt zwei Farben – Sprecher 0, 2 … die gewählte, 1, 3 … die andere
pub fn marker_json(woerter: &[Wort], tuerkis: bool) -> String {
    let liste: Vec<serde_json::Value> = woerter
        .iter()
        .take(MARKER_WORTE_MAX)
        .map(|w| {
            let farbe = if tuerkis != (w.sprecher % 2 == 1) { "tuerkis" } else { "rot" };
            serde_json::json!({"word": marker_wort(&w.text), "start": w.von, "end": w.bis.max(w.von + 0.06), "farbe": farbe})
        })
        .collect();
    serde_json::Value::Array(liste).to_string()
}

/// Gemalte Marker-Untertitel (`scripts/marker/clip_untertitel.py`, Einstellung `untertitel_stil`): schreibt nur den
/// durchsichtigen Streifen (1080×520, QuickTime RLE mit Alpha) nach `mov`; aufgelegt wird er in `tiktok::Render`.
/// Jeder Fehler → false, dann nimmt `tiktok::render` die klassischen ASS-Untertitel.
pub async fn marker(app: &App, woerter: &[Wort], tuerkis: bool, mov: &Path) -> bool {
    let Some(ende) = woerter.last().map(|w| w.bis) else { return false };
    // malen kostet CPU (etwa 1 s je Wort, ein Kern); Zeitlimit wächst mit der Wortzahl
    let limit = (60 + 4 * woerter.len().min(MARKER_WORTE_MAX) as u64).min(900);
    malen(app, marker_json(woerter, tuerkis), tuerkis, mov, (ende + 1.0).clamp(1.0, 180.0), MARKER_GROESSE, false, limit).await
}

/// Schriftgröße des gemalten Hooks (größer als die Untertitel; lange Hooks macht das Skript selbst kleiner bzw. zweizeilig)
const HOOK_GROESSE: &str = "84";

/// so weit unter der Oberkante des Streifens liegt die Mitte der gemalten Hook-Schrift (ausgemessen bei `HOOK_GROESSE`)
pub const HOOK_MITTE: i32 = 277;

/// Wortliste für den gemalten Hook: alle Wörter stehen die ganze Zeit, der Markerbalken wandert einmal durch
fn hook_json(hook: &str) -> Option<String> {
    let worte: Vec<String> = hook.split_whitespace().map(marker_wort).collect();
    if worte.is_empty() {
        return None;
    }
    let je = (HOOK_S - 0.5) / worte.len() as f64;
    let liste: Vec<serde_json::Value> =
        worte.iter().enumerate().map(|(i, w)| serde_json::json!({"word": w, "start": i as f64 * je, "end": (i + 1) as f64 * je})).collect();
    Some(serde_json::Value::Array(liste).to_string())
}

/// Hook im Marker-Stil (gleiches Skript wie die Untertitel, Zusatz `--ein-happen`): durchsichtiger Streifen, `HOOK_S` lang.
/// `hook` ist schon gesäubert (`bild::hook_saeubern`) und geht nur als Datei hinein. Fehler → false, dann bleibt der ASS-Hook.
pub async fn marker_hook(app: &App, hook: &str, tuerkis: bool, mov: &Path) -> bool {
    let Some(json) = hook_json(hook) else { return false };
    malen(app, json, tuerkis, mov, HOOK_S, HOOK_GROESSE, true, 90).await
}

/// ein Lauf des Marker-Skripts: Wortliste → Streifen `mov`
#[allow(clippy::too_many_arguments)]
async fn malen(app: &App, worte: String, tuerkis: bool, mov: &Path, dauer: f64, groesse: &str, ein_happen: bool, limit: u64) -> bool {
    let mut teile = app.cfg.marker_cmd.split_whitespace();
    let Some(prog) = teile.next() else { return false };
    if !pfad_ok(mov) {
        return false;
    }
    let json = mov.with_extension("worte.json");
    if let Err(e) = tokio::fs::write(&json, worte).await {
        tracing::warn!("Marker-Untertitel: Wortliste nicht schreibbar: {e}");
        return false;
    }
    let mut cmd = tokio::process::Command::new(prog);
    cmd.args(teile)
        .arg("--worte")
        .arg(&json)
        .arg("--out")
        .arg(mov)
        .args(["--bild", "1080x1920", "--fps", "30", "--band", "--farbe", if tuerkis { "tuerkis" } else { "rot" }])
        .args(["--dauer", &format!("{dauer:.2}")])
        .args(["--groesse", groesse])
        .stdout(std::process::Stdio::null());
    if ein_happen {
        // breiter und mittig: der Hook steht allein im Bild
        cmd.args(["--ein-happen", "--breite", "0.88", "--mitte", "0.5"]);
    }
    // nur eins gleichzeitig
    let res = {
        let _platz = MALEN.lock().await;
        crate::tiktok::run_cmd(cmd, "Marker-Untertitel", limit).await
    };
    let _ = tokio::fs::remove_file(&json).await;
    match res {
        Ok(()) if tokio::fs::metadata(mov).await.map(|m| m.len() > 0).unwrap_or(false) => true,
        Ok(()) => false,
        Err(e) => {
            tracing::warn!("Marker-Untertitel nicht möglich (nehme die klassischen): {e}");
            let _ = tokio::fs::remove_file(mov).await;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn srt(ws: &[(f64, f64, &str)]) -> String {
        let t = |x: f64| {
            let ms = (x * 1000.0).round() as u64;
            format!("00:{:02}:{:02},{:03}", ms / 60000, ms / 1000 % 60, ms % 1000)
        };
        ws.iter().enumerate().map(|(i, (a, b, w))| format!("{}\n{} --> {}\n {w}\n\n", i + 1, t(*a), t(*b))).collect()
    }

    #[test]
    fn woerter_und_einblendungen() {
        let s = srt(&[
            (0.0, 0.0, ""),
            (0.0, 0.4, "Wir"),
            (0.4, 0.8, "sind"),
            (0.8, 1.2, "19.000"),
            (1.2, 1.9, "Zuschauer,"),
            (1.9, 2.2, "[Musik]"),
            (2.2, 2.5, "das"),
            (2.5, 2.8, "ist"),
            (4.0, 4.5, "{\\pos(1,1)}krass!"),
            (6.0, 6.5, "Untertitel"),
            (6.5, 7.0, "im"),
            (7.0, 7.5, "Auftrag"),
            (7.5, 8.0, "des"),
            (8.0, 8.5, "ZDF."),
        ]);
        let w = woerter(&s);
        let texte: Vec<&str> = w.iter().map(|x| x.text.as_str()).collect();
        // Füller raus, ASS-Steuerzeichen raus, erfundener Satz raus
        assert_eq!(texte, ["Wir", "sind", "19.000", "Zuschauer,", "das", "ist", "pos1,1krass!"]);
        let e = einblendungen(&w);
        let t: Vec<String> = e.iter().map(|x| x.text()).collect();
        // max 3 Wörter, Komma beendet, Pause > 0,6 s trennt
        assert_eq!(t, ["Wir sind 19.000", "Zuschauer,", "das ist", "pos1,1krass!"]);
        // keine Überlappung, Nachlauf nur bis zur nächsten
        for p in e.windows(2) {
            assert!(p[0].bis <= p[1].von + 1e-9);
        }
        assert!((e[3].bis - 4.9).abs() < 1e-9);
        let a = ass(&e, "", false);
        assert!(!a.contains(",H,,"));
        let h = ass(&e, "Wie {bekommt} man so Angst?", true);
        assert!(h.contains("Dialogue: 1,0:00:00.00,0:00:04.00,H,,0,0,0,,{\\an5\\pos(540,720)}Wie bekommt man so Angst?\n"));
        // je Wort eine Zeile, lückenlos, nur das gesprochene Wort gelb
        assert!(a.contains("Dialogue: 0,0:00:00.00,0:00:00.40,U,,0,0,0,,{\\c&H00F6FF&}Wir{\\c&HFFFFFF&} sind 19.000\n"), "{a}");
        assert!(a.contains("Dialogue: 0,0:00:00.40,0:00:00.80,U,,0,0,0,,Wir {\\c&H00F6FF&}sind{\\c&HFFFFFF&} 19.000\n"));
        assert!(a.contains("Dialogue: 0,0:00:00.80,0:00:01.20,U,,0,0,0,,Wir sind {\\c&H00F6FF&}19.000{\\c&HFFFFFF&}\n"));
        assert!(a.contains(",,{\\c&H00F6FF&}pos1,1krass!{\\c&HFFFFFF&}\n") && !a.contains("\\pos(1"));
        assert_eq!(a.matches("Dialogue").count(), 7);
    }

    #[test]
    fn zensur() {
        for w in ["Fuck", "FUCKING!", "motherfucker,", "Dildo", "Hurensohn", "shit.", "ficken"] {
            assert!(schlimm(w), "{w}");
        }
        for w in ["Schwanzflosse", "Cocktail", "Dickens", "Hallo", "Sexta", "", "Staffel"] {
            assert!(!schlimm(w), "{w}");
        }
        assert_eq!(ausixen("Fuck!"), "F***!");
        let ws = woerter(&srt(&[(1.0, 1.3, "what"), (1.3, 1.6, "the"), (1.6, 2.0, "fuck."), (2.05, 2.4, "Fuck"), (5.0, 5.2, "ok")]));
        let p = piep_zeiten(&ws);
        assert_eq!(p.len(), 1);
        assert!((p[0].0 - 1.52).abs() < 1e-9 && (p[0].1 - 2.48).abs() < 1e-9, "{p:?}");
        let f = ton_filter(&p).unwrap();
        assert!(f.contains("between(t,1.52,2.48)") && f.ends_with("[a]"), "{f}");
        assert!(ton_filter(&[]).is_none());
    }

    #[test]
    fn erfundenes_ohne_satzzeichen() {
        // 20 Wörter ohne Punkt, mittendrin nach einer Pause „thank you for watching“ → nur das fliegt raus
        let mut ws: Vec<(f64, f64, &str)> = (0..20).map(|i| (i as f64 * 0.3, i as f64 * 0.3 + 0.25, "hallo")).collect();
        ws.extend([(8.0, 8.2, "thank"), (8.2, 8.4, "you"), (8.4, 8.6, "for"), (8.6, 8.8, "watching")]);
        let w = woerter(&srt(&ws));
        assert_eq!(w.len(), 20);
    }

    #[test]
    fn leer_und_pfad() {
        assert!(einblendungen(&woerter("")).is_empty());
        assert!(einblendungen(&woerter(&srt(&[(0.0, 1.0, "[BLANK_AUDIO]")]))).is_empty());
        assert!(pfad_ok(Path::new("/data/work/vorschau/Abc_1-2.ass")));
        assert!(!pfad_ok(Path::new("/data/wo rk/a'b.ass")));
        assert!(!pfad_ok(Path::new("/data/a:b.ass")));
        assert_eq!(ass_zeit(3723.456), "1:02:03.46");
    }
}
