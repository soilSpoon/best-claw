use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

use crate::{
    core::pairing::PairingFile,
    kernel::PairingStorePort,
    runtime::{
        config_files::{
            ConfigFile, SecretsFile, default_config_path, default_secrets_path, profile_dir_path,
            read_toml_file,
        },
        memory::SqliteMemoryStore,
        oauth::resolve_oauth_access_token,
        pairing_store::{FilePairingStore, approve_pairing_code, load_pairing_file},
        skills::{SkillDescriptor, load_all_skills},
    },
};

pub(super) type GatewayConfigFile = ConfigFile;
pub(super) type GatewaySecretsFile = SecretsFile;
pub(super) type GatewaySkillDescriptor = SkillDescriptor;

pub(super) fn default_gateway_config_path() -> Result<PathBuf, String> {
    default_config_path()
}

pub(super) fn default_gateway_secrets_path() -> Result<PathBuf, String> {
    default_secrets_path()
}

pub(super) fn gateway_profile_dir_path() -> Result<PathBuf, String> {
    profile_dir_path()
}

pub(super) fn read_gateway_startup_files(
    config_path: &Path,
    secrets_path: &Path,
) -> Result<(GatewayConfigFile, GatewaySecretsFile), String> {
    let config: GatewayConfigFile = read_toml_file(config_path)?;
    let secrets: GatewaySecretsFile = read_toml_file(secrets_path)?;
    Ok((config, secrets))
}

pub(super) fn resolve_gateway_oauth_access_token(
    config: &GatewayConfigFile,
    secrets: &GatewaySecretsFile,
) -> Result<Option<String>, String> {
    resolve_oauth_access_token(config, secrets)
}

pub(super) fn load_gateway_pairing_file(path: &Path) -> Result<PairingFile, String> {
    load_pairing_file(path)
}

pub(super) fn run_gateway_pairing_approve(path: &Path, code: &str) -> (i32, String) {
    if code.is_empty() {
        return (2, "pairing code is required".to_string());
    }

    match approve_pairing_code(path, code).map(|value| value.map(|id| id.to_string())) {
        Ok(Some(sender_id)) => (
            0,
            format!("Approved telegram sender {} for code {}", sender_id, code),
        ),
        Ok(None) => (1, format!("pairing code invalid or expired: {code}")),
        Err(err) => (2, err),
    }
}

pub(super) fn load_gateway_skills(
    profile_dir: &Path,
) -> Result<Vec<GatewaySkillDescriptor>, String> {
    load_all_skills(profile_dir)
}

pub(super) fn open_gateway_memory_store() -> Result<SqliteMemoryStore, String> {
    SqliteMemoryStore::open_default()
}

pub(super) fn create_gateway_pairing_store(path: PathBuf) -> Arc<dyn PairingStorePort> {
    Arc::new(FilePairingStore::new(path))
}
