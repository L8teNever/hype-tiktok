//! TikTok: Konto verbinden (OAuth, Login Kit) und Treffer als Entwurf hochladen (Content Posting API, „Upload to Inbox“).
//! Ablauf pro Treffer: Clip mit yt-dlp laden → ffmpeg macht 1080×1920 (unscharfer Hintergrund, Clip mittig, Kanalname)
//! → Upload als Entwurf → TikTok schickt eine Benachrichtigung, gepostet wird in der App.
//! TikTok erlaubt höchstens 5 offene Entwürfe pro 24 Stunden – deshalb gibt es ein Tageslimit.

use std::collections::HashMap;
use std::path::{Path as FsPath, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Redirect, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::pipeline::{self, TikTokJob};
use crate::twitch::now_unix;
use crate::App;

/// TikTok: Chunks zwischen 5 und 64 MB, kleinere Dateien am Stück
#[cfg(test)]
const MIN_CHUNK: u64 = 5 * 1024 * 1024;
const MAX_CHUNK: u64 = 64 * 1024 * 1024;
const CHUNK: u64 = 10 * 1024 * 1024;
/// TikTok-Grenze für offene Entwürfe pro 24 h
pub const MAX_PER_DAY: u32 = 5;

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Tokens {
    pub access_token: String,
    pub refresh_token: String,
    #[serde(default)]
    pub open_id: String,
    #[serde(default)]
    pub scope: String,
    pub expires_at: u64,
    #[serde(default)]
    pub refresh_expires_at: u64,
}

/// laufender Verbindungsversuch: state-Wert, Redirect-URI, Startzeit
#[derive(Clone)]
pub struct PendingAuth {
    state: String,
    redirect_uri: String,
    at: u64,
}

pub fn configured(cfg: &crate::config::Config) -> bool {
    cfg.tiktok_client_key.is_some() && cfg.tiktok_client_secret.is_some()
}

fn load_tokens(app: &App) -> Option<Tokens> {
    let text = std::fs::read_to_string(app.cfg.tiktok_file()).ok()?;
    serde_json::from_str(&text).ok()
}

fn save_tokens(app: &App, t: &Tokens) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let path = app.cfg.tiktok_file();
    let tmp = path.with_extension("json.tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(serde_json::to_string(t)?.as_bytes())?;
    std::fs::rename(&tmp, &path)?;
    Ok(())
}

/// Kann hochgeladen werden? Browser-Konto (bevorzugt) oder offizielle API
pub fn ready(app: &App) -> bool {
    crate::tiktok_web::connected(app) || connected(app)
}

pub fn connected(app: &App) -> bool {
    load_tokens(app).is_some_and(|t| t.refresh_expires_at == 0 || t.refresh_expires_at > now_unix())
}

fn random_hex() -> String {
    let mut buf = [0u8; 32];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut buf);
    }
    let mut h = Sha256::new();
    h.update(buf);
    h.update(now_unix().to_le_bytes());
    hex::encode(&h.finalize()[..16])
}

/// Antwort von /oauth/token/ → Tokens
fn parse_tokens(v: &Value) -> anyhow::Result<Tokens> {
    let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let n = |k: &str| v.get(k).and_then(Value::as_u64).unwrap_or(0);
    if s("access_token").is_empty() {
        let msg = [s("error"), s("error_description")].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(": ");
        anyhow::bail!("TikTok-Anmeldung fehlgeschlagen: {}", if msg.is_empty() { v.to_string() } else { msg });
    }
    let now = now_unix();
    Ok(Tokens {
        access_token: s("access_token"),
        refresh_token: s("refresh_token"),
        open_id: s("open_id"),
        scope: s("scope"),
        expires_at: now + n("expires_in"),
        refresh_expires_at: if n("refresh_expires_in") > 0 { now + n("refresh_expires_in") } else { 0 },
    })
}

async fn token_request(app: &App, form: &[(&str, &str)]) -> anyhow::Result<Tokens> {
    let key = app.cfg.tiktok_client_key.clone().unwrap_or_default();
    let secret = app.cfg.tiktok_client_secret.clone().unwrap_or_default();
    let mut all = vec![("client_key", key.as_str()), ("client_secret", secret.as_str())];
    all.extend_from_slice(form);
    let v: Value = app
        .twitch
        .http
        .post(format!("{}/oauth/token/", app.cfg.tiktok_api))
        .form(&all)
        .send()
        .await?
        .json()
        .await?;
    parse_tokens(&v)
}

/// gültiges Access-Token, bei Bedarf erneuert (TikTok tauscht dabei auch das Refresh-Token aus)
async fn access_token(app: &App) -> anyhow::Result<String> {
    let t = load_tokens(app).ok_or_else(|| anyhow::anyhow!("TikTok ist nicht verbunden"))?;
    if t.expires_at > now_unix() + 300 {
        return Ok(t.access_token);
    }
    let mut new = token_request(app, &[("grant_type", "refresh_token"), ("refresh_token", &t.refresh_token)])
        .await
        .map_err(|e| anyhow::anyhow!("{e} – bitte TikTok neu verbinden"))?;
    if new.open_id.is_empty() {
        new.open_id = t.open_id;
    }
    save_tokens(app, &new)?;
    Ok(new.access_token)
}

// ---------- OAuth-Routen ----------

/// Basis-URL, unter der die Seite gerade aufgerufen wird (hinter Cloudflare: https + Host)
fn redirect_uri(app: &App, headers: &HeaderMap) -> String {
    if let Some(u) = &app.cfg.tiktok_redirect_uri {
        return u.clone();
    }
    let h = |k: &str| headers.get(k).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
    let proto = Some(h("x-forwarded-proto")).filter(|p| p == "http" || p == "https").unwrap_or_else(|| "http".into());
    let host = Some(h("x-forwarded-host")).filter(|x| !x.is_empty()).unwrap_or_else(|| h("host"));
    format!("{proto}://{host}/api/tiktok/callback")
}

pub async fn status(State(app): State<App>, headers: HeaderMap) -> Json<Value> {
    let t = load_tokens(&app);
    Json(json!({
        "configured": configured(&app.cfg),
        "connected": connected(&app),
        "open_id": t.as_ref().map(|t| t.open_id.clone()),
        "scope": t.as_ref().map(|t| t.scope.clone()),
        "redirect_uri": redirect_uri(&app, &headers),
        "max_per_day": MAX_PER_DAY,
        "web": crate::tiktok_web::status_json(&app),
    }))
}

/// „Mit TikTok verbinden“ → weiter zu TikTok
pub async fn login(State(app): State<App>, headers: HeaderMap) -> Response {
    let Some(key) = app.cfg.tiktok_client_key.clone().filter(|_| configured(&app.cfg)) else {
        return (StatusCode::BAD_REQUEST, "TIKTOK_CLIENT_KEY/TIKTOK_CLIENT_SECRET fehlen").into_response();
    };
    let pending = PendingAuth { state: random_hex(), redirect_uri: redirect_uri(&app, &headers), at: now_unix() };
    let mut url = reqwest::Url::parse(&app.cfg.tiktok_auth).expect("TIKTOK_AUTH_URL ungültig");
    url.query_pairs_mut()
        .append_pair("client_key", &key)
        .append_pair("scope", "user.info.basic,video.upload")
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", &pending.redirect_uri)
        .append_pair("state", &pending.state);
    *app.tiktok_auth.lock().unwrap() = Some(pending);
    Redirect::to(url.as_str()).into_response()
}

#[derive(Deserialize)]
pub struct CallbackQuery {
    code: Option<String>,
    state: Option<String>,
    error: Option<String>,
    error_description: Option<String>,
}

