//! hype-tiktok – Twitch-Clip-Scout.
//! Rust-Backend (axum) mit Weboberfläche. Claude läuft über die Claude-Code-CLI im Container:
//! Anmelden per `claude auth login` in einem Pseudo-Terminal (PTY), Bewerten per `claude -p` –
//! so wird das Claude-Abo genutzt, kein API-Key nötig.
//! Ablauf: Twitch pollen → Haiku sortiert neue Clips vor → Sonnet prüft → Treffer erscheinen auf der Seite.

mod abnahme;
mod auth;
mod bild;
mod moment;
mod claude;
mod helfer;
mod groq;
mod nvidia;
mod config;
mod cover;
mod duo;
mod sprecher;
mod statistik;
mod streamer;
mod login;
mod pipeline;
mod tiktok;
mod tiktok_web;
mod youtube_web;
mod twitch;
mod untertitel;
mod video;
mod vpn;
mod web;

use std::sync::{Arc, Mutex};

use axum::routing::{delete, get, post};
use axum::Router;
use tokio::sync::Notify;

use crate::config::Config;

#[derive(Clone)]
pub struct App {
    pub cfg: Arc<Config>,
    /// laufender Login-Prozess (`claude auth login` im PTY)
    pub login: Arc<Mutex<Option<login::Session>>>,
    pub twitch: Arc<twitch::Twitch>,
    pub state: Arc<Mutex<pipeline::PipelineState>>,
    pub runtime: Arc<Mutex<pipeline::Runtime>>,
    /// weckt die Poll-Schleife („Jetzt prüfen“, neue Einstellungen)
    pub wake: Arc<Notify>,
    /// laufender TikTok-Verbindungsversuch (OAuth-state)
    pub tiktok_auth: Arc<Mutex<Option<tiktok::PendingAuth>>>,
    /// weckt den TikTok-Arbeiter (neuer Auftrag)
    pub tiktok_wake: Arc<Notify>,
    /// immer nur ein Browser gleichzeitig (Login und Upload teilen sich das Profil)
    pub tiktok_web_lock: Arc<tokio::sync::Mutex<()>>,
    /// WireGuard-Tunnel für den TikTok-Browser
    pub vpn: Arc<vpn::Vpn>,
    /// Whisper ist CPU-lastig: höchstens so viele Läufe gleichzeitig, egal wie viele Prüfungen parallel laufen
    pub rechnen: Arc<tokio::sync::Semaphore>,
    /// PC-Helfer (Whisper/Rendern auf Simons PC, sonst hier)
    pub helfer: Arc<helfer::Helfer>,
    /// Sonnet-Schlange (läuft neben der Poll-Schleife)
    pub pruef: Arc<Mutex<pipeline::Pruefung>>,
}

