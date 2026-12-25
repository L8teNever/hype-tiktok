//! Bildaufteilung fürs Hochformat: Sonnet schlägt vor (ganz / zoom / geteilt + Text im Video), nur dieser Code prüft
//! die Zahlen und baut daraus den ffmpeg-Filter – für den Upload und für die Vorschau (gleicher Filter, kein Auseinanderlaufen).
//! Vorschau: ein Standbild des Clips (beim Prüfen gesichert, sonst Twitch-Vorschaubild) durch denselben Filter.
//! Video-Vorschau: auf Knopfdruck das ganze MP4, genau wie beim Upload (`tiktok::fetch_and_render`), im Cache `work/vorschau/<id>.mp4`.

use crate::App;
use axum::{
    extract::{Path, Request, State},
    http::{header, StatusCode},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::path::{Path as FsPath, PathBuf};

pub const FONT: &str = "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf";
/// Zoom: 1 = ganze Breite, ab ~3,16 füllt ein 16:9-Bild den Hochkant-Rahmen
pub const ZOOM_MAX: f64 = 3.5;
const TEXT_MAX: usize = 60;
const LINE_MAX: usize = 30;
/// Schrift für Kanal-Hinweis und Text im Video (beide gleich)
const TEXT_STYLE: &str = "fontcolor=white:fontsize=46:borderw=3:bordercolor=black@0.7:x=(w-text_w)/2";
/// letzte Zeile des Blocks (70 % der Höhe), darunter verdeckt TikTok mit Konto/Beschreibung
const TEXT_Y: i64 = 1344;
const TEXT_STEP: i64 = 60;
const LINES_MAX: usize = 3;
/// geteilt: Facecam oben, Spiel unten (1080 breit)
const CAM_H: u32 = 640;
const GAME_H: u32 = 1280;

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Layout {
    /// ganzes Bild mittig, unscharfer Hintergrund oben/unten (bisheriges Verhalten)
    #[default]
    Ganz,
    /// Ausschnitt um einen Punkt, je nach Zoom bis bildfüllend
    Zoom,
    /// Facecam oben, Spiel-Ausschnitt unten
    Geteilt,
}

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Anteile 0..1 am Bild (Sonnet liefert Prozent)
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Bild {
    pub layout: Layout,
    /// Mittelpunkt des Wichtigen
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cam: Option<Rect>,
    /// Text im Video (schon bereinigt, Zeilen mit \n)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// ein Satz, was gezeigt wird und warum (nur Anzeige)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plan: String,
}

impl Default for Bild {
    fn default() -> Self {
        Bild { layout: Layout::Ganz, x: 0.5, y: 0.5, zoom: 1.0, cam: None, text: String::new(), plan: String::new() }
    }
}

/// Teil fürs Antwortformat (Prompt)
pub const PROMPT: &str = "Hochformat: Der Clip ist 16:9, TikTok ist 9:16 hochkant. Lege fest, was zu sehen sein soll (\"bild\"). \
Die Einstellung gilt starr für den GANZEN Clip – zoome nur, wenn das Wichtige auf allen Bildern ungefähr an derselben Stelle ist, \
sonst \"ganz\". Koordinaten in Prozent des Bildes (0 = links/oben, 100 = rechts/unten), abzulesen an den Bildern. Layouts: \
\"ganz\" = ganzes Bild klein in der Mitte, oben/unten unscharfer Rand (sicher, z. B. wenn viel im Bild passiert oder Text/Chat wichtig ist); \
\"zoom\" = Ausschnitt um x/y, zoom 1 = ganze Breite, 1.8 = mittlere Nahaufnahme, 3.2 = füllt den ganzen Hochkant-Bildschirm \
(dann ist nur ein senkrechter Streifen von ca. 1/3 der Breite zu sehen), max 3.5; \
\"geteilt\" = Facecam oben (cam = Rechteck der Facecam in Prozent: x, y = linke obere Ecke, b = Breite, h = Höhe), darunter \
das Spiel als bildfüllender Streifen um x – nur wenn es eine klar erkennbare, feste Facecam gibt. \
\"text\" = kurzer Titel, der im Video direkt unter twitch.tv/<Kanal> steht (max 60 Zeichen, ohne Emojis und Hashtags; nur leer lassen, wenn wirklich unnötig). \
\"plan\" = 1 Satz, was man sieht und warum so.";

pub const FORMAT: &str = "\"bild\": {\"layout\": \"ganz\"|\"zoom\"|\"geteilt\", \"x\": 0-100, \"y\": 0-100, \"zoom\": 1-3.5, \
\"cam\": {\"x\": 0-100, \"y\": 0-100, \"b\": 0-100, \"h\": 0-100} (nur bei geteilt), \"text\": \"…\", \"plan\": \"…\"}";

fn num(v: &Value) -> Option<f64> {
    v.as_f64().filter(|n| n.is_finite())
}

fn pct(v: &Value) -> Option<f64> {
    num(v).map(|n| (n / 100.0).clamp(0.0, 1.0))
}

/// Antwort → geprüfte Bildaufteilung; alles Kaputte fällt auf „ganz“ bzw. Standardwerte zurück
pub fn parse(raw: &Value) -> Option<Bild> {
    let b = raw.get("bild")?;
    if !b.is_object() {
        return None;
    }
    let mut out = Bild::default();
    out.layout = match b["layout"].as_str().unwrap_or("").trim().to_lowercase().as_str() {
        "zoom" => Layout::Zoom,
        "geteilt" => Layout::Geteilt,
        _ => Layout::Ganz,
    };
    out.x = pct(&b["x"]).unwrap_or(0.5);
    out.y = pct(&b["y"]).unwrap_or(0.5);
    out.zoom = num(&b["zoom"]).unwrap_or(1.0).clamp(1.0, ZOOM_MAX);
    if out.layout == Layout::Zoom && out.zoom < 1.05 {
        out.layout = Layout::Ganz;
    }
    if out.layout == Layout::Geteilt {
        let c = &b["cam"];
        out.cam = match (pct(&c["x"]), pct(&c["y"]), pct(&c["b"]).or_else(|| pct(&c["w"])), pct(&c["h"])) {
            (Some(x), Some(y), Some(w), Some(h)) if w >= 0.05 && h >= 0.05 => {
                let (x, y) = (x.min(1.0 - w), y.min(1.0 - h));
                Some(Rect { x, y, w, h })
            }
            _ => None,
        };
        if out.cam.is_none() {
            out.layout = Layout::Ganz;
        }
    }
    if out.layout == Layout::Ganz {
        out.zoom = 1.0;
    }
    out.text = clean_text(b["text"].as_str().unwrap_or(""));
    out.plan = b["plan"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(300).collect::<String>().trim().to_string();
    Some(out)
}

/// Text fürs Video: nur Zeichen, die die Schrift kann (keine Emojis), Hashtags raus, umbrechen
pub fn clean_text(s: &str) -> String {
    let ok = |c: char| c == ' ' || c.is_ascii_graphic() || ('\u{c0}'..='\u{17f}').contains(&c) || "–—„“”‘’…".contains(c);
    let s: String = s.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|&c| ok(c) && c != '\\').collect();
    let words: Vec<&str> = s.split_whitespace().filter(|w| !w.starts_with('#')).collect();
    let mut lines: Vec<String> = Vec::new();
    let mut total = 0;
    for w in words {
        let w: String = w.chars().take(LINE_MAX).collect();
        let n = w.chars().count();
        if total + n > TEXT_MAX {
            break;
        }
        total += n + 1;
        let fits = lines.last().is_some_and(|l| l.chars().count() + 1 + n <= LINE_MAX);
        if fits {
            let l = lines.last_mut().unwrap();
            l.push(' ');
            l.push_str(&w);
        } else if lines.len() < LINES_MAX {
            lines.push(w);
        } else {
            break;
        }
    }
    lines.join("\n")
}

fn f(n: f64) -> String {
    format!("{n:.4}")
}

/// ffmpeg-Filter (Eingang [0:v], Ausgang [v], 1080×1920). `text_files` = eine Datei je Textzeile (drawtext textfile).
pub fn filter(bild: &Bild, channel: &str, font: Option<&str>, text_files: &[PathBuf]) -> String {
    let bg = "[0:v]scale=270:480:force_original_aspect_ratio=increase,crop=270:480,boxblur=8:2,eq=brightness=-0.12,scale=1080:1920,setsar=1[bg];";
    let fit = "scale=w=1080:h=1920:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1";
    let mut s = match bild.layout {
        Layout::Ganz => format!("{bg}[0:v]{fit}[fg];[bg][fg]overlay=(W-w)/2:(H-h)/2"),
        Layout::Zoom => {
            let z = f(bild.zoom.clamp(1.0, ZOOM_MAX));
            let (x, y) = (f(bild.x.clamp(0.0, 1.0)), f(bild.y.clamp(0.0, 1.0)));
            format!(
                "{bg}[0:v]crop=w='iw/{z}':h='min(ih,iw/{z}*16/9)':x='clip({x}*iw-ow/2,0,iw-ow)':y='clip({y}*ih-oh/2,0,ih-oh)',{fit}[fg];\
[bg][fg]overlay=(W-w)/2:(H-h)/2"
            )
        }
        Layout::Geteilt => {
            let c = bild.cam.unwrap_or(Rect { x: 0.0, y: 0.0, w: 0.3, h: 0.3 });
            let (cw, ch) = (c.w.clamp(0.05, 1.0), c.h.clamp(0.05, 1.0));
            let (cx, cy) = (c.x.clamp(0.0, 1.0 - cw), c.y.clamp(0.0, 1.0 - ch));
            let x = f(bild.x.clamp(0.0, 1.0));
            format!(
                "[0:v]crop=w='iw*{}':h='ih*{}':x='iw*{}':y='ih*{}',scale=1080:{CAM_H}:force_original_aspect_ratio=increase,crop=1080:{CAM_H},setsar=1[cam];\
[0:v]crop=w='min(iw,ih*1080/{GAME_H})':h='min(ih,iw*{GAME_H}/1080)':x='clip({x}*iw-ow/2,0,iw-ow)':y='(ih-oh)/2',scale=1080:{GAME_H},setsar=1[game];\
[cam][game]vstack=inputs=2",
                f(cw),
                f(ch),
                f(cx),
                f(cy)
            )
        }
    };
    if let Some(font) = font {
        // Kanal-Hinweis, direkt darunter der Text (gleiche Größe und Art)
        let name: String = channel.chars().filter(|c| c.is_alphanumeric() || *c == '_').take(40).collect();
        let rows = text_files.len() as i64 + i64::from(!name.is_empty());
        let mut y = TEXT_Y - (rows - 1).max(0) * TEXT_STEP;
        if !name.is_empty() {
            s.push_str(&format!(
                ",drawtext=fontfile={font}:text='twitch.tv/{name}':{TEXT_STYLE}:y={y}"
            ));
            y += TEXT_STEP;
        }
        for p in text_files {
            s.push_str(&format!(",drawtext=fontfile={font}:textfile={}:expansion=none:{TEXT_STYLE}:y={y}", p.display()));
            y += TEXT_STEP;
        }
    }
    s.push_str(",format=yuv420p[v]");
    s
}

/// Textzeilen als Dateien neben `base` ablegen (drawtext liest sie, kein Escaping nötig) – Aufrufer löscht sie
pub async fn write_text_files(bild: &Bild, base: &FsPath) -> anyhow::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for (i, line) in bild.text.lines().filter(|l| !l.trim().is_empty()).take(LINES_MAX).enumerate() {
        let p = base.with_extension(format!("t{i}.txt"));
        tokio::fs::write(&p, line).await?;
        files.push(p);
    }
    Ok(files)
}

