//! Gleicher Moment, mehrere Clips: Clippen mehrere Zuschauer dieselbe Szene, soll daraus nur EIN Treffer werden.
//! Ein Moment ist eine Zeitspanne im Stream: mit Aufzeichnung über `vod_offset` (≈ Ende des Clips), sonst über
//! die Erstellzeit (Twitch-Clips enden meist kurz vor dem Klick). Gleiches Thema zu anderer Zeit = neuer Moment.

use serde::{Deserialize, Serialize};

use crate::twitch::{parse_rfc3339, Clip};

/// so lange merken wir uns Momente von Treffern (spätere Clips derselben Szene kommen meist binnen Stunden)
pub const KEEP_S: u64 = 2 * 86400;
/// so viel der kürzeren Spanne muss sich überdecken, damit es dieselbe Szene ist
const UEBERDECKUNG: f64 = 0.5;
/// so dicht hintereinander (Lücke zwischen den Spannen, Offsets sind nur ±30 s genau) kann es noch dieselbe Szene sein –
/// z. B. zwei Stücke desselben Songs. Das entscheidet dann Sonnet (`nachbar`).
pub const NACHBAR_S: f64 = 90.0;

/// Moment eines Treffers (oder eines neuen Clips zum Vergleichen)
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq, Default)]
pub struct Moment {
    /// Clip-ID des Treffers
    pub id: String,
    pub title: String,
    /// Kanal (klein geschrieben)
    pub kanal: String,
    #[serde(default)]
    pub video_id: String,
    /// Ende im VOD (Sekunden), falls bekannt
    #[serde(default)]
    pub vod_ende: Option<f64>,
    /// Erstellzeit (Unix) ≈ Ende des Clips
    pub erstellt: u64,
    pub dauer: f64,
    /// Sonnets Beschreibung des Treffers (gesäubert) – für Nachbar-Clips, auch wenn der Treffer schon gepostet ist
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub grund: String,
}

/// Verweis auf den Treffer, zu dem ein Clip doppelt war
#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
pub struct Verweis {
    pub id: String,
    pub title: String,
}

impl Moment {
    pub fn of(c: &Clip) -> Self {
        Moment {
            id: c.id.clone(),
            title: c.title.clone(),
            kanal: c.broadcaster_name.to_lowercase(),
            video_id: if crate::video::has_vod(c) { c.video_id.clone() } else { String::new() },
            vod_ende: if crate::video::has_vod(c) { c.vod_offset } else { None },
            erstellt: parse_rfc3339(&c.created_at).unwrap_or(0),
            dauer: c.duration,
            grund: String::new(),
        }
    }

    /// Moment eines Treffers mit eigenem Schnitt: die geschnittene Spanne zählt (fängt spätere Clips darin)
    pub fn mit_schnitt(c: &Clip, schnitt: Option<&crate::pipeline::Cut>) -> Self {
        let mut m = Moment::of(c);
        if let Some(s) = schnitt.filter(|s| !m.video_id.is_empty() && s.video_id == m.video_id && s.end_s > s.start_s) {
            m.vod_ende = Some(s.end_s);
            m.dauer = s.end_s - s.start_s;
        }
        m
    }

    pub fn verweis(&self) -> Verweis {
        Verweis { id: self.id.clone(), title: self.title.clone() }
    }
}

/// Zeitspannen (Ende, Dauer) zweier Momente in derselben Zeitrechnung – None = nicht vergleichbar
/// (anderer Kanal, andere Aufzeichnung, kaputte Zeit). Beide mit Aufzeichnung → VOD-Sekunden, sonst Erstellzeit.
fn spannen(a: &Moment, b: &Moment) -> Option<((f64, f64), (f64, f64))> {
    if a.kanal.is_empty() || a.kanal != b.kanal {
        return None;
    }
    let (ea, eb) = match (a.vod_ende, b.vod_ende) {
        (Some(x), Some(y)) if !a.video_id.is_empty() && !b.video_id.is_empty() => {
            if a.video_id != b.video_id {
                return None;
            }
            (x, y)
        }
        _ => {
            if a.erstellt == 0 || b.erstellt == 0 {
                return None;
            }
            (a.erstellt as f64, b.erstellt as f64)
        }
    };
    Some(((ea, a.dauer.clamp(5.0, 180.0)), (eb, b.dauer.clamp(5.0, 180.0))))
}

/// Dieselbe Szene? Gleicher Kanal und die Zeitspannen überdecken sich zu mind. der Hälfte der kürzeren.
/// Beide mit Aufzeichnung → VOD-Sekunden (andere Aufzeichnung = anderer Stream), sonst Erstellzeit.
pub fn gleich(a: &Moment, b: &Moment) -> bool {
    let Some(((ea, da), (eb, db))) = spannen(a, b) else { return false };
    let ueber = ea.min(eb) - (ea - da).max(eb - db);
    ueber >= UEBERDECKUNG * da.min(db)
}

