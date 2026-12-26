//! Untertitel über NVIDIAs gehostetes Whisper (build.nvidia.com, kostenloser Testzugang mit API-Schlüssel).
//! Die Anfrage selbst macht `scripts/nvidia-asr.py` (offizieller Riva-Client, gRPC); hier nur Schlüssel, Aufruf und API.
//! Schlüssel in `/data/nvidia.json` (0600), geht nur per Umgebung an das Skript, wird nie geloggt oder zurückgegeben.
//! Kein Wort-Zeitstempel, Anfragelimit, Fehler → `false` → PC-Helfer bzw. keine Untertitel, nie Abbruch.

use crate::App;
use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Höchstdauer eines Aufrufs (Skript hat selbst 150 s)
const ZEIT_S: u64 = 180;
/// nach einem Anfragelimit so lange nicht mehr fragen
const PAUSE_S: u64 = 600;

#[derive(Serialize, Deserialize, Default, Clone)]
struct Datei {
    key: String,
    #[serde(default)]
    sprache: String,
}

#[derive(Default)]
struct Zustand {
    pause_bis: Option<Instant>,
    /// letzte Meldung (ok, Text, wann)
    letzte: Option<(bool, String, Instant)>,
}

static ZUSTAND: Mutex<Option<Zustand>> = Mutex::new(None);

fn zustand<R>(f: impl FnOnce(&mut Zustand) -> R) -> R {
    let mut g = ZUSTAND.lock().unwrap();
    f(g.get_or_insert_with(Zustand::default))
}

fn melden(ok: bool, text: impl Into<String>) {
    let text = text.into();
    zustand(|z| z.letzte = Some((ok, text, Instant::now())));
}

fn pfad(app: &App) -> PathBuf {
    app.cfg.data_dir.join("nvidia.json")
}

fn laden(app: &App) -> Option<Datei> {
    let d: Datei = serde_json::from_slice(&std::fs::read(pfad(app)).ok()?).ok()?;
    key_ok(&d.key).then_some(d)
}

fn speichern(app: &App, d: &Datei) -> std::io::Result<()> {
    let p = pfad(app);
    let tmp = p.with_extension("tmp");
    std::fs::write(&tmp, serde_json::to_vec(d).unwrap_or_default())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(tmp, p)
}

/// Schlüssel sehen aus wie `nvapi-…`: nur Buchstaben, Ziffern, - und _
fn key_ok(k: &str) -> bool {
    (20..=200).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// „multi“ (automatisch) oder ein Sprachcode wie „de“ / „de-DE“
fn sprache_ok(s: &str) -> bool {
    s == "multi"
        || (s.len() == 2 && s.chars().all(|c| c.is_ascii_lowercase()))
        || (s.len() == 5 && s[..2].chars().all(|c| c.is_ascii_lowercase()) && &s[2..3] == "-" && s[3..].chars().all(|c| c.is_ascii_uppercase()))
}

/// Schlüssel eingetragen und gerade keine Pause wegen Anfragelimit
pub fn bereit(app: &App) -> bool {
    laden(app).is_some() && !zustand(|z| z.pause_bis.is_some_and(|t| Instant::now() < t))
}

/// `wav` (16 kHz mono) → SRT mit einem Wort je Block nach `ziel`. `false` = nicht da/Fehler → anderer Weg.
pub async fn transkribieren(app: &App, wav: &Path, ziel: &Path) -> bool {
    let Some(d) = laden(app) else { return false };
    if !bereit(app) {
        return false;
    }
    match lauf(app, &d, wav, ziel).await {
        Ok(n) => {
            tracing::info!("NVIDIA: {n}");
            melden(true, format!("zuletzt: {n} mit Zeiten erkannt"));
            true
        }
        Err(e) => {
            tracing::warn!("NVIDIA-Untertitel nicht möglich: {e}");
            melden(false, e.to_string());
            false
        }
    }
}

async fn lauf(app: &App, d: &Datei, wav: &Path, ziel: &Path) -> anyhow::Result<String> {
    // FLAC statt WAV: 180 s Ton passen so locker in eine gRPC-Nachricht
    let flac = ziel.with_extension("nv.flac");
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-i"]).arg(wav).args(["-ac", "1", "-ar", "16000", "-c:a", "flac"]).arg(&flac);
    crate::tiktok::run_cmd(cmd, "ffmpeg (FLAC)", 60).await?;
    let res = skript(app, d, &flac, ziel).await;
    let _ = tokio::fs::remove_file(&flac).await;
    res
}

async fn skript(app: &App, d: &Datei, flac: &Path, ziel: &Path) -> anyhow::Result<String> {
    let mut teile = app.cfg.nvidia_asr_cmd.split_whitespace();
    let prog = teile.next().ok_or_else(|| anyhow::anyhow!("kein Befehl"))?;
    let mut cmd = tokio::process::Command::new(prog);
    cmd.args(teile)
        .arg(flac)
        .arg(ziel)
        .env("NVIDIA_API_KEY", &d.key)
        .env("NVIDIA_ASR_SPRACHE", if sprache_ok(&d.sprache) { d.sprache.as_str() } else { "multi" })
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| anyhow::anyhow!("Skript nicht startbar: {e}"))?;
    let out = tokio::time::timeout(Duration::from_secs(ZEIT_S), child.wait_with_output())
        .await
        .map_err(|_| anyhow::anyhow!("Zeitlimit überschritten"))??;
    // Das Skript schreibt nur eine kurze Zeile ohne Schlüssel; trotzdem nur harmlose Zeichen und gekürzt weitergeben
    let zeile: String = String::from_utf8_lossy(&out.stderr)
        .lines()
        .last()
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_alphanumeric() || " .,:-_()".contains(*c))
        .take(120)
        .collect();
    let zeile = zeile.replace(&d.key, "…");
    match out.status.code() {
        Some(0) => Ok(if zeile.is_empty() { "fertig".into() } else { zeile }),
        Some(2) => {
            zustand(|z| z.pause_bis = Some(Instant::now() + Duration::from_secs(PAUSE_S)));
            anyhow::bail!("Anfragelimit erreicht – {} min Pause", PAUSE_S / 60)
        }
        Some(3) => anyhow::bail!("NVIDIA liefert keine Wortzeiten"),
        _ => anyhow::bail!("{}", if zeile.is_empty() { "Fehler".into() } else { zeile }),
    }
}

