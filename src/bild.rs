//! Bildaufteilung fürs Hochformat: Sonnet schlägt vor (ganz / zoom / geteilt), nur dieser Code prüft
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
/// Oberkante der Untertitel-Zeile unter dem Bild (70 % der Höhe; hier stand früher „twitch.tv/<Kanal>“ – der Kanal steht
/// ohnehin in der Beschreibung, darum kein Text mehr im Video, Wunsch des Nutzers). Darunter verdeckt TikTok mit Konto/Beschreibung.
const TEXT_Y: i64 = 1484;
/// Abstand zwischen Bild-Unterkante und Untertitel-Zeile
const TEXT_ABSTAND: i64 = 24;
/// Unterkante unserer Untertitel: eine Zeile ab TEXT_Y, bei jedem Layout gleich (mehr Zeilen wachsen nach oben ins Bild)
const UT_UNTEN: i64 = TEXT_Y + 56;
/// Oberkante des Marker-Untertitel-Streifens (520 px hoch, Schrift liegt in dessen Mitte) – Schrift endet etwa auf UT_UNTEN
pub const MARKER_Y: i64 = 1216;
/// Bild (ganz/zoom/Ausschnitt) rückt nach oben, bis der Textblock darunter passt – aber nicht über diese Linie
/// (oben blendet TikTok „Folge ich | Für dich“ ein). Passt es so nicht, liegt der Text unten im Bild.
const OBEN_MIN: i64 = 160;
/// geteilt: Facecam oben, Spiel unten (1080 breit)
const CAM_H: u32 = 720;
const GAME_H: u32 = 1200;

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
    /// nur die Facecam groß (z. B. am Anfang, bevor im Spiel etwas passiert)
    Cam,
}

/// späterer Layout-Wechsel im Video (ab `ab_s` Sekunden der gerenderten Quelle; nur über `parse` gesetzt)
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
pub struct Wechsel {
    pub ab_s: f64,
    pub layout: Layout,
    pub x: f64,
    pub y: f64,
    pub zoom: f64,
}

/// höchstens so viele Wechsel (jeder Abschnitt wird über die ganze Länge gerechnet → CPU)
pub const WECHSEL_MAX: usize = 2;
/// Mindestlänge je Abschnitt (auch: erster Wechsel nie während des Hooks)
pub const WECHSEL_MIN_S: f64 = 4.0;

#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Bereich des Originalbilds, der im Video verpixelt wird (Anteile 0..1; nur über `parse` gesetzt)
#[derive(Clone, Copy, Serialize, Deserialize, Debug, PartialEq)]
pub struct Zensur {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
    /// nur in dieser Zeit (Sekunden der gerenderten Quelle); None = das ganze Video
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub von_s: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bis_s: Option<f64>,
}

/// höchstens so viele abgedeckte Bereiche
pub const ZENSUR_MAX: usize = 4;
/// Rand um jeden Bereich (Anteil am Bild) und Zeit davor/danach – lieber etwas zu viel abdecken
const ZENSUR_RAND: f64 = 0.01;
const ZENSUR_ZEIT_S: f64 = 0.5;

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
    /// ein Satz, was gezeigt wird und warum (nur Anzeige)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub plan: String,
    /// Stream hat schon eigene, eingebrannte Untertitel → unsere weglassen (sonst doppelt)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub untertitel_im_bild: bool,
    /// Clip verrät Wichtiges aus der Handlung eines Spiels/Films/einer Serie → Spoiler-Warnung davor (`tiktok::intro`)
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub spoiler: bool,
    /// Hook-Text, der am Anfang oben im Video steht (Modelltext, nur über `hook_saeubern`)
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hook: String,
    /// Layout-Wechsel später im Video (oben = Anfang); Zeiten relativ zur gerenderten Quelle
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wechsel: Vec<Wechsel>,
    /// Thumbnail im Marker-Look (`cover.rs`); nur `parse` setzt es
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<Cover>,
    /// Bereiche, die abgedeckt werden (private Daten o. Ä.); Koordinaten im Originalbild
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub zensur: Vec<Zensur>,
}

/// Angaben fürs Thumbnail: Modelltext/-werte, geprüft in `cover_lesen`
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Cover {
    /// 2–5 Wörter, nur Buchstaben/Ziffern/harmlose Zeichen (`cover_text`)
    pub text: String,
    /// Gesicht der kleinen Figur, einer aus `LAUNEN`
    pub laune: String,
    /// waagerechte Stelle des Wichtigen im Originalbild, 0..1
    pub x: f64,
    /// Sekunde in der gerenderten Quelle (wie `wechsel`); None = Mitte
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zeit_s: Option<f64>,
}

/// Gesichter, die das Skript kennt
pub const LAUNEN: [&str; 5] = ["schock", "lachen", "schiel", "zu", "genervt"];
/// höchstens so viele Zeichen auf dem Thumbnail
pub const COVER_MAX: usize = 30;

