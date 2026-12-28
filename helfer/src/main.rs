//! hype-helfer: läuft auf dem PC, holt sich über WARP Rechenarbeit vom hype-tiktok-Server
//! (Whisper: Ton → Text, Render: ffmpeg ins Hochformat) und schickt das Ergebnis zurück.
//! Ist das Programm zu, rechnet der Server alles selbst – nichts geht verloren.
//!
//! Sicherheit: Der Server schickt nur Argumentlisten. Ausgeführt wird nur ffmpeg/whisper, nur mit erlaubten
//! Schaltern, nur mit festen Dateinamen im eigenen Arbeitsordner (`pruefe_render`, `pruefe_whisper`).

mod werkzeuge;

use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{bail, Context};
use serde::{Deserialize, Serialize};

const STANDARD_SERVER: &str = "http://10.7.0.1:8464";
/// erlaubte Eingabedateien (vom Server vorgegebene feste Namen)
const NAMEN: [&str; 8] = ["src.mp4", "ut.ass", "ut.mov", "hook.mov", "font.ttf", "outro.mp4", "cover.jpg", "ton.wav"];
/// längster Lauf
const MAX_LAUF: Duration = Duration::from_secs(900);

#[derive(Serialize, Deserialize, Clone, Default)]
#[serde(default)]
pub struct Einstellungen {
    /// Adresse des Servers im WARP-Netz
    pub server: String,
    /// Schlüssel aus den Einstellungen der Seite („PC-Helfer“)
    pub token: String,
    /// leer = automatisch (werkzeuge/ bzw. PATH)
    pub ffmpeg: String,
    pub whisper: String,
    pub modell: String,
    /// „auto“, „libx264“, „h264_nvenc“, „h264_qsv“, „h264_amf“
    pub encoder: String,
    /// Whisper-Threads (0 = automatisch)
    pub threads: u32,
    /// so viele Aufträge gleichzeitig (Standard 2)
    pub parallel: u32,
}

struct Lage {
    cfg: Einstellungen,
    ffmpeg: String,
    whisper: String,
    modell: String,
    encoder: String,
    threads: u32,
    info: String,
    ordner: PathBuf,
    http: reqwest::blocking::Client,
    /// letzte Verbindungsmeldung (nur bei Änderung ausgeben)
    verbindung: Mutex<String>,
}

#[derive(Deserialize)]
struct Auftrag {
    id: u64,
    art: String,
    dateien: Vec<String>,
    args: Vec<String>,
    ergebnis: String,
}

fn log(msg: &str) {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // Uhrzeit grob in Ortszeit Deutschland (Winter +1 h reicht fürs Log)
    let s = (t + 3600) % 86400;
    println!("[{:02}:{:02}:{:02}] {msg}", s / 3600, s / 60 % 60, s % 60);
}

fn programm_ordner() -> PathBuf {
    if let Ok(o) = std::env::var("HELFER_ORDNER") {
        return PathBuf::from(o);
    }
    std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)).unwrap_or_else(|| PathBuf::from("."))
}

fn frage(text: &str) -> String {
    print!("{text}");
    let _ = std::io::stdout().flush();
    let mut s = String::new();
    let _ = std::io::stdin().lock().read_line(&mut s);
    s.trim().to_string()
}

fn einstellungen_laden(ordner: &Path) -> anyhow::Result<Einstellungen> {
    let pfad = ordner.join("hype-helfer.json");
    let mut cfg: Einstellungen = std::fs::read(&pfad).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    // für Tests/Fortgeschrittene: Umgebungsvariablen haben Vorrang
    for (var, feld) in [
        ("HELFER_SERVER", &mut cfg.server),
        ("HELFER_TOKEN", &mut cfg.token),
        ("HELFER_FFMPEG", &mut cfg.ffmpeg),
        ("HELFER_WHISPER", &mut cfg.whisper),
        ("HELFER_MODELL", &mut cfg.modell),
        ("HELFER_ENCODER", &mut cfg.encoder),
    ] {
        if let Ok(v) = std::env::var(var) {
            *feld = v;
        }
    }
    let mut neu = false;
    if cfg.server.is_empty() {
        let s = frage(&format!("Server-Adresse [{STANDARD_SERVER}]: "));
        cfg.server = if s.is_empty() { STANDARD_SERVER.into() } else { s };
        neu = true;
    }
    if cfg.token.is_empty() {
        println!("Den Schlüssel findest du auf der Seite unter Einstellungen → PC-Helfer.");
        cfg.token = frage("Schlüssel: ");
        if cfg.token.is_empty() {
            bail!("ohne Schlüssel geht es nicht");
        }
        neu = true;
    }
    cfg.server = cfg.server.trim_end_matches('/').to_string();
    if cfg.encoder.is_empty() {
        cfg.encoder = "auto".into();
    }
    if cfg.parallel == 0 {
        cfg.parallel = 2;
    }
    if neu {
        std::fs::write(&pfad, serde_json::to_vec_pretty(&cfg)?).context("Einstellungen speichern")?;
        println!("Gespeichert in {} – dort kannst du später alles ändern.", pfad.display());
    }
    Ok(cfg)
}

