//! Alles rund um die Claude-Code-CLI: Umgebung, Login-Status, Abmelden, Token und ein einzelner Bewertungs-Aufruf.

use std::process::Stdio;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

use crate::config::Config;
use crate::App;

/// CLI-Aufruf mit unserem Login-Ordner
pub fn command(cfg: &Config) -> Command {
    let mut c = Command::new(&cfg.claude_bin);
    c.current_dir(cfg.work_dir())
        .env("CLAUDE_CONFIG_DIR", cfg.claude_dir())
        .env("DISABLE_AUTOUPDATER", "1")
        .env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1")
        .env("CLAUDE_CODE_DISABLE_GIT_INSTRUCTIONS", "1")
        .env_remove("ANTHROPIC_API_KEY")
        .kill_on_drop(true);
    match pasted_token(cfg) {
        Some(t) => c.env("CLAUDE_CODE_OAUTH_TOKEN", t),
        None => c.env_remove("CLAUDE_CODE_OAUTH_TOKEN"),
    };
    c
}

fn pasted_token(cfg: &Config) -> Option<String> {
    std::fs::read_to_string(cfg.token_file()).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty())
}

/// Ein Prompt, eine Antwort (Text). Clip-Titel sind fremder Text: deshalb ohne Tools, ohne MCP, ohne Session und ohne
/// Permission-Bypass. Mit `read_dir` gibt es nur `Read`, und die CLI läuft in genau diesem Ordner: Lesen ist dann nur
/// darin erlaubt, alles andere (auch Symlinks nach draußen) wird im -p-Modus verweigert – sonst könnte ein präparierter
/// Titel z. B. Tokens auslesen lassen. Nie `--allowedTools Read` pauschal setzen (gibt das ganze Dateisystem frei).
pub async fn ask(cfg: &Config, model: &str, system: &str, prompt: &str, read_dir: Option<&std::path::Path>) -> anyhow::Result<String> {
    let mut cmd = basis(cfg, model, system);
    if let Some(dir) = read_dir {
        cmd.current_dir(dir).args(["--tools", "Read"]);
    } else {
        cmd.args(["--tools", ""]);
    }
    lauf(cfg, cmd, prompt).await
}

/// Wie `ask`, aber nur mit der Websuche (Streamer-Recherche). Läuft in `dir` (frisch und leer) und hat kein Read,
/// kein WebFetch, keine Shell: Gefundenes kann also höchstens die Antwort verfälschen, nichts auslesen oder ändern.
pub async fn ask_web(cfg: &Config, model: &str, system: &str, prompt: &str, dir: &std::path::Path) -> anyhow::Result<String> {
    let mut cmd = basis(cfg, model, system);
    cmd.current_dir(dir).args(["--tools", "WebSearch", "--allowedTools", "WebSearch"]);
    lauf(cfg, cmd, prompt).await
}

fn basis(cfg: &Config, model: &str, system: &str) -> Command {
    let mut cmd = command(cfg);
    cmd.args(["-p", "--model", model, "--output-format", "json", "--no-session-persistence", "--strict-mcp-config"])
        .args(["--system-prompt", system]);
    cmd
}

async fn lauf(cfg: &Config, mut cmd: Command, prompt: &str) -> anyhow::Result<String> {
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
        .map_err(|e| anyhow::anyhow!("Claude-CLI nicht startbar ({}): {e}", cfg.claude_bin))?;
    // Prompt über stdin – keine Längengrenze für Argumente
    let mut stdin = child.stdin.take().expect("stdin");
    stdin.write_all(prompt.as_bytes()).await?;
    drop(stdin);
    let out = tokio::time::timeout(Duration::from_secs(cfg.run_timeout_s), child.wait_with_output())
        .await
        .map_err(|_| anyhow::anyhow!("Claude-CLI hat nach {} s nicht geantwortet", cfg.run_timeout_s))??;
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(text.trim()).map_err(|_| {
        let err = String::from_utf8_lossy(&out.stderr);
        let msg = if err.trim().is_empty() { text.trim().to_string() } else { err.trim().to_string() };
        anyhow::anyhow!("Claude-CLI: {}", msg.chars().take(400).collect::<String>())
    })?;
    let result = v["result"].as_str().unwrap_or_default().to_string();
    if v["is_error"] == true || !out.status.success() {
        anyhow::bail!("Claude-CLI: {}", if result.is_empty() { v["subtype"].to_string() } else { result.chars().take(400).collect() });
    }
    Ok(result)
}

/// Das erste JSON-Objekt aus einer Modell-Antwort (auch wenn es in ```json … ``` steht)
pub fn extract_json(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    serde_json::from_str(text.get(start..=end)?).ok()
}

type ApiResult = Result<Json<Value>, (StatusCode, String)>;

fn err(e: impl std::fmt::Display) -> (StatusCode, String) {
    (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
}

/// `claude auth status` liefert JSON (loggedIn, email, …) – nur das Nötige geht an den Browser
pub async fn status_value(cfg: &Config) -> Value {
    let out = command(cfg).args(["auth", "status"]).stdin(Stdio::null()).output().await;
    let Ok(out) = out else {
        return json!({"loggedIn": false, "error": format!("Claude-CLI nicht gefunden ({})", cfg.claude_bin)});
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let v: Value = serde_json::from_str(text.trim()).unwrap_or_else(|_| json!({"loggedIn": false}));
    let keep = ["loggedIn", "email", "authMethod", "subscriptionType", "orgName"];
    let mut obj: serde_json::Map<String, Value> =
        v.as_object().map(|o| o.iter().filter(|(k, _)| keep.contains(&k.as_str())).map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default();
    obj.insert("tokenLogin".into(), json!(pasted_token(cfg).is_some()));
    Value::Object(obj)
}

pub async fn status(State(app): State<App>) -> Json<Value> {
    Json(status_value(&app.cfg).await)
}

pub async fn logout(State(app): State<App>) -> ApiResult {
    let _ = std::fs::remove_file(app.cfg.token_file());
    command(&app.cfg).env_remove("CLAUDE_CODE_OAUTH_TOKEN").args(["auth", "logout"]).stdin(Stdio::null()).output().await.map_err(err)?;
    Ok(Json(json!({"ok": true})))
}

#[derive(Deserialize)]
pub struct TokenBody {
    token: String,
}

/// Alternative zum Browser-Login: Token aus `claude setup-token` (läuft 1 Jahr)
pub async fn set_token(State(app): State<App>, Json(body): Json<TokenBody>) -> ApiResult {
    let t = body.token.trim();
    if !t.starts_with("sk-ant-") {
        return Err((StatusCode::BAD_REQUEST, "Das sieht nicht nach einem Token aus `claude setup-token` aus (sk-ant-…)".into()));
    }
    std::fs::write(app.cfg.token_file(), t).map_err(err)?;
    Ok(Json(json!({"ok": true})))
}
