//! TikTok über den Browser (inoffiziell): eigenes Clip-Konto, Login per Cookie, Upload über tiktok.com/tiktokstudio.
//! Kein Entwurfs-Limit und direkt gepostet (mit Beschreibung) – dafür gegen TikToks Regeln und anfällig für Seiten-Umbauten.
//! Die eigentliche Browser-Steuerung ist `scripts/tiktok-web.mjs` (Playwright); hier nur Aufruf, Zustand und API.

use std::path::{Path as FsPath, PathBuf};
use std::time::Duration;

use axum::extract::State;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::twitch::now_unix;
use crate::App;

/// Obergrenze pro Tag im Browser-Modus (mehr fällt auf)
pub const MAX_PER_DAY: u32 = 10;

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct WebState {
    /// TikTok-Name des Clip-Kontos (falls ermittelbar)
    pub user: String,
    pub at: u64,
}

fn state_file(app: &App) -> PathBuf {
    app.cfg.data_dir.join("tiktok-web.json")
}

fn profile_dir(app: &App) -> PathBuf {
    app.cfg.data_dir.join("tiktok-web-profil")
}

/// Screenshot des letzten Browser-Laufs (Erfolg oder Fehler)
fn shot_file(app: &App) -> PathBuf {
    app.cfg.work_dir().join("tiktok-web-letzter.png")
}

pub fn load(app: &App) -> Option<WebState> {
    let s = std::fs::read_to_string(state_file(app)).ok()?;
    serde_json::from_str(&s).ok()
}

pub fn connected(app: &App) -> bool {
    load(app).is_some()
}

fn disconnect(app: &App) {
    let _ = std::fs::remove_file(state_file(app));
}

/// Datei nur für den App-Nutzer lesbar schreiben (über tmp + rename)
pub fn write_private(path: &FsPath, data: &[u8]) -> anyhow::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let tmp = path.with_extension("tmp");
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(&tmp)?;
    f.write_all(data)?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// Fehler des Browser-Skripts (code z. B. „nicht_angemeldet“, „captcha“, „sichtbarkeit“)