/// Encoder wählen: Grafikkarte, wenn ein Probelauf klappt, sonst CPU (libx264)
fn encoder_waehlen(ffmpeg: &str, wunsch: &str) -> String {
    if wunsch != "auto" {
        return wunsch.into();
    }
    for enc in ["h264_nvenc", "h264_qsv", "h264_amf"] {
        let ok = Command::new(ffmpeg)
            .args(["-hide_banner", "-loglevel", "error", "-f", "lavfi", "-i", "color=c=black:s=1080x1920:d=0.2", "-c:v", enc, "-f", "null", "-"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            return enc.into();
        }
    }
    "libx264".into()
}

fn main() {
    println!("hype-helfer {} ({}) – rechnet Untertitel und Videos für hype-tiktok auf diesem PC.", env!("CARGO_PKG_VERSION"), option_env!("GITHUB_SHA").map(|s| &s[..s.len().min(7)]).unwrap_or("lokal"));
    println!("Fenster offen lassen. Zu = der Server rechnet wieder selbst.\n");
    if let Err(e) = starten() {
        log(&format!("Fehler: {e:#}"));
        frage("\nEnter zum Beenden …");
        std::process::exit(1);
    }
}

fn starten() -> anyhow::Result<()> {
    let ordner = programm_ordner();
    let cfg = einstellungen_laden(&ordner)?;
    let wz = werkzeuge::bereitstellen(&ordner, &cfg)?;
    let encoder = encoder_waehlen(&wz.ffmpeg, &cfg.encoder);
    let threads = if cfg.threads > 0 {
        cfg.threads
    } else {
        std::thread::available_parallelism().map(|n| (n.get() as u32 / 2).clamp(2, 8)).unwrap_or(4)
    };
    let rechner = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "PC".into());
    // geht als HTTP-Header mit → nur ASCII
    let info: String = format!("{rechner} / {encoder} / whisper {}", wz.whisper_art).chars().filter(|c| c.is_ascii_graphic() || *c == ' ').take(80).collect();
    log(&format!("Video: {encoder}, Whisper: {} ({threads} Threads), {}× gleichzeitig", wz.whisper_art, cfg.parallel));
    let arbeit = ordner.join("arbeit");
    let _ = std::fs::remove_dir_all(&arbeit);
    std::fs::create_dir_all(&arbeit)?;
    let lage = Arc::new(Lage {
        ffmpeg: wz.ffmpeg,
        whisper: wz.whisper,
        modell: wz.modell,
        encoder,
        threads,
        info,
        ordner: arbeit,
        http: reqwest::blocking::Client::builder().connect_timeout(Duration::from_secs(10)).build()?,
        verbindung: Mutex::new(String::new()),
        cfg,
    });
    log(&format!("Verbinde mit {} …", lage.cfg.server));
    let mut faeden = Vec::new();
    for nr in 0..lage.cfg.parallel {
        let l = lage.clone();
        faeden.push(std::thread::spawn(move || schleife(&l, nr)));
    }
    for f in faeden {
        let _ = f.join();
    }
    Ok(())
}

fn verbindung(l: &Lage, text: &str) {
    let mut v = l.verbindung.lock().unwrap();
    if *v != text {
        *v = text.to_string();
        log(text);
    }
}

fn anfrage(l: &Lage, methode: reqwest::Method, pfad: &str) -> reqwest::blocking::RequestBuilder {
    l.http
        .request(methode, format!("{}/api/helfer/auftrag{pfad}", l.cfg.server))
        .bearer_auth(&l.cfg.token)
        .header("x-helfer", &l.info)
}

