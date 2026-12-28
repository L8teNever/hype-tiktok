//! YouTube Shorts über den Browser (inoffiziell, wie `tiktok_web`): eigener Clip-Kanal, Login per Cookie-Export,
//! Upload über YouTube Studio. Jedes auf TikTok gepostete Video wandert als Kopie in eine eigene Schlange
//! (`work/youtube/<id>.mp4` + `.json`), ein eigener Worker lädt sie nacheinander hoch – TikTok wartet nie darauf.
//! Die Browser-Steuerung ist `scripts/youtube-web.mjs` (Playwright); hier nur Aufruf, Zustand und API.

use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::tiktok_web::{write_private, ScriptError};
use crate::twitch::now_unix;
use crate::App;

/// höchste einstellbare Grenze pro Tag (YouTube sperrt Kanäle bei zu vielen Uploads selbst)
pub const MAX_PER_DAY: u32 = 100;
/// so viele Videos dürfen höchstens auf den Upload warten (mehr → das neue fällt weg)
const MAX_SCHLANGE: usize = 20;
/// Versuche je Video, danach wird es verworfen (keine Wiederholungsschleifen)
const MAX_VERSUCHE: u32 = 2;
/// wartende Videos, die älter sind, werden gelöscht
const MAX_ALTER_S: u64 = 24 * 3600;
/// Pause nach „Tageslimit erreicht“ von YouTube
const LIMIT_PAUSE_S: u64 = 6 * 3600;

/// nur ein YouTube-Browser gleichzeitig
static LAUF: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
/// schützt Lesen-Ändern-Schreiben der Zustandsdatei
static DATEI: std::sync::Mutex<()> = std::sync::Mutex::new(());
static WECKER: tokio::sync::Notify = tokio::sync::Notify::const_new();
static PAUSE_BIS: AtomicU64 = AtomicU64::new(0);
/// Knopf „Zu YouTube“: Videos, die dafür gerade gerendert werden oder daran gescheitert sind – id → (status, detail)
static HAND: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<String, (String, String)>>> = std::sync::LazyLock::new(Default::default);
/// „Trennen“ bricht einen laufenden Upload ab (sonst hinge der Knopf bis zu 25 Min. an `LAUF`)
static ABBRUCH: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Räumt die Prozessgruppe des Skripts ab (xvfb-run → node → Browser), wenn es nicht von selbst zu Ende ging:
/// `kill_on_drop` träfe nur xvfb-run, der Browser liefe weiter. Die Nummer kommt von uns, nie von außen.
struct Gruppe(Option<u32>);
impl Drop for Gruppe {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            let _ = std::process::Command::new("sh")
                .args(["-c", &format!("kill -9 -{pid}")])
                .stderr(std::process::Stdio::null())
                .status();
        }
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Post {
    pub id: String,
    pub at: u64,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub privat: bool,
}

fn ja() -> bool {
    true
}
fn zehn() -> u32 {
    10
}

#[derive(Serialize, Deserialize, Clone)]
pub struct YtState {
    #[serde(default)]
    pub verbunden: bool,
    /// Kanal-ID des Clip-Kanals (falls ermittelbar)
    #[serde(default)]
    pub user: String,
    #[serde(default)]
    pub at: u64,
    /// jedes gepostete TikTok auch als Short hochladen
    #[serde(default = "ja")]
    pub auto: bool,
    #[serde(default)]
    pub privat: bool,
    #[serde(default = "zehn")]
    pub max_day: u32,
    /// hochgeladene Shorts der letzten 7 Tage
    #[serde(default)]
    pub posts: Vec<Post>,
    /// letzter Fehler (leer nach einem Erfolg)
    #[serde(default)]
    pub fehler: String,
}

impl Default for YtState {
    fn default() -> Self {
        Self { verbunden: false, user: String::new(), at: 0, auto: true, privat: false, max_day: 10, posts: Vec::new(), fehler: String::new() }
    }
}

fn state_file(app: &App) -> PathBuf {
    app.cfg.data_dir.join("youtube-web.json")
}

fn profile_dir(app: &App) -> PathBuf {
    app.cfg.data_dir.join("youtube-web-profil")
}

fn shot_file(app: &App) -> PathBuf {
    app.cfg.work_dir().join("youtube-web-letzter.png")
}

fn queue_dir(app: &App) -> PathBuf {
    app.cfg.work_dir().join("youtube")
}

