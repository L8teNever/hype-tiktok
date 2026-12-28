//! Zweite Sicht: streamt der Kanal im Clip zusammen mit einem anderen Streamer, holen wir dessen Aufzeichnung zur
//! selben Zeit, gleichen beide Tonspuren ab (Twitchs Zeiten sind nur grob) und legen beide Sichten übereinander.
//! Sonnet nennt nur den Kanalnamen (geprüft, siehe `parse_name`); Aufzeichnung, Zeiten und Filter kommen vom Code.
//! Jeder Fehler → `Err` → das Video bleibt, wie es ohne zweite Sicht wäre.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::twitch::Clip;
use crate::App;

/// Aufzeichnung des Mitstreamers zur Zeit des Clips – nur vom Code gesetzt (`suchen`)
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Partner {
    pub kanal: String,
    pub video_id: String,
    /// Sekunden in seiner Aufzeichnung minus Sekunden in der eigenen (aus den Startzeiten, also nur grob)
    pub versatz_s: f64,
}

/// Merkmale je 10 ms
const TAKT_HZ: usize = 100;
const PCM_HZ: usize = 8000;
/// so gut müssen die Tonspuren mindestens zusammenpassen …
const MIN_R: f32 = 0.35;
/// … und die zweitbeste Stelle (mehr als 1 s daneben) darf höchstens so nah herankommen
const ZWEITE_MAX: f32 = 0.75;
/// Unsicherheit der Lage: Clip-Stelle im Stream ±30 s, eigener Schnitt (echte Stream-Sekunden) deutlich genauer
pub const SPIEL_CLIP_S: f64 = 30.0;
pub const SPIEL_SCHNITT_S: f64 = 20.0;
/// längstes Suchfenster in der fremden Aufzeichnung
const FENSTER_MAX_S: f64 = 330.0;

/// Sonnets „mitstreamer“ → Twitch-Kanalname (klein, 3–25 Zeichen, nur a–z/0–9/_), nie der eigene Kanal
pub fn parse_name(raw: &Value, eigener: &str) -> Option<String> {
    let name = raw["mitstreamer"].as_str()?.trim().trim_start_matches('@').to_ascii_lowercase();
    let ok = (3..=25).contains(&name.len()) && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_');
    (ok && name != eigener.trim().to_ascii_lowercase()).then_some(name)
}

/// Aufzeichnung des Mitstreamers suchen, die zur Zeit des Clips lief
pub async fn suchen(app: &App, clip: &Clip, name: &str) -> anyhow::Result<Partner> {
    anyhow::ensure!(crate::video::has_vod(clip), "Clip ohne Aufzeichnung");
    let eigene = app.twitch.video(&app.cfg, &clip.video_id).await?;
    let wann = eigene.start as f64 + clip.vod_offset.unwrap_or_default();
    let nutzer = app.twitch.user_id(&app.cfg, name).await?;
    let liste = app.twitch.aufzeichnungen(&app.cfg, &nutzer).await?;
    // läuft der Stream noch, hinkt die gemeldete Länge hinterher → etwas Luft nach hinten
    let v = liste
        .into_iter()
        .find(|v| crate::video::valid_video_id(&v.id) && (v.start as f64) <= wann - 5.0 && wann <= v.start as f64 + v.dauer_s + 600.0)
        .ok_or_else(|| anyhow::anyhow!("keine Aufzeichnung von {name} zu dieser Zeit"))?;
    Ok(Partner { kanal: name.to_string(), video_id: v.id, versatz_s: eigene.start as f64 - v.start as f64 })
}

/// Fensterlänge der Frequenzzerlegung (32 ms) und Zahl der Tonhöhen-Bänder (ca. 150–3500 Hz)
const FFT_N: usize = 256;
const BAENDER: usize = 16;

/// schnelle Fourier-Transformation an Ort und Stelle (Länge = Zweierpotenz)
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let w = -2.0 * std::f32::consts::PI / len as f32;
        for start in (0..n).step_by(len) {
            for k in 0..len / 2 {
                let (c, s) = ((w * k as f32).cos(), (w * k as f32).sin());
                let (a, b) = (start + k, start + k + len / 2);
                let (tr, ti) = (re[b] * c - im[b] * s, re[b] * s + im[b] * c);
                re[b] = re[a] - tr;
                im[b] = im[a] - ti;
                re[a] += tr;
                im[a] += ti;
            }
        }
        len <<= 1;
    }
}