fn schleife(l: &Lage, nr: u32) {
    loop {
        let r = anfrage(l, reqwest::Method::GET, "").timeout(Duration::from_secs(60)).send();
        match r {
            Err(e) => {
                let grund = std::error::Error::source(&e).map(|s| s.to_string()).unwrap_or_else(|| e.to_string());
                verbindung(l, &format!("Server nicht erreichbar ({grund}) – ist WARP an? Versuche es weiter …"));
                std::thread::sleep(Duration::from_secs(5));
            }
            Ok(r) if r.status() == reqwest::StatusCode::UNAUTHORIZED => {
                verbindung(l, "Schlüssel falsch – in hype-helfer.json eintragen (Einstellungen → PC-Helfer auf der Seite).");
                std::thread::sleep(Duration::from_secs(30));
            }
            Ok(r) if r.status() == reqwest::StatusCode::NO_CONTENT => verbindung(l, "Verbunden – warte auf Arbeit."),
            Ok(r) if r.status().is_success() => {
                verbindung(l, "Verbunden – warte auf Arbeit.");
                match r.json::<Auftrag>() {
                    Ok(a) => auftrag(l, nr, a),
                    Err(e) => log(&format!("Unlesbarer Auftrag: {e}")),
                }
            }
            Ok(r) => {
                verbindung(l, &format!("Server antwortet mit {} – ist das die richtige Adresse?", r.status()));
                std::thread::sleep(Duration::from_secs(10));
            }
        }
    }
}

