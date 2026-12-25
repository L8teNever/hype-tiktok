//! ffmpeg, whisper.cpp und das Whisper-Modell finden – unter Windows beim ersten Start selbst herunterladen
//! (in den Ordner `werkzeuge/` neben der exe). Mit NVIDIA-Karte die CUDA-Version von whisper.cpp.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use anyhow::{bail, Context};

use crate::{log, Einstellungen};

const FFMPEG_ZIP: &str = "https://github.com/BtbN/FFmpeg-Builds/releases/download/latest/ffmpeg-master-latest-win64-gpl.zip";
const WHISPER_RELEASES: &str = "https://api.github.com/repos/ggml-org/whisper.cpp/releases?per_page=15";
/// gleiches Modell wie auf dem Server (gleiche Untertitel); in hype-helfer.json änderbar
const MODELL_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-base.bin";

pub struct Werkzeuge {
    pub ffmpeg: String,
    pub whisper: String,
    pub modell: String,
    /// „cuda“ oder „cpu“
    pub whisper_art: String,
}

fn laeuft(prog: &str, args: &[&str]) -> bool {
    Command::new(prog).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())
}

fn nvidia() -> bool {
    laeuft("nvidia-smi", &["-L"])
}

pub fn bereitstellen(ordner: &Path, cfg: &Einstellungen) -> anyhow::Result<Werkzeuge> {
    let wz = ordner.join("werkzeuge");
    std::fs::create_dir_all(&wz)?;
    let exe = if cfg!(windows) { ".exe" } else { "" };

    // ffmpeg
    let ffmpeg = if !cfg.ffmpeg.is_empty() {
        cfg.ffmpeg.clone()
    } else if wz.join(format!("ffmpeg{exe}")).is_file() {
        wz.join(format!("ffmpeg{exe}")).to_string_lossy().into_owned()
    } else if cfg!(windows) {
        log("ffmpeg fehlt – wird einmalig heruntergeladen (~200 MB) …");
        let zip = wz.join("ffmpeg.zip");
        herunterladen(FFMPEG_ZIP, &zip)?;
        auspacken(&zip, &wz, |n| n.ends_with("bin/ffmpeg.exe"))?;
        let _ = std::fs::remove_file(&zip);
        wz.join("ffmpeg.exe").to_string_lossy().into_owned()
    } else {
        "ffmpeg".into()
    };
    if !laeuft(&ffmpeg, &["-hide_banner", "-version"]) {
        bail!("ffmpeg ({ffmpeg}) startet nicht");
    }

    // whisper.cpp
    let wdir = wz.join("whisper");
    let in_wz = wdir.join(format!("whisper-cli{exe}"));
    let mut whisper_art = if wdir.join("cuda").is_file() { "cuda" } else { "cpu" }.to_string();
    let whisper = if !cfg.whisper.is_empty() {
        whisper_art = "eigene".into();
        cfg.whisper.clone()
    } else if in_wz.is_file() {
        in_wz.to_string_lossy().into_owned()
    } else if cfg!(windows) {
        let mit_cuda = nvidia();
        whisper_art = whisper_laden(&wdir, mit_cuda)?;
        in_wz.to_string_lossy().into_owned()
    } else {
        whisper_art = "eigene".into();
        "whisper-cli".into()
    };

    // Modell
    let modell = if !cfg.modell.is_empty() {
        cfg.modell.clone()
    } else {
        let m = wz.join("ggml-base.bin");
        let neben_exe = ordner.join("ggml-base.bin");
        if m.is_file() {
            m.to_string_lossy().into_owned()
        } else if neben_exe.is_file() {
            // selbst hingelegt (z. B. per Browser geladen)
            neben_exe.to_string_lossy().into_owned()
        } else {
            log("Whisper-Modell fehlt – wird einmalig vom Server geladen (~150 MB) …");
            let url = format!("{}/api/helfer/auftrag/modell", cfg.server.trim_end_matches('/'));
            if let Err(e) = herunterladen_mit(&url, Some(&cfg.token), &m) {
                log(&format!("Vom Server ging es nicht ({e:#}) – versuche Hugging Face …"));
                herunterladen(MODELL_URL, &m).context(
                    "Modell nicht ladbar. Lösung: ggml-base.bin von huggingface.co/ggerganov/whisper.cpp \
                     im Browser laden und neben die exe legen",
                )?;
            }
            m.to_string_lossy().into_owned()
        }
    };
    Ok(Werkzeuge { ffmpeg, whisper, modell, whisper_art })
}