// ---------- API ----------

fn status_json(app: &App) -> Value {
    let d = laden(app);
    let (pause_s, letzte) = zustand(|z| {
        let p = z.pause_bis.and_then(|t| t.checked_duration_since(Instant::now())).map(|d| d.as_secs());
        let l = z.letzte.as_ref().map(|(ok, t, w)| json!({"ok": ok, "text": t, "vor_s": w.elapsed().as_secs()}));
        (p, l)
    });
    json!({
        "gesetzt": d.is_some(),
        "sprache": d.as_ref().map(|d| d.sprache.clone()).filter(|s| sprache_ok(s)).unwrap_or_else(|| "multi".into()),
        "pause_s": pause_s,
        "letzte": letzte,
    })
}

/// `GET /api/nvidia` – nie den Schlüssel, nur ob einer da ist
pub async fn status(State(app): State<App>) -> Json<Value> {
    Json(status_json(&app))
}

#[derive(Deserialize)]
pub struct Eingabe {
    #[serde(default)]
    key: Option<String>,
    #[serde(default)]
    sprache: Option<String>,
}

fn fehler(code: StatusCode, text: &str) -> axum::response::Response {
    (code, Json(json!({"error": text}))).into_response()
}

/// `POST /api/nvidia` – Schlüssel/Sprache setzen. Vorher Probe mit 1 s Stille: nur gespeichert, wenn NVIDIA antwortet.
pub async fn setzen(State(app): State<App>, Json(e): Json<Eingabe>) -> axum::response::Response {
    let alt = laden(&app);
    let key = match e.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        Some(k) if key_ok(k) => k.to_string(),
        Some(_) => return fehler(StatusCode::BAD_REQUEST, "Schlüssel sieht nicht richtig aus (nvapi-…)"),
        None => match &alt {
            Some(d) => d.key.clone(),
            None => return fehler(StatusCode::BAD_REQUEST, "Schlüssel fehlt"),
        },
    };
    let sprache = e.sprache.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| "multi".into());
    if !sprache_ok(&sprache) {
        return fehler(StatusCode::BAD_REQUEST, "Sprache: „multi“ oder ein Code wie „de“");
    }
    let d = Datei { key, sprache };
    let dir = app.cfg.work_dir().join(format!("nvidia-probe-{}", std::process::id()));
    let _ = tokio::fs::create_dir_all(&dir).await;
    let wav = dir.join("stille.wav");
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono", "-t", "1", "-c:a", "pcm_s16le"]).arg(&wav);
    let probe = match crate::tiktok::run_cmd(cmd, "ffmpeg (Probe)", 30).await {
        Ok(()) => lauf(&app, &d, &wav, &dir.join("probe.srt")).await,
        Err(e) => Err(e),
    };
    let _ = tokio::fs::remove_dir_all(&dir).await;
    // Stille kann Whisper zu einem erfundenen Wort ohne Zeiten verleiten – die Verbindung steht trotzdem,
    // die Wortzeiten zeigen sich beim ersten echten Clip (Meldung „zuletzt: …“)
    let ohne_zeiten = matches!(&probe, Err(e) if e.to_string().contains("Wortzeiten"));
    let probe = if ohne_zeiten { Ok(String::new()) } else { probe };
    if let Err(e) = probe {
        melden(false, format!("Probe fehlgeschlagen: {e}"));
        return fehler(StatusCode::BAD_GATEWAY, &format!("NVIDIA-Probe fehlgeschlagen: {e}"));
    }
    if let Err(e) = speichern(&app, &d) {
        tracing::warn!("nvidia.json nicht schreibbar: {e}");
        return fehler(StatusCode::INTERNAL_SERVER_ERROR, "konnte nicht speichern");
    }
    zustand(|z| z.pause_bis = None);
    melden(true, "verbunden – Probe ok");
    Json(status_json(&app)).into_response()
}

/// `DELETE /api/nvidia` – Schlüssel entfernen
pub async fn entfernen(State(app): State<App>) -> Json<Value> {
    let _ = std::fs::remove_file(pfad(&app));
    zustand(|z| *z = Zustand::default());
    Json(status_json(&app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pruefungen() {
        assert!(key_ok("nvapi-AbC_123-xyzxyzxyzxyz"));
        assert!(!key_ok("nvapi-kurz"));
        assert!(!key_ok("nvapi-AbC 123-xyzxyzxyzxyz"));
        assert!(!key_ok("nvapi-AbC;rm -rf-xyzxyzxyz"));
        for s in ["multi", "de", "de-DE", "en-US"] {
            assert!(sprache_ok(s), "{s}");
        }
        for s in ["", "deutsch", "de_DE", "DE", "de-de", "m;lti"] {
            assert!(!sprache_ok(s), "{s}");
        }
    }
}
