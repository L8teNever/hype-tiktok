//! Optionaler Seitenschutz per APP_PASSWORD (Cookie). Ohne Passwort ist alles offen –
//! dann die Seite z. B. mit Cloudflare Access absichern, sonst chattet jeder über dein Claude-Abo.

use axum::extract::{Request, State};
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};

use crate::App;

const COOKIE: &str = "ht_auth";

fn expected(pw: &str) -> String {
    hex::encode(Sha256::digest(format!("hype-tiktok:{pw}").as_bytes()))
}

fn has_cookie(req_cookie: Option<&str>, pw: &str) -> bool {
    let want = expected(pw);
    req_cookie
        .unwrap_or("")
        .split(';')
        .filter_map(|c| c.trim().split_once('='))
        .any(|(k, v)| k == COOKIE && v == want)
}

pub async fn guard(State(app): State<App>, req: Request, next: Next) -> Response {
    let Some(pw) = app.cfg.password.as_deref() else {
        return next.run(req).await;
    };
    let path = req.uri().path();
    // PC-Helfer prüft seinen eigenen Schlüssel (helfer.rs)
    let open = !path.starts_with("/api/") || path == "/api/health" || path == "/api/session" || path.starts_with("/api/helfer/auftrag");
    let cookie = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok());
    if open || has_cookie(cookie, pw) {
        return next.run(req).await;
    }
    (StatusCode::UNAUTHORIZED, Json(json!({"error": "Passwort nötig"}))).into_response()
}

pub async fn session(State(app): State<App>, headers: axum::http::HeaderMap) -> Json<serde_json::Value> {
    let cookie = headers.get(header::COOKIE).and_then(|v| v.to_str().ok());
    let unlocked = app.cfg.password.as_deref().is_none_or(|pw| has_cookie(cookie, pw));
    Json(json!({"password_required": app.cfg.password.is_some(), "unlocked": unlocked}))
}

#[derive(Deserialize)]
pub struct Unlock {
    password: String,
}

pub async fn unlock(State(app): State<App>, Json(body): Json<Unlock>) -> Response {
    match app.cfg.password.as_deref() {
        Some(pw) if pw == body.password => {
            let c = format!("{COOKIE}={}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000", expected(pw));
            ([(header::SET_COOKIE, c)], Json(json!({"ok": true}))).into_response()
        }
        Some(_) => (StatusCode::UNAUTHORIZED, Json(json!({"error": "Falsches Passwort"}))).into_response(),
        None => Json(json!({"ok": true})).into_response(),
    }
}