/// gleichzeitige Whisper-Läufe (Server: 8 Kerne, Whisper nimmt 4 Threads)
const RECHNEN_MAX: usize = 2;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let cfg = Config::from_env()?;
    let app = App {
        state: Arc::new(Mutex::new(pipeline::PipelineState::load(&cfg))),
        cfg: Arc::new(cfg),
        login: Default::default(),
        twitch: Arc::new(twitch::Twitch::new()),
        runtime: Default::default(),
        wake: Default::default(),
        tiktok_auth: Default::default(),
        tiktok_wake: Default::default(),
        tiktok_web_lock: Default::default(),
        vpn: Default::default(),
        rechnen: Arc::new(tokio::sync::Semaphore::new(RECHNEN_MAX)),
        helfer: Default::default(),
        pruef: Default::default(),
    };

    bild::clear_rendered(&app);
    tokio::spawn(pipeline::run_loop(app.clone()));
    tokio::spawn(tiktok::run_worker(app.clone()));
    tokio::spawn(youtube_web::run_worker(app.clone()));
    tokio::spawn(streamer::run_worker(app.clone()));
    tokio::spawn(statistik::run_worker(app.clone()));
    tokio::spawn(vpn::boot(app.clone()));

    let api = Router::new()
        .route("/health", get(|| async { "ok" }))
        .route("/session", get(auth::session).post(auth::unlock))
        .route("/auth/status", get(claude::status))
        .route("/auth/login", get(login::state).post(login::start).delete(login::cancel))
        .route("/auth/login/input", post(login::input))
        .route("/auth/token", post(claude::set_token))
        .route("/auth/logout", post(claude::logout))
        .route("/state", get(pipeline::get_state))
        .route("/settings", axum::routing::put(pipeline::put_settings))
        .route("/poll", post(pipeline::poll_now))
        .route("/hits/{id}", delete(pipeline::delete_hit))
        .route("/hits/{id}/tiktok", post(tiktok::queue_hit))
        .route("/hits/{id}/youtube", post(youtube_web::hit))
        .route("/lehren/{nr}", delete(abnahme::lehre_loeschen))
        .route("/hits/{id}/preview", get(bild::preview))
        .route("/hits/{id}/cover", get(cover::get))
        .route("/hits/{id}/preview/video", get(bild::video_get).post(bild::video_start))
        .route("/hits/{id}/preview.mp4", get(bild::video_file_get))
        .route("/tiktok/status", get(tiktok::status))
        .route("/tiktok/login", get(tiktok::login))
        .route("/tiktok/callback", get(tiktok::callback))
        .route("/tiktok/logout", post(tiktok::logout))
        .route("/tiktok/web/login", post(tiktok_web::login))
        .route("/tiktok/web/logout", post(tiktok_web::logout))
        .route("/tiktok/web/screenshot", get(tiktok_web::screenshot))
        .route("/youtube/web", get(youtube_web::status))
        .route("/youtube/web/login", post(youtube_web::login))
        .route("/youtube/web/logout", post(youtube_web::logout))
        .route("/youtube/web/settings", post(youtube_web::settings))
        .route("/youtube/web/screenshot", get(youtube_web::screenshot))
        .route("/youtube/web/fenster", get(youtube_web::fenster_status).post(youtube_web::fenster_auf))
        .route("/youtube/web/fenster/eingabe", post(youtube_web::fenster_eingabe))
        .route("/youtube/web/fenster/bild", get(youtube_web::fenster_bild_get))
        .route("/youtube/web/fenster/zu", post(youtube_web::fenster_zu))
        .route("/vpn", get(vpn::status).put(vpn::put).delete(vpn::remove))
        .route("/vpn/check", post(vpn::check))
        .route("/nvidia", get(nvidia::status).post(nvidia::setzen).delete(nvidia::entfernen))
        .route("/statistik", get(statistik::status).post(statistik::neu))
        .route("/streamer", get(streamer::status))
        .route("/streamer/{kanal}", post(streamer::neu))
        .route("/streamer/{kanal}/{nr}", delete(streamer::fakt_loeschen))
        .route("/groq", get(groq::status).post(groq::setzen).delete(groq::entfernen))
        .route("/helfer", get(helfer::status))
        .route("/helfer/token", post(helfer::token_neu))
        .route("/helfer/auftrag", get(helfer::abholen))
        .route("/helfer/auftrag/modell", get(helfer::modell))
        .route("/helfer/auftrag/{id}/datei/{name}", get(helfer::datei))
        .route("/helfer/auftrag/{id}/lebt", post(helfer::lebt))
        .route("/helfer/auftrag/{id}/ergebnis", post(helfer::ergebnis).layer(helfer::body_limit()))
        .route("/helfer/auftrag/{id}/fehler", post(helfer::fehler));

    let router = Router::new()
        .nest("/api", api)
        .merge(web::routes())
        .layer(axum::middleware::from_fn_with_state(app.clone(), auth::guard))
        .with_state(app.clone());

    let addr = format!("0.0.0.0:{}", app.cfg.port);
    tracing::info!("hype-tiktok läuft auf http://{addr}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(listener, router)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    Ok(())
}
