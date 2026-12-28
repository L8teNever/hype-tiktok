use std::path::PathBuf;

pub struct Config {
    pub port: u16,
    /// Volume: Claude-Login (claude/), Zustand (state.json), Arbeitsordner der CLI (work/)
    pub data_dir: PathBuf,
    pub claude_bin: String,
    /// optionales Passwort für die Seite (leer = kein Schutz, dann z. B. Cloudflare Access davor)
    pub password: Option<String>,
    /// Twitch-App (dev.twitch.tv/console) – ohne die läuft nur die Seite, aber keine Clip-Suche
    pub twitch_client_id: Option<String>,
    pub twitch_client_secret: Option<String>,
    /// umbiegbar zum Testen gegen einen lokalen Stub
    pub twitch_api: String,
    pub twitch_auth: String,
    /// Startwerte, solange auf der Seite noch nichts eingestellt wurde
    pub default_channels: Vec<String>,
    pub default_interval_s: u64,
    pub stage1_model: String,
    pub stage2_model: String,
    /// Endkontrolle im Auto-Modus (schaut sich das fertige Video an)
    pub review_model: String,
    /// Höchstdauer eines CLI-Aufrufs
    pub run_timeout_s: u64,
    /// TikTok-App (developers.tiktok.com, Login Kit + Content Posting API) – ohne die kein Upload
    pub tiktok_client_key: Option<String>,
    pub tiktok_client_secret: Option<String>,
    /// fest eingetragene Redirect-URI (sonst aus Host/X-Forwarded-Proto der Anfrage)
    pub tiktok_redirect_uri: Option<String>,
    /// umbiegbar zum Testen gegen einen lokalen Stub
    pub tiktok_api: String,
    pub tiktok_auth: String,
    pub ytdlp_bin: String,
    pub ffmpeg_bin: String,
    /// Outro-Video (Hochformat), wird hinten angehängt; leer = keins
    pub outro_file: String,
    /// Spoiler-Warnung (Hochformat), kommt vor Clips, die Sonnet als Spoiler meldet; leer = keine
    pub spoiler_file: String,
    /// Befehl für den Browser-Upload (inoffiziell, eigenes Clip-Konto); Argumente werden angehängt
    pub tiktok_web_cmd: String,
    /// Aufruf des YouTube-Browser-Skripts (`youtube_web.rs`)
    pub youtube_web_cmd: String,
    /// whisper.cpp für das Transkript des Clip-Tons (Sonnet-Prüfung)
    pub whisper_bin: String,
    pub whisper_model: String,
    pub whisper_threads: u32,
    /// Untertitel über NVIDIAs gehostetes Whisper (Skript mit nvidia-riva-client; Server/Funktion per NVIDIA_ASR_* im Skript)
    pub nvidia_asr_cmd: String,
    /// gemalte Marker-Untertitel (scripts/marker/clip_untertitel.py, braucht pillow + cairocffi); leer = gibt es nicht
    pub marker_cmd: String,
    /// Thumbnail im Marker-Look (scripts/marker/marker_stil.py); leer = gibt es nicht
    pub cover_cmd: String,
    /// Sprecher-Erkennung für farbige Untertitel (`scripts/sprecher.py`, leer = aus)
    pub sprecher_cmd: String,
    /// Untertitel über Groqs gehostetes Whisper (OpenAI-artige HTTP-Schnittstelle)
    pub groq_api: String,
    pub groq_model: String,
    /// VPN für den TikTok-Browser (WireGuard → SOCKS5 im Container)
    pub wireproxy_bin: String,
    pub vpn_socks_port: u16,
    /// gibt die öffentliche IP als Text zurück (Prüfung durch den Tunnel)
    pub vpn_check_url: String,
}