fn auftrag(l: &Lage, nr: u32, a: Auftrag) {
    let start = Instant::now();
    let dir = l.ordner.join(format!("{nr}-{}", a.id));
    let _ = std::fs::remove_dir_all(&dir);
    let abbruch = Arc::new(AtomicBool::new(false));
    let fertig = Arc::new(AtomicBool::new(false));
    // Lebenszeichen alle 10 s; Server sagt 410 → er rechnet inzwischen selbst, also abbrechen
    let puls = {
        let (abbruch, fertig) = (abbruch.clone(), fertig.clone());
        let url = format!("/{}/lebt", a.id);
        let (server, token, info) = (l.cfg.server.clone(), l.cfg.token.clone(), l.info.clone());
        std::thread::spawn(move || {
            let http = reqwest::blocking::Client::new();
            while !fertig.load(Ordering::Relaxed) {
                for _ in 0..50 {
                    if fertig.load(Ordering::Relaxed) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
                let r = http
                    .post(format!("{server}/api/helfer/auftrag{url}"))
                    .bearer_auth(&token)
                    .header("x-helfer", &info)
                    .timeout(Duration::from_secs(15))
                    .send();
                if r.is_ok_and(|r| r.status() == reqwest::StatusCode::GONE) {
                    abbruch.store(true, Ordering::Relaxed);
                    return;
                }
            }
        })
    };
    let was = if a.art == "render" { "Video" } else { "Untertitel/Ton" };
    log(&format!("{was}: Auftrag {} angenommen", a.id));
    let res = (|| -> anyhow::Result<PathBuf> {
        std::fs::create_dir_all(&dir)?;
        let (prog, args) = match a.art.as_str() {
            "render" => (l.ffmpeg.clone(), pruefe_render(&a, &l.encoder)?),
            "whisper" => (l.whisper.clone(), pruefe_whisper(&a, l)?),
            x => bail!("unbekannte Art {x}"),
        };
        for name in &a.dateien {
            laden(l, a.id, name, &dir.join(name), &abbruch)?;
        }
        let geladen = start.elapsed().as_secs_f64();
        ausfuehren(&prog, &args, &dir, &abbruch)?;
        let ziel = dir.join(&a.ergebnis);
        if !ziel.is_file() {
            bail!("kein Ergebnis");
        }
        log(&format!("{was}: gerechnet in {:.1} s (Laden {geladen:.1} s)", start.elapsed().as_secs_f64() - geladen));
        Ok(ziel)
    })();
    let ende = match res {
        Ok(ziel) => hochladen(l, a.id, &ziel).map(|()| log(&format!("{was}: fertig, insgesamt {:.1} s", start.elapsed().as_secs_f64()))),
        Err(e) => Err(e),
    };
    if let Err(e) = ende {
        if abbruch.load(Ordering::Relaxed) {
            log(&format!("{was}: abgebrochen – der Server hat es inzwischen selbst gemacht"));
        } else {
            log(&format!("{was}: Fehler – {e:#} (Server rechnet selbst)"));
            let _ = anfrage(l, reqwest::Method::POST, &format!("/{}/fehler", a.id))
                .json(&serde_json::json!({"fehler": format!("{e:#}")}))
                .timeout(Duration::from_secs(15))
                .send();
        }
    }
    fertig.store(true, Ordering::Relaxed);
    let _ = puls.join();
    let _ = std::fs::remove_dir_all(&dir);
}

fn laden(l: &Lage, id: u64, name: &str, ziel: &Path, abbruch: &AtomicBool) -> anyhow::Result<()> {
    if abbruch.load(Ordering::Relaxed) {
        bail!("abgebrochen");
    }
    let mut r = anfrage(l, reqwest::Method::GET, &format!("/{id}/datei/{name}")).timeout(MAX_LAUF).send()?;
    if !r.status().is_success() {
        bail!("{name} nicht ladbar ({})", r.status());
    }
    let mut f = std::fs::File::create(ziel)?;
    r.copy_to(&mut f)?;
    Ok(())
}

fn hochladen(l: &Lage, id: u64, datei: &Path) -> anyhow::Result<()> {
    let f = std::fs::File::open(datei)?;
    let len = f.metadata()?.len();
    let r = anfrage(l, reqwest::Method::POST, &format!("/{id}/ergebnis"))
        .body(reqwest::blocking::Body::sized(f, len))
        .timeout(MAX_LAUF)
        .send()?;
    if r.status() == reqwest::StatusCode::GONE {
        bail!("Server wartet nicht mehr");
    }
    if !r.status().is_success() {
        bail!("Hochladen abgelehnt ({})", r.status());
    }
    Ok(())
}

/// Programm im Arbeitsordner laufen lassen (abbrechbar, Zeitlimit)
fn ausfuehren(prog: &str, args: &[String], dir: &Path, abbruch: &AtomicBool) -> anyhow::Result<()> {
    let mut cmd = Command::new(prog);
    cmd.args(args).current_dir(dir).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // kein eigenes Fenster je Lauf
        cmd.creation_flags(0x0800_0000);
    }
    let mut kind: Child = cmd.spawn().with_context(|| format!("{prog} startet nicht"))?;
    // stderr nebenher lesen (sonst kann ffmpeg blockieren), nur das Ende behalten
    let mut err = kind.stderr.take();
    let leser = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = err.as_mut() {
            use std::io::Read;
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = kind.try_wait()? {
            break s;
        }
        if abbruch.load(Ordering::Relaxed) || start.elapsed() > MAX_LAUF {
            let _ = kind.kill();
            let _ = kind.wait();
            let _ = leser.join();
            bail!("abgebrochen");
        }
        std::thread::sleep(Duration::from_millis(200));
    };
    let fehler = leser.join().unwrap_or_default();
    if !status.success() {
        let ende: String = fehler.lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
        bail!("{} endet mit {status}: {}", Path::new(prog).file_name().map(|n| n.to_string_lossy()).unwrap_or_default(), ende.chars().take(240).collect::<String>());
    }
    Ok(())
}

/// Whisper: nur bekannte Schalter-Sätze, Ergebnis ton.srt/ton.txt
fn pruefe_whisper(a: &Auftrag, l: &Lage) -> anyhow::Result<Vec<String>> {
    let erlaubt: [&[&str]; 3] = [&["-ml", "1", "-sow", "-osrt"], &["-osrt"], &["-nt", "-otxt"]];
    if !erlaubt.iter().any(|e| e.iter().copied().eq(a.args.iter().map(String::as_str))) {
        bail!("unerlaubte Whisper-Schalter");
    }
    let endung = if a.args.iter().any(|x| x == "-otxt") { "ton.txt" } else { "ton.srt" };
    if a.dateien != ["ton.wav"] || a.ergebnis != endung {
        bail!("unerwartete Dateien");
    }
    let mut v: Vec<String> = vec!["-m".into(), l.modell.clone(), "-t".into(), l.threads.to_string(), "-l".into(), "auto".into(), "-np".into()];
    v.extend(a.args.iter().cloned());
    v.extend(["-of".into(), "ton".into(), "-f".into(), "ton.wav".into()]);
    Ok(v)
}

