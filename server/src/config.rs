use crate::client_ip;
use ipnet::IpNet;
use std::path::PathBuf;

/// Server configuration, read from environment variables.
#[derive(Clone, Debug)]
pub struct Config {
    pub bind: String,
    pub data_dir: PathBuf,
    pub outline_dir: PathBuf,
    pub static_dir: PathBuf,
    pub backup_dir: Option<PathBuf>,
    pub backup_keep_days: u32,
    pub anthropic_api_key: Option<String>,
    pub anthropic_base_url: String,
    pub model: String,
    pub lesson_effort: String,
    pub dispute_effort: String,
    /// Disputes each user may send to Claude per day; 0 means no limit.
    pub dispute_daily_limit: u32,
    /// Recordings each user may have scored per day; 0 means no limit.
    pub speak_daily_limit: u32,
    /// Failed logins (and registrations) allowed per client address, and per
    /// account, before they are slowed down; 0 means no limit.
    pub auth_address_limit: u32,
    pub auth_account_limit: u32,
    /// Proxies whose `CF-Connecting-IP` header is believed.
    pub trusted_proxies: Vec<IpNet>,
    pub piper_bin: String,
    pub piper_voice_es: Option<PathBuf>,
    pub piper_voice_fr: Option<PathBuf>,
    pub ffmpeg_bin: String,
    /// whisper.cpp server for scoring speech, e.g. `http://whisper:8080`.
    pub whisper_url: Option<String>,
    /// Lessons to generate ahead of the one being requested.
    pub prefetch: usize,
    /// Maximum concurrent lesson generations.
    pub max_concurrent_generations: usize,
}

fn var(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

impl Config {
    pub fn from_env() -> Config {
        Config {
            bind: var("LINGO_BIND").unwrap_or_else(|| "127.0.0.1:3300".into()),
            data_dir: var("LINGO_DATA_DIR").unwrap_or_else(|| "data".into()).into(),
            outline_dir: var("LINGO_OUTLINE_DIR").unwrap_or_else(|| "outline".into()).into(),
            static_dir: var("LINGO_STATIC_DIR").unwrap_or_else(|| "app/dist".into()).into(),
            backup_dir: var("LINGO_BACKUP_DIR").map(PathBuf::from),
            backup_keep_days: var("LINGO_BACKUP_KEEP_DAYS").and_then(|v| v.parse().ok()).unwrap_or(14),
            anthropic_api_key: var("ANTHROPIC_API_KEY"),
            anthropic_base_url: var("ANTHROPIC_BASE_URL").unwrap_or_else(|| "https://api.anthropic.com".into()),
            model: var("LINGO_MODEL").unwrap_or_else(|| "claude-opus-5-5".into()),
            lesson_effort: var("LINGO_LESSON_EFFORT").unwrap_or_else(|| "medium".into()),
            dispute_effort: var("LINGO_DISPUTE_EFFORT").unwrap_or_else(|| "low".into()),
            dispute_daily_limit: var("LINGO_DISPUTE_DAILY_LIMIT")
                .and_then(|v| v.parse().ok())
                .unwrap_or(30),
            speak_daily_limit: var("LINGO_SPEAK_DAILY_LIMIT")
                .and_then(|v| v.parse().ok())
                .unwrap_or(200),
            auth_address_limit: var("LINGO_AUTH_ADDRESS_LIMIT")
                .and_then(|v| v.parse().ok())
                .unwrap_or(30),
            auth_account_limit: var("LINGO_AUTH_ACCOUNT_LIMIT")
                .and_then(|v| v.parse().ok())
                .unwrap_or(10),
            trusted_proxies: client_ip::parse_proxies(
                &var("LINGO_TRUSTED_PROXIES").unwrap_or_else(|| "127.0.0.1,::1".into()),
            ),
            piper_bin: var("PIPER_BIN").unwrap_or_else(|| "piper".into()),
            piper_voice_es: var("PIPER_VOICE_ES").map(PathBuf::from),
            piper_voice_fr: var("PIPER_VOICE_FR").map(PathBuf::from),
            ffmpeg_bin: var("FFMPEG_BIN").unwrap_or_else(|| "ffmpeg".into()),
            whisper_url: var("LINGO_WHISPER_URL"),
            prefetch: var("LINGO_PREFETCH").and_then(|v| v.parse().ok()).unwrap_or(3),
            max_concurrent_generations: var("LINGO_MAX_GENERATIONS").and_then(|v| v.parse().ok()).unwrap_or(3),
        }
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir.join("lingo.db")
    }

    pub fn audio_dir(&self) -> PathBuf {
        self.data_dir.join("audio")
    }
}
