//! Twitch Helix: App-Token (Client-Credentials), Kanalname → ID, neue Clips, Spielnamen.
//! Doku: https://dev.twitch.tv/docs/api/reference/#get-clips

use std::collections::HashMap;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::Mutex;

use crate::config::Config;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Clip {
    pub id: String,
    pub url: String,
    #[serde(default)]
    pub embed_url: String,
    #[serde(default)]
    pub broadcaster_name: String,
    #[serde(default)]
    pub creator_name: String,
    #[serde(default)]
    pub game_id: String,
    /// Spielname (wird von uns nachgetragen)
    #[serde(default)]
    pub game: String,
    #[serde(default)]
    pub language: String,
    pub title: String,
    #[serde(default)]
    pub view_count: u64,
    pub created_at: String,
    #[serde(default)]
    pub thumbnail_url: String,
    #[serde(default)]
    pub duration: f64,
    /// Stream-Aufzeichnung (VOD), aus der der Clip stammt – leer, wenn es keine gibt
    #[serde(default)]
    pub video_id: String,
    /// ungefähre Stelle im VOD in Sekunden (gemessen: eher das Ende des Clips als der Anfang)
    #[serde(default)]
    pub vod_offset: Option<f64>,
    /// wie viele andere Clips desselben Kanals ±2 Minuten drumherum entstanden sind (von uns berechnet)
    #[serde(default)]
    pub burst: u32,
}

pub struct Twitch {
    pub http: reqwest::Client,
    token: Mutex<Option<(String, Instant)>>,
    ids: Mutex<HashMap<String, String>>,
    games: Mutex<HashMap<String, String>>,
}

impl Twitch {
    pub fn new() -> Self {
        let http = reqwest::Client::builder().timeout(Duration::from_secs(20)).user_agent("hype-tiktok").build().expect("http");
        Twitch { http, token: Mutex::new(None), ids: Default::default(), games: Default::default() }
    }

    pub fn configured(cfg: &Config) -> bool {
        cfg.twitch_client_id.is_some() && cfg.twitch_client_secret.is_some()
    }

    async fn token(&self, cfg: &Config, fresh: bool) -> anyhow::Result<String> {
        let mut slot = self.token.lock().await;
        if let Some((t, until)) = slot.as_ref() {
            if !fresh && Instant::now() < *until {
                return Ok(t.clone());
            }
        }
        let (Some(id), Some(secret)) = (&cfg.twitch_client_id, &cfg.twitch_client_secret) else {
            anyhow::bail!("TWITCH_CLIENT_ID / TWITCH_CLIENT_SECRET fehlen");
        };
        let res = self
            .http
            .post(&cfg.twitch_auth)
            .query(&[("client_id", id.as_str()), ("client_secret", secret.as_str()), ("grant_type", "client_credentials")])
            .send()
            .await?;
        if !res.status().is_success() {
            anyhow::bail!("Twitch-Login fehlgeschlagen ({}) – Client-ID/Secret prüfen", res.status());
        }
        let v: Value = res.json().await?;
        let t = v["access_token"].as_str().ok_or_else(|| anyhow::anyhow!("Twitch: kein access_token"))?.to_string();
        let secs = v["expires_in"].as_u64().unwrap_or(3600).saturating_sub(300);
        *slot = Some((t.clone(), Instant::now() + Duration::from_secs(secs)));
        Ok(t)
    }

    /// GET auf Helix; bei 401 einmal mit neuem Token
    async fn get(&self, cfg: &Config, path: &str, query: &[(&str, String)]) -> anyhow::Result<Value> {
        let client_id = cfg.twitch_client_id.clone().unwrap_or_default();
        for attempt in 0..2 {
            let token = self.token(cfg, attempt > 0).await?;
            let res = self
                .http
                .get(format!("{}{path}", cfg.twitch_api))
                .query(query)
                .header("Client-Id", &client_id)
                .bearer_auth(token)
                .send()
                .await?;
            if res.status() == reqwest::StatusCode::UNAUTHORIZED && attempt == 0 {
                continue;
            }
            if !res.status().is_success() {
                let status = res.status();
                let body = res.text().await.unwrap_or_default();
                anyhow::bail!("Twitch {path}: {status} {}", body.chars().take(200).collect::<String>());
            }
            return Ok(res.json().await?);
        }
        unreachable!()
    }