/// whisper.cpp von GitHub: mit NVIDIA die CUDA-12-Version (läuft sie nicht → CPU-Version)
fn whisper_laden(wdir: &Path, mit_cuda: bool) -> anyhow::Result<String> {
    let http = reqwest::blocking::Client::builder().user_agent("hype-helfer").build()?;
    let releases: serde_json::Value = http.get(WHISPER_RELEASES).send()?.error_for_status()?.json()?;
    let assets: Vec<(String, String)> = releases
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|r| r["assets"].as_array().cloned().unwrap_or_default())
        .filter_map(|a| Some((a["name"].as_str()?.to_string(), a["browser_download_url"].as_str()?.to_string())))
        .collect();
    let finde = |pruef: &dyn Fn(&str) -> bool| assets.iter().find(|(n, _)| pruef(n)).cloned();
    let cpu = finde(&|n| n == "whisper-bin-x64.zip").context("whisper.cpp für Windows nicht gefunden")?;
    if mit_cuda {
        let cuda = finde(&|n| n.ends_with(".zip") && n.contains("x64") && (n.contains("cuda-12") || n.contains("cublas-12")));
        if let Some((name, url)) = cuda {
            log(&format!("NVIDIA-Karte gefunden – lade whisper.cpp mit CUDA ({name}, groß, nur einmal) …"));
            if einbauen(wdir, &url).is_ok() && laeuft(&wdir.join("whisper-cli.exe").to_string_lossy(), &["-h"]) {
                std::fs::write(wdir.join("cuda"), "")?;
                return Ok("cuda".into());
            }
            log("CUDA-Version läuft nicht – nehme die CPU-Version.");
        }
    }
    log("Lade whisper.cpp (CPU) …");
    einbauen(wdir, &cpu.1)?;
    Ok("cpu".into())
}

fn einbauen(wdir: &Path, url: &str) -> anyhow::Result<()> {
    let _ = std::fs::remove_dir_all(wdir);
    std::fs::create_dir_all(wdir)?;
    let zip = wdir.join("w.zip");
    herunterladen(url, &zip)?;
    auspacken(&zip, wdir, |n| n.ends_with(".exe") || n.ends_with(".dll"))?;
    let _ = std::fs::remove_file(&zip);
    if !wdir.join("whisper-cli.exe").is_file() {
        bail!("whisper-cli.exe fehlt im Paket");
    }
    Ok(())
}

fn herunterladen(url: &str, ziel: &Path) -> anyhow::Result<()> {
    herunterladen_mit(url, None, ziel)
}

/// wie `herunterladen`, optional mit Schlüssel (Bearer) – für Dateien vom eigenen Server
fn herunterladen_mit(url: &str, token: Option<&str>, ziel: &Path) -> anyhow::Result<()> {
    let http = reqwest::blocking::Client::builder()
        .user_agent("hype-helfer")
        .connect_timeout(std::time::Duration::from_secs(15))
        .timeout(None::<std::time::Duration>)
        .build()?;
    let mut anfrage = http.get(url);
    if let Some(t) = token {
        anfrage = anfrage.bearer_auth(t);
    }
    let r = anfrage.send().with_context(|| format!("{url} nicht erreichbar"))?;
    if r.status() == reqwest::StatusCode::NOT_FOUND && token.is_some() {
        bail!("Server kennt das noch nicht (404) – Server-Update abwarten");
    }
    let mut r = r.error_for_status().with_context(|| format!("Download {url}"))?;
    let gesamt = r.content_length().unwrap_or(0);
    let tmp: PathBuf = ziel.with_extension("teil");
    let mut f = std::fs::File::create(&tmp)?;
    let mut buf = vec![0u8; 1 << 16];
    let (mut geladen, mut gemeldet) = (0u64, 0u64);
    loop {
        let n = r.read(&mut buf)?;
        if n == 0 {
            break;
        }
        f.write_all(&buf[..n])?;
        geladen += n as u64;
        if gesamt > 0 && geladen * 10 / gesamt > gemeldet {
            gemeldet = geladen * 10 / gesamt;
            print!(" {}%", gemeldet * 10);
            let _ = std::io::stdout().flush();
        }
    }
    println!();
    drop(f);
    std::fs::rename(&tmp, ziel)?;
    Ok(())
}

/// passende Dateien flach (ohne Unterordner) auspacken
fn auspacken(zip: &Path, ziel: &Path, nehmen: impl Fn(&str) -> bool) -> anyhow::Result<()> {
    let mut a = zip::ZipArchive::new(std::fs::File::open(zip)?)?;
    for i in 0..a.len() {
        let mut e = a.by_index(i)?;
        let name = e.name().replace('\\', "/");
        if e.is_dir() || !nehmen(&name) {
            continue;
        }
        let Some(datei) = Path::new(&name).file_name() else { continue };
        let mut out = std::fs::File::create(ziel.join(datei))?;
        std::io::copy(&mut e, &mut out)?;
    }
    Ok(())
}