pub fn load(app: &App) -> YtState {
    std::fs::read_to_string(state_file(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Zustand unter dem Datei-Lock ändern und speichern
fn aendern(app: &App, f: impl FnOnce(&mut YtState)) -> YtState {
    let _g = DATEI.lock().unwrap();
    let mut s = load(app);
    f(&mut s);
    let now = now_unix();
    s.posts.retain(|p| p.at + 7 * 24 * 3600 > now);
    if let Err(e) = write_private(&state_file(app), serde_json::to_string(&s).unwrap().as_bytes()) {
        tracing::warn!("YouTube-Zustand nicht gespeichert: {e}");
    }
    s
}

fn heute(s: &YtState) -> usize {
    let now = now_unix();
    s.posts.iter().filter(|p| p.at + 24 * 3600 > now).count()
}

/// Clip-ID als Dateiname (nur harmlose Zeichen)
fn sicher(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(120).collect()
}

/// Skript starten, letzte JSON-Zeile von stdout auswerten
async fn run_script(app: &App, args: &[&FsPath], timeout_s: u64) -> anyhow::Result<Value> {
    let mut parts = app.cfg.youtube_web_cmd.split_whitespace();
    let prog = parts.next().ok_or_else(|| anyhow::anyhow!("YOUTUBE_WEB_CMD ist leer"))?;
    // VPN eingetragen → nur durch den Tunnel, sonst abbrechen (nie direkt vom Server aus)
    let proxy = crate::vpn::ensure_up(app).await?;
    let mut cmd = tokio::process::Command::new(prog);
    match proxy {
        Some(p) => cmd.env("YT_PROXY", p),
        None => cmd.env_remove("YT_PROXY"),
    };
    cmd.args(parts).args(args.iter().map(|p| p.as_os_str()));
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    #[cfg(unix)]
    cmd.process_group(0);
    let child = cmd.spawn().map_err(|e| anyhow::anyhow!("YouTube-Browser nicht startbar: {e}"))?;
    let mut gruppe = Gruppe(if cfg!(unix) { child.id() } else { None });
    let o = tokio::time::timeout(Duration::from_secs(timeout_s), child.wait_with_output())
        .await
        .map_err(|_| anyhow::anyhow!("YouTube-Browser: Zeitlimit überschritten"))??;
    gruppe.0 = None;
    let stdout = String::from_utf8_lossy(&o.stdout);
    let last = stdout.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok().filter(|v| v.is_object()));
    match last {
        Some(v) if v["ok"].as_bool() == Some(true) => Ok(v),
        Some(v) => Err(ScriptError {
            code: v["code"].as_str().unwrap_or("fehler").into(),
            msg: v["fehler"].as_str().unwrap_or("unbekannter Fehler").chars().take(400).collect(),
        }
        .into()),
        None => {
            let err = String::from_utf8_lossy(&o.stderr);
            let tail: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).rev().take(3).collect();
            anyhow::bail!("YouTube-Browser abgestürzt: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" | "))
        }
    }
}

// ---------- Schlange ----------

#[derive(Serialize, Deserialize)]
struct Auftrag {
    id: String,
    titel: String,
    text: String,
    at: u64,
    #[serde(default)]
    versuche: u32,
    /// vom Knopf „Zu YouTube“: wird auch hochgeladen, wenn „automatisch“ aus ist
    #[serde(default)]
    hand: bool,
}

/// Titel (≤ 100 Zeichen, ohne spitze Klammern) und Beschreibung mit Hashtags
pub fn texte(clip: &crate::twitch::Clip, idee: &str) -> (String, String) {
    let (text, tags) = crate::tiktok_web::caption(clip, idee);
    let sauber = |s: &str| s.chars().filter(|c| !matches!(c, '<' | '>') && !c.is_control()).collect::<String>();
    let text = sauber(&text);
    let titel: String = if text.chars().count() <= 100 { text.clone() } else { text.chars().take(97).collect::<String>() + "…" };
    let mut hash: Vec<String> = tags.iter().map(|t| format!("#{t}")).collect();
    hash.push("#shorts".into());
    (titel, format!("{text}\n\n{}", hash.join(" ")))
}

fn auftraege(app: &App) -> Vec<Auftrag> {
    let mut v: Vec<Auftrag> = std::fs::read_dir(queue_dir(app))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
        .filter_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok())
        .collect();
    v.sort_by_key(|a: &Auftrag| a.at);
    v
}

/// Idee/Beschreibung von Sonnet zum Treffer (leer, wenn es ihn nicht mehr gibt)
fn idee(app: &App, clip_id: &str) -> String {
    let st = app.state.lock().unwrap();
    st.eintrag(clip_id).and_then(|h| h.stage2.as_ref()).map(|v| v.tiktok_idee.clone()).unwrap_or_default()
}

fn weg(app: &App, id: &str) {
    let d = queue_dir(app);
    let _ = std::fs::remove_file(d.join(format!("{id}.mp4")));
    let _ = std::fs::remove_file(d.join(format!("{id}.json")));
}

/// Nach einem TikTok-Post: fertiges Video für YouTube vormerken (Kopie, das Original räumt der TikTok-Worker weg)
pub async fn einreihen(app: &App, clip: &crate::twitch::Clip, video: &FsPath) {
    let s = load(app);
    let id = sicher(&clip.id);
    if !s.verbunden || !s.auto || id.is_empty() || s.posts.iter().any(|p| p.id == id) {
        return;
    }
    if auftraege(app).len() >= MAX_SCHLANGE {
        tracing::warn!("YouTube: Schlange voll, {id} wird ausgelassen");
        return;
    }
    let (titel, text) = texte(clip, &idee(app, &clip.id));
    let d = queue_dir(app);
    let res = async {
        tokio::fs::create_dir_all(&d).await?;
        tokio::fs::copy(video, d.join(format!("{id}.mp4"))).await?;
        let a = Auftrag { id: id.clone(), titel, text, at: now_unix(), versuche: 0, hand: false };
        tokio::fs::write(d.join(format!("{id}.json")), serde_json::to_string(&a)?).await?;
        anyhow::Ok(())
    }
    .await;
    match res {
        Ok(()) => WECKER.notify_one(),
        Err(e) => {
            tracing::warn!("YouTube: {id} nicht vorgemerkt: {e}");
            weg(app, &id);
        }
    }
}

/// Ein eigener Worker: lädt die vorgemerkten Videos nacheinander hoch
pub async fn run_worker(app: App) {
    // Reste eines abgebrochenen Renderns für den Knopf (Neustart mittendrin)
    for e in std::fs::read_dir(queue_dir(&app)).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        if n.ends_with(".src.mp4") || n.ends_with(".neu.mp4") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    loop {
        let _ = tokio::time::timeout(Duration::from_secs(60), WECKER.notified()).await;
        let now = now_unix();
        let mut liste = auftraege(&app);
        liste.retain(|a| {
            let alt = a.at + MAX_ALTER_S < now;
            if alt {
                weg(&app, &a.id);
            }
            !alt
        });
        for mut a in liste {
            let s = load(&app);
            if !s.verbunden || heute(&s) >= s.max_day.clamp(1, MAX_PER_DAY) as usize || PAUSE_BIS.load(Ordering::Relaxed) > now_unix() {
                break;
            }
            // „automatisch“ aus → nur, was per Knopf kam
            if !s.auto && !a.hand {
                continue;
            }
            let d = queue_dir(&app);
            let video = d.join(format!("{}.mp4", a.id));
            if !video.exists() {
                weg(&app, &a.id);
                continue;
            }
            match upload(&app, &video, &a.titel, &a.text, s.privat).await {
                Ok(url) => {
                    tracing::info!("YouTube: {} hochgeladen{}", a.id, if s.privat { " (privat)" } else { "" });
                    weg(&app, &a.id);
                    aendern(&app, |s| {
                        s.fehler.clear();
                        s.posts.push(Post { id: a.id.clone(), at: now_unix(), url, privat: s.privat });
                    });
                }
                Err(e) => {
                    let code = e.downcast_ref::<ScriptError>().map(|s| s.code.clone()).unwrap_or_default();
                    if code == "getrennt" {
                        // der Nutzer hat getrennt: kein Fehler, nichts weiter versuchen
                        tracing::info!("YouTube: Upload von {} abgebrochen (getrennt)", a.id);
                        break;
                    }
                    tracing::warn!("YouTube: {} fehlgeschlagen ({code}): {e:#}", a.id);
                    let msg: String = format!("{e:#}").chars().take(300).collect();
                    aendern(&app, |s| {
                        s.fehler = msg;
                        if code == "nicht_angemeldet" {
                            s.verbunden = false;
                        }
                    });
                    match code.as_str() {
                        // Sitzung weg → Videos bleiben liegen, bis neu verbunden wird (oder sie zu alt sind)
                        "nicht_angemeldet" => break,
                        "limit" => {
                            PAUSE_BIS.store(now_unix() + LIMIT_PAUSE_S, Ordering::Relaxed);
                            break;
                        }
                        _ => {
                            a.versuche += 1;
                            if a.versuche >= MAX_VERSUCHE {
                                weg(&app, &a.id);
                            } else {
                                let _ = std::fs::write(d.join(format!("{}.json", a.id)), serde_json::to_string(&a).unwrap());
                            }
                            // nach einem Fehler nicht sofort das nächste Video hinterher
                            tokio::time::sleep(Duration::from_secs(60)).await;
                        }
                    }
                }
            }
        }
    }
}

/// Video über den Browser hochladen → Link (kann leer sein)
async fn upload(app: &App, video: &FsPath, titel: &str, text: &str, privat: bool) -> anyhow::Result<String> {
    let getrennt = || anyhow::Error::from(ScriptError { code: "getrennt".into(), msg: "YouTube wurde getrennt".into() });
    let _guard = LAUF.lock().await;
    // inzwischen getrennt (Knopf während des Wartens auf `LAUF`) → gar nicht erst anfangen
    if !load(app).verbunden {
        return Err(getrennt());
    }
    let job = video.with_extension("auftrag");
    std::fs::write(&job, json!({"video": video, "titel": titel, "text": text, "privat": privat}).to_string())?;
    let (profil, bild) = (profile_dir(app), shot_file(app));
    let args = [FsPath::new("upload"), job.as_path(), profil.as_path(), bild.as_path()];
    let res = tokio::select! {
        r = run_script(app, &args, 25 * 60) => r,
        // Skript fällt hier weg → `Gruppe` beendet Browser und Xvfb
        _ = ABBRUCH.notified() => Err(getrennt()),
    };
    let _ = std::fs::remove_file(&job);
    let v = res?;
    // nur eine echte YouTube-Adresse übernehmen (wird in der Oberfläche verlinkt)
    let url = v["url"].as_str().unwrap_or("");
    let ok = (url.starts_with("https://youtu.be/") || url.starts_with("https://www.youtube.com/") || url.starts_with("https://youtube.com/"))
        && url.len() <= 200
        && url.chars().all(|c| c.is_ascii_alphanumeric() || "/:.-_?=&".contains(c));
    Ok(if ok { url.to_string() } else { String::new() })
}

/// Aufrufe und Einschränkungen je Short aus dem Studio lesen (ändert nichts; wartet, bis kein Upload läuft)
pub async fn stats(app: &App) -> anyhow::Result<Value> {
    let _guard = LAUF.lock().await;
    if !load(app).verbunden {
        anyhow::bail!("YouTube ist nicht verbunden");
    }
    let (profil, bild) = (profile_dir(app), app.cfg.work_dir().join("youtube-web-statistik.png"));
    let args = [FsPath::new("stats"), profil.as_path(), bild.as_path()];
    tokio::select! {
        r = run_script(app, &args, 4 * 60) => r,
        _ = ABBRUCH.notified() => anyhow::bail!("YouTube wurde getrennt"),
    }
}

// ---------- API ----------

pub fn status_json(app: &App) -> Value {
    let s = load(app);
    let letzte: Vec<&Post> = s.posts.iter().rev().take(5).collect();
    let wartet: Vec<String> = auftraege(app).into_iter().map(|a| a.id).collect();
    json!({
        // für die Liste „Gepostet“ im Verlauf: je Clip-ID, ob (und wo) es auch auf YouTube liegt
        "posts": s.posts, "wartet": wartet,
        // Knopf „Zu YouTube“: was dafür gerade gerendert wird bzw. daran scheiterte
        "hand": HAND.lock().unwrap().iter().map(|(k, (st, d))| (k.clone(), json!({"status": st, "detail": d}))).collect::<serde_json::Map<String, Value>>(),
        "connected": s.verbunden, "user": s.user, "auto": s.auto, "privat": s.privat, "max_day": s.max_day,
        "heute": heute(&s), "wartend": auftraege(app).len(), "fehler": s.fehler, "letzte": letzte,
        "pause": PAUSE_BIS.load(Ordering::Relaxed) > now_unix(), "screenshot": shot_file(app).exists(),
    })
}

/// GET /api/youtube/web
pub async fn status(State(app): State<App>) -> Json<Value> {
    Json(status_json(&app))
}

#[derive(Deserialize)]
pub struct LoginBody {
    cookie: String,
}

/// POST /api/youtube/web/login – Cookies übernehmen und prüfen (die Datei wird danach gelöscht, das Profil behält die Sitzung)
pub async fn login(State(app): State<App>, Json(body): Json<LoginBody>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let err = |m: String| (StatusCode::BAD_REQUEST, Json(json!({"error": m})));
    let cookie = body.cookie.trim();
    if cookie.len() < 20 || cookie.len() > 400_000 {
        return Err(err("Bitte den Cookie-Export von youtube.com einfügen.".into()));
    }
    let _guard = LAUF.lock().await;
    let file = app.cfg.data_dir.join("youtube-web-cookie.txt");
    write_private(&file, cookie.as_bytes()).map_err(|e| err(format!("Speichern fehlgeschlagen: {e}")))?;
    let _ = std::fs::create_dir_all(app.cfg.work_dir());
    let res = run_script(&app, &[FsPath::new("login"), &file, &profile_dir(&app), &shot_file(&app)], 180).await;
    let _ = std::fs::remove_file(&file);
    match res {
        Ok(v) => {
            let user: String = v["user"].as_str().unwrap_or("").chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').take(40).collect();
            aendern(&app, |s| {
                s.verbunden = true;
                s.user = user.clone();
                s.at = now_unix();
                s.fehler.clear();
            });
            PAUSE_BIS.store(0, Ordering::Relaxed);
            WECKER.notify_one();
            tracing::info!("YouTube-Browser verbunden ({})", if user.is_empty() { "?" } else { &user });
            Ok(Json(status_json(&app)))
        }
        Err(e) => Err(err(format!("{e:#}"))),
    }
}

/// POST /api/youtube/web/logout – Sitzung (Browser-Profil) und wartende Videos löschen
pub async fn logout(State(app): State<App>) -> Json<Value> {
    // erst trennen und einen laufenden Upload abbrechen, dann auf den Browser warten (sonst hängt der Knopf)
    let trennen = |app: &App| {
        aendern(app, |s| {
            s.verbunden = false;
            s.user.clear();
            s.fehler.clear();
        })
    };
    trennen(&app);
    ABBRUCH.notify_waiters();
    let _guard = LAUF.lock().await;
    trennen(&app);
    let _ = tokio::fs::remove_dir_all(profile_dir(&app)).await;
    let _ = tokio::fs::remove_dir_all(queue_dir(&app)).await;
    Json(status_json(&app))
}

/// POST /api/hits/{id}/youtube – Knopf „Zu YouTube“: Treffer rendern (oder die fertige Video-Vorschau nehmen) und
/// in die Schlange legen, unabhängig von TikTok und von „automatisch“. Geht auch für schon auf TikTok gepostete Clips
/// (Reiter „Gepostet“, Knopf „Auch zu YouTube“): der Treffer ist dann weg, gelesen wird sein Verlauf-Eintrag. Tageslimit und Sichtbarkeit gelten wie sonst.
pub async fn hit(State(app): State<App>, Path(id): Path<String>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let err = |c: StatusCode, m: &str| (c, Json(json!({"error": m})));
    let sid = sicher(&id);
    let clip = {
        let st = app.state.lock().unwrap();
        st.eintrag(&id).map(|h| h.clip.clone())
    };
    let Some(clip) = clip.filter(|_| !sid.is_empty() && sid == id) else {
        return Err(err(StatusCode::NOT_FOUND, "Treffer unbekannt"));
    };
    let s = load(&app);
    if !s.verbunden {
        return Err(err(StatusCode::BAD_REQUEST, "YouTube ist nicht verbunden (Einstellungen → YouTube Shorts)."));
    }
    if s.posts.iter().any(|p| p.id == sid) {
        return Err(err(StatusCode::CONFLICT, "Dieser Clip ist schon auf YouTube."));
    }
    let liste = auftraege(&app);
    if liste.iter().any(|a| a.id == sid) {
        return Ok(Json(status_json(&app)));
    }
    if liste.len() >= MAX_SCHLANGE {
        return Err(err(StatusCode::BAD_REQUEST, "Die YouTube-Schlange ist voll."));
    }
    {
        let mut h = HAND.lock().unwrap();
        if h.get(&sid).is_some_and(|(st, _)| st != "fehler") {
            drop(h);
            return Ok(Json(status_json(&app)));
        }
        h.insert(sid.clone(), ("rendert".into(), "wartet auf einen freien Platz".into()));
    }
    let app2 = app.clone();
    tokio::spawn(async move {
        match hand_video(&app2, &clip, &sid).await {
            Ok(()) => {
                HAND.lock().unwrap().remove(&sid);
                WECKER.notify_one();
            }
            Err(e) => {
                tracing::warn!("YouTube: {sid} nicht vorbereitet: {e:#}");
                let d = queue_dir(&app2);
                for n in ["src.mp4", "neu.mp4"] {
                    let _ = std::fs::remove_file(d.join(format!("{sid}.{n}")));
                }
                weg(&app2, &sid);
                let msg: String = format!("{e:#}").chars().take(300).collect();
                HAND.lock().unwrap().insert(sid, ("fehler".into(), msg));
            }
        }
    });
    Ok(Json(status_json(&app)))
}

/// Video für den Knopf bereitstellen: fertige Video-Vorschau kopieren, sonst wie beim Upload rendern
async fn hand_video(app: &App, clip: &crate::twitch::Clip, sid: &str) -> anyhow::Result<()> {
    let d = queue_dir(app);
    tokio::fs::create_dir_all(&d).await?;
    let neu = d.join(format!("{sid}.neu.mp4"));
    let fertig = crate::bild::video_file(app, sid);
    if fertig.is_file() {
        tokio::fs::copy(&fertig, &neu).await?;
    } else {
        // gleicher Platz wie die Video-Vorschau: nie zwei solche Renderings gleichzeitig (Server-CPU)
        let _slot = crate::bild::VIDEO_SLOT.acquire().await?;
        let src = d.join(format!("{sid}.src.mp4"));
        let melden = |_: &str, detail: &str| {
            if let Some(j) = HAND.lock().unwrap().get_mut(sid) {
                j.1 = detail.chars().take(200).collect();
            }
        };
        let res = crate::tiktok::fetch_and_render(app, clip, &src, &neu, &melden).await;
        let _ = tokio::fs::remove_file(&src).await;
        res?;
    }
    anyhow::ensure!(load(app).verbunden, "YouTube wurde inzwischen getrennt");
    let (titel, text) = texte(clip, &idee(app, &clip.id));
    tokio::fs::rename(&neu, d.join(format!("{sid}.mp4"))).await?;
    let a = Auftrag { id: sid.to_string(), titel, text, at: now_unix(), versuche: 0, hand: true };
    tokio::fs::write(d.join(format!("{sid}.json")), serde_json::to_string(&a)?).await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct SettingsBody {
    auto: Option<bool>,
    privat: Option<bool>,
    max_day: Option<u32>,
}

/// POST /api/youtube/web/settings
pub async fn settings(State(app): State<App>, Json(body): Json<SettingsBody>) -> Json<Value> {
    aendern(&app, |s| {
        if let Some(a) = body.auto {
            s.auto = a;
        }
        if let Some(p) = body.privat {
            s.privat = p;
        }
        if let Some(m) = body.max_day {
            s.max_day = m.clamp(1, MAX_PER_DAY);
        }
    });
    WECKER.notify_one();
    Json(status_json(&app))
}

/// GET /api/youtube/web/screenshot – was der Browser zuletzt gesehen hat
pub async fn screenshot(State(app): State<App>) -> Response {
    match tokio::fs::read(shot_file(&app)).await {
        Ok(b) => ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-store")], b).into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "noch kein Screenshot").into_response(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn titel_und_beschreibung() {
        let clip = crate::twitch::Clip { broadcaster_name: "Papaplatte".into(), game: "Minecraft".into(), title: "Titel".into(), ..Default::default() };
        let (titel, text) = texte(&clip, "Er <b>hat</b> es gemacht");
        assert_eq!(titel, "Er bhat/b es gemacht 🎥 twitch.tv/papaplatte");
        assert!(text.ends_with("#papaplatte #minecraft #twitch #streamer #fyp #shorts"), "{text}");
        let (titel, _) = texte(&clip, &"lang ".repeat(60));
        assert_eq!(titel.chars().count(), 98);
        assert_eq!(sicher("Ab-1_2/../x"), "Ab-1_2x");
    }
}
