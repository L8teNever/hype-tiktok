//! Clip ansehen für die Sonnet-Prüfung: Video laden, eine Bildtafel (Bilder über die ganze Länge, mit Zeitstempel)
//! bauen und den Ton lokal mit whisper.cpp abschreiben. Will Sonnet mehr sehen, kommt ein Ausschnitt aus der
//! Stream-Aufzeichnung (VOD) rund um den Clip dazu. Alles landet in `work/pruefung/<id>/` – Sonnet läuft
//! in genau diesem Ordner und darf nur dort lesen – und wird nach der Prüfung gelöscht.

use std::path::{Path, PathBuf};

use crate::twitch::Clip;
use crate::App;

/// Unterordner von work/ für die Clip-Dateien der Prüfung
pub const DIR: &str = "pruefung";
const FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf";
/// Transkript kürzen – ein 60-s-Clip hat selten mehr als ~1000 Zeichen
const MAX_TRANSCRIPT: usize = 3000;
const MAX_TRANSCRIPT_VOD: usize = 8000;
/// Fenster aus dem Stream: so viel vor bzw. nach dem Clip. `vod_offset` von Twitch ist nur ungefähr
/// (gemessen: eher das Ende des Clips als der Anfang), deshalb großzügig.
pub const VOD_BEFORE_S: f64 = 60.0;
pub const VOD_AFTER_S: f64 = 120.0;
/// Grenzen für den Schnitt, den Sonnet wählen darf
pub const CUT_MIN_S: f64 = 5.0;
pub const CUT_MAX_S: f64 = 180.0;

#[derive(Default)]
pub struct Seen {
    /// Bildtafel oder (Rückfall) Vorschaubild
    pub image: Option<PathBuf>,
    pub sheet: bool,
    pub transcript: Option<String>,
    /// kurz für die Oberfläche, z. B. „16 Bilder + Ton“
    pub label: String,
    /// was nicht geklappt hat (geht ins Log)
    pub problems: Vec<String>,
}

/// Ausschnitt aus der Stream-Aufzeichnung
pub struct Window {
    pub video_id: String,
    /// Beginn im VOD (Sekunden)
    pub start: f64,
    /// tatsächliche Länge der Datei
    pub len: f64,
    /// ungefähre Lage des Original-Clips im Fenster
    pub clip_from: f64,
    pub clip_to: f64,
}

pub fn clip_dir(app: &App, clip: &Clip) -> PathBuf {
    app.cfg.work_dir().join(DIR).join(crate::tiktok::safe_id(&clip.id))
}

/// Gibt es zu dem Clip eine Stream-Aufzeichnung, aus der man mehr holen kann?
pub fn has_vod(clip: &Clip) -> bool {
    valid_video_id(&clip.video_id) && clip.vod_offset.is_some()
}

pub fn valid_video_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 20 && id.chars().all(|c| c.is_ascii_digit())
}

