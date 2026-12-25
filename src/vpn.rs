//! VPN nur für den TikTok-Browser: WireGuard-Konfiguration (z. B. aus der FritzBox) einfügen →
//! `wireproxy` baut den Tunnel im Container (Userspace, ohne NET_ADMIN, ohne Änderung am Host) und bietet
//! einen SOCKS5-Proxy auf 127.0.0.1. Der Browser geht darüber raus, TikTok sieht die IP von zu Hause.
//! Ist ein VPN eingetragen, aber nicht erreichbar, wird abgebrochen – nie ohne VPN posten.
//! Der private Schlüssel landet nur in `/data/wireproxy.conf` (0600) und wird nie geloggt oder zurückgegeben.

use std::path::PathBuf;
use std::time::Duration;

use axum::extract::State;
use axum::http::StatusCode;
use axum::Json;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::App;

/// Tunnel-Prozess (nur einer startet/prüft gleichzeitig) + letzte Prüfung (für die Anzeige, blockiert nie)
#[derive(Default)]
pub struct Vpn {
    child: tokio::sync::Mutex<Option<tokio::process::Child>>,
    last: std::sync::Mutex<Last>,
}

#[derive(Default, Clone)]
struct Last {
    /// öffentliche IP laut letzter Prüfung durch den Tunnel
    ip: Option<String>,
    error: Option<String>,
    checked_at: u64,
    running: bool,
    busy: bool,
}

fn conf_file(app: &App) -> PathBuf {
    app.cfg.data_dir.join("wireproxy.conf")
}

pub fn configured(app: &App) -> bool {
    conf_file(app).exists()
}

fn proxy_url(app: &App) -> String {
    format!("socks5://127.0.0.1:{}", app.cfg.vpn_socks_port)
}

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---------- Konfiguration einlesen ----------

/// geprüfte Werte aus der eingefügten WireGuard-Konfiguration
#[derive(Debug, PartialEq)]
struct WgConf {
    private_key: String,
    address: Vec<String>,
    dns: Vec<String>,
    mtu: Option<u32>,
    public_key: String,
    preshared_key: Option<String>,
    endpoint: String,
    keepalive: u32,
}

/// WireGuard-Schlüssel: 32 Byte Base64 = 44 Zeichen mit „=“ am Ende
fn valid_key(k: &str) -> bool {
    k.len() == 44 && k.ends_with('=') && k[..43].chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/')
}

/// nur IPv4 (der Tunnel läuft rein über IPv4, FritzBox-IPv6 ist oft nur ULA)
fn ipv4_net(s: &str) -> Option<String> {
    let (ip, mask) = s.split_once('/').unwrap_or((s, "32"));
    let ip: std::net::Ipv4Addr = ip.trim().parse().ok()?;
    let mask: u8 = mask.trim().parse().ok().filter(|m| *m <= 32)?;
    Some(format!("{ip}/{mask}"))
}

/// Endpoint „host:port“ (DynDNS-Name, IPv4 oder [IPv6])
fn valid_endpoint(e: &str) -> bool {
    let Some((host, port)) = e.rsplit_once(':') else { return false };
    if port.parse::<u16>().map_or(true, |p| p == 0) || host.is_empty() || host.len() > 253 {
        return false;
    }
    if let Some(v6) = host.strip_prefix('[').and_then(|h| h.strip_suffix(']')) {
        return v6.parse::<std::net::Ipv6Addr>().is_ok();
    }
    host.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
}

fn split_list(v: &str) -> impl Iterator<Item = &str> {
    v.split(',').map(str::trim).filter(|s| !s.is_empty())
}

