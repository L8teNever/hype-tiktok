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
/// Material Symbols als SVG-Sprite (lokal, kein CDN) – wird in die Seite eingesetzt
const ICONS: &str = include_str!("../web/icons.svg");
/// PWA: Manifest, Service Worker und App-Icons
const MANIFEST: &str = include_str!("../web/manifest.webmanifest");
const SW: &str = include_str!("../web/sw.js");
const ICON_192: &[u8] = include_bytes!("../web/icon-192.png");
const ICON_512: &[u8] = include_bytes!("../web/icon-512.png");

/// CSS/JS mit Inhalts-Hash verlinken, damit Browser nach einem Update nie die alte Version nehmen
static PAGE: LazyLock<String> = LazyLock::new(|| {
    INDEX
        .replace("\"/style.css\"", &format!("\"/style.css?v={}\"", version(CSS)))
        .replace("\"/app.js\"", &format!("\"/app.js?v={}\"", version(JS)))
        .replace("<!--ICONS-->", ICONS)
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
        // kurze Adresse fürs Anmelde-Fenster von YouTube
        .route("/youtube", get(|| async { axum::response::Redirect::to("/#/youtube-anmelden") }))
        .route("/terms", get(|| async { asset("text/html; charset=utf-8", TERMS) }))
        .route("/privacy", get(|| async { asset("text/html; charset=utf-8", PRIVACY) }))
        .route("/icon.png", get(|| async { ([(header::CONTENT_TYPE, "image/png")], ICON).into_response() }))
        .route("/manifest.webmanifest", get(|| async { asset("application/manifest+json; charset=utf-8", MANIFEST) }))
        .route("/sw.js", get(|| async { asset("text/javascript; charset=utf-8", SW) }))
        .route("/icon-192.png", get(|| async { ([(header::CONTENT_TYPE, "image/png")], ICON_192).into_response() }))
        .route("/icon-512.png", get(|| async { ([(header::CONTENT_TYPE, "image/png")], ICON_512).into_response() }))
}