pub fn font() -> Option<&'static str> {
    FsPath::new(FONT).exists().then_some(FONT)
}

// ---------- Vorschau ----------

pub fn preview_dir(app: &App) -> PathBuf {
    app.cfg.work_dir().join("vorschau")
}

/// Standbild aus dem Prüf-Ordner für die Vorschau übernehmen (Clip-Mitte in voller Auflösung)
pub async fn keep_still(app: &App, clip_id: &str, from: &FsPath) {
    let dir = preview_dir(app);
    if from.exists() && tokio::fs::create_dir_all(&dir).await.is_ok() {
        let id = crate::tiktok::safe_id(clip_id);
        let _ = tokio::fs::rename(from, dir.join(format!("{id}.src.jpg"))).await;
        let _ = tokio::fs::remove_file(dir.join(format!("{id}.jpg"))).await;
    }
}

pub async fn forget(app: &App, clip_id: &str) {
    let dir = preview_dir(app);
    let id = crate::tiktok::safe_id(clip_id);
    VIDEO_JOBS.lock().unwrap().remove(&id);
    for f in [format!("{id}.src.jpg"), format!("{id}.jpg"), format!("{id}.mp4")] {
        let _ = tokio::fs::remove_file(dir.join(f)).await;
    }
}

static PREVIEW_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// GET /api/hits/{id}/preview → JPEG 1080×1920, so wie das TikTok aussähe
pub async fn preview(State(app): State<App>, Path(id): Path<String>) -> Response {
    match render_preview(&app, &id).await {
        Ok(bytes) => ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "private, no-cache")], bytes).into_response(),
        Err(e) => (StatusCode::NOT_FOUND, format!("Keine Vorschau: {e}")).into_response(),
    }
}