fn parse_conf(text: &str) -> Result<WgConf, String> {
    let mut section = String::new();
    let (mut pk, mut pubk, mut psk, mut endpoint, mut mtu, mut keepalive) = (None, None, None, None, None, None);
    let (mut address, mut dns, mut allowed) = (Vec::new(), Vec::new(), Vec::new());
    let mut peers = 0;
    for line in text.lines() {
        let line = line.split(['#', ';']).next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            section = line.trim_matches(['[', ']']).trim().to_lowercase();
            if section == "peer" {
                peers += 1;
            }
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim().to_lowercase(), v.trim());
        match (section.as_str(), k.as_str()) {
            ("interface", "privatekey") => pk = Some(v.to_string()),
            ("interface", "address") => address.extend(split_list(v).filter_map(ipv4_net)),
            // „DNS = fritz.box“ ist nur eine Suchdomain → nur IPv4-Adressen behalten
            ("interface", "dns") => dns.extend(split_list(v).filter(|d| d.parse::<std::net::Ipv4Addr>().is_ok()).map(String::from)),
            ("interface", "mtu") => mtu = v.parse::<u32>().ok().filter(|m| (1200..=1500).contains(m)),
            ("peer", "publickey") => pubk = Some(v.to_string()),
            ("peer", "presharedkey") => psk = Some(v.to_string()),
            ("peer", "endpoint") => endpoint = Some(v.to_string()),
            ("peer", "allowedips") => allowed.extend(split_list(v).map(String::from)),
            ("peer", "persistentkeepalive") => keepalive = v.parse::<u32>().ok().filter(|k| *k <= 600),
            _ => {}
        }
    }
    let pk = pk.ok_or("[Interface] mit PrivateKey fehlt – bitte die ganze Konfigurationsdatei einfügen.")?;
    if !valid_key(&pk) {
        return Err("PrivateKey sieht nicht wie ein WireGuard-Schlüssel aus.".into());
    }
    if peers != 1 {
        return Err("Es muss genau ein [Peer] (die FritzBox) drinstehen.".into());
    }
    let pubk = pubk.filter(|k| valid_key(k)).ok_or("PublicKey im [Peer] fehlt oder ist ungültig.")?;
    if psk.as_deref().is_some_and(|k| !valid_key(k)) {
        return Err("PresharedKey ist ungültig.".into());
    }
    let endpoint = endpoint.filter(|e| valid_endpoint(e)).ok_or("Endpoint (z. B. xyz.myfritz.net:51820) fehlt oder ist ungültig.")?;
    if address.is_empty() {
        return Err("Address mit einer IPv4-Adresse fehlt (z. B. 192.168.178.201/24).".into());
    }
    if !allowed.iter().any(|a| a == "0.0.0.0/0") {
        return Err("AllowedIPs muss 0.0.0.0/0 enthalten – in der FritzBox beim Einrichten „Gesamten Internetverkehr über VPN senden“ wählen.".into());
    }
    if dns.is_empty() {
        // ohne DNS-Eintrag Cloudflare fragen (läuft auch durch den Tunnel)
        dns.push("1.1.1.1".into());
    }
    Ok(WgConf { private_key: pk, address, dns, mtu, public_key: pubk, preshared_key: psk, endpoint, keepalive: keepalive.unwrap_or(25).max(15) })
}

/// eigene wireproxy-Konfiguration (nur geprüfte Werte, nie der eingefügte Text)
fn render(c: &WgConf, port: u16) -> String {
    let mut s = format!("[Interface]\nPrivateKey = {}\nAddress = {}\nDNS = {}\n", c.private_key, c.address.join(", "), c.dns.join(", "));
    if let Some(m) = c.mtu {
        s += &format!("MTU = {m}\n");
    }
    s += &format!("\n[Peer]\nPublicKey = {}\n", c.public_key);
    if let Some(p) = &c.preshared_key {
        s += &format!("PresharedKey = {p}\n");
    }
    s += &format!("Endpoint = {}\nAllowedIPs = 0.0.0.0/0\nPersistentKeepalive = {}\n", c.endpoint, c.keepalive);
    s += &format!("\n[Socks5]\nBindAddress = 127.0.0.1:{port}\n");
    s
}