/// TikTok leitet hierher zurück
pub async fn callback(State(app): State<App>, Query(q): Query<CallbackQuery>) -> Response {
    let back = |msg: &str| Redirect::to(&format!("/?tiktok={}", urlenc(msg))).into_response();
    let pending = app.tiktok_auth.lock().unwrap().take();
    if let Some(e) = q.error {
        return back(&format!("TikTok: {} {}", e, q.error_description.unwrap_or_default()));
    }
    let Some(p) = pending.filter(|p| q.state.as_deref() == Some(p.state.as_str()) && now_unix() - p.at < 900) else {
        return back("Anmeldung abgelaufen oder ungültig – bitte nochmal verbinden");
    };
    let Some(code) = q.code else { return back("TikTok hat keinen Code geschickt") };
    match token_request(&app, &[("code", &code), ("grant_type", "authorization_code"), ("redirect_uri", &p.redirect_uri)]).await {
        Ok(t) => match save_tokens(&app, &t) {
            Ok(()) => {
                if !t.scope.contains("video.upload") {
                    return back("Verbunden, aber ohne Upload-Recht (video.upload) – in der TikTok-App den Content Posting API hinzufügen");
                }
                app.tiktok_wake.notify_one();
                back("ok")
            }
            Err(e) => back(&format!("Speichern fehlgeschlagen: {e}")),
        },
        Err(e) => back(&e.to_string()),
    }
}