async fn render_preview(app: &App, id: &str) -> anyhow::Result<Vec<u8>> {
    let (bild, channel, thumb) = {
        let st = app.state.lock().unwrap();
        let h = st.hits.iter().find(|h| h.clip.id == id).ok_or_else(|| anyhow::anyhow!("Treffer unbekannt"))?;
        let bild = h.stage2.as_ref().and_then(|v| v.bild.clone()).unwrap_or_default();
        (bild, h.clip.broadcaster_name.clone(), h.clip.thumbnail_url.clone())
    };
    let sid = crate::tiktok::safe_id(id);
    anyhow::ensure!(!sid.is_empty(), "ungültige ID");
    let dir = preview_dir(app);
    let (src, out) = (dir.join(format!("{sid}.src.jpg")), dir.join(format!("{sid}.jpg")));
    if let Ok(b) = tokio::fs::read(&out).await {
        return Ok(b);
    }
    let _slot = PREVIEW_SLOTS.acquire().await?;
    if let Ok(b) = tokio::fs::read(&out).await {
        return Ok(b);
    }
    tokio::fs::create_dir_all(&dir).await?;
    if !src.exists() {
        // ältere Treffer: Twitch-Vorschaubild (kleiner, aber zeigt die Aufteilung)
        anyhow::ensure!(thumb.starts_with("https://"), "kein Vorschaubild");
        app.twitch.download(&thumb, &src).await?;
    }
    let files = write_text_files(&bild, &dir.join(format!("{sid}.vorschau"))).await?;
    // erst unter anderem Namen schreiben, dann umbenennen – sonst liest ein zweiter Aufruf ein halbes Bild
    let tmp = dir.join(format!("{sid}.neu.jpg"));
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&src)
        .args(["-filter_complex", &filter(&bild, &channel, font(), &files), "-map", "[v]", "-frames:v", "1", "-q:v", "4"])
        .arg(&tmp);
    let res = crate::tiktok::run_cmd(cmd, "ffmpeg (Vorschau)", 60).await;
    for p in files {
        let _ = tokio::fs::remove_file(p).await;
    }
    res?;
    tokio::fs::rename(&tmp, &out).await?;
    Ok(tokio::fs::read(&out).await?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bild_pruefen() {
        assert_eq!(parse(&json!({})), None);
        assert_eq!(parse(&json!({"bild": "zoom"})), None);
        let b = parse(&json!({"bild": {"layout": "zoom", "x": 150, "y": -3, "zoom": 9, "text": "Hallo 🔥 #fyp Welt"}})).unwrap();
        assert_eq!((b.layout, b.x, b.y, b.zoom), (Layout::Zoom, 1.0, 0.0, ZOOM_MAX));
        assert_eq!(b.text, "Hallo Welt");
        // Unsinn → ganz
        let b = parse(&json!({"bild": {"layout": "kaputt", "x": "a", "zoom": f64::NAN}})).unwrap();
        assert_eq!(b, Bild::default());
        let b = parse(&json!({"bild": {"layout": "zoom", "zoom": 1}})).unwrap();
        assert_eq!(b.layout, Layout::Ganz);
        // geteilt ohne brauchbare Facecam → ganz; Facecam wird ins Bild geschoben
        assert_eq!(parse(&json!({"bild": {"layout": "geteilt"}})).unwrap().layout, Layout::Ganz);
        let b = parse(&json!({"bild": {"layout": "geteilt", "x": 40, "cam": {"x": 90, "y": 95, "b": 25, "h": 20}}})).unwrap();
        assert_eq!(b.cam, Some(Rect { x: 0.75, y: 0.8, w: 0.25, h: 0.2 }));
    }

    #[test]
    fn text_umbrechen() {
        let t = clean_text("Er wollte nur kurz ins Archiv und dann passierte das hier wirklich unglaublich lange");
        assert!(t.lines().count() <= LINES_MAX && t.lines().all(|l| l.chars().count() <= LINE_MAX));
        assert!(t.chars().filter(|c| *c != '\n').count() <= TEXT_MAX);
        assert_eq!(clean_text("Größer: 100% \\n 'x'"), "Größer: 100% n 'x'");
    }

    #[test]
    fn filter_ohne_sonderzeichen() {
        let f = filter(&Bild::default(), "pa'pa:platte", Some(FONT), &[]);
        assert!(f.contains("twitch.tv/papaplatte") && f.ends_with("[v]"));
        assert!(!filter(&Bild::default(), "x", None, &[]).contains("drawtext"));
    }

    #[test]
    fn text_direkt_unter_kanal() {
        let t = [PathBuf::from("/w/a.t0.txt"), PathBuf::from("/w/a.t1.txt")];
        let f = filter(&Bild::default(), "trymacs", Some(FONT), &t);
        let kanal = f.find("twitch.tv/trymacs").unwrap();
        let t0 = f.find("a.t0.txt").unwrap();
        assert!(kanal < t0 && t0 < f.find("a.t1.txt").unwrap());
        // letzte Zeile endet auf TEXT_Y, alle gleich groß
        assert!(f.contains(&format!("a.t1.txt:expansion=none:{TEXT_STYLE}:y={TEXT_Y}")));
        assert!(f.contains(&format!("{TEXT_STYLE}:y={}", TEXT_Y - 2 * TEXT_STEP)));
        assert_eq!(f.matches("fontsize=").count(), 3);
    }
}