/// Render: nur bekannte ffmpeg-Schalter, Eingaben nur aus der Dateiliste, Ausgabe out.mp4, Filterkette ohne
/// Dateizugriffe außer ut.ass/font.ttf. Encoder wird gegen den eigenen getauscht.
fn pruefe_render(a: &Auftrag, encoder: &str) -> anyhow::Result<Vec<String>> {
    for d in &a.dateien {
        if !NAMEN.contains(&d.as_str()) || d == "ton.wav" {
            bail!("unerwarteter Dateiname");
        }
    }
    if a.ergebnis != "out.mp4" || a.args.last().map(String::as_str) != Some("out.mp4") {
        bail!("unerwartete Ausgabe");
    }
    let zahl = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit() || c == '.');
    let mut out = Vec::new();
    let mut i = 0;
    let n = a.args.len() - 1;
    while i < n {
        let flag = a.args[i].as_str();
        let wert = a.args.get(i + 1).map(String::as_str).unwrap_or("");
        match flag {
            "-hide_banner" | "-y" => {
                out.push(flag.to_string());
                i += 1;
                continue;
            }
            "-loglevel" if wert == "error" => {}
            "-t" | "-r" | "-crf" | "-ar" if zahl(wert) => {}
            "-i" if a.dateien.iter().any(|d| d == wert) => {}
            "-map" if wert.chars().all(|c| c.is_ascii_alphanumeric() || "[]:?_".contains(c)) => {}
            "-filter_complex" => pruefe_graph(wert)?,
            "-c:a" if wert == "aac" => {}
            "-b:a" if wert == "160k" => {}
            "-movflags" if wert == "+faststart" => {}
            "-preset" if wert == "veryfast" => {}
            "-c:v" if wert == "libx264" => {}
            _ => bail!("unerlaubter Schalter {flag}"),
        }
        out.push(flag.to_string());
        out.push(wert.to_string());
        i += 2;
    }
    // eigenen Encoder einsetzen (Grafikkarte), Qualität ungefähr wie crf 21
    if encoder != "libx264" {
        let mut neu = Vec::new();
        let mut j = 0;
        while j < out.len() {
            match out[j].as_str() {
                "-c:v" => neu.extend(["-c:v".into(), encoder.to_string()]),
                "-preset" => neu.extend(["-preset".into(), if encoder == "h264_nvenc" { "p5".into() } else { "medium".into() }]),
                "-crf" => match encoder {
                    "h264_nvenc" => neu.extend(["-rc".into(), "vbr".into(), "-cq".into(), "23".into(), "-b:v".into(), "0".into()]),
                    "h264_qsv" => neu.extend(["-global_quality".into(), "23".into()]),
                    _ => neu.extend(["-rc".into(), "cqp".into(), "-qp_i".into(), "21".into(), "-qp_p".into(), "23".into()]),
                },
                x => {
                    neu.push(x.to_string());
                    j += 1;
                    continue;
                }
            }
            j += 2;
        }
        out = neu;
    }
    out.push("out.mp4".into());
    Ok(out)
}

