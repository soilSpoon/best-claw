use std::{
    fs,
    path::{Path, PathBuf},
    sync::mpsc,
};

use crate::{core::profile::compose_profile_system_prompt, runtime::memory::SqliteMemoryStore};

use super::deps::{
    GatewayConfigFile, GatewaySecretsFile, GatewaySkillDescriptor, gateway_profile_dir_path,
    load_gateway_skills, open_gateway_memory_store, resolve_gateway_oauth_access_token,
};

pub(super) struct GatewayBootstrap {
    pub(super) provider_name: String,
    pub(super) model: String,
    pub(super) oauth_access_token: Option<String>,
    pub(super) profile_system_prompt: String,
    pub(super) dm_policy: String,
    pub(super) allowlist_users: Vec<String>,
    pub(super) pairing_path: PathBuf,
    pub(super) discovered_skills: Vec<GatewaySkillDescriptor>,
    pub(super) memory_store: Option<SqliteMemoryStore>,
    pub(super) telegram_bot_token: String,
}

pub(super) fn read_profile_markdown(path: &Path) -> Result<String, String> {
    if !path.exists() {
        return Ok(String::new());
    }
    fs::read_to_string(path)
        .map(|content| content.trim().to_string())
        .map_err(|err| format!("failed reading {}: {err}", path.display()))
}

pub(super) fn load_profile_system_prompt(profile_dir: &Path) -> Result<String, String> {
    let agents = read_profile_markdown(&profile_dir.join("AGENTS.md"))?;
    let soul = read_profile_markdown(&profile_dir.join("SOUL.md"))?;
    let user = read_profile_markdown(&profile_dir.join("USER.md"))?;
    let identity = read_profile_markdown(&profile_dir.join("IDENTITY.md"))?;
    Ok(compose_profile_system_prompt(
        &agents, &soul, &user, &identity,
    ))
}

pub(super) fn validate_telegram_bot_token(token: &str) -> Result<(), String> {
    if token.trim().is_empty() {
        return Err("telegram bot token is empty in secrets.toml".to_string());
    }
    Ok(())
}

pub(super) fn prepare_gateway_bootstrap(
    config: &GatewayConfigFile,
    secrets: &GatewaySecretsFile,
    log_tx: &mpsc::Sender<String>,
) -> Result<GatewayBootstrap, String> {
    validate_telegram_bot_token(&secrets.telegram.bot_token)?;

    let profile_dir = gateway_profile_dir_path()?;
    let profile_system_prompt = load_profile_system_prompt(&profile_dir)?;

    let provider_name = config.codex.provider.clone();
    let model = config.codex.model.clone();
    let oauth_access_token = resolve_gateway_oauth_access_token(config, secrets)
        .ok()
        .flatten();

    let discovered_skills = match load_gateway_skills(&profile_dir) {
        Ok(skills) => skills,
        Err(err) => {
            let _ = log_tx.send(format!("skills discovery warning: {err}"));
            Vec::new()
        }
    };

    let memory_store = match open_gateway_memory_store() {
        Ok(store) => {
            let _ = log_tx.send("memory sqlite initialized".to_string());

            if let Err(err) = store.sync_skills_registry(&discovered_skills) {
                let _ = log_tx.send(format!("skills registry sync warning: {err}"));
            }
            match store.enabled_skills() {
                Ok(enabled) => {
                    if !enabled.is_empty() {
                        let names = enabled
                            .iter()
                            .map(|s| {
                                let version =
                                    s.version.clone().unwrap_or_else(|| "unknown".to_string());
                                let source =
                                    s.source.clone().unwrap_or_else(|| "unknown".to_string());
                                format!(
                                    "{}@{} ({}, enabled={})",
                                    s.skill_name, version, source, s.enabled
                                )
                            })
                            .collect::<Vec<String>>()
                            .join(", ");
                        let _ = log_tx.send(format!("skills restored: {names}"));
                    }
                }
                Err(err) => {
                    let _ = log_tx.send(format!("skills restore warning: {err}"));
                }
            }

            Some(store)
        }
        Err(err) => {
            let _ = log_tx.send(format!("memory disabled: {err}"));
            None
        }
    };

    Ok(GatewayBootstrap {
        provider_name,
        model,
        oauth_access_token,
        profile_system_prompt,
        dm_policy: config.telegram.dm_policy.clone(),
        allowlist_users: config.telegram.allow_from.clone(),
        pairing_path: PathBuf::from(&config.telegram.pairing_store_path),
        discovered_skills,
        memory_store,
        telegram_bot_token: secrets.telegram.bot_token.clone(),
    })
}