// ---------- Video-Vorschau ----------

/// So viele fertige Vorschau-Videos bleiben liegen (ältere werden gelöscht)
const MAX_VIDEOS: usize = 4;
/// immer nur ein Video gleichzeitig rendern (Server-CPU)
static VIDEO_SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
/// laufende/fehlgeschlagene Video-Vorschauen: id → (status, detail)
static VIDEO_JOBS: LazyLock<Mutex<HashMap<String, (String, String)>>> = LazyLock::new(Default::default);

fn video_file(app: &App, sid: &str) -> PathBuf {
    preview_dir(app).join(format!("{sid}.mp4"))
}

fn video_status(app: &App, sid: &str) -> Value {
    if video_file(app, sid).is_file() {
        return json!({"status": "fertig"});
    }
    match VIDEO_JOBS.lock().unwrap().get(sid) {
        Some((st, detail)) => json!({"status": st, "detail": detail}),
        None => json!({"status": "keins"}),
    }
}

/// GET /api/hits/{id}/preview/video → {"status": "keins"|"wartet"|"laedt"|"schneidet"|"fertig"|"fehler", "detail"}
pub async fn video_get(State(app): State<App>, Path(id): Path<String>) -> axum::Json<Value> {
    axum::Json(video_status(&app, &crate::tiktok::safe_id(&id)))
}