/// Filterkette: keine Filter, die Dateien lesen/schreiben oder Befehle annehmen; Dateien nur ut.ass/font.ttf
fn pruefe_graph(g: &str) -> anyhow::Result<()> {
    let klein = g.to_ascii_lowercase();
    for verboten in ["movie", "sendcmd", "zmq", "textfile", "..", "\\", "ladspa", "lv2", "frei0r", "ocr", "fifo"] {
        if klein.contains(verboten) {
            bail!("unerlaubter Filter");
        }
    }
    for (schluessel, erlaubt) in [("filename=", "ut.ass"), ("fontfile=", "font.ttf"), ("fontsdir=", ".")] {
        let mut rest = klein.as_str();
        while let Some(p) = rest.find(schluessel) {
            rest = &rest[p + schluessel.len()..];
            let wert: String = rest.chars().take_while(|c| !":,;[".contains(*c)).collect();
            if wert != erlaubt {
                bail!("unerlaubte Datei in der Filterkette");
            }
        }
    }
    // sonst keine Dateinamen/Pfade (absolute Pfade, Laufwerke)
    if klein.contains("=/") || klein.contains("'/") || klein.contains(":/") {
        bail!("Pfad in der Filterkette");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(args: &[&str], dateien: &[&str]) -> Auftrag {
        Auftrag {
            id: 1,
            art: "render".into(),
            dateien: dateien.iter().map(|s| s.to_string()).collect(),
            args: args.iter().map(|s| s.to_string()).collect(),
            ergebnis: "out.mp4".into(),
        }
    }

    const GUT: &[&str] = &[
        "-hide_banner", "-loglevel", "error", "-y", "-t", "175.80", "-i", "src.mp4", "-i", "outro.mp4", "-filter_complex",
        "[0:v]scale=1080:1920[bg];[bg]overlay=x=(W-w)/2:y='min((H-h)/2,max(80,1300-h))',subtitles=filename=ut.ass:fontsdir=.:force_style='MarginV=600',drawtext=fontfile=font.ttf:text='twitch.tv/abc':y=1344,format=yuv420p[v]",
        "-map", "[vo]", "-map", "[ao]", "-c:v", "libx264", "-preset", "veryfast", "-crf", "21", "-r", "30", "-c:a", "aac", "-b:a",
        "160k", "-ar", "44100", "-movflags", "+faststart", "out.mp4",
    ];

    #[test]
    fn render_gut_und_encoder() {
        let a = render(GUT, &["src.mp4", "ut.ass", "font.ttf", "outro.mp4"]);
        assert_eq!(pruefe_render(&a, "libx264").unwrap(), GUT.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        let nv = pruefe_render(&a, "h264_nvenc").unwrap().join(" ");
        assert!(nv.contains("-c:v h264_nvenc -preset p5 -rc vbr -cq 23 -b:v 0 -r 30"), "{nv}");
        assert!(!nv.contains("crf") && nv.ends_with("out.mp4"));
    }

    #[test]
    fn render_boese() {
        let ersetze = |von: &str, nach: &str| GUT.iter().map(|s| s.replace(von, nach)).collect::<Vec<_>>();
        let teste = |args: Vec<String>| {
            let r: Vec<&str> = args.iter().map(String::as_str).collect();
            pruefe_render(&render(&r, &["src.mp4", "ut.ass", "font.ttf", "outro.mp4"]), "libx264").is_err()
        };
        assert!(teste(ersetze("ut.ass", "C:/Users/x/geheim.txt")));
        assert!(teste(ersetze("ut.ass", "/etc/passwd")));
        assert!(teste(ersetze("font.ttf", "..\\x.ttf")));
        assert!(teste(ersetze("format=yuv420p[v]", "format=yuv420p[v];movie=x.mp4[m]")));
        assert!(teste(ersetze("src.mp4", "C:\\x.mp4")));
        assert!(teste(ersetze("+faststart", "+faststart -f")));
        assert!(teste(ersetze("out.mp4", "C:/Windows/x.mp4")));
        let mut extra: Vec<String> = GUT.iter().map(|s| s.to_string()).collect();
        extra.insert(4, "-dump_attachment:t".into());
        extra.insert(5, "x".into());
        assert!(teste(extra));
        // Ausgabe nicht ans Ende → mitten in der Liste wäre ein zweiter Ausgang
        let mut zwei: Vec<String> = GUT.iter().map(|s| s.to_string()).collect();
        zwei.insert(8, "out2.mp4".into());
        assert!(teste(zwei));
    }

    #[test]
    fn whisper_nur_bekannte_schalter() {
        let a = |args: &[&str], erg: &str| Auftrag {
            id: 1,
            art: "whisper".into(),
            dateien: vec!["ton.wav".into()],
            args: args.iter().map(|s| s.to_string()).collect(),
            ergebnis: erg.into(),
        };
        let l = Lage {
            cfg: Einstellungen::default(),
            ffmpeg: String::new(),
            whisper: String::new(),
            modell: "m.bin".into(),
            encoder: String::new(),
            threads: 4,
            info: String::new(),
            ordner: PathBuf::new(),
            http: reqwest::blocking::Client::new(),
            verbindung: Mutex::new(String::new()),
        };
        assert!(pruefe_whisper(&a(&["-ml", "1", "-sow", "-osrt"], "ton.srt"), &l).is_ok());
        assert!(pruefe_whisper(&a(&["-nt", "-otxt"], "ton.txt"), &l).is_ok());
        assert!(pruefe_whisper(&a(&["-osrt", "-of", "C:/x"], "ton.srt"), &l).is_err());
        assert!(pruefe_whisper(&a(&["-osrt"], "ton.txt"), &l).is_err());
    }
}