fn urlenc(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

pub async fn logout(State(app): State<App>) -> Json<Value> {
    if let Some(t) = load_tokens(&app) {
        let key = app.cfg.tiktok_client_key.clone().unwrap_or_default();
        let secret = app.cfg.tiktok_client_secret.clone().unwrap_or_default();
        let _ = app
            .twitch
            .http
            .post(format!("{}/oauth/revoke/", app.cfg.tiktok_api))
            .form(&[("client_key", key.as_str()), ("client_secret", secret.as_str()), ("token", t.access_token.as_str())])
            .timeout(Duration::from_secs(10))
            .send()
            .await;
    }
    let _ = std::fs::remove_file(app.cfg.tiktok_file());
    Json(json!({"ok": true}))
}

/// „Zu TikTok“ an einem Treffer
pub async fn queue_hit(
    State(app): State<App>,
    Path(id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    // ?sofort=1: am Tageslimit vorbei und vor allen anderen wartenden Clips
    let sofort = q.get("sofort").is_some_and(|v| v == "1");
    let err = |m: &str| (StatusCode::BAD_REQUEST, Json(json!({"error": m})));
    if !ready(&app) {
        return Err(err("TikTok ist nicht verbunden (Einstellungen → TikTok)"));
    }
    {
        let mut st = app.state.lock().unwrap();
        let Some(h) = st.hits.iter_mut().find(|h| h.clip.id == id) else { return Err(err("Treffer nicht gefunden")) };
        match h.tiktok.as_mut() {
            // wartet schon (z. B. Tageslimit) → nur vorziehen; von Hand = ohne Endkontrolle wie der normale Knopf
            Some(j) if sofort && j.status == "wartet" => {
                j.sofort = true;
                j.auto = false;
                j.detail = "kommt als Nächstes dran (Jetzt posten)".into();
            }
            Some(j) if j.busy() => return Err(err("läuft schon")),
            _ => {
                let mut j = TikTokJob::new("wartet", "in der Warteschlange");
                j.sofort = sofort;
                h.tiktok = Some(j);
            }
        }
    }
    pipeline::save_state(&app);
    app.tiktok_wake.notify_one();
    Ok(Json(json!({"ok": true})))
}

// ---------- Arbeiter: rendern + hochladen ----------

/// Uploads der letzten 24 Stunden (für das Tageslimit)
pub fn uploads_last_day(st: &pipeline::PipelineState) -> u32 {
    let cutoff = now_unix().saturating_sub(86400);
    let in_hits = st.hits.iter().filter(|h| h.tiktok.as_ref().is_some_and(|j| j.uploaded_at.is_some_and(|t| t >= cutoff))).count();
    (in_hits + st.posted.iter().filter(|p| p.at >= cutoff).count()) as u32
}

/// Render-Reste eines Clips löschen (falls ein Upload abgebrochen ist)
pub async fn forget_render(app: &App, clip_id: &str) {
    let dir = app.cfg.work_dir().join("render");
    let id = safe_id(clip_id);
    for f in [format!("{id}.src.mp4"), format!("{id}.tiktok.mp4")] {
        let _ = tokio::fs::remove_file(dir.join(f)).await;
    }
}

/// hochgeladene Treffer aus der Liste nehmen und ihre Vorschau-Dateien löschen
async fn sweep_posted(app: &App) {
    let moved = app.state.lock().unwrap().sweep_posted();
    if moved.is_empty() {
        return;
    }
    pipeline::save_state(app);
    for id in moved {
        crate::bild::forget(app, &id).await;
    }
}

fn set_job(app: &App, id: &str, status: &str, detail: &str) {
    let mut st = app.state.lock().unwrap();
    if let Some(h) = st.hits.iter_mut().find(|h| h.clip.id == id) {
        let j = h.tiktok.get_or_insert_with(|| TikTokJob::new(status, detail));
        j.status = status.into();
        j.detail = detail.chars().take(300).collect();
        j.at = now_unix();
        if pipeline::UPLOADED.contains(&status) {
            j.uploaded_at = Some(now_unix());
        }
    }
}

/// So viele Videos werden gleichzeitig vorbereitet (laden, kürzen, rendern, Endkontrolle). Hochgeladen wird immer einzeln.
const VORBEREITER: usize = 3;
/// So viele fertige Videos dürfen auf den Upload warten, bevor nichts Neues mehr vorbereitet wird.
const BEREIT_MAX: usize = 2;
/// weckt den Hochlader, sobald ein Video fertig vorbereitet ist
static BEREIT: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Tagesgrenze: API höchstens 5 offene Entwürfe; Browser = Einstellung (1–500), gilt auch für den Knopf.
fn tagesgrenze(app: &App, web: bool) -> u32 {
    if web { app.state.lock().unwrap().settings.tiktok_max_day.clamp(1, crate::tiktok_web::MAX_PER_DAY) } else { MAX_PER_DAY }
}

fn dateien(app: &App, id: &str) -> (PathBuf, PathBuf) {
    let dir = app.cfg.work_dir().join("render");
    let id = safe_id(id);
    (dir.join(format!("{id}.src.mp4")), dir.join(format!("{id}.tiktok.mp4")))
}

async fn aufraeumen(app: &App, id: &str) {
    let (src, out) = dateien(app, id);
    let _ = tokio::fs::remove_file(&src).await;
    let _ = tokio::fs::remove_file(&out).await;
}

/// Fehler am Job vermerken; Fehlversuche nicht stur wiederholen (fällt bei TikTok auf): nach 2 in Folge Automatik aus
fn fehler_merken(app: &App, id: &str, e: &anyhow::Error) {
    tracing::warn!("TikTok-Upload {id}: {e:#}");
    let mut detail = format!("{e:#}");
    let fails = FAILS.fetch_add(1, Ordering::Relaxed) + 1;
    let blocked = e.downcast_ref::<crate::tiktok_web::ScriptError>().is_some_and(|s| s.code == "captcha" || s.code == "nicht_angemeldet");
    if fails >= 2 || blocked {
        let mut st = app.state.lock().unwrap();
        if st.settings.tiktok_auto {
            st.settings.tiktok_auto = false;
            detail.push_str(" – automatischer Upload wurde pausiert");
        }
    }
    set_job(app, id, "fehler", &detail);
}

/// Start: Vorbereiter (mehrere gleichzeitig) + ein Hochlader (immer nur ein Upload gleichzeitig)
pub async fn run_worker(app: App) {
    // yt-dlp veraltet schnell (Twitch ändert gern etwas): Kopie auf dem Volume, die sich beim Start selbst aktualisiert
    let bin = prepare_ytdlp(&app).await;
    let _ = YTDLP.set(bin);
    // nach einem Neustart: halb erledigte Jobs nochmal von vorn
    {
        let mut st = app.state.lock().unwrap();
        for h in st.hits.iter_mut() {
            if let Some(j) = h.tiktok.as_mut().filter(|j| j.busy() && j.status != "wartet") {
                j.status = "wartet".into();
                j.detail = "nach Neustart neu eingereiht".into();
            }
        }
    }
    // schon hochgeladene Treffer (auch von vor diesem Update) aus der Liste nehmen
    sweep_posted(&app).await;
    for _ in 0..VORBEREITER {
        tokio::spawn(vorbereiter(app.clone()));
    }
    hochlader(app).await;
}

/// Nächsten wartenden Treffer zum Vorbereiten nehmen und gleich als „laedt“ markieren (damit ihn kein zweiter nimmt).
/// „Jetzt posten“ zuerst und immer; sonst die älteste – aber nur, solange nicht schon genug fertige Videos warten
/// und das Tageslimit (hochgeladen + schon in Arbeit) noch Platz hat.
fn naechster(app: &App) -> Option<(crate::twitch::Clip, bool)> {
    let bereit_app = ready(app);
    let web = crate::tiktok_web::connected(app);
    let max = tagesgrenze(app, web);
    // „Nur YouTube“: ob dort gerade Platz ist (vor der Sperre gefragt, liest Dateien)
    let yt_platz = crate::youtube_web::platz(app);
    let mut st = app.state.lock().unwrap();
    let nur_yt = st.settings.nur_youtube;
    // Auto-Modus: liegengebliebene Treffer ohne Auftrag (z. B. aus der Zeit mit vollem Limit oder vor dem Einschalten) nachholen
    if (bereit_app || nur_yt) && st.settings.tiktok_auto {
        for h in st.hits.iter_mut().filter(|h| h.tiktok.is_none()) {
            h.tiktok = Some(pipeline::TikTokJob { auto: true, ..pipeline::TikTokJob::new("wartet", "automatisch nachgeholt – Endkontrolle vor dem Posten") });
        }
    }
    let status = |h: &pipeline::Entry, s: &[&str]| h.tiktok.as_ref().is_some_and(|j| s.contains(&j.status.as_str()));
    let sofort = st.hits.iter().rev().position(|h| h.tiktok.as_ref().is_some_and(|j| j.status == "wartet" && j.sofort));
    let nr = match sofort {
        Some(n) => n,
        None => {
            let n = st.hits.iter().rev().position(|h| status(h, &["wartet"]))?;
            // automatischer Auftrag bei „Nur YouTube“: es zählen Verbindung, Schlange und Tageslimit von YouTube
            if nur_yt && st.hits.iter().rev().nth(n).and_then(|h| h.tiktok.as_ref()).is_some_and(|j| j.auto) {
                if st.hits.iter().filter(|h| status(h, &["bereit"])).count() >= BEREIT_MAX {
                    return None;
                }
                if let Err(text) = &yt_platz {
                    if let Some(j) = st.hits.iter_mut().rev().nth(n).and_then(|h| h.tiktok.as_mut()).filter(|j| &j.detail != text) {
                        j.detail = text.clone();
                    }
                    return None;
                }
            } else if !bereit_app {
                // unten als Fehler vermerkt
            } else if st.hits.iter().filter(|h| status(h, &["bereit"])).count() >= BEREIT_MAX {
                return None;
            } else {
                let in_arbeit = st.hits.iter().filter(|h| status(h, &["laedt", "schneidet", "prueft", "bereit", "hochladen"])).count() as u32;
                if uploads_last_day(&st) + in_arbeit >= max {
                    let text = format!("Tageslimit erreicht ({max} in 24 h) – geht später automatisch weiter");
                    if let Some(j) = st.hits.iter_mut().rev().nth(n).and_then(|h| h.tiktok.as_mut()).filter(|j| j.detail != text) {
                        j.detail = text;
                    }
                    return None;
                }
            }
            n
        }
    };
    let h = st.hits.iter_mut().rev().nth(nr)?;
    let j = h.tiktok.as_mut()?;
    j.at = now_unix();
    if !bereit_app && !(nur_yt && j.auto) {
        j.status = "fehler".into();
        j.detail = "TikTok ist nicht verbunden".into();
        return None;
    }
    j.status = "laedt".into();
    j.detail = "wird vorbereitet".into();
    Some((h.clip.clone(), j.auto))
}

/// Schleife: bereitet wartende Treffer vor (mehrere dieser Schleifen laufen nebeneinander)
async fn vorbereiter(app: App) {
    loop {
        let Some((clip, auto)) = naechster(&app) else {
            let _ = tokio::time::timeout(Duration::from_secs(20), app.tiktok_wake.notified()).await;
            continue;
        };
        match vorbereiten(&app, &clip, auto).await {
            Ok(None) => {
                set_job(&app, &clip.id, "bereit", "fertig – wird gleich hochgeladen");
                BEREIT.notify_one();
            }
            Ok(Some(grund)) => {
                FAILS.store(0, Ordering::Relaxed);
                set_job(&app, &clip.id, "abgelehnt", &format!("Endkontrolle: {grund}"));
                aufraeumen(&app, &clip.id).await;
            }
            Err(e) => {
                fehler_merken(&app, &clip.id, &e);
                aufraeumen(&app, &clip.id).await;
            }
        }
        pipeline::save_state(&app);
    }
}

/// Schleife: lädt fertig vorbereitete Videos hoch – immer nur eins gleichzeitig
async fn hochlader(app: App) {
    loop {
        let web = crate::tiktok_web::connected(&app);
        let max = tagesgrenze(&app, web);
        let next = {
            let st = app.state.lock().unwrap();
            let bereit = |h: &&pipeline::Entry, sofort: bool| h.tiktok.as_ref().is_some_and(|j| j.status == "bereit" && (!sofort || j.sofort));
            // „Jetzt posten“ zuerst (im Browser-Modus am Tageslimit vorbei), sonst das älteste
            let voll = uploads_last_day(&st) >= max;
            // automatische Aufträge bei „Nur YouTube“ gehen nicht zu TikTok (dessen Limit zählt dann nicht)
            let nur_yt = st.settings.nur_youtube;
            let zu_yt = |h: &&pipeline::Entry| nur_yt && h.tiktok.as_ref().is_some_and(|j| j.auto && !j.sofort);
            st.hits
                .iter()
                .rev()
                .find(|h| bereit(h, true) && (web || !voll))
                .or_else(|| st.hits.iter().rev().find(|h| bereit(h, false) && (!voll || zu_yt(h))))
                .map(|h| (h.clip.clone(), zu_yt(&h)))
        };
        let Some((clip, nur_yt)) = next else {
            let _ = tokio::time::timeout(Duration::from_secs(30), BEREIT.notified()).await;
            continue;
        };
        // „Nur YouTube“: das fertige Video geht an den YouTube-Worker, TikTok bekommt nichts
        if nur_yt {
            match crate::youtube_web::uebergeben(&app, &clip, &dateien(&app, &clip.id).1).await {
                Ok(()) => set_job(&app, &clip.id, "youtube", "an YouTube übergeben – nicht auf TikTok gepostet"),
                Err(e) => set_job(&app, &clip.id, "fehler", &format!("YouTube: {e:#}")),
            }
            aufraeumen(&app, &clip.id).await;
            pipeline::save_state(&app);
            app.tiktok_wake.notify_one();
            continue;
        }
        match hochladen(&app, &clip).await {
            Ok((status, detail)) => {
                FAILS.store(0, Ordering::Relaxed);
                // direkt gepostet → dasselbe Video auch für YouTube vormerken (eigener Worker, TikTok wartet nicht)
                if status.starts_with("gepostet") {
                    crate::youtube_web::einreihen(&app, &clip, &dateien(&app, &clip.id).1).await;
                }
                set_job(&app, &clip.id, &status, &detail)
            }
            Err(e) => fehler_merken(&app, &clip.id, &e),
        }
        aufraeumen(&app, &clip.id).await;
        pipeline::save_state(&app);
        // auf TikTok gelandet → raus aus den Treffern (Ergebnis steht dann im Verlauf)
        sweep_posted(&app).await;
        // Platz frei → nächstes Video vorbereiten
        app.tiktok_wake.notify_one();
    }
}

static YTDLP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
/// Fehlversuche in Folge (setzt sich bei Erfolg zurück)
static FAILS: AtomicU32 = AtomicU32::new(0);

/// Ist YTDLP_BIN nicht gesetzt (Standard „yt-dlp“), wird das Programm aus dem Image nach /data/bin kopiert –
/// dort darf es sich selbst ersetzen (`yt-dlp -U`), im Image-Ordner nicht.
async fn prepare_ytdlp(app: &App) -> String {
    if app.cfg.ytdlp_bin != "yt-dlp" {
        return app.cfg.ytdlp_bin.clone();
    }
    let local = app.cfg.data_dir.join("bin").join("yt-dlp");
    if !local.exists() {
        let copied = async {
            tokio::fs::create_dir_all(local.parent().unwrap()).await?;
            tokio::fs::copy("/usr/local/bin/yt-dlp", &local).await?;
            use std::os::unix::fs::PermissionsExt;
            tokio::fs::set_permissions(&local, std::fs::Permissions::from_mode(0o755)).await
        }
        .await;
        if let Err(e) = copied {
            tracing::info!("yt-dlp nicht kopiert, nehme das aus dem Image: {e}");
            return "yt-dlp".into();
        }
    }
    let mut cmd = tokio::process::Command::new(&local);
    cmd.arg("-U");
    if let Err(e) = run_cmd(cmd, "yt-dlp -U", 120).await {
        tracing::info!("yt-dlp nicht aktualisiert: {e}");
    }
    local.to_string_lossy().into_owned()
}

pub fn safe_id(id: &str) -> String {
    id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_').collect()
}

/// Laden, rendern und (Auto-Modus) Endkontrolle. Ok(None) = Video liegt fertig da, Ok(Some(grund)) = abgelehnt.
async fn vorbereiten(app: &App, clip: &crate::twitch::Clip, auto: bool) -> anyhow::Result<Option<String>> {
    let (src, out) = dateien(app, &clip.id);
    tokio::fs::create_dir_all(app.cfg.work_dir().join("render")).await?;
    let report = |status: &str, detail: &str| set_job(app, &clip.id, status, detail);
    if auto {
        // Auto-Modus: Opus schaut sich das fertige Video an, bevor es rausgeht (abgelehnt ist kein Fehler)
        let q = fetch_source(app, clip, &src, &out, &report).await?;
        endkontrolle(app, clip, &src, &out, &q, &report).await
    } else {
        fetch_and_render(app, clip, &src, &out, &report).await?;
        Ok(None)
    }
}

/// Das fertig vorbereitete Video posten (Browser-Modus) bzw. als Entwurf hochladen (API)
async fn hochladen(app: &App, clip: &crate::twitch::Clip) -> anyhow::Result<(String, String)> {
    let (_, out) = dateien(app, &clip.id);
    anyhow::ensure!(out.exists(), "fertiges Video fehlt – bitte nochmal einreihen");
    if crate::tiktok_web::connected(app) {
        let (idee, privat) = {
            let st = app.state.lock().unwrap();
            let idee = st.hits.iter().find(|h| h.clip.id == clip.id).and_then(|h| h.stage2.as_ref()).map(|v| v.tiktok_idee.clone()).unwrap_or_default();
            (idee, st.settings.tiktok_privat)
        };
        let (text, tags) = crate::tiktok_web::caption(clip, &idee);
        set_job(app, &clip.id, "hochladen", if privat { "wird gepostet (Nur ich)" } else { "wird öffentlich gepostet" });
        crate::tiktok_web::upload(app, &out, &text, &tags, privat).await
    } else {
        set_job(app, &clip.id, "hochladen", "wird zu TikTok hochgeladen");
        upload(app, &out).await
    }
}

/// geladene Quelle: Ausschnitt (fast schwarzes Bild), Untertitel und Piep-Stellen – für einen oder mehrere Renderläufe
pub struct Quelle {
    pub aus: Option<crate::bild::Ausschnitt>,
    pub ton: crate::untertitel::Ton,
    /// Quelle ist die, auf die sich Sonnets Wechsel-Zeiten beziehen (nicht: Schnitt gewollt, aber Clip genommen)
    pub zeiten_ok: bool,
    /// zweite Sicht liegt schon in der Quelle (fertiges Hochformat, `duo::mischen`): Kanalname des Mitstreamers
    pub duo: Option<String>,
}

/// Sonnets Bild für diese Quelle: passen die Wechsel-Zeiten nicht (Schnitt gewollt, Clip geladen) → nur das Start-Layout
fn bild_von(app: &App, clip_id: &str, q: &Quelle) -> crate::bild::Bild {
    let st = app.state.lock().unwrap();
    let b = st.eintrag(clip_id).and_then(|h| h.stage2.as_ref()).and_then(|v| v.bild.clone()).unwrap_or_default();
    if q.duo.is_some() {
        // Quelle ist schon 1080×1920 (zwei Sichten übereinander) → nur einpassen, Sonnets/Opus' Layout gilt dafür nicht
        let cover = if q.zeiten_ok { b.cover } else { b.nur_start().cover };
        return crate::bild::Bild { hook: b.hook, untertitel_im_bild: b.untertitel_im_bild, spoiler: b.spoiler, cover, ..Default::default() };
    }
    if q.zeiten_ok { b } else { b.nur_start() }
}

/// Video laden (Sonnets Schnitt aus dem Stream, sonst der Clip) und ins Hochformat bringen – für Upload und Video-Vorschau.
/// `report(status, detail)` meldet den Fortschritt.
pub async fn fetch_and_render(
    app: &App,
    clip: &crate::twitch::Clip,
    src: &FsPath,
    out: &FsPath,
    report: &(dyn Fn(&str, &str) + Sync),
) -> anyhow::Result<()> {
    let q = fetch_source(app, clip, src, out, report).await?;
    report("schneidet", "wird ins Hochformat gebracht");
    let bild = bild_von(app, &clip.id, &q);
    let cover = crate::cover::aus_video(app, clip, src, &bild).await;
    render(app, src, out, &clip.broadcaster_name, &bild, &q, cover.as_deref()).await
}

/// Quelle laden, sichtbaren Bereich messen, Untertitel erstellen (noch nicht rendern)
pub async fn fetch_source(
    app: &App,
    clip: &crate::twitch::Clip,
    src: &FsPath,
    out: &FsPath,
    report: &(dyn Fn(&str, &str) + Sync),
) -> anyhow::Result<Quelle> {
    let (schnitt, kuerzen, partner, x_oben, zensur) = {
        let st = app.state.lock().unwrap();
        let v = st.eintrag(&clip.id).and_then(|h| h.stage2.as_ref());
        // Streifen der eigenen Sicht: Sonnets x, wenn es eins gewählt hat (zoom/geteilt), sonst Mitte
        let x = v.and_then(|v| v.bild.as_ref()).filter(|b| matches!(b.layout, crate::bild::Layout::Zoom | crate::bild::Layout::Geteilt)).map_or(0.5, |b| b.x);
        let partner = v.and_then(|v| v.partner.clone()).filter(|_| st.settings.zweite_sicht);
        // zweite Sicht baut die Quelle um → dort gleich abdecken (ohne Zeiten: das ganze Video)
        let zensur = v.and_then(|v| v.bild.as_ref()).map(|b| b.zensur_immer()).unwrap_or_default();
        (v.and_then(|v| v.schnitt.clone()), v.and_then(|v| v.kuerzen), partner, x, zensur)
    };
    let schnitt_ab = schnitt.as_ref().map(|c| c.start_s);
    let mut from_vod = false;
    let wanted_cut = schnitt.is_some();
    if let Some(c) = schnitt {
        report("laedt", &format!("Schnitt aus dem Stream wird geladen ({})", crate::video::fmt_len(c.end_s - c.start_s)));
        match download_vod(app, &c.video_id, c.start_s, c.end_s, src, None).await {
            Ok(()) => from_vod = true,
            Err(e) => tracing::warn!("Schnitt für {} nicht ladbar, nehme den Clip: {e}", clip.id),
        }
    }
    if !from_vod {
        report("laedt", if wanted_cut { "Schnitt nicht verfügbar, Clip wird genommen" } else { "Clip wird heruntergeladen" });
        download_clip(app, &clip.url, src).await?;
    }
    // Sonnets Kürzung (nur am Clip): genau schneiden, danach zählt alles (Untertitel, Ausschnitt, Wechsel) ab dem neuen Beginn
    let mut zeiten_ok = from_vod || !wanted_cut;
    let mut gekuerzt_ab = 0.0;
    if let (Some(k), false) = (kuerzen, wanted_cut) {
        report("schneidet", &format!("Clip wird gekürzt ({:.0}–{:.0} s)", k.von_s, k.bis_s));
        match kuerzen_datei(app, src, k.von_s, k.bis_s).await {
            Ok(()) => gekuerzt_ab = k.von_s,
            Err(e) => {
                tracing::warn!("Kürzen von {} fehlgeschlagen, nehme den ganzen Clip: {e}", clip.id);
                zeiten_ok = false;
            }
        }
    }
    // zweite Sicht (Mitstreamer zur selben Zeit): wo die Quelle in der eigenen Aufzeichnung beginnt – beim Schnitt genau,
    // beim Clip nur grob (Twitchs Stelle liegt irgendwo zwischen Anfang und Ende, ±30 s); den Rest findet der Ton-Abgleich
    let mut duo = None;
    if let Some(p) = partner {
        let wo = match (from_vod, schnitt_ab, clip.vod_offset) {
            (true, Some(ab), _) => Some((ab, crate::duo::SPIEL_SCHNITT_S)),
            (false, None, Some(off)) => Some((off - clip.duration / 2.0 + gekuerzt_ab, clip.duration / 2.0 + crate::duo::SPIEL_CLIP_S)),
            _ => None,
        };
        if let Some((start, spiel)) = wo {
            report("laedt", &format!("zweite Sicht von {} wird geladen und abgeglichen", p.kanal));
            match crate::duo::mischen(app, src, &p, start, spiel, x_oben, &zensur).await {
                Ok(()) => duo = Some(p.kanal.clone()),
                Err(e) => tracing::warn!("Zweite Sicht für {} ({}) nicht möglich, Video ohne: {e}", clip.id, p.kanal),
            }
        }
    }
    report("schneidet", "wird ins Hochformat gebracht");
    // fertiges Doppelbild: kein „fast schwarz“-Ausschnitt suchen
    let aus = if duo.is_some() { None } else { crate::bild::content_box(app, src).await };
    let (mit_ut, zensieren) = {
        let s = &app.state.lock().unwrap().settings;
        (s.untertitel, s.zensieren)
    };
    if mit_ut || zensieren {
        report("schneidet", if mit_ut { "Untertitel werden erstellt" } else { "Ton wird auf Schimpfwörter geprüft" });
    }
    let ton = crate::untertitel::erstellen(app, src, out, mit_ut, zensieren).await;
    Ok(Quelle { aus, ton, zeiten_ok, duo })
}

/// Auto-Modus: rendern, Opus schauen lassen; schlägt es ein anderes Hochformat vor, einmal neu rendern und nochmal schauen.
/// Ok(None) = posten, Ok(Some(grund)) = nicht posten.
async fn endkontrolle(
    app: &App,
    clip: &crate::twitch::Clip,
    src: &FsPath,
    out: &FsPath,
    q: &Quelle,
    report: &(dyn Fn(&str, &str) + Sync),
) -> anyhow::Result<Option<String>> {
    // zeigt das Video nur den Ausschnitt, ändert ein anderes Layout nichts
    let aus_fest = q.aus.as_ref().is_some_and(|a| a.zeiten.is_empty());
    let mut bild = bild_von(app, &clip.id, q);
    let cover = crate::cover::aus_video(app, clip, src, &bild).await;
    for runde in 0..2 {
        report("schneidet", if runde == 0 { "wird ins Hochformat gebracht" } else { "wird nach Opus' Vorschlag neu gerendert" });
        render(app, src, out, &clip.broadcaster_name, &bild, q, cover.as_deref()).await?;
        report("prueft", "Opus schaut sich das fertige Video an");
        let u = crate::abnahme::pruefen(app, clip, src, out, &bild, runde == 0, aus_fest, &q.ton.gesagt).await;
        if let Some(l) = &u.lehre {
            let neu = crate::abnahme::lehre_merken(&mut app.state.lock().unwrap().lehren, l, crate::twitch::now_unix());
            if neu {
                tracing::info!("Endkontrolle hat etwas gelernt");
            }
        }
        if u.posten {
            return Ok(None);
        }
        let Some(mut neu) = u.bild else { return Ok(Some(u.grund)) };
        // Plan setzen, wenn Opus keinen mitschickt
        // Hook behalten, wenn Opus nur das Layout ändert
        if neu.hook.is_empty() {
            neu.hook = bild.hook.clone();
        }
        // Opus sieht nur Bilder: ob Spoiler, entscheidet weiter Sonnet
        neu.spoiler = bild.spoiler;
        // Thumbnail bleibt Sonnets (Opus ändert nur das Hochformat)
        neu.cover = bild.cover.clone();
        // Abgedecktes bleibt; Opus darf weitere Bereiche nennen
        let mut zs = bild.zensur.clone();
        zs.extend(neu.zensur.iter().copied().filter(|z| !bild.zensur.contains(z)));
        zs.truncate(crate::bild::ZENSUR_MAX);
        neu.zensur = zs;
        if neu.plan.is_empty() {
            neu.plan = format!("von der Endkontrolle geändert: {}", u.grund.chars().take(200).collect::<String>());
        }
        bild = neu;
        {
            let mut st = app.state.lock().unwrap();
            if let Some(v) = st.hits.iter_mut().find(|h| h.clip.id == clip.id).and_then(|h| h.stage2.as_mut()) {
                v.bild = Some(bild.clone());
            }
            // Verlauf zeigt das Hochformat, das wirklich gepostet wird
            if let Some(v) = st.recent.iter_mut().find(|h| h.clip.id == clip.id).and_then(|h| h.stage2.as_mut()) {
                v.bild = Some(bild.clone());
            }
        }
        // Vorschau zeigt sonst noch das alte Hochformat
        crate::bild::vorschau_veraltet(app, &clip.id).await;
        pipeline::save_state(app);
    }
    Ok(Some("auch nach dem Neu-Rendern nicht gut genug".into()))
}

/// Datei auf von..bis (Sekunden) kürzen, neu kodiert (bildgenau, `-c copy` springt auf Keyframes); ersetzt `src`
async fn kuerzen_datei(app: &App, src: &FsPath, von: f64, bis: f64) -> anyhow::Result<()> {
    anyhow::ensure!(von.is_finite() && bis.is_finite() && von >= 0.0 && bis > von, "ungültige Kürzung");
    let tmp = src.with_extension("kurz.mp4");
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-ss", &format!("{von:.2}"), "-i"])
        .arg(src)
        .args(["-t", &format!("{:.2}", bis - von), "-map", "0:v:0", "-map", "0:a:0?", "-c:v", "libx264", "-preset", "ultrafast", "-crf", "16"])
        .args(["-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"])
        .arg(&tmp);
    let res = run_cmd(cmd, "ffmpeg (kürzen)", 300).await;
    if res.is_err() || !tmp.exists() {
        let _ = tokio::fs::remove_file(&tmp).await;
        return res.and(Err(anyhow::anyhow!("keine Datei geschrieben")));
    }
    tokio::fs::rename(&tmp, src).await?;
    Ok(())
}

pub async fn run_cmd(mut cmd: tokio::process::Command, what: &str, timeout_s: u64) -> anyhow::Result<()> {
    cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| anyhow::anyhow!("{what} nicht startbar: {e}"))?;
    let out = tokio::time::timeout(Duration::from_secs(timeout_s), child.wait_with_output())
        .await
        .map_err(|_| anyhow::anyhow!("{what}: Zeitlimit überschritten"))??;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = err.lines().rev().take(3).collect();
        anyhow::bail!("{what} fehlgeschlagen: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" | "));
    }
    Ok(())
}

pub async fn download_clip(app: &App, url: &str, dest: &FsPath) -> anyhow::Result<()> {
    if !url.starts_with("https://") {
        anyhow::bail!("ungültige Clip-URL");
    }
    let mut cmd = tokio::process::Command::new(YTDLP.get().unwrap_or(&app.cfg.ytdlp_bin));
    cmd.args(["--no-playlist", "--no-progress", "-q", "--no-warnings", "--force-overwrites", "-f", "best[ext=mp4]/best", "-o"])
        .arg(dest)
        .arg("--")
        .arg(url);
    run_cmd(cmd, "yt-dlp", 300).await?;
    if !dest.exists() {
        anyhow::bail!("yt-dlp hat keine Datei geschrieben");
    }
    Ok(())
}

/// Zeitlimit fürs Laden eines Stream-Ausschnitts zum Ansehen (480p, max. ~4 min)
const VOD_ANSEHEN_S: u64 = 150;

/// Ausschnitt aus einer Stream-Aufzeichnung (VOD) laden; `max_h` begrenzt die Auflösung (zum Ansehen reicht 480p)
pub async fn download_vod(app: &App, video_id: &str, from: f64, to: f64, dest: &FsPath, max_h: Option<u32>) -> anyhow::Result<()> {
    if !crate::video::valid_video_id(video_id) || !(from >= 0.0 && to > from) {
        anyhow::bail!("ungültiger Stream-Ausschnitt");
    }
    let format = max_h.map(|h| format!("best[height<={h}]/best")).unwrap_or_else(|| "best".into());
    let mut cmd = tokio::process::Command::new(YTDLP.get().unwrap_or(&app.cfg.ytdlp_bin));
    cmd.args(["--no-playlist", "--no-progress", "-q", "--no-warnings", "--force-overwrites", "-f", &format])
        .args(["--download-sections", &format!("*{from:.0}-{to:.0}"), "-o"])
        .arg(dest)
        .arg("--")
        .arg(format!("https://www.twitch.tv/videos/{video_id}"));
    // zum Ansehen (max_h) reicht ein kurzes Limit – sonst hängt die Prüfung 10 Minuten an einem kaputten Stream
    run_cmd(cmd, "yt-dlp (Stream)", if max_h.is_some() { VOD_ANSEHEN_S } else { 600 }).await?;
    if !dest.exists() {
        anyhow::bail!("yt-dlp hat keine Datei geschrieben");
    }
    Ok(())
}

/// Hochformat 1080×1920 nach Sonnets Bildaufteilung (gleicher Filter wie die Vorschau)
async fn render(
    app: &App,
    src: &FsPath,
    out: &FsPath,
    channel: &str,
    bild: &crate::bild::Bild,
    q: &Quelle,
    cover: Option<&FsPath>,
) -> anyhow::Result<()> {
    // Thumbnail als erstes Bild nur, wenn eingeschaltet
    let cover = cover.filter(|_| app.state.lock().unwrap().settings.cover_im_video);
    // eigene Untertitel im Stream → unsere weglassen (Piepen bleibt); Hook oben am Anfang, wenn eingeschaltet
    // Stil „Marker“: gemalter Streifen als eigenes Video, wird im Render aufgelegt; klappt das nicht → klassische ASS-Untertitel
    let stil = app.state.lock().unwrap().settings.untertitel_stil.clone();
    let mov_pfad = out.with_extension("ut.mov");
    let marker = stil != "klassisch"
        && !bild.untertitel_im_bild
        && !q.ton.woerter.is_empty()
        && crate::untertitel::marker(app, &q.ton.woerter, stil == "marker_tuerkis", &mov_pfad).await;
    let einbl: &[crate::untertitel::Einbl] = if bild.untertitel_im_bild || marker { &[] } else { &q.ton.einbl };
    let hook = if app.state.lock().unwrap().settings.hook { bild.hook.as_str() } else { "" };
    let geteilt = bild.layout == crate::bild::Layout::Geteilt;
    // Hook im selben gemalten Stil wie Untertitel und Thumbnail (eigener kurzer Streifen); klappt das nicht → ASS-Hook
    let hook_pfad = out.with_extension("hook.mov");
    let hook_gemalt =
        stil != "klassisch" && !hook.is_empty() && crate::untertitel::marker_hook(app, hook, stil == "marker_tuerkis", &hook_pfad).await;
    let hook_mov = hook_gemalt.then(|| (hook_pfad.as_path(), (if geteilt { 720 } else { 360 }) - crate::untertitel::HOOK_MITTE));
    let hook = if hook_gemalt { "" } else { hook };
    let ass_pfad = out.with_extension("ass");
    let ass = if (einbl.is_empty() && hook.is_empty()) || !crate::untertitel::pfad_ok(&ass_pfad) {
        None
    } else {
        let text = crate::untertitel::ass(einbl, hook, geteilt);
        match tokio::fs::write(&ass_pfad, text).await {
            Ok(()) => Some(ass_pfad.as_path()),
            Err(e) => {
                tracing::warn!("Untertitel-Datei nicht schreibbar: {e}");
                None
            }
        }
    };
    // mit zweiter Sicht stehen beide Kanäle unten
    let kanaele = match &q.duo {
        Some(d) => format!("{channel}+{d}"),
        None => channel.to_string(),
    };
    let res = render_mit(app, src, out, &kanaele, bild, q, ass, marker.then_some(mov_pfad.as_path()), hook_mov, cover).await;
    if marker {
        let _ = tokio::fs::remove_file(&mov_pfad).await;
    }
    if hook_gemalt {
        let _ = tokio::fs::remove_file(&hook_pfad).await;
    }
    if ass.is_some() {
        let _ = tokio::fs::remove_file(&ass_pfad).await;
    }
    res
}

#[allow(clippy::too_many_arguments)]
async fn render_mit(
    app: &App,
    src: &FsPath,
    out: &FsPath,
    channel: &str,
    bild: &crate::bild::Bild,
    q: &Quelle,
    ass: Option<&FsPath>,
    marker: Option<&FsPath>,
    hook: Option<(&FsPath, i32)>,
    cover: Option<&FsPath>,
) -> anyhow::Result<()> {
    let outro = outro(app).await;
    let intro = intro(app, bild).await;
    let src_ton = crate::video::has_audio(src).await;
    let outro_ton = match &outro {
        Some((d, _)) => crate::video::has_audio(FsPath::new(d)).await,
        None => false,
    };
    let intro_ton = match &intro {
        Some((d, _)) => crate::video::has_audio(FsPath::new(d)).await,
        None => false,
    };
    let font = crate::bild::font();
    // PC-Helfer (falls da): gleiche Argumente, nur mit festen relativen Namen in seinem Arbeitsordner.
    // Mit Spoiler-Warnung rendert der Server selbst (der Helfer kennt nur src/outro, seine Positivliste lehnt mehr ab).
    if intro.is_none() && crate::helfer::online(app) {
        let mut dateien = vec![("src.mp4".to_string(), src.to_path_buf())];
        if let Some(p) = ass {
            dateien.push(("ut.ass".into(), p.to_path_buf()));
        }
        if let Some(f) = font {
            dateien.push(("font.ttf".into(), f.into()));
        }
        if let Some(m) = marker {
            dateien.push(("ut.mov".into(), m.to_path_buf()));
        }
        // kennt erst die neue exe (alte lehnt ab → Server rendert)
        if let Some((h, _)) = hook {
            dateien.push(("hook.mov".into(), h.to_path_buf()));
        }
        if let Some((d, _)) = &outro {
            dateien.push(("outro.mp4".into(), d.into()));
        }
        // kennt erst die neue exe (alte lehnt ab → Server rendert)
        if let Some(c) = cover {
            dateien.push(("cover.jpg".into(), c.to_path_buf()));
        }
        let r = Render {
            graph: crate::bild::filter(bild, q.aus.as_ref(), ass.map(|_| FsPath::new("ut.ass")), channel, font.map(|_| "font.ttf")),
            piep: &q.ton.piep,
            src: "src.mp4",
            src_ton,
            outro: outro.as_ref().map(|(_, l)| ("outro.mp4", *l, outro_ton)),
            intro: None,
            marker: marker.map(|_| "ut.mov"),
            hook: hook.map(|(_, y)| ("hook.mov", y)),
            cover: cover.map(|_| "cover.jpg"),
            out: "out.mp4",
        };
        if crate::helfer::ausfuehren(app, crate::helfer::Art::Render, true, dateien, r.args(), "out.mp4", out, 45, 900).await {
            return Ok(());
        }
    }
    let marker_s = marker.map(|m| m.to_string_lossy().into_owned());
    let hook_s = hook.map(|(h, y)| (h.to_string_lossy().into_owned(), y));
    let cover_s = cover.map(|m| m.to_string_lossy().into_owned());
    let r = Render {
        graph: crate::bild::filter(bild, q.aus.as_ref(), ass, channel, font),
        piep: &q.ton.piep,
        src: &src.to_string_lossy(),
        src_ton,
        outro: outro.as_ref().map(|(d, l)| (d.as_str(), *l, outro_ton)),
        intro: intro.as_ref().map(|(d, l)| (d.as_str(), *l, intro_ton)),
        marker: marker_s.as_deref(),
        hook: hook_s.as_ref().map(|(h, y)| (h.as_str(), *y)),
        cover: cover_s.as_deref(),
        out: &out.to_string_lossy(),
    };
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(r.args());
    run_cmd(cmd, "ffmpeg", 900).await
}

/// alles für einen ffmpeg-Lauf – hier mit echten Pfaden, für den PC-Helfer mit festen Namen
struct Render<'a> {
    /// Bild-Filterkette aus `bild::filter` (Ausgang [v])
    graph: String,
    piep: &'a [(f64, f64)],
    src: &'a str,
    src_ton: bool,
    /// (Datei, Länge, hat Ton)
    outro: Option<(&'a str, f64, bool)>,
    /// Spoiler-Warnung davor (Datei, Länge, hat Ton)
    intro: Option<(&'a str, f64, bool)>,
    /// gemalte Marker-Untertitel: durchsichtiger Streifen (letzter Eingang), liegt ab `bild::MARKER_Y` über dem Hauptteil
    marker: Option<&'a str>,
    /// gemalter Hook: durchsichtiger Streifen (Eingang nach dem Marker-Streifen), Oberkante y; endet nach `HOOK_S` von selbst
    hook: Option<(&'a str, i32)>,
    /// Thumbnail (1080×1920): liegt die ersten `COVER_S` über dem allerersten Bild des fertigen Videos (allerletzter Eingang)
    cover: Option<&'a str>,
    out: &'a str,
}

/// so lange steht das Thumbnail ganz am Anfang (3 Bilder bei 30/s) – als erstes Bild nehmen es die Plattformen als Cover
pub const COVER_S: f64 = 0.1;

impl Render<'_> {
    /// ffmpeg-Argumente (ohne Programmnamen)
    fn args(&self) -> Vec<String> {
        let mut graph = self.graph.clone();
        // gemalte Streifen (Untertitel, dann Hook) nur über den Hauptteil (vor Warnung/Outro); Eingänge = nach src, Warnung und Outro
        let streifen: Vec<(&str, &str, i32)> =
            self.marker.iter().map(|m| (*m, "vb", crate::bild::MARKER_Y as i32)).chain(self.hook.iter().map(|h| (h.0, "vh", h.1))).collect();
        let streifen = if self.graph.ends_with("[v]") { streifen } else { Vec::new() };
        let erster = 1 + usize::from(self.intro.is_some()) + usize::from(self.outro.is_some());
        for (i, (_, k, y)) in streifen.iter().enumerate() {
            if let Some(g) = graph.strip_suffix("[v]") {
                graph = format!("{g}[{k}];[{k}][{}:v]overlay=x=0:y={y}:eof_action=pass,format=yuv420p[v]", erster + i);
            }
        }
        // Schimpfwörter überpiepen (Spannen kommen nur vor, wenn Ton erkannt wurde, also eine Tonspur da ist)
        let ton = crate::untertitel::ton_filter(self.piep);
        if let Some(t) = &ton {
            graph = format!("{graph};{t}");
        }
        let mut a: Vec<String> = ["-hide_banner", "-loglevel", "error", "-y"].map(String::from).to_vec();
        let (v, au);
        if self.outro.is_some() || self.intro.is_some() {
            // Spoiler-Warnung davor / Outro dahinter: alle Teile auf dasselbe Format bringen, dann aneinanderhängen
            // (nur feste Werte, keine fremden Texte)
            let haupt_ton = if ton.is_some() {
                "[a]".to_string()
            } else if self.src_ton {
                "[0:a]".to_string()
            } else {
                // ohne Ton: kurze Stille, concat füllt bis zum Ende des Bilds auf
                graph = format!("{graph};anullsrc=r=44100:cl=stereo,atrim=duration=0.1[stille]");
                "[stille]".to_string()
            };
            // (Kürzel, Datei, Länge, hat Ton) in der Reihenfolge der Eingänge: erst Warnung, dann Outro
            let teile: Vec<(&str, &str, f64, bool)> =
                self.intro.iter().map(|t| ("i", t.0, t.1, t.2)).chain(self.outro.iter().map(|t| ("o", t.0, t.1, t.2))).collect();
            let mut toene = Vec::new();
            for (nr, (k, _, _, hat_ton)) in teile.iter().enumerate() {
                toene.push(if *hat_ton {
                    format!("[{}:a]", nr + 1)
                } else {
                    graph = format!("{graph};anullsrc=r=44100:cl=stereo,atrim=duration=0.1[{k}stille]");
                    format!("[{k}stille]")
                });
            }
            graph = format!("{graph};[v]fps=30,setsar=1,format=yuv420p[hv];{haupt_ton}{AFMT}[ha]");
            for (nr, (k, _, _, _)) in teile.iter().enumerate() {
                graph = format!(
                    "{graph};[{}:v]scale=1080:1920:force_original_aspect_ratio=decrease,pad=1080:1920:(ow-iw)/2:(oh-ih)/2,fps=30,setsar=1,format=yuv420p[{k}v];\
                     {}{AFMT}[{k}a]",
                    nr + 1,
                    toene[nr]
                );
            }
            let vor = if self.intro.is_some() { "[iv][ia]" } else { "" };
            let nach = if self.outro.is_some() { "[ov][oa]" } else { "" };
            graph = format!("{graph};{vor}[hv][ha]{nach}concat=n={}:v=1:a=1[vo][ao]", teile.len() + 1);
            // Gesamtlänge bleibt ≤ 180 s
            let extra: f64 = teile.iter().map(|t| t.2).sum();
            a.extend(["-t".into(), format!("{:.2}", (180.0 - extra).max(5.0)), "-i".into(), self.src.into()]);
            for (_, datei, _, _) in &teile {
                a.extend(["-i".into(), datei.to_string()]);
            }
            (v, au) = ("[vo]", "[ao]");
        } else {
            a.extend(["-t".into(), "180".into(), "-i".into(), self.src.into()]);
            (v, au) = ("[v]", if ton.is_some() { "[a]" } else { "0:a?" });
        }
        let mut eingaenge = 1 + usize::from(self.intro.is_some()) + usize::from(self.outro.is_some());
        for (datei, _, _) in &streifen {
            a.extend(["-i".into(), datei.to_string()]);
            eingaenge += 1;
        }
        let mut v = v;
        if let Some(c) = self.cover {
            // über das allererste Bild (auch über die Spoiler-Warnung); Ton und alle Zeiten bleiben, wie sie sind
            a.extend(["-i".into(), c.into()]);
            graph = format!(
                "{graph};[{eingaenge}:v]scale=1080:1920,setsar=1[cb];{v}[cb]overlay=x=0:y=0:enable='lt(t,{COVER_S})',format=yuv420p[vc]"
            );
            v = "[vc]";
        }
        a.extend(["-filter_complex".into(), graph, "-map".into(), v.into(), "-map".into(), au.into()]);
        a.extend(
            ["-c:v", "libx264", "-preset", "veryfast", "-crf", "21", "-r", "30", "-c:a", "aac", "-b:a", "160k", "-ar", "44100", "-movflags", "+faststart"]
                .map(String::from),
        );
        a.push(self.out.into());
        a
    }
}

/// Ton beider Teile gleich machen (concat braucht gleiches Format)
const AFMT: &str = "aresample=44100,aformat=sample_fmts=fltp:channel_layouts=stereo";

/// Outro (Datei, Länge in s), wenn eingeschaltet und vorhanden
pub async fn outro(app: &App) -> Option<(String, f64)> {
    if !app.state.lock().unwrap().settings.outro || app.cfg.outro_file.is_empty() {
        return None;
    }
    let datei = app.cfg.outro_file.clone();
    let laenge = crate::video::probe_duration(FsPath::new(&datei)).await?;
    Some((datei, laenge))
}

/// Spoiler-Warnung (Datei, Länge in s) – nur wenn Sonnet den Clip als Spoiler gemeldet hat, eingeschaltet und vorhanden
pub async fn intro(app: &App, bild: &crate::bild::Bild) -> Option<(String, f64)> {
    if !bild.spoiler || !app.state.lock().unwrap().settings.spoiler_intro || app.cfg.spoiler_file.is_empty() {
        return None;
    }
    let datei = app.cfg.spoiler_file.clone();
    let laenge = crate::video::probe_duration(FsPath::new(&datei)).await?;
    Some((datei, laenge))
}

/// Größen für den Chunk-Upload: (chunk_size, Anzahl) – der Rest kommt in den letzten Chunk
pub fn chunking(size: u64) -> (u64, u64) {
    if size <= MAX_CHUNK {
        return (size, 1);
    }
    let count = size / CHUNK;
    (CHUNK, count.max(1))
}

async fn upload(app: &App, file: &FsPath) -> anyhow::Result<(String, String)> {
    let token = access_token(app).await?;
    let data = tokio::fs::read(file).await?;
    let size = data.len() as u64;
    if size < 1024 {
        anyhow::bail!("gerenderte Datei ist leer");
    }
    let (chunk, count) = chunking(size);
    let http = &app.twitch.http;
    let init: Value = http
        .post(format!("{}/post/publish/inbox/video/init/", app.cfg.tiktok_api))
        .bearer_auth(&token)
        .json(&json!({"source_info": {"source": "FILE_UPLOAD", "video_size": size, "chunk_size": chunk, "total_chunk_count": count}}))
        .send()
        .await?
        .json()
        .await?;
    check_error(&init)?;
    let upload_url = init["data"]["upload_url"].as_str().ok_or_else(|| anyhow::anyhow!("TikTok: keine upload_url"))?.to_string();
    let publish_id = init["data"]["publish_id"].as_str().unwrap_or("").to_string();

    for i in 0..count {
        let start = i * chunk;
        let end = if i + 1 == count { size } else { start + chunk }; // exklusiv
        let res = http
            .put(&upload_url)
            .header("Content-Type", "video/mp4")
            .header("Content-Range", format!("bytes {}-{}/{}", start, end - 1, size))
            .body(data[start as usize..end as usize].to_vec())
            .timeout(Duration::from_secs(600))
            .send()
            .await?;
        if !res.status().is_success() {
            let s = res.status();
            anyhow::bail!("Upload-Teil {}/{} abgelehnt: {} {}", i + 1, count, s, res.text().await.unwrap_or_default().chars().take(200).collect::<String>());
        }
    }

    // Status abfragen, bis der Entwurf im Postfach ist (oder wir es aufgeben, nachzusehen)
    for _ in 0..12 {
        tokio::time::sleep(Duration::from_secs(10)).await;
        let Ok(token) = access_token(app).await else { break };
        let Ok(r) = http
            .post(format!("{}/post/publish/status/fetch/", app.cfg.tiktok_api))
            .bearer_auth(&token)
            .json(&json!({"publish_id": publish_id}))
            .send()
            .await
        else {
            continue;
        };
        let Ok(v) = r.json::<Value>().await else { continue };
        match v["data"]["status"].as_str().unwrap_or("") {
            "SEND_TO_USER_INBOX" | "PUBLISH_COMPLETE" => {
                return Ok(("im_postfach".into(), "Entwurf liegt in deiner TikTok-App (Postfach) – dort fertig machen und posten".into()))
            }
            "FAILED" => anyhow::bail!("TikTok hat das Video abgelehnt: {}", v["data"]["fail_reason"].as_str().unwrap_or("unbekannt")),
            _ => {}
        }
    }
    Ok(("hochgeladen".into(), "hochgeladen, TikTok verarbeitet es noch – kommt gleich als Benachrichtigung in der App".into()))
}

fn check_error(v: &Value) -> anyhow::Result<()> {
    let code = v["error"]["code"].as_str().unwrap_or("");
    if code == "ok" {
        return Ok(());
    }
    let hint = match code {
        "spam_risk_too_many_pending_share" => " – zu viele offene Entwürfe: in der TikTok-App posten oder verwerfen",
        "scope_not_authorized" => " – TikTok neu verbinden (Upload-Recht fehlt)",
        "access_token_invalid" => " – TikTok neu verbinden",
        _ => "",
    };
    anyhow::bail!("TikTok: {} {}{hint}", if code.is_empty() { "Fehler" } else { code }, v["error"]["message"].as_str().unwrap_or(""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks() {
        assert_eq!(chunking(4_000_000), (4_000_000, 1));
        assert_eq!(chunking(MAX_CHUNK), (MAX_CHUNK, 1));
        let size = MAX_CHUNK + 123;
        let (c, n) = chunking(size);
        assert_eq!(c, CHUNK);
        assert_eq!(n, size / CHUNK);
        // letzter Chunk ≥ 5 MB und ≤ 128 MB
        let last = size - c * (n - 1);
        assert!(last >= MIN_CHUNK && last <= 2 * MAX_CHUNK);
    }
}