/// Endpoint (ohne Port) aus der gespeicherten Datei – nur zur Anzeige
fn endpoint_host(app: &App) -> Option<String> {
    let text = std::fs::read_to_string(conf_file(app)).ok()?;
    let ep = text.lines().find_map(|l| l.strip_prefix("Endpoint = "))?;
    Some(ep.rsplit_once(':').map_or(ep, |(h, _)| h).to_string())
}

// ---------- Prozess + Prüfung ----------

type ChildSlot = Option<tokio::process::Child>;

async fn stop(v: &mut ChildSlot) {
    if let Some(mut c) = v.take() {
        let _ = c.kill().await;
    }
}

fn spawn(app: &App) -> anyhow::Result<tokio::process::Child> {
    // Ausgaben verwerfen: Fehlermeldungen von wireproxy können Zeilen der Konfiguration enthalten
    tokio::process::Command::new(&app.cfg.wireproxy_bin)
        .args(["-s", "-c"])
        .arg(conf_file(app))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| anyhow::anyhow!("wireproxy nicht startbar: {e}"))
}

/// einmal durch den Tunnel fragen, welche IP die Gegenseite sieht (curl kann SOCKS, reqwest hier nicht)
async fn fetch_ip(app: &App) -> anyhow::Result<String> {
    let out = tokio::process::Command::new("curl")
        .args(["-fsS", "-m", "8", "--socks5-hostname"])
        .arg(format!("127.0.0.1:{}", app.cfg.vpn_socks_port))
        .arg(&app.cfg.vpn_check_url)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output()
        .await?;
    let body = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || body.parse::<std::net::IpAddr>().is_err() {
        anyhow::bail!("kein Durchkommen durch den Tunnel");
    }
    Ok(body)
}

/// Erklärung, falls die FritzBox gar nicht über IPv4 erreichbar ist (DS-Lite)
async fn endpoint_hint(app: &App) -> String {
    let Some(text) = std::fs::read_to_string(conf_file(app)).ok() else { return String::new() };
    let Some(ep) = text.lines().find_map(|l| l.strip_prefix("Endpoint = ")) else { return String::new() };
    match tokio::net::lookup_host(ep.to_string()).await {
        Err(_) => " – der Name der FritzBox lässt sich nicht auflösen (MyFRITZ/DynDNS prüfen)".into(),
        Ok(addrs) => {
            let addrs: Vec<_> = addrs.collect();
            if !addrs.is_empty() && addrs.iter().all(|a| a.is_ipv6()) {
                " – die FritzBox hat nur IPv6 (DS-Lite?), der Server erreicht sie so nicht".into()
            } else {
                " – kommt keine Verbindung zustande (FritzBox an? Port-Freigabe/UDP?)".into()
            }
        }
    }
}

/// Tunnel (neu) starten und prüfen; Handshake darf ein paar Sekunden dauern
async fn start_and_check(app: &App, v: &mut ChildSlot) -> anyhow::Result<String> {
    stop(v).await;
    *v = Some(spawn(app)?);
    let mut last = anyhow::anyhow!("kein Durchkommen durch den Tunnel");
    for _ in 0..3 {
        tokio::time::sleep(Duration::from_millis(1500)).await;
        if let Some(c) = v.as_mut() {
            if let Ok(Some(st)) = c.try_wait() {
                *v = None;
                anyhow::bail!("wireproxy ist beendet ({st}) – Konfiguration ungültig?");
            }
        }
        match fetch_ip(app).await {
            Ok(ip) => return Ok(ip),
            Err(e) => last = e,
        }
    }
    Err(last)
}

fn record(app: &App, res: &anyhow::Result<String>) {
    let mut l = app.vpn.last.lock().unwrap();
    l.checked_at = now_unix();
    l.running = res.is_ok();
    match res {
        Ok(ip) => (l.ip, l.error) = (Some(ip.clone()), None),
        Err(e) => (l.ip, l.error) = (None, Some(format!("{e:#}"))),
    }
}