/// Lautstärke-Verlauf je 10 ms in `BAENDER` Tonhöhen-Bändern (log, je Band ohne den langsamen Anteil), Bänder
/// hintereinander je Takt. Gleich klingende Stellen ergeben ähnliche Muster, auch wenn die Stimmen in beiden
/// Streams verschieden laut gemischt sind; viele Bänder machen die Stelle auch bei kurzen Clips eindeutig.
fn merkmale(pcm: &[i16]) -> Vec<f32> {
    let schritt = PCM_HZ / TAKT_HZ;
    if pcm.len() < FFT_N {
        return Vec::new();
    }
    let takte = (pcm.len() - FFT_N) / schritt + 1;
    let fenster: Vec<f32> = (0..FFT_N).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FFT_N as f32).cos()).collect();
    // Bandgrenzen (FFT-Fächer) gleichmäßig auf einer log-Skala
    let (unten, oben) = (150.0f32, 3500.0f32);
    let fach = |hz: f32| (hz * FFT_N as f32 / PCM_HZ as f32).round() as usize;
    let grenzen: Vec<usize> = (0..=BAENDER).map(|b| fach(unten * (oben / unten).powf(b as f32 / BAENDER as f32))).collect();
    let mut e = vec![0f32; takte * BAENDER];
    let (mut re, mut im) = (vec![0f32; FFT_N], vec![0f32; FFT_N]);
    for t in 0..takte {
        for i in 0..FFT_N {
            re[i] = pcm[t * schritt + i] as f32 * fenster[i];
            im[i] = 0.0;
        }
        fft(&mut re, &mut im);
        for b in 0..BAENDER {
            let (von, bis) = (grenzen[b], grenzen[b + 1].max(grenzen[b] + 1));
            e[t * BAENDER + b] = (von..bis).map(|k| re[k] * re[k] + im[k] * im[k]).sum::<f32>() / (bis - von) as f32;
        }
    }
    // je Band: log mit Boden (Stille zählt nicht), gleitenden Mittelwert über ±0,25 s abziehen
    let r = TAKT_HZ / 4;
    let mut out = vec![0f32; e.len()];
    let mut summe = vec![0f32; takte + 1];
    for b in 0..BAENDER {
        let mittel = (0..takte).map(|t| e[t * BAENDER + b]).sum::<f32>() / takte as f32;
        let boden = (mittel * 0.01).max(1.0);
        for t in 0..takte {
            summe[t + 1] = summe[t] + (e[t * BAENDER + b] + boden).ln();
        }
        for t in 0..takte {
            let (a, z) = (t.saturating_sub(r), (t + r + 1).min(takte));
            out[t * BAENDER + b] = (summe[t + 1] - summe[t]) - (summe[z] - summe[a]) / (z - a) as f32;
        }
    }
    out
}

/// Wo liegt `a` (kurz) in `b` (lang)? → (Verschiebung in Takten, Güte), nur bei eindeutigem Treffer
#[cfg(test)]
fn lage(a: &[f32], b: &[f32]) -> Option<(usize, f32)> {
    let (d, r, zweite) = beste(a, b)?;
    (r >= MIN_R && zweite <= r * ZWEITE_MAX).then_some((d, r))
}

/// beste Stelle von `a` in `b`: (Verschiebung in Takten, Güte, Güte der zweitbesten Stelle mehr als 1 s daneben)
fn beste(a: &[f32], b: &[f32]) -> Option<(usize, f32, f32)> {
    if a.len() < 3 * TAKT_HZ * BAENDER || b.len() < a.len() {
        return None;
    }
    let na = a.iter().map(|x| x * x).sum::<f32>().sqrt();
    let mut q = vec![0f32; b.len() + 1];
    for (i, x) in b.iter().enumerate() {
        q[i + 1] = q[i] + x * x;
    }
    let rs: Vec<f32> = (0..=(b.len() - a.len()) / BAENDER)
        .map(|d| {
            let ab = d * BAENDER;
            let nb = (q[ab + a.len()] - q[ab]).max(0.0).sqrt();
            if na < 1e-3 || nb < 1e-3 {
                return 0.0;
            }
            a.iter().zip(&b[ab..]).map(|(x, y)| x * y).sum::<f32>() / (na * nb)
        })
        .collect();
    let (d, r) = rs.iter().copied().enumerate().max_by(|x, y| x.1.total_cmp(&y.1))?;
    let zweite = rs.iter().enumerate().filter(|(i, _)| i.abs_diff(d) > TAKT_HZ).map(|(_, r)| *r).fold(0f32, f32::max);
    Some((d, r, zweite))
}

