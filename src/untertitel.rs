//! Untertitel fürs Hochformat: Twitch liefert für Clips keine, also schreibt whisper.cpp den Ton Wort für Wort ab
//! (`-ml 1 -sow` → eine SRT-Zeile je Wort mit Zeit). Daraus werden kurze Häppchen (wenige Wörter, TikTok-Stil),
//! die als ASS-Datei per ffmpeg `subtitles` eingebrannt werden. Der Text ist fremd (gesprochen im Stream):
//! nur Buchstaben/Zahlen/Satzzeichen bleiben, nichts davon landet in der Filterkette – dort steht nur der Dateipfad.
//! Fehlt Whisper oder geht etwas schief → Video ohne Untertitel.

use crate::App;
use std::path::{Path, PathBuf};

/// höchstens so viele Wörter / Zeichen je Einblendung
const WORTE_MAX: usize = 3;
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
}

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
pub fn woerter(srt: &str) -> Vec<Wort> {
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
        alle.push(Wort { von, bis, text });
    }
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
        let ende = w.text.ends_with(['.', '!', '?']);
        satz.push(w);
        if ende {
            fertig(&mut satz, &mut out);
        }
    }
    fertig(&mut satz, &mut out);
    out
}

/// Wörter → Einblendungen (von, bis, Text); jede endet spätestens, wenn die nächste beginnt
pub fn einblendungen(woerter: &[Wort]) -> Vec<(f64, f64, String)> {
    let mut out: Vec<(f64, f64, String)> = Vec::new();
    let mut akt: Vec<&Wort> = Vec::new();
    let flush = |akt: &mut Vec<&Wort>, out: &mut Vec<(f64, f64, String)>| {
        if let (Some(a), Some(b)) = (akt.first(), akt.last()) {
            let text = akt.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" ");
            out.push((a.von, b.bis + NACHLAUF, text));
        }
        akt.clear();
    };
    for w in woerter {
        if let (Some(a), Some(b)) = (akt.first(), akt.last()) {
            let laenge: usize = akt.iter().map(|x| x.text.chars().count() + 1).sum::<usize>() + w.text.chars().count();
            let satzende = b.text.ends_with(['.', '!', '?', ',']);
            if akt.len() >= WORTE_MAX || laenge > ZEICHEN_MAX || w.von - b.bis > PAUSE_NEU || w.bis - a.von > DAUER_MAX || satzende {
                flush(&mut akt, &mut out);
            }
        }
        akt.push(w);
    }
    flush(&mut akt, &mut out);
    // Überlappungen kappen
    for i in 1..out.len() {
        let next = out[i].0;
        if out[i - 1].1 > next {
            out[i - 1].1 = next;
        }
    }
    out.retain(|(v, b, _)| b - v >= 0.05);
    out.truncate(EINBLENDUNGEN_MAX);
    out
}

fn ass_zeit(t: f64) -> String {
    let cs = (t.max(0.0) * 100.0).round() as u64;
    format!("{}:{:02}:{:02}.{:02}", cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100)
}

/// ASS-Datei (1080×1920, fett, weiß mit schwarzem Rand, mittig über dem Titelblock)
pub fn ass(einbl: &[(f64, f64, String)]) -> String {
    let mut s = format!(
        "[Script Info]\nScriptType: v4.00+\nPlayResX: 1080\nPlayResY: 1920\nWrapStyle: 0\nScaledBorderAndShadow: yes\n\n\
[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, Alignment, MarginL, MarginR, MarginV, Encoding\n\
Style: U,DejaVu Sans,74,&H00FFFFFF,&H00FFFFFF,&H00000000,&H80000000,-1,0,0,0,100,100,0,0,1,6,2,2,60,60,{},1\n\n\
[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n",
        1920 - UNTERKANTE
    );
    for (v, b, t) in einbl {
        // Text ist schon gesäubert (keine { } \ und keine Zeilenumbrüche)
        s.push_str(&format!("Dialogue: 0,{},{},U,,0,0,0,,{}\n", ass_zeit(*v), ass_zeit(*b), t));
    }
    s
}

/// Pfad taugt für die Filterkette (nur Zeichen ohne Sonderbedeutung in ffmpeg-Filtern)
pub fn pfad_ok(p: &Path) -> bool {
    p.to_str().is_some_and(|s| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c)))
}

/// Ton der Quelle abschreiben und `<out>.ass` schreiben; None = ohne Untertitel
pub async fn erstellen(app: &App, src: &Path, out: &Path) -> Option<PathBuf> {
    match versuch(app, src, out).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!("Untertitel nicht möglich: {e}");
            None
        }
    }
}

async fn versuch(app: &App, src: &Path, out: &Path) -> anyhow::Result<Option<PathBuf>> {
    if !Path::new(&app.cfg.whisper_model).exists() {
        anyhow::bail!("Whisper-Modell fehlt");
    }
    let wav = out.with_extension("ut.wav");
    let base = out.with_extension("ut");
    let ass_pfad = out.with_extension("ass");
    if !pfad_ok(&ass_pfad) {
        anyhow::bail!("Arbeitsordner hat Sonderzeichen im Pfad");
    }
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-i"])
        .arg(src)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-t", "180", "-c:a", "pcm_s16le"])
        .arg(&wav);
    crate::tiktok::run_cmd(cmd, "ffmpeg (Ton)", 120).await?;
    let mut cmd = tokio::process::Command::new(&app.cfg.whisper_bin);
    cmd.arg("-m")
        .arg(&app.cfg.whisper_model)
        .args(["-t", &app.cfg.whisper_threads.to_string(), "-l", "auto", "-np", "-ml", "1", "-sow", "-osrt", "-of"])
        .arg(&base)
        .arg("-f")
        .arg(&wav);
    let res = crate::tiktok::run_cmd(cmd, "whisper (Untertitel)", 600).await;
    let _ = tokio::fs::remove_file(&wav).await;
    res?;
    let srt_pfad = base.with_extension("ut.srt");
    let srt = tokio::fs::read_to_string(&srt_pfad).await;
    let _ = tokio::fs::remove_file(&srt_pfad).await;
    let einbl = einblendungen(&woerter(&srt?));
    if einbl.is_empty() {
        tracing::info!("Untertitel: nichts Gesprochenes erkannt");
        return Ok(None);
    }
    tokio::fs::write(&ass_pfad, ass(&einbl)).await?;
    tracing::info!("Untertitel: {} Einblendungen", einbl.len());
    Ok(Some(ass_pfad))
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
        let t: Vec<&str> = e.iter().map(|x| x.2.as_str()).collect();
        // max 3 Wörter, Komma beendet, Pause > 0,6 s trennt
        assert_eq!(t, ["Wir sind 19.000", "Zuschauer,", "das ist", "pos1,1krass!"]);
        // keine Überlappung, Nachlauf nur bis zur nächsten
        for p in e.windows(2) {
            assert!(p[0].1 <= p[1].0 + 1e-9);
        }
        assert!((e[3].1 - 4.9).abs() < 1e-9);
        let a = ass(&e);
        assert!(a.contains("Dialogue: 0,0:00:00.00,0:00:01.20,U,,0,0,0,,Wir sind 19.000\n"));
        assert!(!a.contains('{'));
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
