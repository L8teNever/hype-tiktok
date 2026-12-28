//! Thumbnail/Cover im gemalten Marker-Look (`scripts/marker/marker_stil.py` aus dem Paket des Nutzers, Aufruf `COVER_CMD`).
//! Sonnet liefert nur Text, Stimmung, Stelle und Zeit (`bild.cover`, geprüft in `bild::parse`); gemalt wird immer mit
//! dem Skript – den Stil nie mit Schrift/drawtext nachbauen. Fehler → kein Cover, nie Abbruch.

use std::path::{Path, PathBuf};

use axum::extract::{Path as UrlPath, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::bild::Cover;
use crate::App;

/// malen kostet CPU → nur eins gleichzeitig
static MALEN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// fertiges Cover eines Clips (`work/vorschau/<id>.cover.jpg`)
pub fn datei(app: &App, clip_id: &str) -> PathBuf {
    crate::bild::preview_dir(app).join(format!("{}.cover.jpg", crate::tiktok::safe_id(clip_id)))
}

/// Kanalname ist fremder Text → nur a–z/0–9/_, höchstens 25 Zeichen
fn name_sauber(kanal: &str) -> String {
    kanal.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(25).collect()
}

/// andere Zahl = anders gemalt; je Clip fest, damit Vorschau und Upload gleich aussehen
fn seed(clip_id: &str) -> u32 {
    clip_id.bytes().fold(7u32, |a, b| (a.wrapping_mul(31).wrapping_add(b as u32)) % 9000) + 1
}

/// Argumente für das Skript: jeder Wert als `--name=wert` (ein Wert mit „-“ vorn kann so keine Option werden)
fn args(bild: &Path, ziel: &Path, kanal: &str, c: &Cover, tuerkis: bool, seed: u32) -> Vec<std::ffi::OsString> {
    let mut a: Vec<std::ffi::OsString> = Vec::new();
    let mut pfad = |name: &str, p: &Path| {
        let mut s = std::ffi::OsString::from(name);
        s.push(p);
        a.push(s);
    };
    pfad("--bild=", bild);
    pfad("--out=", ziel);
    a.push(format!("--text={}", c.text).into());
    a.push(format!("--fokus={:.2}", c.x.clamp(0.0, 1.0)).into());
    a.push(format!("--figur={}", if tuerkis { "tuerkis" } else { "rot" }).into());
    a.push(format!("--laune={}", c.laune).into());
    a.push(format!("--seed={seed}").into());
    let name = name_sauber(kanal);
    if !name.is_empty() {
        a.push(format!("--streamer={name}").into());
    }
    a
}

/// Cover aus einem Bild malen → `datei(clip)`; false = keins
async fn malen(app: &App, clip_id: &str, kanal: &str, bild: &Path, c: &Cover) -> bool {
    let mut teile = app.cfg.cover_cmd.split_whitespace();
    let Some(prog) = teile.next() else { return false };
    if c.text.is_empty() {
        return false;
    }
    let ziel = datei(app, clip_id);
    let tmp = ziel.with_extension("neu.jpg");
    let tuerkis = app.state.lock().unwrap().settings.untertitel_stil == "marker_tuerkis";
    let mut cmd = tokio::process::Command::new(prog);
    cmd.args(teile).args(args(bild, &tmp, kanal, c, tuerkis, seed(clip_id)));
    let res = {
        let _platz = MALEN.lock().await;
        crate::tiktok::run_cmd(cmd, "Cover", 90).await
    };
    match res {
        Ok(()) if tokio::fs::metadata(&tmp).await.map(|m| m.len() > 0).unwrap_or(false) => tokio::fs::rename(&tmp, &ziel).await.is_ok(),
        Ok(()) => false,
        Err(e) => {
            tracing::warn!("Cover für {clip_id} nicht möglich: {e}");
            let _ = tokio::fs::remove_file(&tmp).await;
            false
        }
    }
}

/// Stelle im Video fürs Cover: Sonnets Zeit, wenn sie in der Quelle liegt, sonst die Mitte
fn stelle(zeit_s: Option<f64>, dauer: f64) -> f64 {
    match zeit_s {
        Some(t) if t.is_finite() && t >= 0.0 && t < dauer - 0.3 => t,
        _ => (dauer * 0.5).max(0.0),
    }
}

/// Cover aus der Quelle, die gerade gerendert wird (Zeiten des `bild` gelten für sie). Ohne `bild.cover` passiert nichts.
/// Rückgabe: die frisch gemalte Datei (nie eine alte), sonst None.
pub async fn aus_video(app: &App, clip: &crate::twitch::Clip, src: &Path, bild: &crate::bild::Bild) -> Option<PathBuf> {
    let c = bild.cover.as_ref()?;
    let dir = crate::bild::preview_dir(app);
    if tokio::fs::create_dir_all(&dir).await.is_err() {
        return None;
    }
    let dauer = crate::video::probe_duration(src).await.unwrap_or(0.0);
    let jpg = datei(app, &clip.id).with_extension("bild.jpg");
    if let Err(e) = crate::video::still(app, src, &jpg, stelle(c.zeit_s, dauer)).await {
        tracing::warn!("Cover für {}: kein Standbild: {e}", clip.id);
        return None;
    }
    let t = stelle(c.zeit_s, dauer);
    let ok = match abgedeckt(app, &jpg, &bild.bei(t).zensur).await {
        Some(b) => {
            let ok = malen(app, &clip.id, &clip.broadcaster_name, &b, c).await;
            if b != jpg {
                let _ = tokio::fs::remove_file(&b).await;
            }
            ok
        }
        None => false,
    };
    let _ = tokio::fs::remove_file(&jpg).await;
    ok.then(|| datei(app, &clip.id))
}

/// Standbild fürs Thumbnail mit abgedeckten Bereichen: ohne Bereiche das Bild selbst, mit Bereichen eine neue Datei daneben;
/// None = Abdecken misslang → lieber kein Thumbnail als ein unzensiertes
async fn abgedeckt(app: &App, jpg: &Path, zs: &[crate::bild::Zensur]) -> Option<PathBuf> {
    if zs.is_empty() {
        return Some(jpg.to_path_buf());
    }
    let nach = jpg.with_extension("z.jpg");
    crate::bild::standbild_abdecken(app, jpg, &nach, zs).await.then_some(nach)
}

/// GET /api/hits/{id}/cover → das Cover als JPEG; gibt es noch keins, wird es aus dem Standbild der Clip-Mitte gemalt
pub async fn get(State(app): State<App>, UrlPath(id): UrlPath<String>) -> Response {
    let sid = crate::tiktok::safe_id(&id);
    if sid.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ziel = datei(&app, &sid);
    if !ziel.is_file() {
        let hit = {
            let st = app.state.lock().unwrap();
            st.hits.iter().find(|h| h.clip.id == id).map(|h| {
                let b = h.stage2.as_ref().and_then(|v| v.bild.as_ref());
                (h.clip.broadcaster_name.clone(), b.and_then(|b| b.cover.clone()), b.map(|b| b.zensur_immer()).unwrap_or_default())
            })
        };
        let Some((kanal, Some(c), zs)) = hit else { return (StatusCode::NOT_FOUND, "Kein Thumbnail").into_response() };
        let still = crate::bild::preview_dir(&app).join(format!("{sid}.src.jpg"));
        let bild = if still.is_file() { abgedeckt(&app, &still, &zs).await } else { None };
        let ok = match &bild {
            Some(b) => malen(&app, &id, &kanal, b, &c).await,
            None => false,
        };
        if let Some(b) = bild.filter(|b| *b != still) {
            let _ = tokio::fs::remove_file(&b).await;
        }
        if !ok {
            return (StatusCode::NOT_FOUND, "Kein Thumbnail").into_response();
        }
    }
    match tokio::fs::read(&ziel).await {
        Ok(b) => ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, no-cache")], b).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn werte_nur_als_wert() {
        let c = Cover { text: "-x WAS WAR DAS".into(), laune: "schock".into(), x: 7.0, zeit_s: None };
        let a = args(Path::new("/w/a.jpg"), Path::new("/w/b.jpg"), "--out=/etc/x;rm KAI_zockt", &c, true, 5);
        let a: Vec<String> = a.iter().map(|s| s.to_string_lossy().to_string()).collect();
        assert_eq!(a, ["--bild=/w/a.jpg", "--out=/w/b.jpg", "--text=-x WAS WAR DAS", "--fokus=1.00", "--figur=tuerkis", "--laune=schock", "--seed=5", "--streamer=outetcxrmKAI_zockt"]);
        // leerer Kanalname → kein Name im Bild
        assert_eq!(args(Path::new("a"), Path::new("b"), "!!!", &c, false, 1).len(), 7);
    }

    #[test]
    fn stelle_im_video() {
        assert_eq!(stelle(Some(4.0), 20.0), 4.0);
        assert_eq!(stelle(Some(25.0), 20.0), 10.0);
        assert_eq!(stelle(Some(-1.0), 20.0), 10.0);
        assert_eq!(stelle(None, 20.0), 10.0);
        assert_eq!(stelle(Some(f64::NAN), 0.0), 0.0);
        assert!((1..=9000).contains(&seed("AbcDef-123")));
    }
}
