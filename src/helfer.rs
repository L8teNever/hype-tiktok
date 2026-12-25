//! PC-Helfer: ein Programm auf Simons PC (`helfer/`, Windows-exe) holt sich über WARP Rechenarbeit ab –
//! Whisper (Ton → Text) und das Rendern mit ffmpeg. Der PC wählt sich ein (Long-Poll), der Server ruft nie den PC an.
//! Alles Denken bleibt hier (Filterkette, Untertitel, Zensur, Endkontrolle, Upload); der PC führt nur fertige
//! Argumentlisten mit festen, relativen Dateinamen aus. Ist er aus, antwortet nicht oder scheitert → `false` und der
//! Aufrufer rechnet wie bisher selbst. Kein Auftrag hängt am PC fest.
//!
//! Anmeldung: Schlüssel in `/data/helfer.json` (0600), nur per `Authorization: Bearer …`, nie geloggt.
//! Die Abhol-Routen `/api/helfer/auftrag…` sind vom Seitenpasswort ausgenommen und prüfen nur diesen Schlüssel.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use axum::extract::{Path as UrlPath, Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::sync::oneshot;

use crate::App;

/// so lange gilt der PC nach seinem letzten Lebenszeichen als da (Long-Poll dauert bis zu 25 s)
const ONLINE_S: u64 = 35;
/// Long-Poll: so lange wartet die Abfrage auf einen Auftrag
const POLL_S: u64 = 25;
/// abgeholter Auftrag ohne Lebenszeichen so lange → PC weg, selbst rechnen
const STILL_S: u64 = 45;
/// größtes Ergebnis (fertiges Video ≤ 180 s)
const MAX_ERGEBNIS: u64 = 1 << 30;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Art {
    Whisper,
    Render,
}

struct Auftrag {
    art: Art,
    /// Posten/Video-Vorschau – holt der PC vor den Prüfungen ab
    vorrang: bool,
    /// Name beim PC → Datei hier
    dateien: Vec<(String, PathBuf)>,
    args: Vec<String>,
    /// Name des Ergebnisses beim PC (`out.mp4`, `ton.srt`, `ton.txt`)
    ergebnis: String,
    /// hierhin kommt das Ergebnis
    ziel: PathBuf,
    erstellt: Instant,
    abgeholt: Option<Instant>,
    lebt: Instant,
    fertig: Option<oneshot::Sender<Result<(), String>>>,
}

#[derive(Default)]
struct Inner {
    schlange: VecDeque<u64>,
    auftraege: HashMap<u64, Auftrag>,
    naechste: u64,
    zuletzt: Option<Instant>,
    /// was der PC über sich sagt (Name, Encoder) – gesäubert
    info: String,
    erledigt: u64,
    zurueck: u64,
}

#[derive(Default)]
pub struct Helfer {
    inner: Mutex<Inner>,
}

#[derive(Serialize, Deserialize, Default)]
struct Datei {
    token: String,
}

fn datei_pfad(app: &App) -> PathBuf {
    app.cfg.data_dir.join("helfer.json")
}

/// Schlüssel lesen, beim ersten Mal anlegen
pub fn token(app: &App) -> String {
    if let Some(t) = std::fs::read(datei_pfad(app)).ok().and_then(|b| serde_json::from_slice::<Datei>(&b).ok()).map(|d| d.token) {
        if t.len() >= 32 {
            return t;
        }
    }
    neuer_token(app)
}

fn neuer_token(app: &App) -> String {
    let mut buf = [0u8; 32];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        use std::io::Read;
        let _ = f.read_exact(&mut buf);
    }
    let mut h = Sha256::new();
    h.update(buf);
    h.update(format!("{:?}", Instant::now()).as_bytes());
    let t = hex::encode(h.finalize());
    let pfad = datei_pfad(app);
    let _ = std::fs::write(&pfad, serde_json::to_vec(&Datei { token: t.clone() }).unwrap_or_default());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&pfad, std::fs::Permissions::from_mode(0o600));
    }
    t
}