/// Lücke in Sekunden zwischen den Spannen (0 = überlappen); negativ = `a` liegt vor `b`, positiv = danach
pub fn abstand(a: &Moment, b: &Moment) -> Option<f64> {
    let ((ea, da), (eb, db)) = spannen(a, b)?;
    Some(if ea < eb - db {
        -(eb - db - ea)
    } else if eb < ea - da {
        ea - da - eb
    } else {
        0.0
    })
}

/// Nah dran (gleich oder höchstens NACHBAR_S Lücke) – solche Clips werden nacheinander geprüft
pub fn nah(a: &Moment, b: &Moment) -> bool {
    abstand(a, b).is_some_and(|d| d.abs() <= NACHBAR_S)
}

/// Nachbar: nah dran, aber nicht sicher dieselbe Szene (Sonnet entscheidet)
pub fn nachbar(a: &Moment, b: &Moment) -> bool {
    nah(a, b) && !gleich(a, b)
}

/// Clips so ordnen, dass bei mehreren Clips derselben Szene der beste zuerst geprüft wird (mehr Views, dann länger).
/// Sonst bleibt die Reihenfolge (älteste zuerst). Erwartet nach Erstellzeit sortierte Clips.
pub fn beste_zuerst(clips: &mut Vec<Clip>) {
    let m: Vec<Moment> = clips.iter().map(Moment::of).collect();
    // Gruppe = Index des ersten (ältesten) Clips derselben Szene
    let mut gruppe: Vec<usize> = (0..clips.len()).collect();
    for i in 0..clips.len() {
        if let Some(j) = (0..i).find(|&j| gleich(&m[j], &m[i])) {
            gruppe[i] = gruppe[j];
        }
    }
    let mut idx: Vec<usize> = (0..clips.len()).collect();
    idx.sort_by(|&a, &b| {
        gruppe[a].cmp(&gruppe[b]).then(clips[b].view_count.cmp(&clips[a].view_count)).then(clips[b].duration.total_cmp(&clips[a].duration))
    });
    let alt = std::mem::take(clips);
    let mut alt: Vec<Option<Clip>> = alt.into_iter().map(Some).collect();
    *clips = idx.into_iter().filter_map(|i| alt[i].take()).collect();
}