/// Ton einer Datei als 8-kHz-Mono-Samples (Sprachband)
async fn pcm(app: &App, src: &Path) -> anyhow::Result<Vec<i16>> {
    let ziel = src.with_extension("pcm");
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(src)
        .args(["-vn", "-map", "0:a:0", "-ac", "1", "-ar", &PCM_HZ.to_string(), "-af", "highpass=f=150,lowpass=f=3500", "-f", "s16le"])
        .arg(&ziel);
    let res = crate::tiktok::run_cmd(cmd, "ffmpeg (Ton für die zweite Sicht)", 120).await;
    let roh = tokio::fs::read(&ziel).await;
    let _ = tokio::fs::remove_file(&ziel).await;
    res?;
    Ok(roh?.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect())
}

/// Zweite Sicht unter die geladene Quelle legen: `src` (beginnt etwa bei `start_s` der eigenen Aufzeichnung, ±`spiel_s`)
/// wird durch ein fertiges 1080×1920-Bild ersetzt – oben die eigene Sicht (Streifen um `x`), unten die des Mitstreamers,
/// Ton von der eigenen. Zeiten und Länge bleiben gleich.
pub async fn mischen(app: &App, src: &Path, p: &Partner, start_s: f64, spiel_s: f64, x: f64, zensur: &[crate::bild::Zensur]) -> anyhow::Result<()> {
    anyhow::ensure!(crate::video::valid_video_id(&p.video_id) && start_s.is_finite() && spiel_s.is_finite(), "ungültige Angaben");
    let dauer = crate::video::probe_duration(src).await.ok_or_else(|| anyhow::anyhow!("Länge unbekannt"))?;
    let spiel_s = spiel_s.clamp(5.0, 75.0);
    anyhow::ensure!(dauer >= 3.0 && dauer + 2.0 * spiel_s <= FENSTER_MAX_S, "Video zu kurz oder zu lang für die zweite Sicht");
    let von = (start_s + p.versatz_s - spiel_s).max(0.0).floor();
    let bis = (start_s + p.versatz_s + dauer + spiel_s).ceil();
    anyhow::ensure!(bis > von + dauer, "Stelle liegt vor Beginn der Aufzeichnung");
    let fremd = src.with_extension("duo.mp4");
    let tmp = src.with_extension("mix.mp4");
    let res = async {
        crate::tiktok::download_vod(app, &p.video_id, von, bis, &fremd, None).await?;
        let (a, b) = (pcm(app, src).await?, pcm(app, &fremd).await?);
        let (d, r, zweite) = tokio::task::spawn_blocking(move || beste(&merkmale(&a), &merkmale(&b)))
            .await?
            .ok_or_else(|| anyhow::anyhow!("zu wenig Ton für den Abgleich"))?;
        anyhow::ensure!(
            r >= MIN_R && zweite <= r * ZWEITE_MAX,
            "Tonspuren passen nicht eindeutig zusammen (Güte {r:.2}, zweitbeste Stelle {zweite:.2})"
        );
        let ab = d as f64 / TAKT_HZ as f64;
        tracing::info!("Zweite Sicht {}: Ton passt (Güte {r:.2}), Stelle {ab:.2} s im Fenster", p.kanal);
        // nur Zahlen im Filter: beide Sichten als 9:8-Streifen, 30 Bilder/s, übereinander
        let streifen = |x: f64| {
            format!(
                "fps=30,crop=w='min(iw,ih*9/8)':h='min(ih,iw*8/9)':x='clip({:.4}*iw-ow/2,0,iw-ow)':y='(ih-oh)/2',scale=1080:960,setsar=1",
                x.clamp(0.0, 1.0)
            )
        };
        // abzudeckende Bereiche gelten fürs eigene Originalbild → vor dem Zuschneiden (nur Zahlen)
        let ab_decken = crate::bild::zensur_graph("[0:v]", zensur);
        let ab_decken = if ab_decken.is_empty() { "[0:v]".to_string() } else { format!("{ab_decken},") };
        let graph = format!("{ab_decken}{}[o];[1:v]{}[u];[o][u]vstack=shortest=1,format=yuv420p[v]", streifen(x), streifen(0.5));
        let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
        cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
            .arg(src)
            .args(["-ss", &format!("{ab:.2}"), "-i"])
            .arg(&fremd)
            .args(["-filter_complex", &graph, "-map", "[v]", "-map", "0:a:0?", "-t", &format!("{dauer:.2}")])
            .args(["-c:v", "libx264", "-preset", "ultrafast", "-crf", "16", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"])
            .arg(&tmp);
        crate::tiktok::run_cmd(cmd, "ffmpeg (zweite Sicht)", 600).await?;
        // die zweite Sicht muss die ganze Länge abdecken, sonst lieber ohne
        let neu = crate::video::probe_duration(&tmp).await.unwrap_or(0.0);
        anyhow::ensure!(neu >= dauer - 1.0, "zweite Sicht deckt den Moment nicht ganz ab");
        tokio::fs::rename(&tmp, src).await?;
        Ok(())
    }
    .await;
    let _ = tokio::fs::remove_file(&fremd).await;
    let _ = tokio::fs::remove_file(&tmp).await;
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn name_pruefen() {
        let n = |v: Value| parse_name(&v, "PapaPlatte");
        assert_eq!(n(json!({"mitstreamer": "@Rewinside"})), Some("rewinside".into()));
        assert_eq!(n(json!({"mitstreamer": " rev_ed99 "})), Some("rev_ed99".into()));
        for v in [json!({"mitstreamer": "papaplatte"}), json!({"mitstreamer": "ab"}), json!({"mitstreamer": "a b; rm -rf"}),
                  json!({"mitstreamer": "../../etc"}), json!({"mitstreamer": null}), json!({"mitstreamer": 5}), json!({}),
                  json!({"mitstreamer": "x".repeat(26)}), json!({"mitstreamer": "müller"})] {
            assert_eq!(n(v.clone()), None, "{v}");
        }
    }

    /// Pseudo-Zufall ohne Abhängigkeit
    fn rauschen(n: usize, mut s: u32) -> Vec<f32> {
        (0..n)
            .map(|_| {
                s = s.wrapping_mul(1664525).wrapping_add(1013904223);
                (s >> 8) as f32 / (1u32 << 24) as f32 - 0.5
            })
            .collect()
    }

    /// „Stimme“: Abschnitte von 80–400 ms, laut oder fast still, jeder mit drei eigenen Tonhöhen plus etwas Rauschen
    fn stimme(sek: usize, saat: u32) -> Vec<f32> {
        let r = rauschen(sek * PCM_HZ, saat);
        let wahl = rauschen(sek * 80, saat ^ 77);
        let w = |k: usize| wahl[k % wahl.len()] + 0.5;
        let (mut i, mut k, mut out) = (0, 0, Vec::with_capacity(r.len()));
        while i < r.len() {
            let laut = if w(k) > 0.5 { 1.0 } else { 0.03 };
            let lang = PCM_HZ / 12 + (w(k + 1) * (PCM_HZ as f32 * 0.32)) as usize;
            let hz = [200.0 + w(k + 2) * 500.0, 800.0 + w(k + 3) * 1000.0, 2000.0 + w(k + 4) * 1200.0];
            for _ in 0..lang.min(r.len() - i) {
                let t = i as f32 / PCM_HZ as f32;
                let ton: f32 = hz.iter().map(|f| (2.0 * std::f32::consts::PI * f * t).sin()).sum::<f32>() / 3.0;
                out.push((ton * 0.7 + r[i] * 0.3) * laut);
                i += 1;
            }
            k += 5;
        }
        out
    }

    fn zu_pcm(teile: &[(&[f32], f32)]) -> Vec<i16> {
        (0..teile[0].0.len()).map(|i| (teile.iter().map(|(t, g)| t[i] * g).sum::<f32>() * 12000.0) as i16).collect()
    }

    #[test]
    fn ton_abgleich() {
        // gemeinsamer Ton (Voice-Chat) + je eigener Ton; der Clip beginnt 37,42 s im Fenster des anderen
        let (gemeinsam, eigen_a, eigen_b) = (stimme(90, 1), stimme(90, 2), stimme(90, 3));
        let ab = 37 * PCM_HZ + 42 * PCM_HZ / 100;
        // kurzer Clip (8 s), der eigene Ton halb so laut wie der gemeinsame bzw. beim anderen fast gleich laut
        let lang = 8 * PCM_HZ;
        let a = zu_pcm(&[(&gemeinsam[ab..ab + lang], 0.6), (&eigen_a[..lang], 0.3)]);
        let b = zu_pcm(&[(&gemeinsam, 0.4), (&eigen_b, 0.3)]);
        let (d, r) = lage(&merkmale(&a), &merkmale(&b)).expect("Treffer");
        assert!(d.abs_diff(3742) <= 1, "Stelle {d}, Güte {r}");
        let (_, r, zweite) = beste(&merkmale(&a), &merkmale(&b)).unwrap();
        assert!(zweite <= r * 0.5, "nicht eindeutig genug: {r} / {zweite}");
        // ganz anderer Ton → kein Treffer
        let fremd = zu_pcm(&[(&eigen_b, 1.0)]);
        assert_eq!(lage(&merkmale(&a), &merkmale(&fremd)), None);
        // Stille bzw. zu kurz → kein Treffer
        assert_eq!(lage(&merkmale(&vec![0i16; lang]), &merkmale(&b)), None);
        assert_eq!(lage(&merkmale(&a[..PCM_HZ]), &merkmale(&b)), None);
    }
}