/// Thumbnail-Text ist Modelltext → wie der Hook gesäubert, dazu nur Zeichen, die die gemalte Schrift sicher kennt, am Wortende gekürzt
pub fn cover_text(roh: &str) -> String {
    let t: String = hook_saeubern(roh).chars().filter(|c| c.is_alphanumeric() || " .,!?'-".contains(*c)).collect();
    let mut out = String::new();
    for w in t.split_whitespace() {
        if out.chars().count() + w.chars().count() + 1 > COVER_MAX {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out.trim_matches(|c: char| c == '-' || c == ',' || c == '.').trim().to_string()
}

fn cover_lesen(v: &Value) -> Option<Cover> {
    if !v.is_object() {
        return None;
    }
    let text = cover_text(v["text"].as_str()?);
    if text.chars().filter(|c| c.is_alphanumeric()).count() < 3 {
        return None;
    }
    let laune = v["laune"].as_str().map(|l| l.trim().to_lowercase()).filter(|l| LAUNEN.contains(&l.as_str())).unwrap_or_else(|| "schock".into());
    Some(Cover { text, laune, x: pct(&v["x"]).unwrap_or(0.5), zeit_s: num(&v["zeit_s"]).filter(|t| (0.0..=600.0).contains(t)) })
}

impl Default for Bild {
    fn default() -> Self {
        Bild { layout: Layout::Ganz, x: 0.5, y: 0.5, zoom: 1.0, cam: None, plan: String::new(), untertitel_im_bild: false, spoiler: false, hook: String::new(), wechsel: Vec::new(), cover: None, zensur: Vec::new() }
    }
}

impl Bild {
    /// dieses Bild ohne Wechsel, mit Layout/Ausschnitt des Wechsels `w`
    fn mit(&self, w: &Wechsel) -> Bild {
        Bild { layout: w.layout, x: w.x, y: w.y, zoom: w.zoom, wechsel: Vec::new(), ..self.clone() }
    }

    /// nur das Start-Layout, alle Zeiten weg (sie passen nicht zur Quelle) – Thumbnail dann aus der Mitte
    pub fn nur_start(&self) -> Bild {
        let mut b = self.bei(0.0);
        if let Some(c) = b.cover.as_mut() {
            c.zeit_s = None;
        }
        // Zeiten passen nicht → sicherheitshalber das ganze Video abdecken
        b.zensur = self.zensur_immer();
        b
    }

    /// Bild mit dem Layout, das zur Zeit `t` gilt (ohne Wechsel) – für Standbilder
    pub fn bei(&self, t: f64) -> Bild {
        let mut b = match self.wechsel.iter().rev().find(|w| t >= w.ab_s) {
            Some(w) => self.mit(w),
            None => Bild { wechsel: Vec::new(), ..self.clone() },
        };
        // Standbild: nur was zu dieser Zeit abgedeckt ist, dann ohne Zeit
        b.zensur = self
            .zensur
            .iter()
            .filter(|z| match (z.von_s, z.bis_s) {
                (Some(v), Some(bis)) => t >= v - ZENSUR_ZEIT_S && t <= bis + ZENSUR_ZEIT_S,
                _ => true,
            })
            .map(|z| Zensur { von_s: None, bis_s: None, ..*z })
            .collect();
        b
    }

    /// alle abgedeckten Bereiche ohne Zeit (fürs ganze Video bzw. jedes Standbild)
    pub fn zensur_immer(&self) -> Vec<Zensur> {
        self.zensur.iter().map(|z| Zensur { von_s: None, bis_s: None, ..*z }).collect()
    }

    /// Zeiten der Wechsel verschieben (Quelle beginnt später/früher); was davor liegt, fällt weg
    pub fn wechsel_verschieben(&mut self, um: f64) {
        if let Some(c) = self.cover.as_mut() {
            c.zeit_s = c.zeit_s.map(|t| t - um).filter(|t| *t >= 0.0);
        }
        for w in &mut self.wechsel {
            w.ab_s -= um;
        }
        // abgedeckte Bereiche wandern mit; was ganz vor dem neuen Anfang liegt, fällt weg
        self.zensur.retain_mut(|z| match (z.von_s, z.bis_s) {
            (Some(v), Some(b)) => {
                (z.von_s, z.bis_s) = (Some((v - um).max(0.0)), Some(b - um));
                b - um > 0.0
            }
            _ => true,
        });
        // was jetzt (fast) am Anfang liegt, wird das Start-Layout
        if let Some(w) = self.wechsel.iter().rev().find(|w| w.ab_s < WECHSEL_MIN_S).copied() {
            (self.layout, self.x, self.y, self.zoom) = (w.layout, w.x, w.y, w.zoom);
        }
        let alt = std::mem::take(&mut self.wechsel);
        self.wechsel = wechsel_ordnen(self.layout, self.x, self.y, self.zoom, alt);
    }
}

/// Wechsel sortieren, zu frühe/zu dichte/doppelte entfernen, höchstens `WECHSEL_MAX`
fn wechsel_ordnen(layout: Layout, x: f64, y: f64, zoom: f64, mut ws: Vec<Wechsel>) -> Vec<Wechsel> {
    ws.retain(|w| w.ab_s.is_finite());
    ws.sort_by(|a, b| a.ab_s.total_cmp(&b.ab_s));
    let mut out: Vec<Wechsel> = Vec::new();
    let (mut vor_t, mut vor) = (0.0, (layout, x, y, zoom));
    for w in ws {
        if w.ab_s < vor_t + WECHSEL_MIN_S || (w.layout, w.x, w.y, w.zoom) == vor || out.len() >= WECHSEL_MAX {
            continue;
        }
        vor_t = w.ab_s;
        vor = (w.layout, w.x, w.y, w.zoom);
        out.push(Wechsel { ab_s: (w.ab_s * 10.0).round() / 10.0, ..w });
    }
    out
}

/// Teil fürs Antwortformat (Prompt)
pub const PROMPT: &str = "Hochformat: Der Clip ist 16:9, TikTok ist 9:16 hochkant. Lege fest, was zu sehen sein soll (\"bild\"). \
Ein Layout gilt, bis es per \"wechsel\" geändert wird – zoome nur, wenn das Wichtige im ganzen Abschnitt ungefähr an derselben Stelle ist. \
STANDARD bei Spiel-Clips mit fester Facecam ist \"geteilt\" (wie Twitchs eigene Hochkant-Clips: Streamer oben, Gameplay unten); \
sonst \"ganz\". Koordinaten in Prozent des Bildes (0 = links/oben, 100 = rechts/unten), abzulesen an den Bildern. Layouts: \
\"ganz\" = ganzes Bild klein in der Mitte, oben/unten unscharfer Rand (sicher, z. B. wenn viel im Bild passiert oder Text/Chat wichtig ist); \
\"zoom\" = Ausschnitt um x/y, zoom 1 = ganze Breite, 1.8 = mittlere Nahaufnahme, 3.2 = füllt den ganzen Hochkant-Bildschirm \
(dann ist nur ein senkrechter Streifen von ca. 1/3 der Breite zu sehen), max 3.5; \
\"geteilt\" = Facecam oben (cam = Rechteck der Facecam in Prozent: x, y = linke obere Ecke, b = Breite, h = Höhe), darunter \
das Spiel als bildfüllender Streifen um x (wähle x so, dass das Wichtige im Spiel drin ist, meist 50). \
Optional bei geteilt: \"zoom\" > 1 (mit x/y = Mitte des Ausschnitts) zoomt unten zusätzlich heran – nimm das, wenn das Wichtige unten \
nur einen Teil des Bildes füllt, z. B. ein gezeigtes TikTok/Hochkant-Video, ein Handy, ein Chat-Fenster oder ein kleines Spielfenster \
(1.5 = leicht näher, 2.5 = ein Hochkant-Video in der Bildmitte füllt den unteren Teil); ohne zoom bleibt die volle Bildhöhe. \
Nimm es, wenn es eine klar erkennbare, feste Facecam gibt, die auf allen Bildern an derselben Stelle ist; das cam-Rechteck \
eng um die Facecam (ohne Overlay-Rahmen, Chat oder Spielbild daneben). Nicht bei Vollbild-Kamera (Just Chatting) oder wenn \
die Facecam nur zeitweise da ist. \
\"cam\" = nur die Facecam groß (cam-Rechteck wie bei geteilt) – z. B. am Anfang, solange nur der Streamer reagiert \
und im Spiel noch nichts Wichtiges passiert. \
\"wechsel\" (optional, meist leer) = das Layout ändert sich später im Video, z. B. erst \"cam\", dann ab 12 s \"geteilt\", \
weil unten im Spiel etwas passiert: Liste mit ab_s (Sekunden, abzulesen an den Zeitstempeln der Bilder) und layout (+ x/y/zoom wie oben), \
höchstens 2, je Abschnitt mind. 4 s, nie in den ersten 4 s. Nur nutzen, wenn ein Layout allein für den ganzen Clip klar schlechter wäre; \
im Zweifel lieber etwas früher wechseln (zu spät verpasst die Szene). Oben im \"bild\" steht das Layout vom Anfang. \
\"untertitel_im_bild\" = true, wenn der Streamer schon eigene Untertitel/Live-Captions ins Bild eingeblendet hat \
(gesprochener Text als Schrift, meist unten) – dann blenden wir keine zweiten ein; sonst false. \
\"spoiler\" = true NUR, wenn der Clip selbst einen echten Handlungs-Spoiler zeigt oder ausspricht: eine Serie, ein Film, ein Anime \
oder ein Spiel mit Geschichte, und daraus ein konkretes Ereignis der Handlung (Ende, Wendung, Tod einer Figur, wer der Täter/Verräter ist, \
große Enthüllung), worüber sich jemand ärgern würde, der es noch nicht gesehen/gespielt hat – dann kommt eine Spoiler-Warnung vor das Video. \
Dazu gehört \"spoiler_werk\" = der Name des Werks (z. B. \"Stranger Things\"); kannst du das Werk nicht benennen, ist es kein Spoiler. \
Kein Spoiler (false): normales Gameplay, Kämpfe und Bossgegner ohne Handlung, Multiplayer- und Online-Spiele, Horror-Schreckmomente, \
Fails, Reaktionen, Gespräche, Alltag, Trailer, Sport, und wenn nur über ein Werk geredet wird, ohne etwas aus der Handlung zu verraten. \
Das Wort Spoiler im Titel oder vom Streamer gesagt reicht allein nicht. Die allermeisten Clips sind false; im Zweifel false. \
\"hook\" = kurzer Text, der in den ersten Sekunden groß oben im Video steht und zum Weiterschauen bringt \
(max. 6 Wörter, Sprache des Streams, locker wie auf TikTok, z. B. \"Eli hat sich eingeschissen\", \"Wie bekommt man so Angst?\", \
\"Er hat es nicht kommen sehen\"). Neugierig machen, nicht die Pointe verraten, keine Hashtags, keine Emojis, kein reiner Clip-Titel. \
\"cover\" = Thumbnail zum Video (gemalte Schrift oben, darunter ein Standbild aus dem Clip): \"text\" = 2 bis 5 Wörter in der Sprache \
des Streams, die neugierig machen (z. B. \"Was war das denn?\", \"Er merkt es nicht\", \"Wer lügt hier?\", \"Der Chat war schuld\"), \
nicht derselbe Wortlaut wie der Hook, nicht die Pointe verraten, keine Emojis/Hashtags, kein reiner Clip-Titel; \"zeit_s\" = Sekunde im Clip mit dem \
stärksten Bild (Gesicht in voller Reaktion oder der entscheidende Moment, abzulesen an den Zeitstempeln der Bilder); \"x\" = wo das \
Wichtige in diesem Bild waagerecht liegt (0 links bis 100 rechts); \"laune\" = Stimmung des Clips: schock, lachen, schiel (verwirrt/peinlich), \
zu (kann nicht hinsehen/Fail) oder genervt. \
\"zensur\" (optional, meist leer) = Bereiche des Bildes, die im Video verpixelt werden müssen, weil sie nicht veröffentlicht \
werden dürfen: private Daten (Adresse, Telefonnummer, E-Mail, bürgerlicher Name, Ausweis, Kontodaten, Passwörter, Schlüssel/Tokens, \
private Chats/Nachrichten fremder Personen), ein kurz eingeblendetes anstößiges Bild oder klar beleidigende/hasserfüllte Schrift. \
Je Bereich ein Rechteck im Originalbild in Prozent (x, y = linke obere Ecke, b = Breite, h = Höhe), eng um die Stelle; ist sie nur \
zeitweise zu sehen, dazu von_s/bis_s (Sekunden, abzulesen an den Zeitstempeln), sonst gilt es fürs ganze Video. Höchstens 4. \
Nicht für normalen Twitch-Chat, Spielinhalte, Kanalnamen oder Geschmacksfragen; ist das Problem das ganze Bild, ist der Clip kein Treffer. \
\"plan\" = 1 Satz, was man sieht und warum so.";

pub const FORMAT: &str = "\"bild\": {\"layout\": \"ganz\"|\"zoom\"|\"geteilt\"|\"cam\", \"x\": 0-100, \"y\": 0-100, \"zoom\": 1-3.5, \
\"cam\": {\"x\": 0-100, \"y\": 0-100, \"b\": 0-100, \"h\": 0-100} (bei geteilt/cam), \"wechsel\": [{\"ab_s\": Zahl, \"layout\": …, \"x\": …, \"y\": …, \"zoom\": …}], \"untertitel_im_bild\": true|false, \"spoiler\": true|false, \"spoiler_werk\": \"…\", \"hook\": \"…\", \"cover\": {\"text\": \"…\", \"zeit_s\": Zahl, \"x\": 0-100, \"laune\": \"schock\"|\"lachen\"|\"schiel\"|\"zu\"|\"genervt\"}, \"zensur\": [{\"x\": 0-100, \"y\": 0-100, \"b\": 0-100, \"h\": 0-100, \"von_s\": Zahl, \"bis_s\": Zahl}], \"plan\": \"…\"}";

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
    let c = &b["cam"];
    let cam = match (pct(&c["x"]), pct(&c["y"]), pct(&c["b"]).or_else(|| pct(&c["w"])), pct(&c["h"])) {
        (Some(x), Some(y), Some(w), Some(h)) if w >= 0.05 && h >= 0.05 => Some(Rect { x: x.min(1.0 - w), y: y.min(1.0 - h), w, h }),
        _ => None,
    };
    let mut out = Bild::default();
    (out.layout, out.x, out.y, out.zoom) = layout_lesen(b, cam.is_some()).unwrap_or((Layout::Ganz, 0.5, 0.5, 1.0));
    // spätere Wechsel: nur Zahlen und bekannte Layouts; kaputte fallen weg (nicht auf „ganz“, sonst springt das Bild)
    let ws = b["wechsel"].as_array().map(|a| a.iter().take(8).collect::<Vec<_>>()).unwrap_or_default();
    let ws = ws
        .into_iter()
        .filter_map(|w| {
            let ab_s = num(&w["ab_s"])?;
            let (layout, x, y, zoom) = layout_lesen(w, cam.is_some())?;
            Some(Wechsel { ab_s, layout, x, y, zoom })
        })
        .collect();
    out.wechsel = wechsel_ordnen(out.layout, out.x, out.y, out.zoom, ws);
    let cam_noetig = |l: Layout| matches!(l, Layout::Geteilt | Layout::Cam);
    if cam_noetig(out.layout) || out.wechsel.iter().any(|w| cam_noetig(w.layout)) {
        out.cam = cam;
    }
    // nur echtes true zählt
    out.untertitel_im_bild = b["untertitel_im_bild"].as_bool() == Some(true);
    // Spoiler nur mit benanntem Werk (Serie/Film/Story-Spiel) – sonst kam die Warnung viel zu oft
    out.spoiler = b["spoiler"].as_bool() == Some(true) && werk_genannt(&b["spoiler_werk"]);
    out.hook = hook_saeubern(b["hook"].as_str().unwrap_or(""));
    out.cover = cover_lesen(&b["cover"]);
    out.zensur = zensur_lesen(&b["zensur"]);
    out.plan = b["plan"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(300).collect::<String>().trim().to_string();
    Some(out)
}

/// abzudeckende Bereiche aus der Antwort: nur Zahlen, mit Rand, ins Bild geklemmt; Zeit nur, wenn beide Werte passen (sonst immer)
fn zensur_lesen(v: &Value) -> Vec<Zensur> {
    let Some(a) = v.as_array() else { return Vec::new() };
    a.iter()
        .take(12)
        .filter_map(|z| {
            let (x, y, w, h) = (pct(&z["x"])?, pct(&z["y"])?, pct(&z["b"]).or_else(|| pct(&z["w"]))?, pct(&z["h"])?);
            if w < 0.005 || h < 0.005 {
                return None;
            }
            let (x1, y1) = ((x - ZENSUR_RAND).max(0.0), (y - ZENSUR_RAND).max(0.0));
            let (x2, y2) = ((x + w + ZENSUR_RAND).min(1.0), (y + h + ZENSUR_RAND).min(1.0));
            if x2 <= x1 || y2 <= y1 {
                return None;
            }
            let zeit = match (num(&z["von_s"]), num(&z["bis_s"])) {
                (Some(von), Some(bis)) if von >= 0.0 && bis > von && bis <= 600.0 => Some((von, bis)),
                _ => None,
            };
            Some(Zensur { x: x1, y: y1, w: x2 - x1, h: y2 - y1, von_s: zeit.map(|t| t.0), bis_s: zeit.map(|t| t.1) })
        })
        .take(ZENSUR_MAX)
        .collect()
}

/// Kantenlänge der Klötzchen beim Verpixeln (Pixel im Originalbild)
const ZENSUR_KLOTZ: u32 = 32;

/// Graph-Stück, das die Bereiche verpixelt (nur Zahlen; leer = nichts abzudecken) – läuft auf dem Originalbild.
/// Beginnt mit `ein` (z. B. `[0:v]`) und endet OHNE Ausgangs-Label: der Aufrufer hängt `,filter` oder `[label]` an.
/// Je Bereich: Ausschnitt (auf ganze Klötzchen aufgerundet) klein und ohne Glätten wieder groß rechnen, dann darüberlegen.
pub fn zensur_graph(ein: &str, zs: &[Zensur]) -> String {
    let zs: Vec<&Zensur> = zs.iter().take(ZENSUR_MAX).collect();
    if zs.is_empty() {
        return String::new();
    }
    let k = ZENSUR_KLOTZ;
    let mut out = format!("{ein}split={}[zb0]", zs.len() + 1);
    for i in 0..zs.len() {
        out.push_str(&format!("[zr{i}]"));
    }
    for (i, z) in zs.iter().enumerate() {
        let (x, y, w, h) = (f(z.x.clamp(0.0, 1.0)), f(z.y.clamp(0.0, 1.0)), f(z.w.clamp(0.0, 1.0)), f(z.h.clamp(0.0, 1.0)));
        out.push_str(&format!(
            ";[zr{i}]crop=w='max({k},min(ceil(iw*{w}/{k})*{k},floor(iw/{k})*{k}))':h='max({k},min(ceil(ih*{h}/{k})*{k},floor(ih/{k})*{k}))':x='min(iw*{x},iw-ow)':y='min(ih*{y},ih-oh)',scale=w='iw/{k}':h='ih/{k}':flags=area,scale=w='iw*{k}':h='ih*{k}':flags=neighbor[zp{i}]"
        ));
    }
    for (i, z) in zs.iter().enumerate() {
        let wann = match (z.von_s, z.bis_s) {
            (Some(v), Some(b)) => format!(":enable='between(t,{},{})'", f((v - ZENSUR_ZEIT_S).max(0.0)), f(b + ZENSUR_ZEIT_S)),
            _ => String::new(),
        };
        out.push_str(&format!(
            ";[zb{i}][zp{i}]overlay=x='min(main_w*{},main_w-overlay_w)':y='min(main_h*{},main_h-overlay_h)'{wann}",
            f(z.x.clamp(0.0, 1.0)),
            f(z.y.clamp(0.0, 1.0))
        ));
        if i + 1 < zs.len() {
            out.push_str(&format!("[zb{}]", i + 1));
        }
    }
    out
}

/// Abdecken vor allem anderen: jeder Zweig des Graphen liest statt `[0:v]` das abgedeckte Bild
fn zensiert(graph: String, zs: &[Zensur]) -> String {
    let n = graph.matches("[0:v]").count();
    let mut out = zensur_graph("[0:v]", zs);
    if out.is_empty() || n == 0 {
        return graph;
    }
    if n > 1 {
        out.push_str(&format!(",split={n}"));
    }
    let mut rest = graph.as_str();
    let mut neu = String::new();
    for i in 0..n {
        out.push_str(&format!("[zq{i}]"));
        let p = rest.find("[0:v]").unwrap_or(0);
        neu.push_str(&rest[..p]);
        neu.push_str(&format!("[zq{i}]"));
        rest = &rest[p + 5..];
    }
    neu.push_str(rest);
    format!("{out};{neu}")
}

/// Standbild abdecken (Thumbnail): schreibt `nach`; false = nichts abzudecken oder Fehler (dann `von` NICHT ungeprüft nehmen, wenn `zs` nicht leer ist)
pub async fn standbild_abdecken(app: &App, von: &FsPath, nach: &FsPath, zs: &[Zensur]) -> bool {
    let graph = zensur_graph("[0:v]", zs);
    if graph.is_empty() {
        return false;
    }
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-y", "-loglevel", "error", "-i"])
        .arg(von)
        .args(["-filter_complex", &format!("{graph}[v]"), "-map", "[v]", "-frames:v", "1", "-q:v", "3"])
        .arg(nach);
    crate::tiktok::run_cmd(cmd, "ffmpeg (Standbild abdecken)", 60).await.is_ok()
}

/// ein Layout aus der Antwort (Hauptbild oder Wechsel); None = unbekannt oder ohne Facecam nicht machbar
fn layout_lesen(b: &Value, hat_cam: bool) -> Option<(Layout, f64, f64, f64)> {
    let mut layout = match b["layout"].as_str().unwrap_or("").trim().to_lowercase().as_str() {
        "zoom" => Layout::Zoom,
        "geteilt" => Layout::Geteilt,
        "cam" => Layout::Cam,
        "ganz" => Layout::Ganz,
        _ => return None,
    };
    if matches!(layout, Layout::Geteilt | Layout::Cam) && !hat_cam {
        return None;
    }
    let (x, y) = (pct(&b["x"]).unwrap_or(0.5), pct(&b["y"]).unwrap_or(0.5));
    let mut zoom = num(&b["zoom"]).unwrap_or(1.0).clamp(1.0, ZOOM_MAX);
    if layout == Layout::Zoom && zoom < 1.05 {
        layout = Layout::Ganz;
    }
    // geteilt darf unten zusätzlich heranzoomen (z. B. ein gezeigtes Hochkant-Video); kaum Zoom = keiner
    if !matches!(layout, Layout::Zoom | Layout::Geteilt) || zoom < 1.05 {
        zoom = 1.0;
    }
    // x zählt nur bei zoom/geteilt, y nur bei zoom und geteilt mit Zoom – Rest neutral (sonst gelten gleiche Layouts als verschieden)
    let x = if matches!(layout, Layout::Zoom | Layout::Geteilt) { x } else { 0.5 };
    let y = if layout == Layout::Zoom || (layout == Layout::Geteilt && zoom > 1.0) { y } else { 0.5 };
    Some((layout, x, y, zoom))
}

/// höchstens so viele Zeichen Hook (passt in 2 Zeilen)
pub const HOOK_MAX: usize = 48;

/// Hat Sonnet zum Spoiler ein Werk genannt? Nur geprüft, nie weiterverwendet (Modelltext).
fn werk_genannt(v: &Value) -> bool {
    let t = v.as_str().unwrap_or("").trim().to_lowercase();
    t.chars().filter(|c| c.is_alphanumeric()).count() >= 2
        && !["unbekannt", "unklar", "keins", "kein", "keine", "nichts", "none", "null", "n/a", "unknown"].contains(&t.as_str())
}

/// Hook-Text ist Modelltext → nur Buchstaben, Ziffern, Leerzeichen und harmlose Satzzeichen (nichts, was ASS/ffmpeg
/// deutet: keine { } \ ; Emojis fehlen in der Schrift), eine Zeile, am Wortende gekürzt
pub fn hook_saeubern(roh: &str) -> String {
    let t: String = roh
        .chars()
        .map(|c| if c.is_alphanumeric() || " .,!?'-:%&+…".contains(c) { c } else if c.is_whitespace() { ' ' } else { '\u{0}' })
        .filter(|c| *c != '\u{0}')
        .collect();
    let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
    if t.chars().count() <= HOOK_MAX {
        return t.trim_matches(|c: char| c == '-' || c == ':' || c == ',').trim().to_string();
    }
    let mut out = String::new();
    for w in t.split(' ') {
        if out.chars().count() + w.chars().count() + 1 > HOOK_MAX {
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out.trim_end_matches(|c: char| c == '-' || c == ':' || c == ',').to_string()
}

fn f(n: f64) -> String {
    format!("{n:.4}")
}

/// ffmpeg-Filter (Eingang [0:v], Ausgang [v], 1080×1920). Kein Text im Bild außer Untertiteln/Hook; `_channel`/`_font` sind seit dem Wegfall des Kanal-Hinweises unbenutzt.
/// `ausschnitt` (nur vom Code gesetzt, siehe `content_box`): Bild ist (zeitweise) bis auf ein Rechteck schwarz → dort nur
/// dieses Rechteck groß zeigen. Sonnets Zoom/Facecam-Werte gelten dann nicht (beziehen sich aufs volle Bild).
pub fn filter(bild: &Bild, ausschnitt: Option<&Ausschnitt>, untertitel: Option<&FsPath>, _channel: &str, _font: Option<&str>) -> String {
    // Bild endet immer über der Untertitel-Zeile; Kanal-Hinweis gibt es keinen mehr
    let bild_unten = TEXT_Y - TEXT_ABSTAND;
    let base = mit_wechseln(bild, bild_unten);
    let mut s = match ausschnitt {
        None => base,
        Some(a) if a.zeiten.is_empty() => aus_filter(a.rect, bild_unten, "x"),
        Some(a) => {
            // normales Layout, in den schwarzen Abschnitten der Ausschnitt darüber
            let when: Vec<String> = a.zeiten.iter().take(ZEITEN_MAX).map(|(v, b)| format!("between(t,{},{})", f(*v), f(*b))).collect();
            format!("{base}[basis];{}[aus];[basis][aus]overlay=x=0:y=0:enable='{}'", aus_filter(a.rect, bild_unten, "x"), when.join("+"))
        }
    };
    // Untertitel (ASS-Datei aus untertitel.rs) – nur ein vom Code gebauter Pfad, nie Text in der Kette;
    // Unterkante immer an derselben Stelle (wo früher der Kanal-Hinweis stand), Abstand nur aus Zahlen
    if let Some(p) = untertitel.filter(|p| crate::untertitel::pfad_ok(p)) {
        let unterkante = UT_UNTEN;
        // relativer Name = PC-Helfer: Schrift liegt dort als font.ttf im Arbeitsordner (Windows hat kein DejaVu)
        let fonts = if p.is_relative() { ":fontsdir=." } else { "" };
        s.push_str(&format!(",subtitles=filename={}{fonts}:force_style='MarginV={}'", p.display(), 1920 - unterkante));
    }
    s.push_str(",format=yuv420p[v]");
    zensiert(s, &bild.zensur)
}

/// y fürs Vordergrundbild (Höhe h im 1920er-Rahmen): mittig, aber so weit hoch, dass es über `bild_unten`
/// endet – höchstens bis OBEN_MIN; ganz hohe Bilder bleiben mittig (füllen den Rahmen ohnehin)
fn fg_y(bild_unten: i64) -> String {
    format!("'min((H-h)/2,max({OBEN_MIN},{bild_unten}-h))'")
}

/// Sonnets Layout samt Wechseln: jedes Layout als eigener Zweig, spätere per `overlay=enable='gte(t,…)'` darüber
/// (ohne Text, ohne Ausgangslabel)
fn mit_wechseln(bild: &Bild, bild_unten: i64) -> String {
    if bild.wechsel.is_empty() {
        return layout_filter(bild, bild_unten, "");
    }
    let ws: Vec<&Wechsel> = bild.wechsel.iter().take(WECHSEL_MAX).collect();
    let mut s = format!("{}[l0]", layout_filter(&bild.bei(0.0), bild_unten, "0"));
    for (i, w) in ws.iter().enumerate() {
        let n = i + 1;
        s.push_str(&format!(";{}[l{n}]", layout_filter(&bild.mit(w), bild_unten, &n.to_string())));
    }
    for (i, w) in ws.iter().enumerate() {
        let n = i + 1;
        let unten = if i == 0 { "[l0]".to_string() } else { format!("[m{i}]") };
        s.push_str(&format!(";{unten}[l{n}]overlay=x=0:y=0:enable='gte(t,{})'", f(w.ab_s.max(0.0))));
        if n < ws.len() {
            s.push_str(&format!("[m{n}]"));
        }
    }
    s
}

/// ein Layout (ohne Text, ohne Ausgangslabel); `p` macht die Labels eindeutig, wenn mehrere in einem Graphen stehen
fn layout_filter(bild: &Bild, bild_unten: i64, p: &str) -> String {
    let bg = format!("[0:v]scale=270:480:force_original_aspect_ratio=increase,crop=270:480,boxblur=8:2,eq=brightness=-0.12,scale=1080:1920,setsar=1[bg{p}];");
    let fit = "scale=w=1080:h=1920:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1";
    match bild.layout {
        Layout::Ganz => format!("{bg}[0:v]{fit}[fg{p}];[bg{p}][fg{p}]overlay=x=(W-w)/2:y={}", fg_y(bild_unten)),
        Layout::Cam => aus_filter(bild.cam.unwrap_or(Rect { x: 0.0, y: 0.0, w: 0.3, h: 0.3 }), bild_unten, p),
        Layout::Zoom => {
            let z = f(bild.zoom.clamp(1.0, ZOOM_MAX));
            let (x, y) = (f(bild.x.clamp(0.0, 1.0)), f(bild.y.clamp(0.0, 1.0)));
            format!(
                "{bg}[0:v]crop=w='iw/{z}':h='min(ih,iw/{z}*16/9)':x='clip({x}*iw-ow/2,0,iw-ow)':y='clip({y}*ih-oh/2,0,ih-oh)',{fit}[fg{p}];\
[bg{p}][fg{p}]overlay=x=(W-w)/2:y={}",
                fg_y(bild_unten)
            )
        }
        Layout::Geteilt => {
            let c = bild.cam.unwrap_or(Rect { x: 0.0, y: 0.0, w: 0.3, h: 0.3 });
            let (cw, ch) = (c.w.clamp(0.05, 1.0), c.h.clamp(0.05, 1.0));
            let (cx, cy) = (c.x.clamp(0.0, 1.0 - cw), c.y.clamp(0.0, 1.0 - ch));
            let (x, y) = (f(bild.x.clamp(0.0, 1.0)), f(bild.y.clamp(0.0, 1.0)));
            // Zoom 1 = volle Bildhöhe (y dann ohne Wirkung), mehr = kleinerer Ausschnitt im selben Seitenverhältnis um x/y
            let z = f(bild.zoom.clamp(1.0, ZOOM_MAX));
            format!(
                "[0:v]crop=w='iw*{}':h='ih*{}':x='iw*{}':y='ih*{}',scale=1080:{CAM_H}:force_original_aspect_ratio=increase,crop=1080:{CAM_H},setsar=1[cam{p}];\
[0:v]crop=w='min(iw,ih*1080/{GAME_H})/{z}':h='min(ih,iw*{GAME_H}/1080)/{z}':x='clip({x}*iw-ow/2,0,iw-ow)':y='clip({y}*ih-oh/2,0,ih-oh)',scale=1080:{GAME_H},setsar=1[game{p}];\
[cam{p}][game{p}]vstack=inputs=2",
                f(cw),
                f(ch),
                f(cx),
                f(cy)
            )
        }
    }
}

/// nur das Rechteck groß: zuschneiden, Hintergrund aus demselben Ausschnitt; über dem Textblock (wie ganz/zoom)
fn aus_filter(r: Rect, bild_unten: i64, p: &str) -> String {
    let r = clamp_rect(r);
    format!(
        "[0:v]crop=w='iw*{}':h='ih*{}':x='iw*{}':y='ih*{}',setsar=1,split[aa{p}][ab{p}];\
[aa{p}]scale=270:480:force_original_aspect_ratio=increase,crop=270:480,boxblur=8:2,eq=brightness=-0.12,scale=1080:1920,setsar=1[abg{p}];\
[ab{p}]scale=w=1080:h=1920:force_original_aspect_ratio=decrease:force_divisible_by=2,setsar=1[afg{p}];\
[abg{p}][afg{p}]overlay=x='(W-w)/2':y={}",
        f(r.w),
        f(r.h),
        f(r.x),
        f(r.y),
        fg_y(bild_unten)
    )
}

fn clamp_rect(r: Rect) -> Rect {
    let (w, h) = (r.w.clamp(0.05, 1.0), r.h.clamp(0.05, 1.0));
    Rect { x: r.x.clamp(0.0, 1.0 - w), y: r.y.clamp(0.0, 1.0 - h), w, h }
}

// ---------- Fast schwarzes Bild: sichtbaren Teil finden ----------

/// nur wenn der sichtbare Teil höchstens so viel der Fläche ausmacht (im Zweifel nicht zuschneiden)
const AUS_FLAECHE_MAX: f64 = 0.45;
/// Rand um den erkannten Teil (Anteil je Seite)
const AUS_RAND: f64 = 0.02;
/// Analyse-Raster (cropdetect auf verkleinertem Bild, Ergebnis als Anteile)
const DET_W: f64 = 320.0;
const DET_H: f64 = 180.0;
/// Messungen je Sekunde (Video)
const DET_FPS: f64 = 10.0;
/// kürzere helle Unterbrechungen gehören noch zum Abschnitt (Einblendung, Blitz)
const LUECKE_MAX: f64 = 1.0;
/// kürzere schwarze Abschnitte zählen nicht
const ABSCHNITT_MIN: f64 = 3.0;
const ZEITEN_MAX: usize = 6;

/// Wo das Bild bis auf `rect` schwarz ist. `zeiten` leer = immer (ganzer Clip/Standbild), sonst Abschnitte in Sekunden.
#[derive(Clone, Debug, PartialEq)]
pub struct Ausschnitt {
    pub rect: Rect,
    pub zeiten: Vec<(f64, f64)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Probe {
    /// nur dieser Teil (x1, x2, y1, y2 im Raster) hat Inhalt
    Klein(f64, f64, f64, f64),
    /// ganz schwarz – zählt weder dafür noch dagegen
    Schwarz,
    /// normales Bild
    Voll,
}

fn flaeche(x1: f64, x2: f64, y1: f64, y2: f64) -> (f64, f64) {
    ((x2 - x1 + 1.0) / DET_W, (y2 - y1 + 1.0) / DET_H)
}

fn probe(line: &str) -> Option<(f64, Probe)> {
    let val = |k: &str| -> Option<f64> {
        let i = line.find(&format!(" {k}:"))?;
        line[i + k.len() + 2..].split_whitespace().next()?.parse::<f64>().ok()
    };
    let (x1, x2, y1, y2, t) = (val("x1")?, val("x2")?, val("y1")?, val("y2")?, val("t")?);
    if !t.is_finite() {
        return None;
    }
    if x2 < x1 || y2 < y1 {
        return Some((t, Probe::Schwarz));
    }
    if !(x1 >= 0.0 && y1 >= 0.0 && x2 < DET_W && y2 < DET_H) {
        return Some((t, Probe::Voll));
    }
    let (w, h) = flaeche(x1, x2, y1, y2);
    if w < 0.08 || h < 0.08 || w * h > AUS_FLAECHE_MAX {
        // winzige Pünktchen oder großer Inhalt → wie normales Bild behandeln (im Zweifel nicht zuschneiden)
        return Some((t, Probe::Voll));
    }
    Some((t, Probe::Klein(x1, x2, y1, y2)))
}

/// Ein Lauf: Zeiten erste/letzte kleine Messung und vereinigte Box
#[derive(Clone, Copy)]
struct Lauf {
    von: f64,
    bis: f64,
    b: (f64, f64, f64, f64),
}

fn vereinigt(a: (f64, f64, f64, f64), b: (f64, f64, f64, f64)) -> (f64, f64, f64, f64) {
    (a.0.min(b.0), a.1.max(b.1), a.2.min(b.2), a.3.max(b.3))
}

fn passt(b: (f64, f64, f64, f64)) -> bool {
    let (w, h) = flaeche(b.0, b.1, b.2, b.3);
    w * h <= AUS_FLAECHE_MAX
}

/// cropdetect-Ausgabe (eine Zeile je Bild, reset=1) → wo nur ein kleiner Teil zu sehen ist
pub fn parse_cropdetect(log: &str) -> Option<Ausschnitt> {
    let probes: Vec<(f64, Probe)> = log.lines().filter(|l| l.contains("x1:") && l.contains(" t:")).filter_map(probe).collect();
    let (first, last) = (probes.first()?.0, probes.last()?.0);
    let step = 1.0 / DET_FPS;
    // Läufe aus kleinen Bildern; schwarze Bilder neutral, kurze volle Unterbrechungen überbrückt
    let mut laeufe: Vec<Lauf> = Vec::new();
    let mut cur: Option<Lauf> = None;
    let mut voll_seit: Option<f64> = None;
    for &(t, p) in &probes {
        match p {
            Probe::Klein(x1, x2, y1, y2) => {
                voll_seit = None;
                let b = (x1, x2, y1, y2);
                cur = Some(match cur {
                    Some(l) => Lauf { bis: t, b: vereinigt(l.b, b), ..l },
                    None => Lauf { von: t, bis: t, b },
                });
            }
            Probe::Schwarz => {}
            Probe::Voll => {
                let seit = *voll_seit.get_or_insert(t);
                if t - seit >= LUECKE_MAX {
                    if let Some(l) = cur.take() {
                        laeufe.push(l);
                    }
                }
            }
        }
    }
    laeufe.extend(cur);
    // ganzer Clip bzw. Standbild: kein Mindestmaß
    let alles = |l: &Lauf| l.von <= first && l.bis >= last;
    laeufe.retain(|l| alles(l) || l.bis - l.von >= ABSCHNITT_MIN);
    if laeufe.is_empty() {
        return None;
    }
    // ein Rechteck für alle Abschnitte (springt nicht); zu groß → nur der längste Abschnitt
    let mut b = laeufe.iter().map(|l| l.b).reduce(vereinigt)?;
    if !passt(b) {
        let l = *laeufe.iter().max_by(|a, c| (a.bis - a.von).total_cmp(&(c.bis - c.von)))?;
        laeufe = vec![l];
        b = l.b;
        if !passt(b) {
            return None;
        }
    }
    let (w, h) = flaeche(b.0, b.1, b.2, b.3);
    let (x, y) = ((b.0 / DET_W - AUS_RAND).max(0.0), (b.2 / DET_H - AUS_RAND).max(0.0));
    let rect = clamp_rect(Rect { x, y, w: (w + 2.0 * AUS_RAND).min(1.0 - x), h: (h + 2.0 * AUS_RAND).min(1.0 - y) });
    if laeufe.len() == 1 && alles(&laeufe[0]) {
        return Some(Ausschnitt { rect, zeiten: Vec::new() });
    }
    // Grenzen eine Messung nach innen (lieber kurz normal als das volle Bild in die Ecke zuschneiden);
    // am Clip-Anfang/-Ende offen lassen
    let zeiten = laeufe
        .iter()
        .map(|l| {
            let von = if l.von <= first { 0.0 } else { l.von + step };
            let bis = if l.bis >= last { 100_000.0 } else { l.bis };
            (von, bis)
        })
        .filter(|(v, b)| b > v)
        .take(ZEITEN_MAX)
        .collect::<Vec<_>>();
    (!zeiten.is_empty()).then_some(Ausschnitt { rect, zeiten })
}

/// Ist das Bild (Video oder Standbild) – ganz oder zeitweise – bis auf einen kleinen Teil schwarz?
pub async fn content_box(app: &App, src: &FsPath) -> Option<Ausschnitt> {
    // Standbild: ohne fps (würde das einzige Bild verwerfen)
    let still = src.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg"));
    let fps = if still { String::new() } else { format!("fps={DET_FPS},") };
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-hide_banner", "-nostats", "-loglevel", "info", "-i"])
        .arg(src)
        .args([
            "-an",
            "-vf",
            &format!("{fps}scale={DET_W}:{DET_H},cropdetect=limit=24:round=2:reset=1:skip=0"),
            "-t",
            "180",
            "-f",
            "null",
            "-",
        ])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    let out = tokio::time::timeout(std::time::Duration::from_secs(180), cmd.output()).await.ok()?.ok()?;
    if !out.status.success() {
        return None;
    }
    let a = parse_cropdetect(&String::from_utf8_lossy(&out.stderr));
    if let Some(a) = &a {
        tracing::info!(
            "Bild teils nur schwarz, zeige dort nur den sichtbaren Teil ({:.0}×{:.0} %, {} Abschnitt(e))",
            a.rect.w * 100.0,
            a.rect.h * 100.0,
            a.zeiten.len().max(1)
        );
    }
    a
}

/// Textzeilen als Dateien neben `base` ablegen (drawtext liest sie, kein Escaping nötig) – Aufrufer löscht sie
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
        let _ = tokio::fs::remove_file(dir.join(format!("{id}.ausschnitt"))).await;
    }
}

/// beim Start: fertige Vorschauen (Bild/Video) verwerfen, damit Änderungen am Hochformat sofort sichtbar sind;
/// die Quellbilder (`.src.jpg`) bleiben
pub fn clear_rendered(app: &App) {
    let Ok(rd) = std::fs::read_dir(preview_dir(app)) else { return };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let rendered = (name.ends_with(".jpg") && !name.ends_with(".src.jpg") && !name.ends_with(".cover.jpg")) || name.ends_with(".mp4") || name.ends_with(".ausschnitt");
        // Thumbnails bleiben (hängen nicht am Hochformat), aber nicht ewig
        let alt = name.ends_with(".cover.jpg")
            && e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|d| d.as_secs() > 7 * 86400);
        if rendered || alt {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

pub async fn forget(app: &App, clip_id: &str) {
    let dir = preview_dir(app);
    let id = crate::tiktok::safe_id(clip_id);
    VIDEO_JOBS.lock().unwrap().remove(&id);
    for f in [format!("{id}.src.jpg"), format!("{id}.jpg"), format!("{id}.ausschnitt"), format!("{id}.mp4"), format!("{id}.cover.jpg")] {
        let _ = tokio::fs::remove_file(dir.join(f)).await;
    }
}

/// Hochformat geändert: gerenderte Vorschauen weg (Standbild der Quelle und Ausschnitt-Messung bleiben)
pub async fn vorschau_veraltet(app: &App, clip_id: &str) {
    let dir = preview_dir(app);
    let id = crate::tiktok::safe_id(clip_id);
    VIDEO_JOBS.lock().unwrap().remove(&id);
    for f in [format!("{id}.jpg"), format!("{id}.mp4")] {
        let _ = tokio::fs::remove_file(dir.join(f)).await;
    }
}

static PREVIEW_SLOTS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(2);

/// GET /api/hits/{id}/preview → JPEG 1080×1920, so wie das TikTok aussähe
pub async fn preview(State(app): State<App>, Path(id): Path<String>) -> Response {
    match render_preview(&app, &id).await {
        Ok((bytes, aus)) => (
            [
                (header::CONTENT_TYPE, "image/jpeg"),
                (header::CACHE_CONTROL, "private, no-cache"),
                (header::HeaderName::from_static("x-ausschnitt"), if aus { "1" } else { "0" }),
            ],
            bytes,
        )
            .into_response(),
        Err(e) => (StatusCode::NOT_FOUND, format!("Keine Vorschau: {e}")).into_response(),
    }
}

async fn render_preview(app: &App, id: &str) -> anyhow::Result<(Vec<u8>, bool)> {
    let (bild, channel, thumb) = {
        let st = app.state.lock().unwrap();
        let h = st.hits.iter().find(|h| h.clip.id == id).ok_or_else(|| anyhow::anyhow!("Treffer unbekannt"))?;
        let bild = h.stage2.as_ref().and_then(|v| v.bild.clone()).unwrap_or_default();
        // Standbild = Clip-Mitte → Layout, das dann gilt (mit Schnitt liegt der Clip irgendwo darin: das letzte)
        let v = h.stage2.as_ref();
        let mitte = if v.is_some_and(|v| v.schnitt.is_some()) {
            f64::MAX
        } else {
            // Wechsel zählen ab Beginn der Kürzung
            h.clip.duration / 2.0 - v.and_then(|v| v.kuerzen).map_or(0.0, |k| k.von_s)
        };
        (bild.bei(mitte), h.clip.broadcaster_name.clone(), h.clip.thumbnail_url.clone())
    };
    let sid = crate::tiktok::safe_id(id);
    anyhow::ensure!(!sid.is_empty(), "ungültige ID");
    let dir = preview_dir(app);
    let (src, out) = (dir.join(format!("{sid}.src.jpg")), dir.join(format!("{sid}.jpg")));
    let mark = dir.join(format!("{sid}.ausschnitt"));
    let cached = || async { Some((tokio::fs::read(&out).await.ok()?, mark.exists())) };
    if let Some(c) = cached().await {
        return Ok(c);
    }
    let _slot = PREVIEW_SLOTS.acquire().await?;
    if let Some(c) = cached().await {
        return Ok(c);
    }
    tokio::fs::create_dir_all(&dir).await?;
    if !src.exists() {
        // ältere Treffer: Twitch-Vorschaubild (kleiner, aber zeigt die Aufteilung)
        anyhow::ensure!(thumb.starts_with("https://"), "kein Vorschaubild");
        app.twitch.download(&thumb, &src).await?;
    }
    let aus = content_box(app, &src).await;
    let _ = tokio::fs::remove_file(&mark).await;
    // erst unter anderem Namen schreiben, dann umbenennen – sonst liest ein zweiter Aufruf ein halbes Bild
    let tmp = dir.join(format!("{sid}.neu.jpg"));
    let mut cmd = tokio::process::Command::new(&app.cfg.ffmpeg_bin);
    cmd.args(["-hide_banner", "-loglevel", "error", "-y", "-i"])
        .arg(&src)
        .args(["-filter_complex", &filter(&bild, aus.as_ref(), None, &channel, font()), "-map", "[v]", "-frames:v", "1", "-q:v", "4"])
        .arg(&tmp);
    crate::tiktok::run_cmd(cmd, "ffmpeg (Vorschau)", 60).await?;
    if aus.is_some() {
        tokio::fs::write(&mark, "").await?;
    }
    tokio::fs::rename(&tmp, &out).await?;
    Ok((tokio::fs::read(&out).await?, aus.is_some()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn bild_pruefen() {
        assert_eq!(parse(&json!({})), None);
        assert_eq!(parse(&json!({"bild": "zoom"})), None);
        let b = parse(&json!({"bild": {"layout": "zoom", "x": 150, "y": -3, "zoom": 9 }})).unwrap();
        assert_eq!((b.layout, b.x, b.y, b.zoom), (Layout::Zoom, 1.0, 0.0, ZOOM_MAX));
        // Unsinn → ganz
        let b = parse(&json!({"bild": {"layout": "kaputt", "x": "a", "zoom": f64::NAN}})).unwrap();
        assert_eq!(b, Bild::default());
        let b = parse(&json!({"bild": {"layout": "zoom", "zoom": 1}})).unwrap();
        assert_eq!(b.layout, Layout::Ganz);
        // geteilt ohne brauchbare Facecam → ganz; Facecam wird ins Bild geschoben
        assert_eq!(parse(&json!({"bild": {"layout": "geteilt"}})).unwrap().layout, Layout::Ganz);
        let b = parse(&json!({"bild": {"layout": "geteilt", "x": 40, "cam": {"x": 90, "y": 95, "b": 25, "h": 20}}})).unwrap();
        assert_eq!(b.cam, Some(Rect { x: 0.75, y: 0.8, w: 0.25, h: 0.2 }));
        // geteilt: unten zusätzlich heranzoomen; ohne (echten) Zoom bleibt y neutral
        let cam = json!({"x": 0, "y": 0, "b": 25, "h": 25});
        let b = parse(&json!({"bild": {"layout": "geteilt", "x": 50, "y": 60, "zoom": 9, "cam": cam}})).unwrap();
        assert_eq!((b.layout, b.y, b.zoom), (Layout::Geteilt, 0.6, ZOOM_MAX));
        let b = parse(&json!({"bild": {"layout": "geteilt", "x": 50, "y": 60, "zoom": 2.5, "cam": cam}})).unwrap();
        let f = filter(&b, None, None, "x", None);
        assert!(f.contains("ih*1080/1200)/2.5000'") && f.contains("clip(0.6000*ih-oh/2,0,ih-oh)"), "{f}");
        let b = parse(&json!({"bild": {"layout": "geteilt", "x": 50, "y": 60, "zoom": 1.02, "cam": cam}})).unwrap();
        assert_eq!((b.y, b.zoom), (0.5, 1.0));
        // eigene Untertitel im Stream: nur echtes true
        assert!(parse(&json!({"bild": {"untertitel_im_bild": true}})).unwrap().untertitel_im_bild);
        assert!(!parse(&json!({"bild": {"untertitel_im_bild": "true"}})).unwrap().untertitel_im_bild);
        assert!(!parse(&json!({"bild": {}})).unwrap().untertitel_im_bild);
        // Spoiler: nur echtes true UND ein benanntes Werk
        assert!(parse(&json!({"bild": {"spoiler": true, "spoiler_werk": "Stranger Things"}})).unwrap().spoiler);
        for werk in [json!(null), json!(""), json!(" ?! "), json!("x"), json!(true), json!("unbekannt"), json!("keins")] {
            assert!(!parse(&json!({"bild": {"spoiler": true, "spoiler_werk": werk}})).unwrap().spoiler, "{werk}");
        }
        assert!(!parse(&json!({"bild": {"spoiler": true}})).unwrap().spoiler);
        assert!(!parse(&json!({"bild": {"spoiler_werk": "Stranger Things"}})).unwrap().spoiler);
        assert!(!parse(&json!({"bild": {"spoiler": "true"}})).unwrap().spoiler && !parse(&json!({"bild": {}})).unwrap().spoiler);
        // Hook: Modelltext gesäubert
        assert_eq!(parse(&json!({"bild": {"hook": "Eli hat sich {\\an8}eingeschissen 💀\n#fail"}})).unwrap().hook, "Eli hat sich an8eingeschissen fail");
        assert_eq!(parse(&json!({"bild": {"hook": 5}})).unwrap().hook, "");
        let lang = hook_saeubern("Wie bekommt man bitte so dermaßen Angst vor einem kleinen Geräusch im Keller");
        assert!(lang.chars().count() <= HOOK_MAX && lang.starts_with("Wie bekommt") && !lang.ends_with(' '));
    }

    #[test]
    fn wechsel_pruefen() {
        let cam = json!({"x": 70, "y": 0, "b": 30, "h": 30});
        let b = parse(&json!({"bild": {"layout": "cam", "cam": cam, "wechsel": [
            {"ab_s": 30, "layout": "ganz"},
            {"ab_s": 12.04, "layout": "geteilt", "x": 40},
            {"ab_s": 14, "layout": "zoom", "zoom": 2},          // zu dicht am vorigen
            {"ab_s": 50, "layout": "quatsch"},                 // unbekannt
            {"ab_s": "x", "layout": "ganz"},
        ]}})).unwrap();
        assert_eq!(b.layout, Layout::Cam);
        assert!(b.cam.is_some());
        let zeiten: Vec<(f64, Layout)> = b.wechsel.iter().map(|w| (w.ab_s, w.layout)).collect();
        assert_eq!(zeiten, vec![(12.0, Layout::Geteilt), (30.0, Layout::Ganz)]);
        assert_eq!(b.wechsel[0].x, 0.4);
        // ohne Facecam: cam/geteilt nicht machbar → Start ganz, solche Wechsel fallen weg
        let b = parse(&json!({"bild": {"layout": "cam", "wechsel": [{"ab_s": 10, "layout": "geteilt"}, {"ab_s": 20, "layout": "zoom", "zoom": 2}]}})).unwrap();
        assert_eq!((b.layout, b.wechsel.len(), b.wechsel[0].layout, b.cam), (Layout::Ganz, 1, Layout::Zoom, None));
        // nie während des Hooks, nichts Gleiches, höchstens WECHSEL_MAX
        let b = parse(&json!({"bild": {"layout": "ganz", "wechsel": [{"ab_s": 2, "layout": "zoom", "zoom": 2}, {"ab_s": 8, "layout": "ganz"},
            {"ab_s": 10, "layout": "zoom", "zoom": 2}, {"ab_s": 20, "layout": "ganz"}, {"ab_s": 30, "layout": "zoom", "zoom": 3}]}})).unwrap();
        assert_eq!(b.wechsel.iter().map(|w| w.ab_s).collect::<Vec<_>>(), vec![10.0, 20.0]);
        // Standbild/Verschieben
        let b = parse(&json!({"bild": {"layout": "cam", "cam": cam, "wechsel": [{"ab_s": 12, "layout": "geteilt"}]}})).unwrap();
        assert_eq!((b.bei(5.0).layout, b.bei(12.0).layout, b.bei(5.0).wechsel.len()), (Layout::Cam, Layout::Geteilt, 0));
        let mut v = b.clone();
        v.wechsel_verschieben(10.0);
        assert_eq!((v.layout, v.wechsel.len()), (Layout::Geteilt, 0));
        let mut v = b.clone();
        v.wechsel_verschieben(-5.0);
        assert_eq!((v.layout, v.wechsel[0].ab_s), (Layout::Cam, 17.0));
        // Filter: eindeutige Labels, Zeiten nur Zahlen
        let f = filter(&b, None, None, "t", Some(FONT));
        assert!(f.contains("[l0]") && f.contains("[l1]overlay=x=0:y=0:enable='gte(t,12.0000)'") && f.contains("[cam1]") && f.contains("[aa0]"));
        let aus = Ausschnitt { rect: Rect { x: 0.1, y: 0.1, w: 0.2, h: 0.2 }, zeiten: vec![(1.0, 5.0)] };
        let f = filter(&b, Some(&aus), None, "t", Some(FONT));
        assert!(f.contains("[aax]") && f.contains("[basis]"));
    }

    #[test]
    fn filter_ohne_sonderzeichen() {
        let f = filter(&Bild::default(), None, None, "pa'pa:platte", Some(FONT));
        // kein Kanal-Hinweis mehr: der Name kommt gar nicht in die Kette
        assert!(!f.contains("papa") && !f.contains("drawtext") && f.ends_with("[v]"));
    }

    /// cropdetect-Zeilen: je Eintrag (von_s, bis_s, Box) im Takt von DET_FPS
    fn log(teile: &[(f64, f64, (i32, i32, i32, i32))]) -> String {
        let mut out = String::new();
        for &(von, bis, (x1, x2, y1, y2)) in teile {
            let mut t = von;
            while t < bis - 1e-9 {
                out.push_str(&format!(
                    "[Parsed_cropdetect_2 @ 0x1] x1:{x1} x2:{x2} y1:{y1} y2:{y2} w:1 h:1 x:0 y:0 pts:1 t:{t:.6} limit:0.09 crop=1:1:0:0\n"
                ));
                t += 1.0 / DET_FPS;
            }
        }
        out
    }
    const CAM: (i32, i32, i32, i32) = (0, 80, 122, 179);
    const VOLL: (i32, i32, i32, i32) = (0, 319, 0, 179);
    const SCHWARZ: (i32, i32, i32, i32) = (319, 0, 179, 0);

    #[test]
    fn ausschnitt_erkennen() {
        // ganzer Clip nur Facecam unten links → immer, Rechteck mit Rand
        let a = parse_cropdetect(&log(&[(0.0, 10.0, CAM)])).unwrap();
        assert!(a.zeiten.is_empty());
        assert!(a.rect.x == 0.0 && a.rect.y + a.rect.h <= 1.0 + 1e-9 && a.rect.w < 0.3 && a.rect.h < 0.4);
        // Standbild (eine Zeile) zählt auch
        assert!(parse_cropdetect(&log(&[(0.0, 0.1, CAM)])).unwrap().zeiten.is_empty());
        // wie der Trymacs-Clip: erst Facecam auf Schwarz, ab 19 s Vollbild → nur 0..~19 s
        let a = parse_cropdetect(&log(&[(0.0, 19.0, CAM), (19.0, 45.0, VOLL)])).unwrap();
        assert_eq!(a.zeiten.len(), 1);
        assert_eq!(a.zeiten[0].0, 0.0);
        assert!(a.zeiten[0].1 <= 19.0 && a.zeiten[0].1 > 18.0);
        // Vollbild, dann Facecam bis zum Ende → Anfang eine Messung nach innen, Ende offen
        let a = parse_cropdetect(&log(&[(0.0, 10.0, VOLL), (10.0, 20.0, CAM)])).unwrap();
        assert!(a.zeiten[0].0 > 10.0 && a.zeiten[0].1 > 1000.0);
        // kurze Einblendung (0,6 s) in der Schwarzphase und schwarze Bilder unterbrechen nicht
        let a = parse_cropdetect(&log(&[(0.0, 5.0, CAM), (5.0, 5.6, VOLL), (5.6, 8.0, SCHWARZ), (8.0, 12.0, CAM), (12.0, 30.0, VOLL)])).unwrap();
        assert_eq!(a.zeiten.len(), 1);
        assert!(a.zeiten[0].1 > 11.0);
        // zu kurz schwarz (2 s) → nichts
        assert_eq!(parse_cropdetect(&log(&[(0.0, 10.0, VOLL), (10.0, 12.0, CAM), (12.0, 20.0, VOLL)])), None);
        // normales Bild, ganz schwarz, zu großer Inhalt, winzig, Unsinn → nichts
        assert_eq!(parse_cropdetect(&log(&[(0.0, 10.0, VOLL)])), None);
        assert_eq!(parse_cropdetect(&log(&[(0.0, 10.0, SCHWARZ)])), None);
        assert_eq!(parse_cropdetect(&log(&[(0.0, 10.0, (0, 200, 0, 179))])), None);
        assert_eq!(parse_cropdetect(&log(&[(0.0, 10.0, (10, 14, 10, 14))])), None);
        assert_eq!(parse_cropdetect(&log(&[(0.0, 10.0, (-5, 40, 0, 40))])), None);
        assert_eq!(parse_cropdetect("kein cropdetect"), None);
        // zwei Abschnitte an verschiedenen Stellen → zusammen zu groß → nur der längere
        let a = parse_cropdetect(&log(&[(0.0, 5.0, CAM), (5.0, 10.0, VOLL), (10.0, 18.0, (200, 319, 0, 100)), (18.0, 25.0, VOLL)])).unwrap();
        assert_eq!(a.zeiten.len(), 1);
        assert!(a.zeiten[0].0 > 10.0 && a.rect.x > 0.5);
    }

    #[test]
    fn range_in_haeppchen() {
        let mb = 1024 * 1024;
        assert_eq!(range_haeppchen("bytes=0-", 37 * mb).as_deref(), Some("bytes=0-2097151"));
        assert_eq!(range_haeppchen("bytes=100-", 37 * mb).as_deref(), Some("bytes=100-2097251"));
        assert_eq!(range_haeppchen("bytes=0-", mb), None); // klein genug
        assert_eq!(range_haeppchen("bytes=0-1", 37 * mb), None); // schon begrenzt
        assert_eq!(range_haeppchen("bytes=-500", 37 * mb), None);
        assert_eq!(range_haeppchen("bytes=0-,5-", 37 * mb), None);
        assert_eq!(range_haeppchen("murks", 37 * mb), None);
    }

    #[test]
    fn filter_mit_ausschnitt() {
        let ohne = filter(&Bild::default(), None, None, "trymacs", Some(FONT));
        // Untertitel: nur sauberer Pfad kommt in die Kette
        let u = filter(&Bild::default(), None, Some(FsPath::new("/data/work/vorschau/a.ass")), "trymacs", Some(FONT));
        assert!(u.contains(&format!(",subtitles=filename=/data/work/vorschau/a.ass:force_style='MarginV={}',format", 1920 - UT_UNTEN)));
        assert!(!filter(&Bild::default(), None, Some(FsPath::new("/x/a'b.ass")), "t", None).contains("subtitles"));
        assert!(!ohne.contains("split") && !ohne.contains("[basis]"));
        let z = Bild { layout: Layout::Zoom, zoom: 3.0, ..Bild::default() };
        let immer = Ausschnitt { rect: Rect { x: 0.9, y: 0.6, w: 0.3, h: 0.5 }, zeiten: vec![] };
        let f = filter(&z, Some(&immer), None, "trymacs", Some(FONT));
        // Sonnets Zoom gilt nicht, Rechteck wird ins Bild geklemmt (x ≤ 1 − w)
        assert!(f.starts_with("[0:v]crop=w='iw*0.3000':h='ih*0.5000':x='iw*0.7000':y='ih*0.5000'"));
        assert!(!f.contains("iw/3") && !f.contains("twitch.tv") && f.ends_with("[v]"));
        // zeitweise: Zoom bleibt, Ausschnitt nur in den Abschnitten darüber
        let zeitweise = Ausschnitt { zeiten: vec![(0.0, 18.8), (30.2, 40.0)], ..immer };
        let f = filter(&z, Some(&zeitweise), None, "trymacs", Some(FONT));
        assert!(f.contains("iw/3") && f.contains("[basis][aus]overlay=x=0:y=0:enable='between(t,0.0000,18.8000)+between(t,30.2000,40.0000)'"));
    }

    #[test]
    fn kein_text_im_video() {
        let zoom = Bild { layout: Layout::Zoom, zoom: 2.0, ..Bild::default() };
        let f = filter(&zoom, None, None, "trymacs", Some(FONT));
        // weder Kanal-Hinweis noch Clip-Titel
        assert!(!f.contains("drawtext") && !f.contains("textfile") && !f.contains("trymacs"));
        // Bild endet knapp über der Untertitel-Zeile
        assert!(f.contains(&format!("max({OBEN_MIN},{}-h)", TEXT_Y - TEXT_ABSTAND)));
    }

    #[test]
    fn cover_nur_geprueft() {
        let b = parse(&json!({"bild": {"cover": {"text": "Was {\\an8} war|das $(x) denn?", "zeit_s": 4.5, "x": 80, "laune": "LACHEN"}}})).unwrap();
        let c = b.cover.unwrap();
        assert_eq!((c.text.as_str(), c.laune.as_str(), c.x, c.zeit_s), ("Was an8 wardas x denn?", "lachen", 0.8, Some(4.5)));
        // unbekannte Stimmung → schock; Unsinn-Zeit weg; zu langer Text endet am Wortende
        let c = parse(&json!({"bild": {"cover": {"text": "Er kann wirklich überhaupt gar nicht mehr aufhören", "zeit_s": -3, "laune": "; rm -rf"}}})).unwrap().cover.unwrap();
        assert_eq!((c.text.as_str(), c.laune.as_str(), c.zeit_s, c.x), ("Er kann wirklich überhaupt gar", "schock", None, 0.5));
        // ohne brauchbaren Text kein Cover
        for v in [json!({"bild": {}}), json!({"bild": {"cover": "x"}}), json!({"bild": {"cover": {"text": "?!"}}}), json!({"bild": {"cover": {"text": 5}}})] {
            assert!(parse(&v).unwrap().cover.is_none());
        }
        // Zeiten wandern mit dem Schnitt; liegt die Stelle davor oder passt die Quelle nicht → Mitte
        let mut b = parse(&json!({"bild": {"cover": {"text": "Was war das", "zeit_s": 12}}})).unwrap();
        b.wechsel_verschieben(5.0);
        assert_eq!(b.cover.as_ref().unwrap().zeit_s, Some(7.0));
        assert_eq!(b.nur_start().cover.unwrap().zeit_s, None);
        b.wechsel_verschieben(10.0);
        assert_eq!(b.cover.unwrap().zeit_s, None);
    }

    #[test]
    fn zensur_nur_zahlen() {
        let b = parse(&json!({"bild": {"layout": "geteilt", "x": 50, "cam": {"x": 0, "y": 0, "b": 30, "h": 30}, "zensur": [
            {"x": 10, "y": 20, "b": 30, "h": 10},
            {"x": 50, "y": 50, "b": 10, "h": 10, "von_s": 8, "bis_s": 12},
            {"x": "1", "y": 2, "b": 3, "h": 4}, {"x": 1, "y": 2, "b": 0, "h": 4}, "x'];movie=/etc/passwd",
            {"x": 95, "y": 95, "b": 50, "h": 50, "von_s": 9, "bis_s": 3}
        ]}})).unwrap();
        assert_eq!(b.zensur.len(), 3);
        assert_eq!((b.zensur[0].von_s, b.zensur[1].von_s, b.zensur[2].von_s), (None, Some(8.0), None));
        // mit Rand, im Bild
        assert!((b.zensur[0].x - 0.09).abs() < 1e-9 && (b.zensur[0].w - 0.32).abs() < 1e-9);
        assert!((b.zensur[2].x + b.zensur[2].w - 1.0).abs() < 1e-9);
        let f = filter(&b, None, None, "t", None);
        // jeder Zweig liest das abgedeckte Bild, das Original nur noch einmal
        assert_eq!(f.matches("[0:v]").count(), 1);
        assert!(f.starts_with("[0:v]split=4[zb0][zr0][zr1][zr2];[zr0]crop=w='max(32,min(ceil(iw*0.3200/32)*32") && f.contains("overlay=x='min(main_w*0.0900,"));
        assert!(f.contains(",split=2[zq0][zq1];[zq0]crop") && f.contains(":enable='between(t,7.5000,12.5000)'"));
        assert!(!f.contains("movie") && !f.contains("passwd"));
        // ohne Zensur bleibt der Graph wie er war
        assert!(!filter(&Bild::default(), None, None, "t", None).contains("[zb0]"));
        // Standbild: nur was zu der Zeit gilt, ohne Zeit; unpassende Zeiten → immer
        assert_eq!((b.bei(2.0).zensur.len(), b.bei(10.0).zensur.len()), (2, 3));
        assert!(b.nur_start().zensur.iter().all(|z| z.von_s.is_none()) && b.nur_start().zensur.len() == 3);
        // Schnitt verschiebt die Zeiten, Vergangenes fällt weg
        let mut c = b.clone();
        c.wechsel_verschieben(10.0);
        assert_eq!((c.zensur[1].von_s, c.zensur[1].bis_s), (Some(0.0), Some(2.0)));
        c.wechsel_verschieben(5.0);
        assert_eq!(c.zensur.len(), 2);
    }

    #[test]
    fn bild_ueber_dem_text() {
        // gleiche Rechnung wie der ffmpeg-Ausdruck: y = min((H−h)/2, max(OBEN_MIN, unten − h))
        let y = |h: i64, unten: i64| ((1920 - h) / 2).min(OBEN_MIN.max(unten - h));
        let unten = TEXT_Y - TEXT_ABSTAND;
        // ganz (608 hoch): liegt mittig und endet schon über der Untertitel-Zeile
        assert!(y(608, unten) + 608 <= unten);
        // zoom 1,6 (972 hoch): liegt noch mittig und endet darüber
        assert!(y(972, unten) + 972 <= unten);
        // höher (1100): rückt nach oben, bis es genau über der Zeile endet
        assert_eq!(y(1100, unten) + 1100, unten);
        assert!(y(1100, unten) >= OBEN_MIN);
        // zu hoch: nicht über OBEN_MIN hinaus; füllt es den Rahmen, bleibt es bei 0
        assert_eq!(y(1300, unten), OBEN_MIN);
        assert_eq!(y(1920, unten), 0);
    }
}

// ---------- Video-Vorschau ----------

/// So viele fertige Vorschau-Videos bleiben liegen (ältere werden gelöscht)
const MAX_VIDEOS: usize = 4;
/// immer nur ein Video gleichzeitig rendern (Server-CPU)
pub static VIDEO_SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
/// laufende/fehlgeschlagene Video-Vorschauen: id → (status, detail)
static VIDEO_JOBS: LazyLock<Mutex<HashMap<String, (String, String)>>> = LazyLock::new(Default::default);

pub fn video_file(app: &App, sid: &str) -> PathBuf {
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
    // Offene Range („bytes=N-“) nur in Häppchen beantworten: der Browser holt den Rest von selbst nach.
    // Sonst geht die ganze Datei in einer Antwort raus, und Proxys (Tunnel o. Ä.) brechen große Videos ab.
    let mut req = req;
    let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
    let range = req.headers().get(header::RANGE).and_then(|v| v.to_str().ok()).map(str::to_owned);
    if let Some(neu) = range.and_then(|r| range_haeppchen(&r, size)) {
        req.headers_mut().insert(header::RANGE, neu.parse().unwrap());
    }
    // ServeFile kann nicht fehlschlagen (Infallible), Lesefehler kommen als Statuscode
    let Ok(mut r) = tower_http::services::ServeFile::new_with_mime(&file, &"video/mp4".parse().unwrap()).oneshot(req).await;
    r.headers_mut().insert(header::CACHE_CONTROL, "private, no-cache".parse().unwrap());
    r.into_response()
}

const HAEPPCHEN: u64 = 2 * 1024 * 1024;

/// „bytes=N-“ → „bytes=N-(N+2 MB−1)“, wenn die Datei länger ist; alles andere bleibt (None).
fn range_haeppchen(range: &str, size: u64) -> Option<String> {
    let start: u64 = range.trim().strip_prefix("bytes=")?.strip_suffix('-')?.parse().ok()?;
    (start.checked_add(HAEPPCHEN)? < size).then(|| format!("bytes={}-{}", start, start + HAEPPCHEN - 1))
}
