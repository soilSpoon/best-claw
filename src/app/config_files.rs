use std::{
    fs,
    path::{Path, PathBuf},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use rand::RngCore;
use serde::{Deserialize, Serialize, de::DeserializeOwned};

pub(super) const DEFAULT_CODEX_PROVIDER: &str = "openai";
pub(super) const DEFAULT_CODEX_MODEL: &str = "gpt-4.1-mini";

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
    pub provider: String,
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

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsString,
        fs,
        path::{Path, PathBuf},
        sync::{Mutex, OnceLock},
        time::{SystemTime, UNIX_EPOCH},
    };

    use base64::Engine as _;
    use serde::Deserialize;

    use super::{
        generate_token_store_key_base64, read_toml_file, seed_profile_files_if_missing, write_file,
    };

    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!("best-claw-{name}-{}-{nanos}", std::process::id()))
    }

    fn with_temp_home<T>(name: &str, f: impl FnOnce(&Path) -> T) -> T {
        let lock = ENV_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .expect("lock HOME mutation");
        let home = unique_temp_path(name);
        fs::create_dir_all(&home).expect("create temp home");
        let previous: Option<OsString> = std::env::var_os("HOME");
        unsafe {
            std::env::set_var("HOME", &home);
        }
        let result = f(&home);
        match previous {
            Some(value) => unsafe {
                std::env::set_var("HOME", value);
            },
            None => unsafe {
                std::env::remove_var("HOME");
            },
        }
        let _ = fs::remove_dir_all(&home);
        drop(lock);
        result
    }

    #[derive(Debug, Deserialize, PartialEq, Eq)]
    struct ExampleToml {
        value: i32,
    }

    #[test]
    fn generate_token_store_key_decodes_to_32_bytes() {
        let encoded = generate_token_store_key_base64();
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(encoded)
            .expect("decode token store key");
        assert_eq!(decoded.len(), 32);
    }

    #[test]
    fn write_file_creates_parent_dirs_and_writes_content() {
        let root = unique_temp_path("config-write-file");
        let path = root.join("a/b/c/test.txt");
        write_file(&path, "hello").expect("write file");
        let content = fs::read_to_string(&path).expect("read file");
        assert_eq!(content, "hello");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn read_toml_file_parses_valid_content() {
        let root = unique_temp_path("config-read-ok");
        fs::create_dir_all(&root).expect("create root");
        let path = root.join("valid.toml");
        fs::write(&path, "value = 7\n").expect("write toml");
        let parsed: ExampleToml = read_toml_file(&path).expect("parse toml");
        assert_eq!(parsed, ExampleToml { value: 7 });
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn read_toml_file_returns_error_for_invalid_content() {
        let root = unique_temp_path("config-read-invalid");
        fs::create_dir_all(&root).expect("create root");
        let path = root.join("invalid.toml");
        fs::write(&path, "value = nope\n").expect("write invalid toml");
        let err = read_toml_file::<ExampleToml>(&path).expect_err("invalid TOML should fail");
        assert!(err.contains("failed parsing"));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn seed_profile_files_is_idempotent_for_existing_files() {
        with_temp_home("config-seed-profile", |home| {
            seed_profile_files_if_missing().expect("first seed");
            let profile_dir = home.join(".best-claw/profile");
            let user_file = profile_dir.join("USER.md");
            fs::write(&user_file, "custom-user\n").expect("overwrite USER.md");

            seed_profile_files_if_missing().expect("second seed");

            let user_content = fs::read_to_string(&user_file).expect("read USER.md");
            assert_eq!(user_content, "custom-user\n");
            assert!(profile_dir.join("README.md").exists());
            assert!(profile_dir.join("MEMORY.md").exists());
            assert!(profile_dir.join("IDENTITY.md").exists());
        });
    }
}