/// andere Clips derselben Szene aus einer Liste (ohne den Clip selbst)
pub fn geschwister<'a>(clip: &Clip, alle: &'a [Clip]) -> Vec<&'a Clip> {
    let m = Moment::of(clip);
    alle.iter().filter(|c| c.id != clip.id && gleich(&m, &Moment::of(c))).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(id: &str, kanal: &str, erstellt: &str, dauer: f64, vod: Option<(&str, f64)>, views: u64) -> Clip {
        Clip {
            id: id.into(),
            title: format!("T {id}"),
            broadcaster_name: kanal.into(),
            created_at: erstellt.into(),
            duration: dauer,
            video_id: vod.map(|v| v.0.to_string()).unwrap_or_default(),
            vod_offset: vod.map(|v| v.1),
            view_count: views,
            ..Default::default()
        }
    }

    #[test]
    fn gleiche_szene_erkennen() {
        let m = |c: Clip| Moment::of(&c);
        // echte Daten (Trymacs): gleiche Aufzeichnung, Offsets 12266 / 12286, 45 s / 60 s → gleich
        let a = m(clip("a", "Trymacs", "2026-12-25T14:57:30Z", 45.0, Some(("2968377562", 12266.0)), 9));
        let b = m(clip("b", "trymacs", "2026-12-25T14:57:51Z", 60.0, Some(("2968377562", 12286.0)), 3));
        assert!(gleich(&a, &b) && gleich(&b, &a));
        // gleiche Aufzeichnung, 2 Minuten später → neuer Moment
        let c = m(clip("c", "Trymacs", "2026-12-25T15:00:00Z", 30.0, Some(("2968377562", 12420.0)), 1));
        assert!(!gleich(&a, &c));
        // knapp aneinander (Überdeckung < Hälfte) → neu
        let d = m(clip("d", "Trymacs", "2026-12-25T14:58:00Z", 30.0, Some(("2968377562", 12290.0)), 1));
        assert!(!gleich(&a, &d));
        // andere Aufzeichnung → nie gleich
        let e = m(clip("e", "Trymacs", "2026-12-25T14:57:30Z", 45.0, Some(("1111", 12266.0)), 1));
        assert!(!gleich(&a, &e));
        // anderer Kanal → nie gleich
        let f = m(clip("f", "xQc", "2026-12-25T14:57:30Z", 45.0, None, 1));
        assert!(!gleich(&a, &f));
        // ohne Aufzeichnung: Erstellzeit (xQc 04:56:53 / 04:56:55, je 30 s) → gleich; 87 s auseinander → neu
        let g = m(clip("g", "xQc", "2026-12-25T04:56:53Z", 30.0, None, 1));
        let h = m(clip("h", "xQc", "2026-12-25T04:56:55Z", 30.0, None, 1));
        let i = m(clip("i", "xQc", "2026-12-25T04:58:22Z", 60.0, None, 1));
        assert!(gleich(&g, &h) && !gleich(&g, &i));
        // einer mit, einer ohne Aufzeichnung → Erstellzeit
        assert!(gleich(&a, &m(clip("j", "Trymacs", "2026-12-25T14:57:40Z", 30.0, None, 1))));
        // kaputte Zeit → nie gleich
        assert!(!gleich(&m(clip("k", "xQc", "", 30.0, None, 1)), &m(clip("l", "xQc", "", 30.0, None, 1))));
    }

    #[test]
    fn echte_treffer_paare_vom_25_12() {
        let m = |c: Clip| Moment::of(&c);
        let hugo = |off: f64, dur: f64, t: &str| m(clip(t, "LetsHugoTV", t, dur, Some(("2968564281", off)), 1));
        // gleiche Szene → ein Treffer
        assert!(gleich(&hugo(840.0, 30.0, "2026-12-25T17:17:26Z"), &hugo(858.0, 60.0, "2026-12-25T17:18:42Z")));
        let x = |t: &str, dur: f64| m(clip(t, "xQc", t, dur, None, 1));
        assert!(gleich(&x("2026-12-25T04:56:53Z", 30.0), &x("2026-12-25T04:56:55Z", 30.0)));
        // nur kurz überlappend bzw. später → eigene Clips
        assert!(!gleich(&hugo(1013.0, 60.0, "2026-12-25T17:21:35Z"), &hugo(1059.0, 60.0, "2026-12-25T17:22:01Z")));
        assert!(!gleich(&x("2026-12-25T03:20:55Z", 60.0), &x("2026-12-25T03:21:31Z", 30.0)));
        assert!(!gleich(&x("2026-12-25T05:32:22Z", 30.0), &x("2026-12-25T05:33:49Z", 60.0)));
    }

    #[test]
    fn nachbarn_erkennen() {
        let m = |c: Clip| Moment::of(&c);
        let hugo = |off: f64, dur: f64| m(clip("h", "LetsHugoTV", "2026-12-25T18:34:21Z", dur, Some(("2968564281", off)), 1));
        // 25.12.: zwei Stücke desselben Karaoke-Songs („All I want for Christmas“ / „Duet“) → Nachbarn, nicht gleich
        let (a, b) = (hugo(5389.0, 47.0), hugo(5443.0, 60.0));
        assert!(!gleich(&a, &b) && nachbar(&a, &b) && nachbar(&b, &a));
        assert_eq!(abstand(&a, &b), Some(0.0));
        // 2 Minuten Lücke → weder gleich noch Nachbar
        let c = hugo(5600.0, 30.0);
        assert!(!nah(&a, &c) && abstand(&a, &c) == Some(-181.0) && abstand(&c, &a) == Some(181.0));
        // gleich ist auch nah, aber kein Nachbar
        let d = hugo(5390.0, 30.0);
        assert!(gleich(&a, &d) && nah(&a, &d) && !nachbar(&a, &d));
        // andere Aufzeichnung / anderer Kanal → nie
        assert!(!nah(&a, &m(clip("x", "LetsHugoTV", "", 47.0, Some(("1", 5443.0)), 1))));
        assert!(!nah(&a, &m(clip("x", "xQc", "", 47.0, Some(("2968564281", 5443.0)), 1))));
    }

    #[test]
    fn schnitt_zaehlt_als_moment() {
        let c = clip("a", "Trymacs", "2026-12-25T14:57:30Z", 30.0, Some(("2968377562", 12266.0)), 1);
        let cut = crate::pipeline::Cut { video_id: "2968377562".into(), start_s: 12230.0, end_s: 12330.0 };
        let m = Moment::mit_schnitt(&c, Some(&cut));
        assert_eq!((m.vod_ende, m.dauer), (Some(12330.0), 100.0));
        // ein später Clip, der im Schnitt liegt, ist derselbe Moment
        let spaet = Moment::of(&clip("b", "Trymacs", "2026-12-25T14:58:30Z", 30.0, Some(("2968377562", 12326.0)), 1));
        assert!(gleich(&m, &spaet) && !gleich(&Moment::of(&c), &spaet));
    }

    #[test]
    fn beste_zuerst_in_der_gruppe() {
        let mut v = vec![
            clip("a", "xQc", "2026-12-25T04:56:53Z", 30.0, None, 5),
            clip("b", "xQc", "2026-12-25T04:56:55Z", 30.0, None, 50),
            clip("x", "Trymacs", "2026-12-25T04:56:56Z", 30.0, None, 1),
            clip("c", "xQc", "2026-12-25T04:57:00Z", 60.0, None, 50),
            clip("d", "xQc", "2026-12-25T05:10:00Z", 30.0, None, 99),
        ];
        beste_zuerst(&mut v);
        let ids: Vec<&str> = v.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["c", "b", "a", "x", "d"]);
        let g: Vec<&str> = geschwister(&v[0], &v).iter().map(|c| c.id.as_str()).collect();
        assert_eq!(g, ["b", "a"]);
    }
}
