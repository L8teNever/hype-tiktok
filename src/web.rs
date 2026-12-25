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
}
