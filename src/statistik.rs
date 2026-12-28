//! Statistik: Aufrufe je Video auf TikTok und YouTube und Hinweise der Plattformen (gesperrt, Urheberrecht …).
//! Die Zahlen liest das jeweilige Browser-Skript (`stats`, nur lesen, gleiche Sitzung und gleiches VPN wie der Upload)
//! aus dem Studio; hier werden sie geprüft und in `/data/statistik.json` gemerkt. Alles vom Skript ist fremder Text:
//! IDs nur aus festen Zeichen, Texte gesäubert und gekürzt, Links baut nur der Code. Kein Captcha-Lösen, keine
//! Wiederholungen: ein Fehler wird gemerkt und erst beim nächsten Lauf neu versucht.

use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::twitch::now_unix;
use crate::App;

/// so oft wird neu gelesen (selten – jeder Lauf ist ein Besuch im Studio)
const ALT_S: u64 = 6 * 3600;
const VIDEOS_MAX: usize = 60;
const TAGE_MAX: usize = 30;
const TEXT_MAX: usize = 120;

static DATEI: std::sync::Mutex<()> = std::sync::Mutex::new(());
static WECKER: tokio::sync::Notify = tokio::sync::Notify::const_new();
static LAEUFT: AtomicBool = AtomicBool::new(false);
static SOFORT: AtomicBool = AtomicBool::new(false);

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
pub struct Video {
    pub id: String,
    pub text: String,
    /// Zeit des Posts (0 = unbekannt)
    #[serde(default)]
    pub at: u64,
    pub views: u64,
    #[serde(default)]
    pub likes: u64,
    #[serde(default)]
    pub kommentare: u64,
    /// Hinweis der Plattform (leer = keiner)
    #[serde(default)]
    pub hinweis: String,
    /// Link, nur vom Code gebaut (leer = keiner)
    #[serde(default)]
    pub url: String,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Seite {
    /// letzter Versuch
    #[serde(default)]
    pub at: u64,
    /// letzter gelungener Lauf
    #[serde(default)]
    pub stand: u64,
    #[serde(default)]
    pub fehler: String,
    /// Hinweis zum ganzen Konto/Kanal (leer = keiner gefunden)
    #[serde(default)]
    pub konto: String,
    #[serde(default)]
    pub videos: Vec<Video>,
}

/// Summe der Aufrufe an einem Tag (für „seit gestern“)
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Tag {
    pub tag: u64,
    #[serde(default)]
    pub tiktok: Option<u64>,
    #[serde(default)]
    pub youtube: Option<u64>,
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Stat {
    #[serde(default)]
    pub tiktok: Seite,
    #[serde(default)]
    pub youtube: Seite,
    #[serde(default)]
    pub tage: Vec<Tag>,
}

fn datei(app: &App) -> std::path::PathBuf {
    app.cfg.data_dir.join("statistik.json")
}

fn load(app: &App) -> Stat {
    std::fs::read_to_string(datei(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn aendern(app: &App, f: impl FnOnce(&mut Stat)) {
    let _g = DATEI.lock().unwrap();
    let mut s = load(app);
    f(&mut s);
    if let Err(e) = crate::tiktok_web::write_private(&datei(app), serde_json::to_string(&s).unwrap().as_bytes()) {
        tracing::warn!("Statistik nicht gespeichert: {e}");
    }
}

/// fremder Text → eine Zeile ohne Steuerzeichen, gekürzt
fn sauber(s: &str) -> String {
    let s: String = s.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !c.is_control()).collect();
    s.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(TEXT_MAX).collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Wo {
    TikTok,
    YouTube,
}

/// Antwort des Skripts prüfen: nur Einträge mit gültiger ID, Zahlen als Zahlen, Texte gesäubert
fn lesen(v: &Value, wo: Wo) -> Vec<Video> {
    let user = v["user"].as_str().unwrap_or("");
    let user_ok = (2..=30).contains(&user.len()) && user.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    let mut out: Vec<Video> = Vec::new();
    for e in v["videos"].as_array().into_iter().flatten() {
        let id = e["id"].as_str().unwrap_or("");
        let id_ok = match wo {
            Wo::TikTok => (15..=22).contains(&id.len()) && id.chars().all(|c| c.is_ascii_digit()),
            Wo::YouTube => (6..=20).contains(&id.len()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
        };
        if !id_ok || out.iter().any(|x| x.id == id) {
            continue;
        }
        let zahl = |k: &str| e[k].as_u64().unwrap_or(0);
        let url = match wo {
            Wo::TikTok if user_ok => format!("https://www.tiktok.com/@{user}/video/{id}"),
            Wo::TikTok => String::new(),
            Wo::YouTube => format!("https://youtu.be/{id}"),
        };
        out.push(Video {
            id: id.to_string(),
            text: sauber(e["text"].as_str().unwrap_or("")),
            at: zahl("at"),
            views: zahl("views"),
            likes: zahl("likes"),
            kommentare: zahl("kommentare"),
            hinweis: sauber(e["hinweis"].as_str().unwrap_or("")),
            url,
        });
        if out.len() >= VIDEOS_MAX {
            break;
        }
    }
    out
}

fn summe(s: &Seite) -> u64 {
    s.videos.iter().map(|v| v.views).sum()
}

/// eine Plattform lesen und merken
async fn holen(app: &App, wo: Wo) {
    let res = match wo {
        Wo::TikTok => crate::tiktok_web::stats(app).await,
        Wo::YouTube => crate::youtube_web::stats(app).await,
    };
    let now = now_unix();
    let name = if wo == Wo::TikTok { "TikTok" } else { "YouTube" };
    let neu = match res {
        Ok(v) => {
            let videos = lesen(&v, wo);
            tracing::info!("Statistik {name}: {} Videos gelesen", videos.len());
            Ok((videos, sauber(v["konto"].as_str().unwrap_or(""))))
        }
        Err(e) => {
            tracing::warn!("Statistik {name}: {e}");
            Err(sauber(&e.to_string()))
        }
    };
    aendern(app, |s| {
        let seite = if wo == Wo::TikTok { &mut s.tiktok } else { &mut s.youtube };
        seite.at = now;
        match neu {
            Ok((videos, konto)) => {
                seite.stand = now;
                seite.konto = konto;
                // nichts gefunden: alte Zahlen behalten und es sagen (Seite umgebaut oder wirklich leer)
                if videos.is_empty() && !seite.videos.is_empty() {
                    seite.fehler = "keine Videos gefunden – alte Zahlen bleiben stehen".into();
                } else {
                    seite.fehler.clear();
                    seite.videos = videos;
                }
            }
            Err(e) => seite.fehler = if e.is_empty() { "Lesen fehlgeschlagen".into() } else { e },
        }
        if seite.fehler.is_empty() {
            let (tag, sum) = (now / 86400, summe(seite));
            if s.tage.last().is_none_or(|t| t.tag != tag) {
                s.tage.push(Tag { tag, ..Default::default() });
            }
            let t = s.tage.last_mut().unwrap();
            if wo == Wo::TikTok {
                t.tiktok = Some(sum);
            } else {
                t.youtube = Some(sum);
            }
            let zu_viel = s.tage.len().saturating_sub(TAGE_MAX);
            s.tage.drain(..zu_viel);
        }
    });
}

pub async fn run_worker(app: App) {
    tokio::time::sleep(Duration::from_secs(120)).await;
    loop {
        let sofort = SOFORT.swap(false, Ordering::Relaxed);
        let (s, now) = (load(&app), now_unix());
        let tt = crate::tiktok_web::connected(&app) && (sofort || s.tiktok.at + ALT_S < now);
        let yt = crate::youtube_web::load(&app).verbunden && (sofort || s.youtube.at + ALT_S < now);
        if tt || yt {
            LAEUFT.store(true, Ordering::Relaxed);
            if tt {
                holen(&app, Wo::TikTok).await;
            }
            if yt {
                holen(&app, Wo::YouTube).await;
            }
            LAEUFT.store(false, Ordering::Relaxed);
        }
        let _ = tokio::time::timeout(Duration::from_secs(600), WECKER.notified()).await;
    }
}

// ---------- API ----------

/// GET /api/statistik
pub async fn status(State(app): State<App>) -> Json<Value> {
    let s = load(&app);
    Json(json!({
        "laeuft": LAEUFT.load(Ordering::Relaxed),
        "tiktok": s.tiktok, "youtube": s.youtube, "tage": s.tage,
        "verbunden": {"tiktok": crate::tiktok_web::connected(&app), "youtube": crate::youtube_web::load(&app).verbunden},
    }))
}

/// POST /api/statistik – jetzt neu lesen
pub async fn neu(State(_app): State<App>) -> Json<Value> {
    SOFORT.store(true, Ordering::Relaxed);
    WECKER.notify_one();
    Json(json!({"ok": true}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nur_gepruefte_werte() {
        let v = json!({"user": "clip.konto", "videos": [
            {"id": "7450000000000000001", "text": "Er  fällt\n um \u{7}", "at": 1798400000u64, "views": 1234, "likes": 5, "kommentare": 2, "hinweis": "takeDown"},
            {"id": "7450000000000000001", "text": "doppelt", "views": 1},
            {"id": "../etc", "text": "x", "views": 9},
            {"id": "7450000000000000002", "text": 5, "views": "viele", "url": "https://boese.example"},
        ]});
        let l = lesen(&v, Wo::TikTok);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].text, "Er fällt um");
        assert_eq!(l[0].url, "https://www.tiktok.com/@clip.konto/video/7450000000000000001");
        assert_eq!((l[0].views, l[0].hinweis.as_str()), (1234, "takeDown"));
        assert_eq!((l[1].views, l[1].text.as_str(), l[1].url.as_str()), (0, "", "https://www.tiktok.com/@clip.konto/video/7450000000000000002"));
        // Kontoname mit fremden Zeichen → kein Link
        let v = json!({"user": "a/b", "videos": [{"id": "7450000000000000001", "views": 3}]});
        assert_eq!(lesen(&v, Wo::TikTok)[0].url, "");
        // YouTube: andere IDs, Link immer aus der ID
        let v = json!({"videos": [{"id": "abcDEF-1234", "views": 7}, {"id": "a b", "views": 1}, {"id": "x\"y<z>123", "views": 1}]});
        let l = lesen(&v, Wo::YouTube);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].url, "https://youtu.be/abcDEF-1234");
        assert!(lesen(&json!({"videos": "nix"}), Wo::YouTube).is_empty());
        assert_eq!(sauber(&"x".repeat(500)).chars().count(), TEXT_MAX);
    }
}