    /// Kanalname (login) → broadcaster_id, zwischengespeichert
    pub async fn user_id(&self, cfg: &Config, login: &str) -> anyhow::Result<String> {
        if let Some(id) = self.ids.lock().await.get(login) {
            return Ok(id.clone());
        }
        let v = self.get(cfg, "/users", &[("login", login.to_string())]).await?;
        let id = v["data"][0]["id"].as_str().ok_or_else(|| anyhow::anyhow!("Twitch-Kanal „{login}“ nicht gefunden"))?.to_string();
        self.ids.lock().await.insert(login.to_string(), id.clone());
        Ok(id)
    }

    /// Clips eines Kanals ab `started_at` (RFC 3339). Twitch sortiert nach Views, nicht nach Datum –
    /// darum immer ein ganzes Zeitfenster holen (mit Blättern) und über die Clip-ID entdoppeln.
    pub async fn clips(&self, cfg: &Config, broadcaster_id: &str, started_at: &str, ended_at: &str) -> anyhow::Result<Vec<Clip>> {
        let mut out = Vec::new();
        let mut cursor: Option<String> = None;
        for _ in 0..5 {
            let mut q = vec![
                ("broadcaster_id", broadcaster_id.to_string()),
                ("started_at", started_at.to_string()),
                ("ended_at", ended_at.to_string()),
                ("first", "100".to_string()),
            ];
            if let Some(c) = &cursor {
                q.push(("after", c.clone()));
            }
            let v = self.get(cfg, "/clips", &q).await?;
            // pro Clip parsen: ein unerwartetes Feld soll nicht die ganze Seite verschlucken
            let mut page = Vec::new();
            for item in v["data"].as_array().into_iter().flatten() {
                match serde_json::from_value::<Clip>(item.clone()) {
                    Ok(c) => page.push(c),
                    Err(e) => tracing::warn!("Clip nicht lesbar ({e}): {}", item.to_string().chars().take(200).collect::<String>()),
                }
            }
            let empty = page.is_empty();
            out.extend(page);
            cursor = v["pagination"]["cursor"].as_str().map(String::from);
            if cursor.is_none() || empty {
                break;
            }
        }
        Ok(out)
    }

    /// Spielnamen zu IDs nachtragen
    pub async fn fill_games(&self, cfg: &Config, clips: &mut [Clip]) {
        let missing: Vec<String> = {
            let known = self.games.lock().await;
            let mut m: Vec<String> = clips.iter().map(|c| c.game_id.clone()).filter(|g| !g.is_empty() && !known.contains_key(g)).collect();
            m.sort();
            m.dedup();
            m
        };
        for chunk in missing.chunks(100) {
            let q: Vec<(&str, String)> = chunk.iter().map(|g| ("id", g.clone())).collect();
            if let Ok(v) = self.get(cfg, "/games", &q).await {
                let mut known = self.games.lock().await;
                for g in v["data"].as_array().into_iter().flatten() {
                    if let (Some(id), Some(name)) = (g["id"].as_str(), g["name"].as_str()) {
                        known.insert(id.into(), name.into());
                    }
                }
            }
        }
        let known = self.games.lock().await;
        for c in clips.iter_mut() {
            if let Some(name) = known.get(&c.game_id) {
                c.game = name.clone();
            }
        }
    }

