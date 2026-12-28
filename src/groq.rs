//! Untertitel über Groqs gehostetes Whisper large-v3 (console.groq.com, kostenloser Zugang mit API-Schlüssel).
//! OpenAI-artige HTTP-Schnittstelle (`/audio/transcriptions`, Antwort `verbose_json` mit Wortzeiten) – kein Skript nötig.
//! Schlüssel in `/data/groq.json` (0600), geht nur als Bearer an Groq, wird nie geloggt oder zurückgegeben.
//! Keine Wortzeiten, Anfragelimit, Fehler → `false` → NVIDIA bzw. PC-Helfer bzw. keine Untertitel, nie Abbruch.

use crate::App;
use axum::{extract::State, http::StatusCode, response::IntoResponse, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Höchstdauer einer Anfrage
const ZEIT_S: u64 = 120;
/// nach einem Anfragelimit so lange nicht mehr fragen (wenn Groq keine Wartezeit nennt)
const PAUSE_S: u64 = 600;
/// genannte Wartezeit nur in diesem Rahmen glauben
const PAUSE_MIN_S: u64 = 30;
const PAUSE_MAX_S: u64 = 3600;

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
    app.cfg.data_dir.join("groq.json")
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

/// Schlüssel sehen aus wie `gsk_…`: nur Buchstaben, Ziffern, - und _
fn key_ok(k: &str) -> bool {
    (20..=200).contains(&k.len()) && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// „multi“ (automatisch) oder ein Sprachcode wie „de“
fn sprache_ok(s: &str) -> bool {
    s == "multi" || (s.len() == 2 && s.chars().all(|c| c.is_ascii_lowercase()))
}

/// Schlüssel eingetragen (egal ob gerade Pause) – dann ist Groq der einzige gehostete Weg
pub fn eingerichtet(app: &App) -> bool {
    laden(app).is_some()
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
    match lauf(app, &d, wav, ziel, false).await {
        Ok(n) => {
            tracing::info!("Groq: {n} Wörter");
            melden(true, format!("zuletzt: {n} Wörter mit Zeiten erkannt"));
            true
        }
        Err(e) => {
            tracing::warn!("Groq-Untertitel nicht möglich: {e}");
            melden(false, e.to_string());
            false
        }
    }
}

/// `probe`: nur die Verbindung zählt (Stille hat keine Wörter)
async fn lauf(app: &App, d: &Datei, wav: &Path, ziel: &Path, probe: bool) -> anyhow::Result<usize> {
    // FLAC statt WAV: 180 s Ton bleiben so weit unter Groqs Dateigrenze
    let flac = ziel.with_extension("gq.flac");
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-i"]).arg(wav).args(["-ac", "1", "-ar", "16000", "-c:a", "flac"]).arg(&flac);
    crate::tiktok::run_cmd(cmd, "ffmpeg (FLAC)", 60).await?;
    let ton = tokio::fs::read(&flac).await;
    let _ = tokio::fs::remove_file(&flac).await;
    let antwort = anfrage(app, d, ton?).await?;
    let (woerter, text_da) = woerter_aus(&antwort);
    if !probe && text_da && woerter.is_empty() {
        anyhow::bail!("Groq liefert keine Wortzeiten");
    }
    tokio::fs::write(ziel, srt(&woerter)).await?;
    Ok(woerter.len())
}

/// Ein Formularfeld (multipart/form-data) – Namen und Werte kommen nur aus dem Code bzw. sind geprüft
fn feld(body: &mut Vec<u8>, grenze: &str, name: &str, wert: &str) {
    body.extend_from_slice(format!("--{grenze}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{wert}\r\n").as_bytes());
}

async fn anfrage(app: &App, d: &Datei, ton: Vec<u8>) -> anyhow::Result<Value> {
    // Trennzeile, die im Ton praktisch nie vorkommt (Hash aus Zeit, Prozess und Tonlänge)
    let grenze = {
        use sha2::{Digest, Sha256};
        let jetzt = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let h = Sha256::digest(format!("{jetzt}-{}-{}", std::process::id(), ton.len()));
        format!("hype-{}", &hex::encode(h)[..32])
    };
    let mut body = Vec::with_capacity(ton.len() + 1024);
    feld(&mut body, &grenze, "model", &app.cfg.groq_model);
    feld(&mut body, &grenze, "response_format", "verbose_json");
    feld(&mut body, &grenze, "timestamp_granularities[]", "word");
    feld(&mut body, &grenze, "temperature", "0");
    if d.sprache != "multi" && sprache_ok(&d.sprache) {
        feld(&mut body, &grenze, "language", &d.sprache);
    }
    body.extend_from_slice(
        format!("--{grenze}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"ton.flac\"\r\nContent-Type: audio/flac\r\n\r\n").as_bytes(),
    );
    body.extend_from_slice(&ton);
    body.extend_from_slice(format!("\r\n--{grenze}--\r\n").as_bytes());

    let http = reqwest::Client::builder().timeout(Duration::from_secs(ZEIT_S)).user_agent("hype-tiktok").build()?;
    let res = http
        .post(format!("{}/audio/transcriptions", app.cfg.groq_api.trim_end_matches('/')))
        .bearer_auth(&d.key)
        .header("content-type", format!("multipart/form-data; boundary={grenze}"))
        .body(body)
        .send()
        .await
        // reqwest-Fehler ohne Adresse/Details weitergeben
        .map_err(|e| anyhow::anyhow!(if e.is_timeout() { "Zeitlimit überschritten" } else { "Groq nicht erreichbar" }))?;
    let code = res.status();
    if code.as_u16() == 429 {
        let warten = res
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<f64>().ok())
            .map(|s| (s.ceil() as u64).clamp(PAUSE_MIN_S, PAUSE_MAX_S))
            .unwrap_or(PAUSE_S);
        zustand(|z| z.pause_bis = Some(Instant::now() + Duration::from_secs(warten)));
        anyhow::bail!("Anfragelimit erreicht – {} min Pause", warten.div_ceil(60));
    }
    if code.as_u16() == 401 || code.as_u16() == 403 {
        anyhow::bail!("Schlüssel wird nicht angenommen ({})", code.as_u16());
    }
    if !code.is_success() {
        // Groqs Fehlertext ist fremder Text: nur harmlose Zeichen, gekürzt, ohne Schlüssel
        let v: Value = res.json().await.unwrap_or(Value::Null);
        let text: String = v["error"]["message"]
            .as_str()
            .unwrap_or("")
            .replace(&d.key, "…")
            .chars()
            .filter(|c| c.is_alphanumeric() || " .,:-_()".contains(*c))
            .take(100)
            .collect();
        anyhow::bail!("Groq-Fehler {} {}", code.as_u16(), text.trim());
    }
    res.json().await.map_err(|_| anyhow::anyhow!("Groq-Antwort nicht lesbar"))
}

/// Wörter mit Zeiten (Millisekunden) aus der Antwort; zweiter Wert: es gab überhaupt Text
fn woerter_aus(v: &Value) -> (Vec<(u64, u64, String)>, bool) {
    let text_da = v["text"].as_str().is_some_and(|t| !t.trim().is_empty());
    let mut woerter = Vec::new();
    for w in v["words"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let (Some(a), Some(b)) = (w["start"].as_f64(), w["end"].as_f64()) else { continue };
        let wort = w["word"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ");
        if wort.is_empty() || !a.is_finite() || !b.is_finite() || a < 0.0 || b < a || b > 36000.0 {
            continue;
        }
        woerter.push(((a * 1000.0).round() as u64, (b * 1000.0).round() as u64, wort));
    }
    woerter.sort_by_key(|w| w.0);
    (woerter, text_da)
}

fn srt_zeit(ms: u64) -> String {
    format!("{:02}:{:02}:{:02},{:03}", ms / 3_600_000, ms / 60_000 % 60, ms / 1000 % 60, ms % 1000)
}

/// Ein Wort je Block – gleiches Format wie whisper.cpp mit `-ml 1 -sow` (gesäubert wird später in `untertitel`)
fn srt(woerter: &[(u64, u64, String)]) -> String {
    let mut s = String::new();
    for (i, (a, b, wort)) in woerter.iter().enumerate() {
        s.push_str(&format!("{}\n{} --> {}\n{}\n\n", i + 1, srt_zeit(*a), srt_zeit(*b), wort));
    }
    s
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

/// `GET /api/groq` – nie den Schlüssel, nur ob einer da ist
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

/// `POST /api/groq` – Schlüssel/Sprache setzen. Vorher Probe mit 1 s Stille: nur gespeichert, wenn Groq antwortet.
pub async fn setzen(State(app): State<App>, Json(e): Json<Eingabe>) -> axum::response::Response {
    let alt = laden(&app);
    let key = match e.key.as_deref().map(str::trim).filter(|k| !k.is_empty()) {
        Some(k) if key_ok(k) => k.to_string(),
        Some(_) => return fehler(StatusCode::BAD_REQUEST, "Schlüssel sieht nicht richtig aus (gsk_…)"),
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
    let dir = app.cfg.work_dir().join(format!("groq-probe-{}", std::process::id()));
    let _ = tokio::fs::create_dir_all(&dir).await;
    let wav = dir.join("stille.wav");
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-f", "lavfi", "-i", "anullsrc=r=16000:cl=mono", "-t", "1", "-c:a", "pcm_s16le"]).arg(&wav);
    let probe = match crate::tiktok::run_cmd(cmd, "ffmpeg (Probe)", 30).await {
        Ok(()) => lauf(&app, &d, &wav, &dir.join("probe.srt"), true).await,
        Err(e) => Err(e),
    };
    let _ = tokio::fs::remove_dir_all(&dir).await;
    if let Err(e) = probe {
        melden(false, format!("Probe fehlgeschlagen: {e}"));
        return fehler(StatusCode::BAD_GATEWAY, &format!("Groq-Probe fehlgeschlagen: {e}"));
    }
    if let Err(e) = speichern(&app, &d) {
        tracing::warn!("groq.json nicht schreibbar: {e}");
        return fehler(StatusCode::INTERNAL_SERVER_ERROR, "konnte nicht speichern");
    }
    zustand(|z| z.pause_bis = None);
    melden(true, "verbunden – Probe ok");
    Json(status_json(&app)).into_response()
}

/// `DELETE /api/groq` – Schlüssel entfernen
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
        assert!(key_ok("gsk_AbC123xyzxyzxyzxyzxyz"));
        assert!(!key_ok("gsk_kurz"));
        assert!(!key_ok("gsk_AbC 123xyzxyzxyzxyzxyz"));
        assert!(!key_ok("gsk_AbC\r\nX-Böse: 1xyzxyzxyz"));
        for s in ["multi", "de", "en"] {
            assert!(sprache_ok(s), "{s}");
        }
        for s in ["", "deutsch", "de-DE", "DE", "m;lti", "d\"e"] {
            assert!(!sprache_ok(s), "{s}");
        }
    }

    #[test]
    fn antwort_zu_srt() {
        let v = json!({"text": " Das fuck Alter.", "words": [
            {"word": "fuck", "start": 1.0, "end": 1.5},
            {"word": " Das", "start": 0.2, "end": 0.8},
            {"word": "Alter.\n2", "start": 1.6, "end": 2.2},
            {"word": "", "start": 3.0, "end": 3.1},
            {"word": "rückwärts", "start": 5.0, "end": 4.0},
            {"word": "ohne", "start": "x"},
        ]});
        let (w, text_da) = woerter_aus(&v);
        assert!(text_da);
        assert_eq!(w.len(), 3);
        assert_eq!(srt(&w), "1\n00:00:00,200 --> 00:00:00,800\nDas\n\n2\n00:00:01,000 --> 00:00:01,500\nfuck\n\n3\n00:00:01,600 --> 00:00:02,200\nAlter. 2\n\n");
        // nur Text, keine Wörter → Aufrufer meldet „keine Wortzeiten“
        let (w, text_da) = woerter_aus(&json!({"text": "Hallo"}));
        assert!(w.is_empty() && text_da);
        let (w, text_da) = woerter_aus(&json!({"text": "  "}));
        assert!(w.is_empty() && !text_da);
    }
}
