use crate::runtime::config_files::{
    ConfigFile, SecretsFile, default_config_path, default_secrets_path, read_toml_file,
};

pub(crate) fn validate_config(config: &ConfigFile, secrets: &SecretsFile) -> Result<(), String> {
    if secrets.telegram.bot_token.trim().is_empty() {
        return Err("telegram bot token is empty in secrets.toml".to_string());
    }
    if config.telegram.dm_policy.trim() != "pairing" {
        return Err("telegram.dm_policy must be 'pairing'".to_string());
    }
    if config.telegram.pairing_store_path.trim().is_empty() {
        return Err("telegram.pairing_store_path is required".to_string());
    }

    Ok(())
}

pub fn run_config_check() -> (i32, String) {
    let config_path = match default_config_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };
    let secrets_path = match default_secrets_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };

    let config: ConfigFile = match read_toml_file(&config_path) {
        Ok(cfg) => cfg,
        Err(err) => return (2, err),
    };
    let secrets: SecretsFile = match read_toml_file(&secrets_path) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    if let Err(err) = validate_config(&config, &secrets) {
        return (2, err);
    }

    (0, "configuration is valid".to_string())
}