#[derive(Debug)]
pub struct ScriptError {
    pub code: String,
    pub msg: String,
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for ScriptError {}

/// Skript starten, letzte JSON-Zeile von stdout auswerten
async fn run_script(app: &App, args: &[&FsPath], timeout_s: u64) -> anyhow::Result<Value> {
    let mut parts = app.cfg.tiktok_web_cmd.split_whitespace();
    let prog = parts.next().ok_or_else(|| anyhow::anyhow!("TIKTOK_WEB_CMD ist leer"))?;
    // VPN eingetragen → nur durch den Tunnel, sonst abbrechen (nie direkt vom Server aus)
    let proxy = crate::vpn::ensure_up(app).await?;
    let mut cmd = tokio::process::Command::new(prog);
    match proxy {
        Some(p) => cmd.env("TT_PROXY", p),
        None => cmd.env_remove("TT_PROXY"),
    };
    cmd.args(parts).args(args.iter().map(|p| p.as_os_str()));
    cmd.stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let child = cmd.spawn().map_err(|e| anyhow::anyhow!("Browser-Upload nicht startbar: {e}"))?;
    let out = tokio::time::timeout(Duration::from_secs(timeout_s), child.wait_with_output())
        .await
        .map_err(|_| anyhow::anyhow!("Browser-Upload: Zeitlimit überschritten"))??;
    let stdout = String::from_utf8_lossy(&out.stdout);
    let parsed = stdout.lines().rev().find_map(|l| serde_json::from_str::<Value>(l.trim()).ok());
    match parsed {
        Some(v) if v["ok"].as_bool() == Some(true) => Ok(v),
        Some(v) => Err(ScriptError {
            code: v["code"].as_str().unwrap_or("fehler").into(),
            msg: v["fehler"].as_str().unwrap_or("unbekannter Fehler").into(),
        }
        .into()),
        None => {
            let err = String::from_utf8_lossy(&out.stderr);
            let tail: Vec<&str> = err.lines().filter(|l| !l.trim().is_empty()).rev().take(3).collect();
            anyhow::bail!("Browser-Upload abgestürzt: {}", tail.into_iter().rev().collect::<Vec<_>>().join(" | "))
        }
    }
}

// ---------- API ----------

#[derive(Deserialize)]
pub struct LoginBody {
    cookie: String,
}

/// POST /api/tiktok/web/login – Cookie übernehmen und prüfen (der Cookie selbst wird danach gelöscht, das Profil behält die Sitzung)
pub async fn login(State(app): State<App>, Json(body): Json<LoginBody>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let err = |m: String| (StatusCode::BAD_REQUEST, Json(json!({"error": m})));
    let cookie = body.cookie.trim();
    if cookie.len() < 10 || cookie.len() > 200_000 {
        return Err(err("Bitte den Wert von „sessionid“ oder den Cookie-Export einfügen.".into()));
    }
    let _guard = app.tiktok_web_lock.lock().await;
    let file = app.cfg.data_dir.join("tiktok-web-cookie.txt");
    write_private(&file, cookie.as_bytes()).map_err(|e| err(format!("Speichern fehlgeschlagen: {e}")))?;
    let _ = std::fs::create_dir_all(app.cfg.work_dir());
    let res = run_script(&app, &[FsPath::new("login"), &file, &profile_dir(&app), &shot_file(&app)], 180).await;
    let _ = std::fs::remove_file(&file);
    match res {
        Ok(v) => {
            let st = WebState { user: v["user"].as_str().unwrap_or("").into(), at: now_unix() };
            write_private(&state_file(&app), serde_json::to_string(&st).unwrap().as_bytes()).map_err(|e| err(e.to_string()))?;
            tracing::info!("TikTok-Browser verbunden ({})", if st.user.is_empty() { "?" } else { &st.user });
            Ok(Json(json!({"ok": true, "user": st.user})))
        }
        Err(e) => Err(err(format!("{e:#}"))),
    }
}

/// POST /api/tiktok/web/logout – Sitzung (Browser-Profil) löschen
pub async fn logout(State(app): State<App>) -> Json<Value> {
    let _guard = app.tiktok_web_lock.lock().await;
    disconnect(&app);
    let _ = tokio::fs::remove_dir_all(profile_dir(&app)).await;
    Json(json!({"ok": true}))
}

/// GET /api/tiktok/web/screenshot – was der Browser zuletzt gesehen hat
pub async fn screenshot(State(app): State<App>) -> Response {
    match tokio::fs::read(shot_file(&app)).await {
        Ok(b) => ([(header::CONTENT_TYPE, "image/png"), (header::CACHE_CONTROL, "no-store")], b).into_response(),
        Err(_) => (StatusCode::NOT_FOUND, "noch kein Screenshot").into_response(),
    }
}

pub fn status_json(app: &App) -> Value {
    match load(app) {
        Some(s) => json!({"connected": true, "user": s.user, "screenshot": shot_file(app).exists()}),
        None => json!({"connected": false, "user": null, "screenshot": shot_file(app).exists()}),
    }
}

// ---------- Upload ----------

/// Beschreibung: Sonnets Hook (oder Clip-Titel) + Quelle; Hashtags getrennt (werden einzeln getippt)
pub fn caption(clip: &crate::twitch::Clip, idee: &str) -> (String, Vec<String>) {
    // „Hook:“/„Caption:“ vorne weg, dann umschließende Anführungszeichen
    let mut hook = idee.trim();
    for p in ["Hook:", "Caption:", "Hook/Caption:", "Beschreibung:"] {
        if hook.len() >= p.len() && hook.is_char_boundary(p.len()) && hook[..p.len()].eq_ignore_ascii_case(p) {
            hook = hook[p.len()..].trim();
        }
    }
    // nur wenn der ganze Text in Anführungszeichen steht (sonst bliebe bei … "Zitat" ein halbes Paar übrig)
    let q = |c: char| matches!(c, '"' | '„' | '“' | '”');
    let hook = match (hook.chars().next(), hook.chars().last()) {
        (Some(a), Some(b)) if hook.chars().count() > 1 && q(a) && q(b) && !hook[a.len_utf8()..hook.len() - b.len_utf8()].contains(q) => {
            hook[a.len_utf8()..hook.len() - b.len_utf8()].trim()
        }
        _ => hook,
    };
    let hook = if hook.is_empty() { clip.title.trim() } else { hook };
    // Hashtags aus dem Hook entfernen – die setzen wir selbst
    let hook: String = hook.split_whitespace().filter(|w| !w.starts_with('#')).collect::<Vec<_>>().join(" ");
    let name: String = clip.broadcaster_name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    let text = format!("{} 🎥 twitch.tv/{}", hook.chars().take(300).collect::<String>(), name.to_lowercase());
    let tag = |s: &str| s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase();
    let mut tags: Vec<String> = Vec::new();
    for t in [tag(&name), tag(&clip.game), "twitch".into(), "streamer".into(), "fyp".into()] {
        if !t.is_empty() && t.len() <= 30 && !tags.contains(&t) {
            tags.push(t);
        }
    }
    (text, tags)
}

/// Video über den Browser posten → (Status, Detail)
pub async fn upload(app: &App, video: &FsPath, caption: &str, tags: &[String], privat: bool) -> anyhow::Result<(String, String)> {
    let _guard = app.tiktok_web_lock.lock().await;
    let job = video.with_extension("auftrag.json");
    let body = json!({"video": video, "caption": caption, "tags": tags, "privat": privat});
    std::fs::write(&job, body.to_string())?;
    let res = run_script(app, &[FsPath::new("upload"), &job, &profile_dir(app), &shot_file(app)], 20 * 60).await;
    let _ = std::fs::remove_file(&job);
    match res {
        Ok(v) => {
            let user = v["user"].as_str().unwrap_or("");
            let wo = if user.is_empty() { "im Clip-Konto".to_string() } else { format!("bei @{user}") };
            if privat {
                Ok(("gepostet_privat".into(), format!("als „Nur ich“ gepostet {wo}")))
            } else {
                Ok(("gepostet".into(), format!("öffentlich gepostet {wo}")))
            }
        }
        Err(e) => {
            if e.downcast_ref::<ScriptError>().is_some_and(|s| s.code == "nicht_angemeldet") {
                disconnect(app);
            }
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caption_mit_tags() {
        let clip = crate::twitch::Clip {
            broadcaster_name: "Papaplatte".into(),
            game: "Counter-Strike 2".into(),
            title: "Titel".into(),
            ..Default::default()
        };
        let (text, tags) = caption(&clip, "„Wartet bis zum Ende 😱 #krass“");
        assert_eq!(text, "Wartet bis zum Ende 😱 🎥 twitch.tv/papaplatte");
        assert_eq!(tags, vec!["papaplatte", "counterstrike2", "twitch", "streamer", "fyp"]);
        let (text, _) = caption(&clip, "Hook: \"Er hat es WIRKLICH gemacht\"");
        assert_eq!(text, "Er hat es WIRKLICH gemacht 🎥 twitch.tv/papaplatte");
        let (text, _) = caption(&clip, "opens the wrong AI 💀 \"Fair enough.\"");
        assert_eq!(text, "opens the wrong AI 💀 \"Fair enough.\" 🎥 twitch.tv/papaplatte");
        let (text, _) = caption(&clip, "  ");
        assert!(text.starts_with("Titel "));
    }
}