fn set_busy(app: &App, busy: bool) {
    app.vpn.last.lock().unwrap().busy = busy;
}

/// vor jedem Browser-Lauf: kein VPN eingetragen → None; sonst Proxy-URL, wenn der Tunnel trägt.
/// Läuft er nicht, einmal neu starten (z. B. neue IP der FritzBox nach der Zwangstrennung), dann abbrechen.
pub async fn ensure_up(app: &App) -> anyhow::Result<Option<String>> {
    if !configured(app) {
        let mut v = app.vpn.child.lock().await;
        stop(&mut v).await;
        return Ok(None);
    }
    let mut v = app.vpn.child.lock().await;
    set_busy(app, true);
    let alive = v.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None)));
    let res = if alive {
        match fetch_ip(app).await {
            Ok(ip) => Ok(ip),
            Err(_) => start_and_check(app, &mut v).await,
        }
    } else {
        start_and_check(app, &mut v).await
    };
    let res = match res {
        Ok(ip) => Ok(ip),
        Err(e) => Err(anyhow::anyhow!("{e:#}{}", endpoint_hint(app).await)),
    };
    record(app, &res);
    set_busy(app, false);
    match res {
        Ok(ip) => {
            tracing::info!("VPN steht, TikTok sieht {ip}");
            Ok(Some(proxy_url(app)))
        }
        Err(e) => {
            stop(&mut v).await;
            anyhow::bail!("VPN nicht erreichbar – abgebrochen ({e:#})")
        }
    }
}

/// beim Start: vorhandenes VPN gleich hochfahren (Fehler stehen dann im Status)
pub async fn boot(app: App) {
    if configured(&app) {
        if let Err(e) = ensure_up(&app).await {
            tracing::warn!("{e:#}");
        }
    }
}

// ---------- API ----------

fn status_value(app: &App) -> Value {
    let l = app.vpn.last.lock().unwrap().clone();
    json!({
        "configured": configured(app),
        "running": l.running,
        "busy": l.busy,
        "ip": l.ip,
        "error": l.error,
        "endpoint": endpoint_host(app),
        "checked_at": l.checked_at,
    })
}

/// GET /api/vpn – Status (nie die Konfiguration selbst)
pub async fn status(State(app): State<App>) -> Json<Value> {
    Json(status_value(&app))
}

#[derive(Deserialize)]
pub struct PutBody {
    config: String,
}

/// PUT /api/vpn – WireGuard-Konfiguration übernehmen, Tunnel starten, prüfen
pub async fn put(State(app): State<App>, Json(body): Json<PutBody>) -> Result<Json<Value>, (StatusCode, Json<Value>)> {
    let err = |m: String| (StatusCode::BAD_REQUEST, Json(json!({"error": m})));
    if body.config.len() > 20_000 {
        return Err(err("Das ist zu lang für eine WireGuard-Konfiguration.".into()));
    }
    let conf = parse_conf(&body.config).map_err(err)?;
    // nicht mitten in einem Upload den Tunnel tauschen
    let _guard = app.tiktok_web_lock.lock().await;
    crate::tiktok_web::write_private(&conf_file(&app), render(&conf, app.cfg.vpn_socks_port).as_bytes())
        .map_err(|e| err(format!("Speichern fehlgeschlagen: {e}")))?;
    tracing::info!("VPN-Konfiguration gespeichert");
    // alten Tunnel beenden, damit die neue Datei sicher gilt
    stop(&mut *app.vpn.child.lock().await).await;
    *app.vpn.last.lock().unwrap() = Last::default();
    drop(_guard);
    Ok(Json(check_in_background(app)))
}