/// POST /api/hits/{id}/preview/video → Video-Vorschau im Hintergrund erstellen
pub async fn video_start(State(app): State<App>, Path(id): Path<String>) -> Result<axum::Json<Value>, (StatusCode, String)> {
    let sid = crate::tiktok::safe_id(&id);
    let clip = {
        let st = app.state.lock().unwrap();
        st.hits.iter().find(|h| h.clip.id == id).map(|h| h.clip.clone())
    };
    let Some(clip) = clip.filter(|_| !sid.is_empty()) else {
        return Err((StatusCode::NOT_FOUND, "Treffer unbekannt".into()));
    };
    {
        let mut jobs = VIDEO_JOBS.lock().unwrap();
        let running = jobs.get(&sid).is_some_and(|(st, _)| st != "fehler");
        if running || video_file(&app, &sid).is_file() {
            drop(jobs);
            return Ok(axum::Json(video_status(&app, &sid)));
        }
        jobs.insert(sid.clone(), ("wartet".into(), "wartet auf eine andere Vorschau".into()));
    }
    let app2 = app.clone();
    let sid2 = sid.clone();
    tokio::spawn(async move {
        let set = |st: &str, d: &str| {
            if let Some(j) = VIDEO_JOBS.lock().unwrap().get_mut(&sid2) {
                *j = (st.into(), d.into());
            }
        };
        let res = make_video(&app2, &clip, &sid2, &set).await;
        match res {
            Ok(()) => {
                VIDEO_JOBS.lock().unwrap().remove(&sid2);
                prune_videos(&app2).await;
            }
            Err(e) => {
                tracing::warn!("Video-Vorschau {}: {e}", clip.id);
                set("fehler", &e.to_string().chars().take(300).collect::<String>());
            }
        }
    });
    Ok(axum::Json(video_status(&app, &sid)))
}