impl Config {
    pub fn from_env() -> anyhow::Result<Self> {
        let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        let cfg = Config {
            port: var("PORT").and_then(|p| p.parse().ok()).unwrap_or(8080),
            data_dir: PathBuf::from(var("DATA_DIR").unwrap_or_else(|| "/data".into())),
            claude_bin: var("CLAUDE_BIN").unwrap_or_else(|| "claude".into()),
            password: var("APP_PASSWORD"),
            twitch_client_id: var("TWITCH_CLIENT_ID"),
            twitch_client_secret: var("TWITCH_CLIENT_SECRET"),
            twitch_api: var("TWITCH_API_URL").unwrap_or_else(|| "https://api.twitch.tv/helix".into()),
            twitch_auth: var("TWITCH_AUTH_URL").unwrap_or_else(|| "https://id.twitch.tv/oauth2/token".into()),
            default_channels: var("TWITCH_CHANNELS")
                .map(|c| c.split([',', ' ', '\n']).map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect())
                .unwrap_or_default(),
            default_interval_s: var("POLL_INTERVAL_S").and_then(|p| p.parse().ok()).unwrap_or(300),
            stage1_model: var("STAGE1_MODEL").unwrap_or_else(|| "haiku".into()),
            stage2_model: var("STAGE2_MODEL").unwrap_or_else(|| "sonnet".into()),
            review_model: var("REVIEW_MODEL").unwrap_or_else(|| "opus".into()),
            run_timeout_s: var("RUN_TIMEOUT_S").and_then(|p| p.parse().ok()).unwrap_or(300),
            tiktok_client_key: var("TIKTOK_CLIENT_KEY"),
            tiktok_client_secret: var("TIKTOK_CLIENT_SECRET"),
            tiktok_redirect_uri: var("TIKTOK_REDIRECT_URI"),
            tiktok_api: var("TIKTOK_API_URL").unwrap_or_else(|| "https://open.tiktokapis.com/v2".into()),
            tiktok_auth: var("TIKTOK_AUTH_URL").unwrap_or_else(|| "https://www.tiktok.com/v2/auth/authorize/".into()),
            ytdlp_bin: var("YTDLP_BIN").unwrap_or_else(|| "yt-dlp".into()),
            ffmpeg_bin: var("FFMPEG_BIN").unwrap_or_else(|| "ffmpeg".into()),
            outro_file: var("OUTRO_FILE").unwrap_or_else(|| "/opt/hype/outro.mp4".into()),
            spoiler_file: var("SPOILER_FILE").unwrap_or_else(|| "/opt/hype/intro-spoiler.mp4".into()),
            tiktok_web_cmd: var("TIKTOK_WEB_CMD").unwrap_or_else(|| "xvfb-run -a node /opt/tiktok-web/tiktok-web.mjs".into()),
            youtube_web_cmd: var("YOUTUBE_WEB_CMD").unwrap_or_else(|| "xvfb-run -a node /opt/tiktok-web/youtube-web.mjs".into()),
            whisper_bin: var("WHISPER_BIN").unwrap_or_else(|| "whisper-cli".into()),
            whisper_model: var("WHISPER_MODEL").unwrap_or_else(|| "/opt/whisper/ggml-base.bin".into()),
            whisper_threads: var("WHISPER_THREADS").and_then(|p| p.parse().ok()).unwrap_or(4),
            nvidia_asr_cmd: var("NVIDIA_ASR_CMD").unwrap_or_else(|| "python3 /opt/hype/nvidia-asr.py".into()),
            sprecher_cmd: std::env::var("SPRECHER_CMD").unwrap_or_else(|_| "python3 -I /opt/hype/sprecher.py".into()),
            cover_cmd: std::env::var("COVER_CMD").unwrap_or_else(|_| "python3 -I /opt/hype/marker/marker_stil.py".into()),
            marker_cmd: std::env::var("MARKER_CMD").unwrap_or_else(|_| "python3 -I /opt/hype/marker/clip_untertitel.py".into()),
            groq_api: var("GROQ_API_URL").unwrap_or_else(|| "https://api.groq.com/openai/v1".into()),
            groq_model: var("GROQ_ASR_MODEL").unwrap_or_else(|| "whisper-large-v3".into()),
            wireproxy_bin: var("WIREPROXY_BIN").unwrap_or_else(|| "wireproxy".into()),
            vpn_socks_port: var("VPN_SOCKS_PORT").and_then(|p| p.parse().ok()).unwrap_or(25344),
            vpn_check_url: var("VPN_CHECK_URL").unwrap_or_else(|| "https://api.ipify.org".into()),
        };
        for d in [cfg.claude_dir(), cfg.work_dir()] {
            std::fs::create_dir_all(d)?;
        }
        Ok(cfg)
    }

    /// CLAUDE_CONFIG_DIR: hier speichert die CLI den Login (.credentials.json)
    pub fn claude_dir(&self) -> PathBuf {
        self.data_dir.join("claude")
    }

    /// Arbeitsordner der CLI (Bilder für die Bewertung landen in pruefung/)
    pub fn work_dir(&self) -> PathBuf {
        self.data_dir.join("work")
    }

    pub fn state_file(&self) -> PathBuf {
        self.data_dir.join("state.json")
    }

    /// Token aus `claude setup-token` (Alternative zum Browser-Login)
    pub fn token_file(&self) -> PathBuf {
        self.data_dir.join("oauth_token")
    }

    /// TikTok-Tokens (nur für den Besitzer lesbar)
    pub fn tiktok_file(&self) -> PathBuf {
        self.data_dir.join("tiktok.json")
    }
}
