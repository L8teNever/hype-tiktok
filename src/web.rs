//! Die Seite (HTML/CSS/JS) ist ins Binary eingebettet – das Image braucht nur die eine Datei.

use std::sync::LazyLock;

use axum::http::header;
use axum::response::IntoResponse;
use axum::routing::get;
use axum::Router;

use crate::App;

const INDEX: &str = include_str!("../web/index.html");
const CSS: &str = include_str!("../web/style.css");
const JS: &str = include_str!("../web/app.js");
// Öffentliche Seiten für die TikTok-App (Nutzungsbedingungen, Datenschutz, Icon) – in Cloudflare Access freigegeben
const TERMS: &str = include_str!("../web/terms.html");
const PRIVACY: &str = include_str!("../web/privacy.html");
const ICON: &[u8] = include_bytes!("../web/icon.png");

/// CSS/JS mit Inhalts-Hash verlinken, damit Browser nach einem Update nie die alte Version nehmen
static PAGE: LazyLock<String> = LazyLock::new(|| {
    INDEX
        .replace("\"/style.css\"", &format!("\"/style.css?v={}\"", version(CSS)))
        .replace("\"/app.js\"", &format!("\"/app.js?v={}\"", version(JS)))
});

fn version(s: &str) -> String {
    use sha2::{Digest, Sha256};
    hex::encode(&Sha256::digest(s.as_bytes())[..6])
}

fn asset(kind: &'static str, body: &'static str) -> axum::response::Response {
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "no-cache")], body).into_response()
}

pub fn routes() -> Router<App> {
    Router::new()
        .route("/", get(|| async { asset("text/html; charset=utf-8", PAGE.as_str()) }))
        .route("/style.css", get(|| async { asset("text/css; charset=utf-8", CSS) }))
        .route("/app.js", get(|| async { asset("text/javascript; charset=utf-8", JS) }))
        .route("/terms", get(|| async { asset("text/html; charset=utf-8", TERMS) }))
        .route("/privacy", get(|| async { asset("text/html; charset=utf-8", PRIVACY) }))
        .route("/icon.png", get(|| async { ([(header::CONTENT_TYPE, "image/png")], ICON).into_response() }))
}