async fn make_video(app: &App, clip: &crate::twitch::Clip, sid: &str, set: &(dyn Fn(&str, &str) + Sync)) -> anyhow::Result<()> {
    let _slot = VIDEO_SLOT.acquire().await?;
    let dir = preview_dir(app);
    tokio::fs::create_dir_all(&dir).await?;
    // eigene Namen (nicht work/render), damit ein gleichzeitiger Upload desselben Clips nichts überschreibt
    let src = dir.join(format!("{sid}.video-src.mp4"));
    let tmp = dir.join(format!("{sid}.neu.mp4"));
    let res = crate::tiktok::fetch_and_render(app, clip, &src, &tmp, set).await;
    let _ = tokio::fs::remove_file(&src).await;
    if let Err(e) = res {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    // Treffer inzwischen gelöscht? Dann nichts liegen lassen
    let still_there = app.state.lock().unwrap().hits.iter().any(|h| h.clip.id == clip.id);
    if !still_there {
        let _ = tokio::fs::remove_file(&tmp).await;
        anyhow::bail!("Treffer wurde entfernt");
    }
    tokio::fs::rename(&tmp, video_file(app, sid)).await?;
    Ok(())
}

/// nur die neuesten MAX_VIDEOS Vorschau-Videos behalten
async fn prune_videos(app: &App) {
    let Ok(rd) = std::fs::read_dir(preview_dir(app)) else { return };
    let mut vids: Vec<(std::time::SystemTime, PathBuf)> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".mp4") && !n.contains(".neu.") && !n.contains(".video-src.")))
        .filter_map(|p| Some((std::fs::metadata(&p).ok()?.modified().ok()?, p)))
        .collect();
    vids.sort_by(|a, b| b.0.cmp(&a.0));
    for (_, p) in vids.into_iter().skip(MAX_VIDEOS) {
        let _ = tokio::fs::remove_file(p).await;
    }
}

/// GET /api/hits/{id}/preview.mp4 → fertiges Vorschau-Video (mit Range, damit Spulen geht)
pub async fn video_file_get(State(app): State<App>, Path(id): Path<String>, req: Request) -> Response {
    use tower::ServiceExt;
    let sid = crate::tiktok::safe_id(&id);
    let file = video_file(&app, &sid);
    if sid.is_empty() || !file.is_file() {
        return (StatusCode::NOT_FOUND, "Noch kein Vorschau-Video").into_response();
    }
    // ServeFile kann nicht fehlschlagen (Infallible), Lesefehler kommen als Statuscode
    let Ok(mut r) = tower_http::services::ServeFile::new_with_mime(&file, &"video/mp4".parse().unwrap()).oneshot(req).await;
    r.headers_mut().insert(header::CACHE_CONTROL, "private, no-cache".parse().unwrap());
    r.into_response()
}
