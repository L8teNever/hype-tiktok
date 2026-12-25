//! Clip ansehen für die Sonnet-Prüfung: Video laden, eine Bildtafel (3×3 Bilder über die ganze Länge, mit Zeitstempel)
//! bauen und den Ton lokal mit whisper.cpp abschreiben. Alles landet in `work/pruefung/<id>/` – nur dort darf
//! Sonnet mit dem Read-Tool lesen – und wird nach der Prüfung gelöscht.

use std::path::{Path, PathBuf};

use crate::twitch::Clip;
use crate::App;

/// Unterordner von work/ für die Clip-Dateien der Prüfung
pub const DIR: &str = "pruefung";
const FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf";
/// Transkript kürzen – ein 60-s-Clip hat selten mehr als ~1000 Zeichen
const MAX_TRANSCRIPT: usize = 3000;

#[derive(Default)]
pub struct Seen {
    /// Bildtafel oder (Rückfall) Vorschaubild
    pub image: Option<PathBuf>,
    pub sheet: bool,
    pub transcript: Option<String>,
    /// kurz für die Oberfläche, z. B. „9 Bilder + Ton“
    pub label: String,
    /// was nicht geklappt hat (geht in den Prompt und ins Log)
    pub problems: Vec<String>,
}

pub fn clip_dir(app: &App, clip: &Clip) -> PathBuf {
    app.cfg.work_dir().join(DIR).join(crate::tiktok::safe_id(&clip.id))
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
            match contact_sheet(app, &src, &sheet, clip.duration).await {
                Ok(()) => {
                    seen.image = Some(sheet);
                    seen.sheet = true;
                }
                Err(e) => seen.problems.push(format!("Bildtafel: {e}")),
            }
            match transcribe(app, &src, dir).await {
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
        (true, true, _) => "9 Bilder + Ton".into(),
        (true, false, _) => "9 Bilder, ohne Ton".into(),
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

/// ffmpeg-Filter der Bildtafel: 9 Bilder gleichmäßig über die Dauer, je 512 px breit, Zeitstempel oben links
pub fn sheet_filter(duration: f64, font: Option<&str>) -> String {
    let d = if duration.is_finite() && duration > 1.0 { duration } else { 30.0 };
    let stamp = font
        .map(|f| format!(",drawtext=fontfile={f}:text='%{{pts\\:hms}}':x=10:y=10:fontsize=26:fontcolor=white:box=1:boxcolor=black@0.6:boxborderw=6"))
        .unwrap_or_default();
    format!("fps=9/{d:.2},scale=512:-2{stamp},tile=3x3")
}

async fn contact_sheet(app: &App, src: &Path, dest: &Path, duration: f64) -> anyhow::Result<()> {
    let font = Path::new(FONT).exists().then_some(FONT);
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-i"])
        .arg(src)
        .args(["-vf", &sheet_filter(duration, font), "-frames:v", "1", "-q:v", "4"])
        .arg(dest);
    crate::tiktok::run_cmd(cmd, "ffmpeg (Bildtafel)", 120).await?;
    if !dest.exists() {
        anyhow::bail!("keine Bildtafel geschrieben");
    }
    Ok(())
}

async fn transcribe(app: &App, src: &Path, dir: &Path) -> anyhow::Result<String> {
    if !Path::new(&app.cfg.whisper_model).exists() {
        anyhow::bail!("Whisper-Modell fehlt ({})", app.cfg.whisper_model);
    }
    // Whisper will 16 kHz mono WAV; höchstens 3 Minuten
    let wav = dir.join("ton.wav");
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-i"])
        .arg(src)
        .args(["-vn", "-ac", "1", "-ar", "16000", "-t", "180", "-c:a", "pcm_s16le"])
        .arg(&wav);
    crate::tiktok::run_cmd(cmd, "ffmpeg (Ton)", 60).await?;

    let base = dir.join("ton");
    let mut cmd = tokio::process::Command::new(&app.cfg.whisper_bin);
    cmd.arg("-m")
        .arg(&app.cfg.whisper_model)
        .args(["-t", &app.cfg.whisper_threads.to_string(), "-l", "auto", "-np", "-nt", "-otxt", "-of"])
        .arg(&base)
        .arg("-f")
        .arg(&wav);
    let res = crate::tiktok::run_cmd(cmd, "whisper", 180).await;
    let _ = tokio::fs::remove_file(&wav).await;
    res?;
    let text = tokio::fs::read_to_string(base.with_extension("txt")).await?;
    Ok(clean_transcript(&text))
}

/// Zeilen zusammenziehen, Leeres raus, kürzen
pub fn clean_transcript(text: &str) -> String {
    let joined = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect::<Vec<_>>().join(" ");
    if joined.chars().count() > MAX_TRANSCRIPT {
        format!("{} …", joined.chars().take(MAX_TRANSCRIPT).collect::<String>())
    } else {
        joined
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filter_und_transkript() {
        let f = sheet_filter(60.0, Some("/f.ttf"));
        assert!(f.starts_with("fps=9/60.00,scale=512:-2,drawtext=fontfile=/f.ttf:text='%{pts\\:hms}'"));
        assert!(f.ends_with(",tile=3x3"));
        assert_eq!(sheet_filter(f64::NAN, None), "fps=9/30.00,scale=512:-2,tile=3x3");
        assert_eq!(clean_transcript("  Hallo\n\n Welt \n"), "Hallo Welt");
        assert!(clean_transcript(&"a".repeat(5000)).ends_with(" …"));
    }
}
