//! Wer spricht wann? Für farbige Untertitel je Sprecher (Einstellung `sprecher_farben`).
//! `scripts/sprecher.py` (sherpa-onnx, kleine Modelle, CPU; Aufruf `SPRECHER_CMD`, leer = aus) liefert Abschnitte
//! `[{von, bis, sprecher}]`; hier werden daraus nur Zahlen (Sprecher 0..`MAX_SPRECHER`) je Wort. Die Farbe selbst setzt
//! `untertitel` – nie Text aus dem Skript. Jeder Fehler → alle Wörter Sprecher 0 (eine Farbe wie bisher), nie Abbruch.

use std::path::Path;
use std::time::Duration;

use crate::untertitel::Wort;
use crate::App;

/// so viele Sprecher bekommen eine eigene Farbe (weitere teilen sich die letzte)
pub const MAX_SPRECHER: u8 = 3;
/// wer insgesamt kürzer spricht, zählt nicht als eigener Sprecher (Zwischenruf, Spielton, Fehlmessung)
const MIN_REDE_S: f64 = 1.5;
/// ein Wort ohne Abschnitt nimmt den nächsten, wenn er höchstens so weit weg ist
const NAH_S: f64 = 0.5;
/// höchstens so viele Abschnitte werden gelesen
const TEILE_MAX: usize = 500;

/// rechnet auf der CPU → nur ein Lauf gleichzeitig
static LAUF: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Abschnitt: (von, bis, Sprecher-Nummer des Skripts)
pub type Teil = (f64, f64, u32);

/// Ausgabe des Skripts lesen – nur Zahlen, alles andere fällt weg
pub fn lesen(json: &str) -> Vec<Teil> {
    let Ok(serde_json::Value::Array(a)) = serde_json::from_str::<serde_json::Value>(json.trim()) else { return Vec::new() };
    a.iter()
        .take(TEILE_MAX)
        .filter_map(|t| {
            let (von, bis, s) = (t["von"].as_f64()?, t["bis"].as_f64()?, t["sprecher"].as_u64()?);
            (von.is_finite() && bis.is_finite() && von >= 0.0 && bis > von && bis <= 3600.0 && s < 64).then_some((von, bis, s as u32))
        })
        .collect()
}

/// Jedem Wort seinen Sprecher geben: 0 = wer am meisten redet (bekommt die gewohnte Farbe), dann 1, 2 …
/// Kurze Sprecher (< `MIN_REDE_S`) zählen nicht, einzelne „fremde“ Wörter mitten in der Rede eines anderen auch nicht.
/// Rückgabe: Zahl der Sprecher, die wirklich vorkommen.
pub fn zuordnen(ws: &mut [Wort], teile: &[Teil]) -> usize {
    for w in ws.iter_mut() {
        w.sprecher = 0;
    }
    // Redezeit je Sprecher → Rangfolge
    let mut zeit: Vec<(u32, f64)> = Vec::new();
    for (von, bis, s) in teile {
        match zeit.iter_mut().find(|z| z.0 == *s) {
            Some(z) => z.1 += bis - von,
            None => zeit.push((*s, bis - von)),
        }
    }
    zeit.retain(|z| z.1 >= MIN_REDE_S);
    zeit.sort_by(|a, b| b.1.total_cmp(&a.1));
    if zeit.len() < 2 {
        return zeit.len().min(1);
    }
    let rang = |s: u32| zeit.iter().position(|z| z.0 == s).map(|p| (p as u8).min(MAX_SPRECHER - 1));
    let mut roh: Vec<Option<u8>> = ws
        .iter()
        .map(|w| {
            let (mut best, mut best_s) = (None, 0.0);
            let (mut nah, mut nah_s) = (None, NAH_S);
            for (von, bis, s) in teile {
                let Some(r) = rang(*s) else { continue };
                let gemeinsam = w.bis.min(*bis) - w.von.max(*von);
                if gemeinsam > best_s {
                    (best, best_s) = (Some(r), gemeinsam);
                }
                let mitte = (w.von + w.bis) / 2.0;
                let weg = if mitte < *von { von - mitte } else { (mitte - bis).max(0.0) };
                if weg < nah_s {
                    (nah, nah_s) = (Some(r), weg);
                }
            }
            best.or(nah)
        })
        .collect();
    // Lücken: wie das Wort davor (am Anfang: wie das erste bekannte)
    let erster = roh.iter().flatten().next().copied().unwrap_or(0);
    let mut letzter = erster;
    for r in roh.iter_mut() {
        letzter = r.unwrap_or(letzter);
        *r = Some(letzter);
    }
    let mut s: Vec<u8> = roh.into_iter().map(|r| r.unwrap_or(0)).collect();
    // ein einzelnes Wort zwischen zwei Wörtern desselben anderen Sprechers ist fast immer eine Fehlmessung
    for i in 1..s.len().saturating_sub(1) {
        if s[i] != s[i - 1] && s[i - 1] == s[i + 1] {
            s[i] = s[i - 1];
        }
    }
    for (w, n) in ws.iter_mut().zip(&s) {
        w.sprecher = *n;
    }
    let mut da = s.clone();
    da.sort_unstable();
    da.dedup();
    if da.len() < 2 {
        for w in ws.iter_mut() {
            w.sprecher = 0;
        }
    }
    da.len()
}