    /// Vorschaubild laden (für Sonnet)
    pub async fn download(&self, url: &str, path: &std::path::Path) -> anyhow::Result<()> {
        let res = self.http.get(url).send().await?.error_for_status()?;
        tokio::fs::write(path, res.bytes().await?).await?;
        Ok(())
    }
    /// eine Aufzeichnung (für Startzeit und Stream-Titel)
    /// Anzeigename und Beschreibung eines Kanals (fremder Text)
    pub async fn profil(&self, cfg: &Config, login: &str) -> anyhow::Result<(String, String)> {
        let v = self.get(cfg, "/users", &[("login", login.to_string())]).await?;
        let u = &v["data"][0];
        if u["id"].as_str().is_none() {
            anyhow::bail!("Twitch-Kanal „{login}“ nicht gefunden");
        }
        Ok((u["display_name"].as_str().unwrap_or_default().to_string(), u["description"].as_str().unwrap_or_default().to_string()))
    }

    pub async fn video(&self, cfg: &Config, id: &str) -> anyhow::Result<Vod> {
        let v = self.get(cfg, "/videos", &[("id", id.to_string())]).await?;
        vod(&v["data"][0]).ok_or_else(|| anyhow::anyhow!("Aufzeichnung {id} nicht gefunden"))
    }

    /// die letzten Stream-Aufzeichnungen eines Kanals (neueste zuerst)
    pub async fn aufzeichnungen(&self, cfg: &Config, user_id: &str) -> anyhow::Result<Vec<Vod>> {
        let q = [("user_id", user_id.to_string()), ("type", "archive".to_string()), ("first", "20".to_string())];
        let v = self.get(cfg, "/videos", &q).await?;
        Ok(v["data"].as_array().map(|a| a.iter().filter_map(vod).collect()).unwrap_or_default())
    }
}

/// Stream-Aufzeichnung laut Helix
pub struct Vod {
    pub id: String,
    /// Beginn (Unix-Sekunden)
    pub start: u64,
    pub dauer_s: f64,
    pub titel: String,
}

fn vod(v: &Value) -> Option<Vod> {
    Some(Vod {
        id: v["id"].as_str()?.to_string(),
        start: parse_rfc3339(v["created_at"].as_str()?)?,
        dauer_s: parse_dauer(v["duration"].as_str().unwrap_or_default()),
        titel: v["title"].as_str().unwrap_or_default().to_string(),
    })
}

/// Twitch-Dauer „3h8m33s“ → Sekunden (Unlesbares zählt 0)
pub fn parse_dauer(s: &str) -> f64 {
    let (mut summe, mut zahl) = (0u64, 0u64);
    for c in s.chars() {
        match c {
            '0'..='9' => zahl = zahl.saturating_mul(10).saturating_add(c as u64 - '0' as u64),
            'h' => (summe, zahl) = (summe + zahl.saturating_mul(3600), 0),
            'm' => (summe, zahl) = (summe + zahl.saturating_mul(60), 0),
            's' => (summe, zahl) = (summe + zahl, 0),
            _ => return 0.0,
        }
    }
    summe.min(7 * 86400) as f64
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Unix-Zeit → "2026-12-24T23:10:05Z" (gleiches Format wie Twitch, daher als Text vergleichbar)
pub fn rfc3339(unix: u64) -> String {
    let days = (unix / 86400) as i64;
    let rem = unix % 86400;
    // Tage seit 1970 → Datum (Howard Hinnant, civil_from_days)
    let z = days + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// "2026-12-24T23:10:05Z" (auch mit Sekundenbruchteilen) → Unix-Zeit, nur UTC
pub fn parse_rfc3339(s: &str) -> Option<u64> {
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d, hh, mm, ss) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    // Datum → Tage seit 1970 (Howard Hinnant, days_from_civil)
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    u64::try_from(days * 86400 + hh * 3600 + mm * 60 + ss).ok()
}

#[cfg(test)]
mod tests {
    #[test]
    fn rfc3339() {
        assert_eq!(super::rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(super::rfc3339(1_798_153_805), "2026-12-24T23:10:05Z");
        assert_eq!(super::rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        for t in [0, 951_782_400, 1_798_153_805, 1_709_251_199] {
            assert_eq!(super::parse_rfc3339(&super::rfc3339(t)), Some(t));
        }
        assert_eq!(super::parse_rfc3339("2026-12-24T23:10:05.123Z"), Some(1_798_153_805));
    }
}
