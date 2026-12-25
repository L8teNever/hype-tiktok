//! Claude-Login (wie in tiktokrich): `claude auth login` läuft im Hintergrund in einem echten Terminal (PTY).
//! Wir lesen den Anmelde-Link aus der Ausgabe, die Seite zeigt ihn an, der Nutzer meldet sich bei Claude an
//! und fügt den Code ein – der geht als Tastatureingabe zurück ins Terminal. Die CLI speichert den Login
//! (inkl. automatischer Erneuerung) selbst in CLAUDE_CONFIG_DIR auf dem Volume.

use std::io::{Read, Write};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Instant;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use portable_pty::{native_pty_system, Child, CommandBuilder, MasterPty, PtySize};
use regex::Regex;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::App;

const BUFFER: usize = 64 * 1024;
/// ein vergessener Login-Prozess wird nach 15 Minuten beendet
const IDLE_LIMIT_S: u64 = 15 * 60;

pub struct Session {
    _master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    child: Box<dyn Child + Send + Sync>,
    output: Arc<Mutex<Vec<u8>>>,
    started: Instant,
    exit_code: Option<u32>,
}

impl Session {
    fn start(app: &App, console: bool) -> anyhow::Result<Self> {
        let pair = native_pty_system().openpty(PtySize { rows: 40, cols: 1000, pixel_width: 0, pixel_height: 0 })?;
        let mut cmd = CommandBuilder::new(&app.cfg.claude_bin);
        cmd.args(["auth", "login", if console { "--console" } else { "--claudeai" }]);
        cmd.cwd(app.cfg.work_dir());
        cmd.env("CLAUDE_CONFIG_DIR", app.cfg.claude_dir());
        cmd.env("BROWSER", "/bin/true"); // kein Browser im Container: nur den Link ausgeben
        cmd.env("TERM", "xterm-256color");
        cmd.env("DISABLE_AUTOUPDATER", "1");
        cmd.env_remove("CLAUDE_CODE_OAUTH_TOKEN"); // ein eingefügter Token darf den echten Login nicht überdecken
        cmd.env_remove("ANTHROPIC_API_KEY");
        let child = pair.slave.spawn_command(cmd)?;
        drop(pair.slave);

        let mut reader = pair.master.try_clone_reader()?;
        let writer = pair.master.take_writer()?;
        let output = Arc::new(Mutex::new(Vec::new()));
        let out = output.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n) = reader.read(&mut buf) {
                if n == 0 {
                    break;
                }
                let mut o = out.lock().unwrap();
                o.extend_from_slice(&buf[..n]);
                let len = o.len();
                if len > BUFFER {
                    o.drain(..len - BUFFER);
                }
            }
        });
        Ok(Session { _master: pair.master, writer, child, output, started: Instant::now(), exit_code: None })
    }

    fn running(&mut self) -> bool {
        if self.exit_code.is_none() {
            if let Ok(Some(status)) = self.child.try_wait() {
                self.exit_code = Some(status.exit_code());
            }
        }
        self.exit_code.is_none()
    }

    fn kill(&mut self) {
        if self.running() {
            let _ = self.child.kill();
        }
    }

    fn view(&mut self) -> Value {
        let running = self.running();
        let raw = self.output.lock().unwrap().clone();
        let text = plain(&String::from_utf8_lossy(&raw));
        let url = URL.find(&text).map(|m| m.as_str().to_string());
        let tail: Vec<&str> = text.lines().map(str::trim_end).filter(|l| !l.is_empty()).collect();
        let tail = tail[tail.len().saturating_sub(12)..].join("\n");
        json!({
            "active": true,
            "running": running,
            "exit_code": self.exit_code,
            "url": url,
            "wants_code": running && text.contains("Paste code"),
            "output": tail,
        })
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.kill();
    }
}

static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    // OSC (z. B. Hyperlinks), CSI (Farben/Cursor), sonstige ESC-Sequenzen
    Regex::new(r"\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b\[[0-?]*[ -/]*[@-~]|\x1b[@-Z\\-_]").unwrap()
});
static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"https://\S+/oauth/authorize\S*").unwrap());

/// Terminal-Ausgabe ohne Steuerzeichen
pub fn plain(s: &str) -> String {
    ANSI.replace_all(s, "").replace('\r', "")
}

#[derive(Deserialize, Default)]
pub struct StartBody {
    #[serde(default)]
    console: bool,
}

pub async fn start(State(app): State<App>, body: Option<Json<StartBody>>) -> Result<Json<Value>, (StatusCode, String)> {
    let console = body.map(|b| b.console).unwrap_or_default();
    let mut slot = app.login.lock().unwrap();
    if let Some(old) = slot.as_mut() {
        old.kill();
    }
    *slot = None;
    let s = Session::start(&app, console).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, format!("Login nicht startbar: {e}")))?;
    *slot = Some(s);
    Ok(Json(slot.as_mut().unwrap().view()))
}

pub async fn state(State(app): State<App>) -> Json<Value> {
    let mut slot = app.login.lock().unwrap();
    match slot.as_mut() {
        Some(s) if s.started.elapsed().as_secs() > IDLE_LIMIT_S => {
            *slot = None;
            Json(json!({"active": false}))
        }
        Some(s) => Json(s.view()),
        None => Json(json!({"active": false})),
    }
}

pub async fn cancel(State(app): State<App>) -> Json<Value> {
    *app.login.lock().unwrap() = None; // Drop beendet den Prozess
    Json(json!({"ok": true}))
}

#[derive(Deserialize)]
pub struct Input {
    text: String,
}

/// Code aus dem Browser (oder sonstige Eingabe) ins Terminal tippen, Enter inklusive
pub async fn input(State(app): State<App>, Json(body): Json<Input>) -> Result<Json<Value>, (StatusCode, String)> {
    let mut slot = app.login.lock().unwrap();
    let s = slot.as_mut().filter(|s| s.exit_code.is_none()).ok_or((StatusCode::CONFLICT, "Kein Login läuft".into()))?;
    let text = body.text.trim().replace(['\r', '\n'], "");
    s.writer
        .write_all(format!("{text}\r").as_bytes())
        .and_then(|_| s.writer.flush())
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({"ok": true})))
}