/// Skript auf der Tondatei (16 kHz mono WAV) laufen lassen und die Wörter einfärben. Fehler → nichts geändert.
pub async fn einfaerben(app: &App, wav: &Path, ws: &mut [Wort]) {
    let mut teile = app.cfg.sprecher_cmd.split_whitespace();
    let Some(prog) = teile.next() else { return };
    if ws.len() < 2 {
        return;
    }
    let mut cmd = tokio::process::Command::new(prog);
    cmd.args(teile).arg(wav).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let out = {
        let _platz = LAUF.lock().await;
        let Ok(kind) = cmd.spawn() else {
            tracing::warn!("Sprecher-Erkennung nicht startbar");
            return;
        };
        tokio::time::timeout(Duration::from_secs(180), kind.wait_with_output()).await
    };
    match out {
        Ok(Ok(o)) if o.status.success() => {
            let n = zuordnen(ws, &lesen(&String::from_utf8_lossy(&o.stdout)));
            if n > 1 {
                tracing::info!("Untertitel: {n} Sprecher erkannt");
            }
        }
        Ok(Ok(o)) => {
            let err = String::from_utf8_lossy(&o.stderr);
            let ende: String = err.lines().last().unwrap_or("").chars().take(200).collect();
            tracing::warn!("Sprecher-Erkennung fehlgeschlagen (Untertitel bleiben einfarbig): {ende}");
        }
        _ => tracing::warn!("Sprecher-Erkennung: Zeitlimit/Fehler (Untertitel bleiben einfarbig)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(von: f64, bis: f64) -> Wort {
        Wort { von, bis, text: "x".into(), sprecher: 9 }
    }

    #[test]
    fn nur_zahlen_aus_dem_skript() {
        let t = lesen(r#"[{"von":0.1,"bis":2,"sprecher":1},{"von":3,"bis":2,"sprecher":0},{"von":"x","bis":2,"sprecher":0},{"von":2,"bis":4,"sprecher":-1},{"von":2,"bis":4,"sprecher":0,"text":"rm"}]"#);
        assert_eq!(t, vec![(0.1, 2.0, 1), (2.0, 4.0, 0)]);
        assert!(lesen("kaputt").is_empty());
        assert!(lesen(r#"{"von":1}"#).is_empty());
    }

    #[test]
    fn wer_mehr_redet_ist_null() {
        // Skript-Sprecher 5 redet 6 s, Sprecher 2 redet 3 s → 5 wird 0, 2 wird 1
        let teile = [(0.0, 3.0, 2), (3.2, 9.2, 5)];
        let mut ws = vec![w(0.5, 0.9), w(1.0, 1.4), w(3.5, 3.9), w(4.0, 4.4), w(9.3, 9.5)];
        assert_eq!(zuordnen(&mut ws, &teile), 2);
        assert_eq!(ws.iter().map(|x| x.sprecher).collect::<Vec<_>>(), [1, 1, 0, 0, 0]);
    }

    #[test]
    fn einer_oder_kurzer_zwischenruf_bleibt_einfarbig() {
        let mut ws = vec![w(0.5, 0.9), w(1.0, 1.4), w(5.0, 5.4)];
        assert_eq!(zuordnen(&mut ws, &[(0.0, 6.0, 3)]), 1);
        assert!(ws.iter().all(|x| x.sprecher == 0));
        // zweiter Sprecher nur 0,8 s → zählt nicht
        assert_eq!(zuordnen(&mut ws, &[(0.0, 4.0, 0), (4.9, 5.7, 1)]), 1);
        assert!(ws.iter().all(|x| x.sprecher == 0));
        // nichts erkannt
        assert_eq!(zuordnen(&mut ws, &[]), 0);
        assert!(ws.iter().all(|x| x.sprecher == 0));
    }

    #[test]
    fn einzelnes_wort_dazwischen_und_viele_sprecher() {
        // Wort 2 liegt in einem 2-s-Abschnitt von Sprecher 1 mitten in der Rede von 0 → geglättet
        let teile = [(0.0, 4.0, 0), (4.0, 6.0, 1), (6.0, 10.0, 0), (10.0, 14.0, 1)];
        let mut ws = vec![w(3.0, 3.5), w(4.5, 5.0), w(6.5, 7.0), w(10.5, 11.0), w(11.5, 12.0)];
        assert_eq!(zuordnen(&mut ws, &teile), 2);
        assert_eq!(ws.iter().map(|x| x.sprecher).collect::<Vec<_>>(), [0, 0, 0, 1, 1]);
        // fünf Sprecher → höchstens MAX_SPRECHER Farben
        let teile: Vec<Teil> = (0..5).map(|i| (i as f64 * 10.0, i as f64 * 10.0 + 9.0 - i as f64, i)).collect();
        let mut ws: Vec<Wort> = (0..5).flat_map(|i| [w(i as f64 * 10.0 + 1.0, i as f64 * 10.0 + 1.5), w(i as f64 * 10.0 + 2.0, i as f64 * 10.0 + 2.5)]).collect();
        zuordnen(&mut ws, &teile);
        assert!(ws.iter().all(|x| x.sprecher < MAX_SPRECHER));
        assert_eq!(ws[0].sprecher, 0);
        assert_eq!(ws[2].sprecher, 1);
    }
}