/// Tunnel im Hintergrund starten/prüfen (dauert bis ~30 s), Seite fragt den Status nach
fn check_in_background(app: App) -> Value {
    set_busy(&app, true);
    let a = app.clone();
    tokio::spawn(async move {
        let _guard = a.tiktok_web_lock.lock().await;
        if let Err(e) = ensure_up(&a).await {
            tracing::warn!("{e:#}");
        }
        set_busy(&a, false);
    });
    status_value(&app)
}

/// POST /api/vpn/check – jetzt prüfen (startet neu, falls nötig)
pub async fn check(State(app): State<App>) -> Json<Value> {
    Json(check_in_background(app))
}

/// DELETE /api/vpn – VPN entfernen (Browser geht danach wieder direkt raus)
pub async fn remove(State(app): State<App>) -> Json<Value> {
    let _guard = app.tiktok_web_lock.lock().await;
    stop(&mut *app.vpn.child.lock().await).await;
    let _ = std::fs::remove_file(conf_file(&app));
    *app.vpn.last.lock().unwrap() = Last::default();
    tracing::info!("VPN entfernt");
    Json(status_value(&app))
}

#[cfg(test)]
mod tests {
    use super::*;

    const K1: &str = "aGVsbG9oZWxsb2hlbGxvaGVsbG9oZWxsb2hlbGxvMTI=";
    const K2: &str = "d29ybGR3b3JsZHdvcmxkd29ybGR3b3JsZHdvcmxkMTI=";

    /// so sieht der Export einer FritzBox aus (IPv6-ULA, Suchdomain als DNS)
    fn fritz() -> String {
        format!(
            "[Interface]\nPrivateKey = {K1}\nAddress = 192.168.178.201/24,fd00::201/64\nDNS = 192.168.178.1,fd00::3a10:d5ff:fe00:1\nDNS = fritz.box\n\n\
             [Peer]\nPublicKey = {K2}\nPresharedKey = {K2}\nAllowedIPs = 192.168.178.0/24,0.0.0.0/0,fd00::/64,::/0\n\
             Endpoint = abcdefgh.myfritz.net:58211\nPersistentKeepalive = 25\n"
        )
    }

    #[test]
    fn parses_fritzbox_export() {
        let c = parse_conf(&fritz()).unwrap();
        assert_eq!(c.address, vec!["192.168.178.201/24"]);
        assert_eq!(c.dns, vec!["192.168.178.1"]);
        assert_eq!(c.endpoint, "abcdefgh.myfritz.net:58211");
        assert_eq!(c.preshared_key.as_deref(), Some(K2));
        let r = render(&c, 25344);
        assert!(r.contains("AllowedIPs = 0.0.0.0/0\n") && r.contains("BindAddress = 127.0.0.1:25344") && !r.contains("fd00"));
    }

    #[test]
    fn rejects_bad_configs() {
        assert!(parse_conf("hallo").is_err());
        assert!(parse_conf(&fritz().replace(",0.0.0.0/0", "")).unwrap_err().contains("Gesamten Internetverkehr"));
        assert!(parse_conf(&fritz().replace(K1, "kurz")).is_err());
        assert!(parse_conf(&fritz().replace("abcdefgh.myfritz.net:58211", "x y:1")).is_err());
        assert!(parse_conf(&format!("{}[Peer]\nPublicKey = {K2}\n", fritz())).is_err());
        // Zeilenumbrüche/Fremdes können nicht in die erzeugte Datei rutschen
        let c = parse_conf(&fritz().replace("PersistentKeepalive = 25", "PersistentKeepalive = 25\n[Socks5]\nBindAddress = 0.0.0.0:1")).unwrap();
        assert!(!render(&c, 1).contains("0.0.0.0:1"));
    }

    #[test]
    fn endpoints() {
        assert!(valid_endpoint("1.2.3.4:51820"));
        assert!(valid_endpoint("[2a02::1]:51820"));
        assert!(!valid_endpoint("host:0"));
        assert!(!valid_endpoint("ho st:5"));
        assert!(!valid_endpoint("[nope]:5"));
    }
}