/// Schlüssel aus dem Header prüfen (Vergleich in fester Zeit über die Hashes)
fn erlaubt(app: &App, headers: &HeaderMap) -> bool {
    let Some(got) = headers.get("authorization").and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")) else {
        return false;
    };
    let a = Sha256::digest(got.trim().as_bytes());
    let b = Sha256::digest(token(app).as_bytes());
    a.iter().zip(b.iter()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn nein() -> Response {
    (StatusCode::UNAUTHORIZED, Json(json!({"error": "falscher Schlüssel"}))).into_response()
}

/// PC hat sich gemeldet (Abfrage, Lebenszeichen)
fn gemeldet(app: &App, headers: &HeaderMap) {
    let info: String = headers
        .get("x-helfer")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .chars()
        .filter(|c| c.is_alphanumeric() || " .,:-_()·/".contains(*c))
        .take(80)
        .collect();
    let mut i = app.helfer.inner.lock().unwrap();
    i.zuletzt = Some(Instant::now());
    if !info.is_empty() {
        i.info = info;
    }
}

/// Ist der PC gerade da?
pub fn online(app: &App) -> bool {
    app.helfer.inner.lock().unwrap().zuletzt.is_some_and(|t| t.elapsed() < Duration::from_secs(ONLINE_S))
}

/// Auftrag an den PC geben und auf das Ergebnis warten. `false` = PC aus/zu langsam/Fehler → selbst rechnen.
/// `warte_s`: so lange darf der Auftrag unabgeholt liegen (PC ausgelastet → lieber selbst).
pub async fn ausfuehren(
    app: &App,
    art: Art,
    vorrang: bool,
    dateien: Vec<(String, PathBuf)>,
    args: Vec<String>,
    ergebnis: &str,
    ziel: &Path,
    warte_s: u64,
    max_s: u64,
) -> bool {
    if !online(app) {
        return false;
    }
    let _ = tokio::fs::remove_file(ziel).await;
    let (tx, mut rx) = oneshot::channel();
    let id = {
        let mut i = app.helfer.inner.lock().unwrap();
        i.naechste += 1;
        let id = i.naechste;
        let jetzt = Instant::now();
        i.auftraege.insert(
            id,
            Auftrag {
                art,
                vorrang,
                dateien,
                args,
                ergebnis: ergebnis.into(),
                ziel: ziel.to_path_buf(),
                erstellt: jetzt,
                abgeholt: None,
                lebt: jetzt,
                fertig: Some(tx),
            },
        );
        if vorrang {
            i.schlange.push_front(id);
        } else {
            i.schlange.push_back(id);
        }
        id
    };
    let start = Instant::now();
    let res = loop {
        tokio::select! {
            r = &mut rx => break r.unwrap_or_else(|_| Err("abgebrochen".into())),
            _ = tokio::time::sleep(Duration::from_secs(2)) => {}
        }
        let i = app.helfer.inner.lock().unwrap();
        let Some(a) = i.auftraege.get(&id) else { break Err("verschwunden".into()) };
        let grund = match a.abgeholt {
            None if a.erstellt.elapsed() > Duration::from_secs(warte_s) => Some("nicht abgeholt"),
            Some(_) if a.lebt.elapsed() > Duration::from_secs(STILL_S) => Some("keine Rückmeldung"),
            _ if start.elapsed() > Duration::from_secs(max_s) => Some("Zeitlimit"),
            _ => None,
        };
        if let Some(g) = grund {
            break Err(g.into());
        }
    };
    {
        let mut i = app.helfer.inner.lock().unwrap();
        i.auftraege.remove(&id);
        i.schlange.retain(|x| *x != id);
        match &res {
            Ok(()) => i.erledigt += 1,
            Err(_) => i.zurueck += 1,
        }
    }
    match res {
        Ok(()) if tokio::fs::metadata(ziel).await.is_ok_and(|m| m.len() > 0) => {
            tracing::info!("PC-Helfer: {art:?} fertig nach {:.1} s", start.elapsed().as_secs_f64());
            true
        }
        Ok(()) => {
            tracing::warn!("PC-Helfer: {art:?} ohne Ergebnis – rechne selbst");
            false
        }
        Err(e) => {
            if e != "nicht abgeholt" {
                tracing::warn!("PC-Helfer: {art:?} – {e}, rechne selbst");
            }
            let _ = tokio::fs::remove_file(ziel).await;
            false
        }
    }
}

// ---------- Routen für den PC ----------

/// `GET /api/helfer/auftrag` – wartet bis zu 25 s auf Arbeit (204 = nichts zu tun)
pub async fn abholen(State(app): State<App>, headers: HeaderMap) -> Response {
    if !erlaubt(&app, &headers) {
        return nein();
    }
    let ende = Instant::now() + Duration::from_secs(POLL_S);
    loop {
        gemeldet(&app, &headers);
        {
            let mut i = app.helfer.inner.lock().unwrap();
            if let Some(id) = i.schlange.pop_front() {
                if let Some(a) = i.auftraege.get_mut(&id) {
                    a.abgeholt = Some(Instant::now());
                    a.lebt = Instant::now();
                    return Json(json!({
                        "id": id,
                        "art": a.art,
                        "vorrang": a.vorrang,
                        "dateien": a.dateien.iter().map(|(n, _)| n).collect::<Vec<_>>(),
                        "args": a.args,
                        "ergebnis": a.ergebnis,
                    }))
                    .into_response();
                }
            }
        }
        if Instant::now() >= ende {
            return StatusCode::NO_CONTENT.into_response();
        }
        tokio::time::sleep(Duration::from_millis(400)).await;
    }
}

/// Pfad einer Eingabedatei – nur Namen aus der Liste des abgeholten Auftrags
fn eingabe(app: &App, id: u64, name: &str) -> Option<PathBuf> {
    let mut i = app.helfer.inner.lock().unwrap();
    let a = i.auftraege.get_mut(&id).filter(|a| a.abgeholt.is_some())?;
    a.lebt = Instant::now();
    a.dateien.iter().find(|(n, _)| n == name).map(|(_, p)| p.clone())
}

/// `GET /api/helfer/auftrag/{id}/datei/{name}`
pub async fn datei(State(app): State<App>, UrlPath((id, name)): UrlPath<(u64, String)>, req: Request) -> Response {
    if !erlaubt(&app, req.headers()) {
        return nein();
    }
    let Some(pfad) = eingabe(&app, id, &name) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    use tower::ServiceExt;
    match tower_http::services::ServeFile::new(pfad).oneshot(req).await {
        Ok(r) => r.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// `GET /api/helfer/auftrag/modell` – Whisper-Modell des Servers für den PC (spart den Umweg über Hugging Face,
/// das hinter WARP/DNS-Filtern auf eine Sperrseite laufen kann). Nur mit Schlüssel, nur genau diese Datei.
pub async fn modell(State(app): State<App>, req: Request) -> Response {
    if !erlaubt(&app, req.headers()) {
        return nein();
    }
    let pfad = PathBuf::from(&app.cfg.whisper_model);
    if !pfad.is_file() {
        return StatusCode::NOT_FOUND.into_response();
    }
    use tower::ServiceExt;
    match tower_http::services::ServeFile::new(pfad).oneshot(req).await {
        Ok(r) => r.into_response(),
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// `POST /api/helfer/auftrag/{id}/lebt` – Lebenszeichen während der Arbeit
pub async fn lebt(State(app): State<App>, UrlPath(id): UrlPath<u64>, headers: HeaderMap) -> Response {
    if !erlaubt(&app, &headers) {
        return nein();
    }
    gemeldet(&app, &headers);
    let mut i = app.helfer.inner.lock().unwrap();
    match i.auftraege.get_mut(&id) {
        Some(a) => {
            a.lebt = Instant::now();
            Json(json!({"ok": true})).into_response()
        }
        // Auftrag gibt es nicht mehr (Server rechnet inzwischen selbst) → PC soll aufhören
        None => StatusCode::GONE.into_response(),
    }
}

/// `POST /api/helfer/auftrag/{id}/ergebnis` – Ergebnisdatei als Body (gestreamt, max. 1 GB)
pub async fn ergebnis(State(app): State<App>, UrlPath(id): UrlPath<u64>, req: Request) -> Response {
    if !erlaubt(&app, req.headers()) {
        return nein();
    }
    gemeldet(&app, req.headers());
    let ziel = {
        let i = app.helfer.inner.lock().unwrap();
        match i.auftraege.get(&id).filter(|a| a.abgeholt.is_some()) {
            Some(a) => a.ziel.clone(),
            None => return StatusCode::GONE.into_response(),
        }
    };
    let tmp = ziel.with_extension("helfer.tmp");
    let res: anyhow::Result<()> = async {
        let mut f = tokio::fs::File::create(&tmp).await?;
        let mut stream = req.into_body().into_data_stream();
        let mut groesse = 0u64;
        use futures_util::StreamExt;
        while let Some(stueck) = stream.next().await {
            let stueck = stueck?;
            groesse += stueck.len() as u64;
            if groesse > MAX_ERGEBNIS {
                anyhow::bail!("Ergebnis zu groß");
            }
            f.write_all(&stueck).await?;
            // langsamer Upload zählt als Lebenszeichen
            if let Some(a) = app.helfer.inner.lock().unwrap().auftraege.get_mut(&id) {
                a.lebt = Instant::now();
            }
        }
        f.flush().await?;
        Ok(())
    }
    .await;
    let mut i = app.helfer.inner.lock().unwrap();
    let Some(a) = i.auftraege.get_mut(&id) else {
        let _ = std::fs::remove_file(&tmp);
        return StatusCode::GONE.into_response();
    };
    let fertig = a.fertig.take();
    let r = res.map_err(|e| e.to_string()).and_then(|()| std::fs::rename(&tmp, &a.ziel).map_err(|e| e.to_string()));
    if r.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    let ok = r.is_ok();
    if let Some(tx) = fertig {
        let _ = tx.send(r);
    }
    if ok {
        Json(json!({"ok": true})).into_response()
    } else {
        StatusCode::BAD_REQUEST.into_response()
    }
}

#[derive(Deserialize)]
pub struct Fehler {
    #[serde(default)]
    fehler: String,
}

/// `POST /api/helfer/auftrag/{id}/fehler` – PC konnte nicht rechnen
pub async fn fehler(State(app): State<App>, UrlPath(id): UrlPath<u64>, headers: HeaderMap, Json(f): Json<Fehler>) -> Response {
    if !erlaubt(&app, &headers) {
        return nein();
    }
    gemeldet(&app, &headers);
    let text: String = f.fehler.chars().filter(|c| !c.is_control()).take(300).collect();
    let mut i = app.helfer.inner.lock().unwrap();
    if let Some(tx) = i.auftraege.get_mut(&id).and_then(|a| a.fertig.take()) {
        let _ = tx.send(Err(format!("PC meldet: {text}")));
    }
    Json(json!({"ok": true})).into_response()
}

// ---------- Oberfläche ----------

pub fn status_json(app: &App) -> Value {
    let i = app.helfer.inner.lock().unwrap();
    let laeuft: Vec<&str> = i
        .auftraege
        .values()
        .filter(|a| a.abgeholt.is_some())
        .map(|a| match a.art {
            Art::Whisper => "whisper",
            Art::Render => "render",
        })
        .collect();
    json!({
        "online": i.zuletzt.is_some_and(|t| t.elapsed() < Duration::from_secs(ONLINE_S)),
        "zuletzt_s": i.zuletzt.map(|t| t.elapsed().as_secs()),
        "info": i.info,
        "laeuft": laeuft,
        "wartend": i.schlange.len(),
        "erledigt": i.erledigt,
        "zurueck": i.zurueck,
    })
}

/// `GET /api/helfer` – Status und Schlüssel (nur hinter dem Seitenschutz)
pub async fn status(State(app): State<App>) -> Json<Value> {
    let mut v = status_json(&app);
    v["token"] = json!(token(&app));
    Json(v)
}

/// `POST /api/helfer/token` – neuen Schlüssel erzeugen (alter gilt nicht mehr)
pub async fn token_neu(State(app): State<App>) -> Json<Value> {
    Json(json!({"token": neuer_token(&app)}))
}

/// Ergebnis-Upload darf größer sein als axums Standard (2 MB) – nur diese eine Route
pub fn body_limit() -> axum::extract::DefaultBodyLimit {
    axum::extract::DefaultBodyLimit::disable()
}

// ---------- Aufträge bauen ----------

/// Whisper auf dem PC: `wav` (16 kHz mono) hin, Text-/SRT-Datei nach `ziel`. Nur feste Schalter aus `flags`
/// (der PC prüft sie nochmal gegen seine Liste); Modell/Threads wählt der PC selbst.
pub async fn whisper(app: &App, wav: &Path, flags: &[&str], ziel: &Path, vorrang: bool) -> bool {
    let endung = if flags.contains(&"-otxt") { "txt" } else { "srt" };
    ausfuehren(
        app,
        Art::Whisper,
        vorrang,
        vec![("ton.wav".into(), wav.to_path_buf())],
        flags.iter().map(|s| s.to_string()).collect(),
        &format!("ton.{endung}"),
        ziel,
        // Prüfungen: nur wenn der PC gleich Zeit hat, sonst rechnet der Server parallel weiter
        if vorrang { 30 } else { 8 },
        300,
    )
    .await
}
