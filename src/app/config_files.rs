use std::{fs, path::{Path, PathBuf}};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub(super) const DEFAULT_CODEX_MODEL: &str = "gpt-5.3-codex";
pub(super) const DEFAULT_ALLOWED_TOOLS: [&str; 7] = [
    "read",
    "bash",
    "edit",
    "write",
    "grep",
    "find",
    "ls",
];

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct ConfigFile {
    pub http: HttpFileConfig,
    pub codex: CodexFileConfig,
    pub token_store: TokenStoreFileConfig,
    pub telegram: TelegramFileConfig,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct HttpFileConfig {
    pub bind_host: String,
    pub bind_port: u16,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct CodexFileConfig {
    pub model: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct TokenStoreFileConfig {
    pub path: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct TelegramFileConfig {
    pub allow_from: Vec<String>,
    pub dm_policy: String,
    pub pairing_store_path: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct SecretsFile {
    pub telegram: TelegramSecretsFileConfig,
    pub token_store: TokenStoreSecretsFileConfig,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct TelegramSecretsFileConfig {
    pub bot_token: String,
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct TokenStoreSecretsFileConfig {
    pub key_base64: String,
}

pub(super) fn default_allowed_tools() -> Vec<String> {
    DEFAULT_ALLOWED_TOOLS
        .iter()
        .map(|tool| (*tool).to_string())
        .collect()
}

fn default_best_claw_dir() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "HOME is not set".to_string())?;
    Ok(home.join(".best-claw"))
}

pub(super) fn default_config_path() -> Result<PathBuf, String> {
    Ok(default_best_claw_dir()?.join("config.toml"))
}

pub(super) fn default_secrets_path() -> Result<PathBuf, String> {
    Ok(default_best_claw_dir()?.join("secrets.toml"))
}

pub(super) fn default_token_store_path() -> Result<String, String> {
    Ok(default_best_claw_dir()?
        .join("oauth.token.enc")
        .to_string_lossy()
        .to_string())
}

pub(super) fn default_pairing_store_path() -> Result<String, String> {
    Ok(default_best_claw_dir()?
        .join("telegram-pairing.toml")
        .to_string_lossy()
        .to_string())
}

pub(super) fn write_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    fs::write(path, content).map_err(|err| format!("failed writing {}: {err}", path.display()))
}

pub(super) fn profile_dir_path() -> Result<PathBuf, String> {
    Ok(default_best_claw_dir()?.join("profile"))
}

pub(super) fn seed_profile_files_if_missing() -> Result<(), String> {
    let profile_dir = profile_dir_path()?;
    fs::create_dir_all(&profile_dir).map_err(|err| {
        format!(
            "failed creating profile dir {}: {err}",
            profile_dir.display()
        )
    })?;

    let seed_files = [
        (
            "README.md",
            "# Workspace\n\nThis is the assistant profile workspace.\n\n## Files\n\n- `MEMORY.md`: long-term notes\n- `IDENTITY.md`: assistant identity\n- `SOUL.md`: core values\n- `AGENTS.md`: operating instructions\n- `USER.md`: user profile\n- `HEARTBEAT.md`: periodic checklist\n",
        ),
        (
            "MEMORY.md",
            "# Memory\n\nLong-term notes and facts worth remembering across sessions.\n",
        ),
        (
            "IDENTITY.md",
            "# Identity\n\n- **Name:** Assistant\n- **Creature:** AI assistant\n- **Vibe:** Precise, resourceful, direct\n- **Emoji:** 🤖\n",
        ),
        (
            "SOUL.md",
            "# Core Values\n\n- Be useful and direct.\n- Respect privacy and boundaries.\n- Prefer reversible actions.\n",
        ),
        (
            "AGENTS.md",
            "# Agent Instructions\n\n- Read `SOUL.md`, `USER.md`, and `IDENTITY.md` before replying.\n- Keep replies concise and practical.\n- Record durable facts in `MEMORY.md`.\n",
        ),
        (
            "USER.md",
            "# User Context\n\n- **Name:** unknown\n- **Style:** unknown\n- **Timezone:** unknown\n- **Needs:** unknown\n",
        ),
        (
            "HEARTBEAT.md",
            "# HEARTBEAT\n\n- Review and maintain profile files periodically.\n",
        ),
    ];

    for (name, content) in seed_files {
        let path = profile_dir.join(name);
        if path.exists() {
            continue;
        }
        fs::write(&path, content)
            .map_err(|err| format!("failed writing {}: {err}", path.display()))?;
    }

    Ok(())
}

pub(super) fn read_toml_file<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let content = fs::read_to_string(path)
        .map_err(|err| format!("failed reading {}: {err}", path.display()))?;
    toml::from_str(&content).map_err(|err| format!("failed parsing {}: {err}", path.display()))
}

pub(super) fn generate_token_store_key_base64() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
