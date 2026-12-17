use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// Always-on denylist for dossier reads, applied on top of each account's `blocked_files`.
pub const BASELINE_BLOCKED_FILES: &[&str] = &[
    "candidato.y*ml",
    ".env",
    ".env.*",
    "*.pem",
    "*.key",
    "*.p12",
    "id_*",
    "credentials*",
    "*.db",
    "*.db-wal",
    "*.db-shm",
    ".git",
    ".git/**",
    ".ssh",
    ".ssh/**",
];

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Config {
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub integrations: IntegrationsConfig,
    #[serde(default)]
    pub accounts: Vec<AccountConfig>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ServerConfig {
    #[serde(default = "default_bind")]
    pub bind: String,
    #[serde(default = "default_data_dir")]
    pub data_dir: PathBuf,
    #[serde(default = "default_static_dir")]
    pub static_dir: Option<PathBuf>,
    #[serde(default)]
    pub public_url: Option<String>,
    #[serde(default = "default_cookie_secure")]
    pub cookie_secure: bool,
    #[serde(default = "default_session_ttl_days")]
    pub session_ttl_days: i64,
    #[serde(default = "default_rate_limit_max_attempts")]
    pub rate_limit_max_attempts: u32,
    #[serde(default = "default_rate_limit_window_secs")]
    pub rate_limit_window_secs: i64,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: default_bind(),
            data_dir: default_data_dir(),
            static_dir: default_static_dir(),
            public_url: None,
            cookie_secure: default_cookie_secure(),
            session_ttl_days: default_session_ttl_days(),
            rate_limit_max_attempts: default_rate_limit_max_attempts(),
            rate_limit_window_secs: default_rate_limit_window_secs(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SttEndpointConfig {
    pub id: String,
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct IntegrationsConfig {
    #[serde(default)]
    pub agenttalk_gateway_url: Option<String>,
    #[serde(default)]
    pub livekit_url: Option<String>,
    #[serde(default)]
    pub livekit_public_url: Option<String>,
    #[serde(default)]
    pub livekit_api_key: Option<String>,
    #[serde(default)]
    pub livekit_api_secret_file: Option<PathBuf>,
    #[serde(default)]
    pub livekit_api_secret: Option<String>,
    #[serde(default)]
    pub tailscale_port: Option<u16>,
    #[serde(default)]
    pub telegram_bot_token_file: Option<PathBuf>,
    #[serde(default)]
    pub telegram_api_base: Option<String>,
    #[serde(default)]
    pub vapid_private_key_file: Option<PathBuf>,
    #[serde(default)]
    pub vapid_public_key: Option<String>,
    #[serde(default)]
    pub vapid_subject: Option<String>,
    #[serde(default)]
    pub push_retry_delay_ms: Option<u64>,
    /// Test/dev only: accept `http://` and loopback/private Web Push endpoints. Leaving this
    /// off keeps a logged-in user from turning the hub into an SSRF proxy.
    #[serde(default)]
    pub push_allow_private_endpoints: bool,
    #[serde(default)]
    pub deadman_ping_url: Option<String>,
    #[serde(default)]
    pub whisper_stt_url: Option<String>,
    #[serde(default)]
    pub stt_endpoints: Vec<SttEndpointConfig>,
    #[serde(default)]
    pub radio_dir: Option<PathBuf>,
    #[serde(default)]
    pub max_upload_bytes: Option<usize>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalMode {
    TwoStage,
    CurationOnly,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AccountFeatures {
    #[serde(default)]
    pub radio: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AccountConfig {
    pub id: String,
    #[serde(default)]
    pub display_name: Option<String>,
    pub agent_profile: String,
    #[serde(default)]
    pub template: Option<String>,
    #[serde(default = "default_approval_mode")]
    pub approval_mode: ApprovalMode,
    #[serde(default)]
    pub repo_root: Option<PathBuf>,
    #[serde(default = "default_blocked_files")]
    pub blocked_files: Vec<String>,
    #[serde(default)]
    pub calendar_agent: Option<String>,
    #[serde(default)]
    pub fallback_telegram_chat_id: Option<String>,
    /// Optional SHA-256 hex hash of a per-agent bearer token declared in config.
    #[serde(default)]
    pub agent_token_hash: Option<String>,
    /// Optional chmod 0600 file holding this account's agenttalk-gateway bearer token.
    #[serde(default)]
    pub agenttalk_token_file: Option<PathBuf>,
    /// Optional inline agenttalk-gateway bearer token (intended for local tests).
    #[serde(default)]
    pub agenttalk_token: Option<String>,
    /// Optional per-account radio episodes directory (overrides integrations.radio_dir).
    #[serde(default)]
    pub radio_dir: Option<PathBuf>,
    #[serde(default = "default_voice_languages")]
    pub voice_languages: Vec<String>,
    #[serde(default)]
    pub features: AccountFeatures,
}

fn default_voice_languages() -> Vec<String> {
    vec!["pt".to_string(), "en-us".to_string()]
}

fn default_bind() -> String {
    "127.0.0.1:8090".to_string()
}

fn default_data_dir() -> PathBuf {
    PathBuf::from("./data")
}

fn default_static_dir() -> Option<PathBuf> {
    Some(PathBuf::from("./web/dist"))
}

fn default_cookie_secure() -> bool {
    true
}

fn default_session_ttl_days() -> i64 {
    30
}

fn default_rate_limit_max_attempts() -> u32 {
    5
}

fn default_rate_limit_window_secs() -> i64 {
    60
}

fn default_approval_mode() -> ApprovalMode {
    ApprovalMode::TwoStage
}

pub fn default_blocked_files() -> Vec<String> {
    BASELINE_BLOCKED_FILES
        .iter()
        .map(|s| (*s).to_string())
        .collect()
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let raw = std::fs::read_to_string(path)
            .with_context(|| format!("failed to read config file {}", path.display()))?;
        let config: Self = toml::from_str(&raw)
            .with_context(|| format!("failed to parse TOML config {}", path.display()))?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        if self.accounts.is_empty() {
            bail!("config must define at least one [[accounts]] entry");
        }
        if self.server.session_ttl_days <= 0 {
            bail!("server.session_ttl_days must be positive");
        }
        if self.server.rate_limit_max_attempts == 0 {
            bail!("server.rate_limit_max_attempts must be at least 1");
        }
        if self.server.rate_limit_window_secs <= 0 {
            bail!("server.rate_limit_window_secs must be positive");
        }

        let mut seen = HashSet::new();
        for acc in &self.accounts {
            if !is_valid_account_id(&acc.id) {
                bail!(
                    "invalid account id '{}': must match [a-z0-9][a-z0-9_-]{{0,63}}",
                    acc.id
                );
            }
            if !seen.insert(acc.id.clone()) {
                bail!("duplicate account id '{}'", acc.id);
            }
            if acc.agent_profile.trim().is_empty() {
                bail!(
                    "account '{}' must specify a non-empty agent_profile",
                    acc.id
                );
            }
            if let Some(ref hash) = acc.agent_token_hash {
                let trimmed = hash.trim();
                if trimmed.len() != 64 || !trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
                    bail!(
                        "account '{}' agent_token_hash must be a 64-char hex SHA-256 digest",
                        acc.id
                    );
                }
            }
        }
        Ok(())
    }

    pub fn account(&self, id: &str) -> Option<&AccountConfig> {
        self.accounts.iter().find(|a| a.id == id)
    }

    pub fn hub_db_path(&self) -> PathBuf {
        self.server.data_dir.join("hub.db")
    }

    pub fn account_db_path(&self, account_id: &str) -> PathBuf {
        self.server
            .data_dir
            .join("accounts")
            .join(format!("{account_id}.db"))
    }

    pub fn account_media_dir(&self, account_id: &str) -> PathBuf {
        self.server
            .data_dir
            .join("accounts")
            .join(account_id)
            .join("media")
    }

    pub fn account_radio_dir(&self, account: &AccountConfig) -> Option<PathBuf> {
        account
            .radio_dir
            .clone()
            .or_else(|| self.integrations.radio_dir.clone())
    }

    pub fn effective_agenttalk_url(&self) -> String {
        self.integrations
            .agenttalk_gateway_url
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("http://127.0.0.1:8787")
            .trim_end_matches('/')
            .to_string()
    }

    pub fn effective_max_upload_bytes(&self) -> usize {
        self.integrations
            .max_upload_bytes
            .unwrap_or(25 * 1024 * 1024)
    }
}

pub fn is_valid_account_id(id: &str) -> bool {
    let bytes = id.as_bytes();
    if bytes.is_empty() || bytes.len() > 64 {
        return false;
    }
    if !(bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit()) {
        return false;
    }
    bytes
        .iter()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || *b == b'-' || *b == b'_')
}