/// Lädt den Clip und bereitet Bilder + Ton auf. Fehler sind nie fatal: dann eben nur Vorschaubild bzw. Metadaten.
pub async fn inspect(app: &App, clip: &Clip, dir: &Path) -> Seen {
    let mut seen = Seen::default();
    if let Err(e) = tokio::fs::create_dir_all(dir).await {
        seen.problems.push(format!("Arbeitsordner: {e}"));
        return seen;
    }
    let src = dir.join("clip.mp4");
    match crate::tiktok::download_clip(app, &clip.url, &src).await {
        Ok(()) => {
            let sheet = dir.join("bilder.jpg");
            match contact_sheet(app, &src, &sheet, clip.duration, 4, 384).await {
                Ok(()) => {
                    seen.image = Some(sheet);
                    seen.sheet = true;
                }
                Err(e) => seen.problems.push(format!("Bildtafel: {e}")),
            }
            // Standbild aus der Clip-Mitte für die Hochformat-Vorschau (nicht fatal)
            if let Err(e) = still(app, &src, &dir.join(STILL), clip.duration / 2.0).await {
                seen.problems.push(format!("Standbild: {e}"));
            }
            match transcribe(app, &src, dir, 180, true).await {
                Ok(t) => seen.transcript = Some(t),
                Err(e) => seen.problems.push(format!("Ton: {e}")),
            }
            let _ = tokio::fs::remove_file(&src).await;
        }
        Err(e) => seen.problems.push(format!("Video: {e}")),
    }
    // ohne Bildtafel wenigstens das Vorschaubild
    if seen.image.is_none() && !clip.thumbnail_url.is_empty() {
        let file = dir.join("vorschau.jpg");
        if app.twitch.download(&clip.thumbnail_url, &file).await.is_ok() {
            seen.image = Some(file);
        }
    }
    seen.label = match (seen.sheet, seen.transcript.is_some(), seen.image.is_some()) {
        (true, true, _) => "16 Bilder + Ton".into(),
        (true, false, _) => "16 Bilder, ohne Ton".into(),
        (false, true, true) => "Vorschaubild + Ton".into(),
        (false, true, false) => "nur Ton".into(),
        (false, false, true) => "nur Vorschaubild".into(),
        (false, false, false) => "nur Titel".into(),
    };
    for p in &seen.problems {
        tracing::warn!("Clip {}: {p}", clip.id);
    }
    seen
}

/// Holt das Fenster rund um den Clip aus dem VOD (480p reicht zum Ansehen): 16 Bilder + Ton mit Zeitstempeln.
pub async fn inspect_vod(app: &App, clip: &Clip, dir: &Path) -> anyhow::Result<(Seen, Window)> {
    anyhow::ensure!(has_vod(clip), "keine Stream-Aufzeichnung");
    let off = clip.vod_offset.unwrap_or_default();
    let start = (off - clip.duration - VOD_BEFORE_S).max(0.0).floor();
    let end = (off + VOD_AFTER_S).ceil();
    tokio::fs::create_dir_all(dir).await?;
    let src = dir.join("stream.mp4");
    let res = async {
        crate::tiktok::download_vod(app, &clip.video_id, start, end, &src, Some(480)).await?;
        // live: hinter dem Clip gibt es evtl. noch nicht viel – echte Länge zählt
        let len = probe_duration(&src).await.unwrap_or(end - start);
        anyhow::ensure!(len > clip.duration.max(5.0), "Aufzeichnung zu kurz ({len:.0} s)");
        let mut seen = Seen::default();
        let sheet = dir.join("stream-bilder.jpg");
        contact_sheet(app, &src, &sheet, len, 4, 384).await?;
        seen.image = Some(sheet);
        seen.sheet = true;
        match transcribe(app, &src, dir, len.ceil() as u64 + 5, true).await {
            Ok(t) => seen.transcript = Some(t),
            Err(e) => seen.problems.push(format!("Ton (Stream): {e}")),
        }
        seen.label = format!("{} aus dem Stream{}", fmt_len(len), if seen.transcript.is_some() { " (16 Bilder + Ton)" } else { " (16 Bilder)" });
        let clip_to = (off - start).clamp(0.0, len);
        let clip_from = (clip_to - clip.duration).max(0.0);
        Ok((seen, Window { video_id: clip.video_id.clone(), start, len, clip_from, clip_to }))
    }
    .await;
    let _ = tokio::fs::remove_file(&src).await;
    res
}

pub fn fmt_len(s: f64) -> String {
    let s = s.round().max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// ffmpeg-Filter der Bildtafel: n×n Bilder gleichmäßig über die Dauer, Zeitstempel oben links
pub fn sheet_filter(duration: f64, font: Option<&str>, n: u32, width: u32) -> String {
    let d = if duration.is_finite() && duration > 1.0 { duration } else { 30.0 };
    let size = if width >= 500 { 26 } else { 22 };
    let stamp = font
        .map(|f| format!(",drawtext=fontfile={f}:text='%{{pts\\:hms}}':x=10:y=10:fontsize={size}:fontcolor=white:box=1:boxcolor=black@0.6:boxborderw=6"))
        .unwrap_or_default();
    format!("fps={}/{d:.2},scale={width}:-2{stamp},tile={n}x{n}", n * n)
}

pub async fn contact_sheet(app: &App, src: &Path, dest: &Path, duration: f64, n: u32, width: u32) -> anyhow::Result<()> {
    contact_sheet_ab(app, src, dest, 0.0, duration, n, width).await
}

/// wie `contact_sheet`, aber erst ab `ab` Sekunden (Zeiten auf der Tafel zählen ab dort)
pub async fn contact_sheet_ab(app: &App, src: &Path, dest: &Path, ab: f64, duration: f64, n: u32, width: u32) -> anyhow::Result<()> {
    let font = Path::new(FONT).exists().then_some(FONT);
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error"]);
    if ab.is_finite() && ab > 0.0 {
        cmd.args(["-ss", &format!("{ab:.2}")]);
    }
    cmd.arg("-i")
        .arg(src)
        .args(["-vf", &sheet_filter(duration, font, n, width), "-frames:v", "1", "-q:v", "4"])
        .arg(dest);
    crate::tiktok::run_cmd(cmd, "ffmpeg (Bildtafel)", 180).await?;
    if !dest.exists() {
        anyhow::bail!("keine Bildtafel geschrieben");
    }
    Ok(())
}

/// Dateiname des Standbilds im Prüf-Ordner (wird bei Treffern für die Vorschau übernommen)
pub const STILL: &str = "standbild.jpg";

pub async fn still(app: &App, src: &Path, dest: &Path, at: f64) -> anyhow::Result<()> {
    let at = if at.is_finite() && at > 0.0 { at } else { 0.0 };
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-ss", &format!("{at:.2}"), "-i"])
        .arg(src)
        .args(["-frames:v", "1", "-q:v", "3"])
        .arg(dest);
    crate::tiktok::run_cmd(cmd, "ffmpeg (Standbild)", 60).await
}

/// hat die Datei eine Tonspur? (ffprobe)
pub async fn has_audio(src: &Path) -> bool {
    let Ok(out) = tokio::process::Command::new("ffprobe")
        .args(["-v", "error", "-select_streams", "a", "-show_entries", "stream=index", "-of", "csv=p=0"])
        .arg(src)
        .kill_on_drop(true)
        .output()
        .await
    else {
        return false;
    };
    !String::from_utf8_lossy(&out.stdout).trim().is_empty()
}

/// Länge einer Videodatei per ffprobe (liegt beim ffmpeg-Paket dabei)
pub async fn probe_duration(src: &Path) -> Option<f64> {
    let out = tokio::process::Command::new("ffprobe")
        .args(["-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0"])
        .arg(src)
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok().filter(|d: &f64| d.is_finite() && *d > 0.0)
}

/// Ton → Text. `timed` = mit Zeitstempeln je Abschnitt (für die Wahl eines Schnitts)
async fn transcribe(app: &App, src: &Path, dir: &Path, max_s: u64, timed: bool) -> anyhow::Result<String> {
    if !Path::new(&app.cfg.whisper_model).exists() {
        anyhow::bail!("Whisper-Modell fehlt ({})", app.cfg.whisper_model);
    }
    // Whisper will 16 kHz mono WAV
    let wav = dir.join("ton.wav");
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-i"])
        .arg(src)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-t", &max_s.to_string(), "-c:a", "pcm_s16le"])
        .arg(&wav);
    crate::tiktok::run_cmd(cmd, "ffmpeg (Ton)", 60).await?;

    let base = dir.join("ton");
    let mut cmd = tokio::process::Command::new(&app.cfg.whisper_bin);
    cmd.arg("-m")
        .arg(&app.cfg.whisper_model)
        .args(["-t", &app.cfg.whisper_threads.to_string(), "-l", "auto", "-np"])
        // -nt nur ohne Zeitmarken: mit -nt schreibt whisper in die srt bloß 30-s-Blöcke
        .args(if timed { &["-osrt"][..] } else { &["-nt", "-otxt"][..] })
        .arg("-of")
        .arg(&base)
        .arg("-f")
        .arg(&wav);
    let file = base.with_extension(if timed { "srt" } else { "txt" });
    let flags: &[&str] = if timed { &["-osrt"] } else { &["-nt", "-otxt"] };
    let res = if crate::helfer::whisper(app, &wav, flags, &file, false).await {
        Ok(())
    } else {
        let _platz = app.rechnen.acquire().await?;
        crate::tiktok::run_cmd(cmd, "whisper", 120 + max_s).await
    };
    let _ = tokio::fs::remove_file(&wav).await;
    res?;
    let text = tokio::fs::read_to_string(&file).await?;
    let _ = tokio::fs::remove_file(&file).await;
    Ok(if timed { srt_lines(&text, MAX_TRANSCRIPT_VOD) } else { clean_transcript(&text) })
}

/// Zeilen zusammenziehen, Leeres raus, kürzen
pub fn clean_transcript(text: &str) -> String {
    let joined = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    cut(joined, MAX_TRANSCRIPT)
}

fn cut(s: String, max: usize) -> String {
    if s.chars().count() > max {
        format!("{} …", s.chars().take(max).collect::<String>())
    } else {
        s
    }
}

/// SRT → „[m:ss] Text“ je Abschnitt, ohne Füller wie [BLANK_AUDIO]
pub fn srt_lines(srt: &str, max: usize) -> String {
    let mut out = Vec::new();
    for block in srt.replace('\r', "").split("\n\n") {
        let mut lines = block.lines().map(str::trim).filter(|l| !l.is_empty());
        let Some(mut first) = lines.next() else { continue };
        if first.chars().all(|c| c.is_ascii_digit()) {
            let Some(t) = lines.next() else { continue };
            first = t;
        }
        let Some((from, _)) = first.split_once("-->") else { continue };
        let text = lines.collect::<Vec<_>>().join(" ");
        let text = text.trim();
        if text.is_empty() || (text.starts_with('[') && text.ends_with(']')) {
            continue;
        }
        let secs = parse_srt_time(from.trim()).unwrap_or(0.0);
        out.push(format!("[{}] {text}", fmt_len(secs.floor())));
    }
    cut(out.join("\n"), max)
}

pub fn parse_srt_time(t: &str) -> Option<f64> {
    let (hms, ms) = t.split_once(',').unwrap_or((t, "0"));
    let p: Vec<f64> = hms.split(':').map(|x| x.parse().ok()).collect::<Option<_>>()?;
    let [h, m, s] = p[..] else { return None };
    Some(h * 3600.0 + m * 60.0 + s + ms.parse::<f64>().ok()? / 1000.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_und_transkript() {
        let f = sheet_filter(60.0, Some("/f.ttf"), 3, 512);
        assert!(f.starts_with("fps=9/60.00,scale=512:-2,drawtext=fontfile=/f.ttf:text='%{pts\\:hms}'"));
        assert!(f.ends_with(",tile=3x3"));
        assert_eq!(sheet_filter(f64::NAN, None, 4, 384), "fps=16/30.00,scale=384:-2,tile=4x4");
        assert_eq!(clean_transcript("  Hallo\n\n Welt \n"), "Hallo Welt");
        assert!(clean_transcript(&"a".repeat(5000)).ends_with(" …"));
        let srt = "1\n00:00:00,000 --> 00:00:13,320\n [BLANK_AUDIO]\n\n2\n00:01:13,320 --> 00:01:21,520\n Yo, wo ist das?\n\n";
        assert_eq!(srt_lines(srt, 100), "[1:13] Yo, wo ist das?");
        assert!(valid_video_id("2967923651") && !valid_video_id("12; rm") && !valid_video_id(""));
        assert_eq!(fmt_len(165.4), "2:45");
    }
}
