mod config_files;
mod gateway;
mod onboard;
pub(crate) mod pairing_store;

use std::path::PathBuf;

use crate::{
    domain::{AppCommand, format_pairing_pending_lines, parse_command},
    tui::TuiModel,
};
use config_files::{
    ConfigFile, SecretsFile, default_config_path, default_secrets_path, read_toml_file,
    seed_profile_files_if_missing,
};
use gateway::{run_gateway, run_gateway_core};
use onboard::run_onboard;
use pairing_store::{approve_pairing_code, load_pairing_file};

fn run_config_check() -> (i32, String) {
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

    if secrets.telegram.bot_token.trim().is_empty() {
        return (2, "telegram bot token is empty in secrets.toml".to_string());
    }
    if config.telegram.dm_policy.trim() != "pairing" {
        return (2, "telegram.dm_policy must be 'pairing'".to_string());
    }
    if config.telegram.pairing_store_path.trim().is_empty() {
        return (2, "telegram.pairing_store_path is required".to_string());
    }

    (0, "configuration is valid".to_string())
}

fn run_pairing_list() -> (i32, String) {
    let config_path = match default_config_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };
    let config: ConfigFile = match read_toml_file(&config_path) {
        Ok(cfg) => cfg,
        Err(err) => return (2, err),
    };

    let pairing_path = PathBuf::from(&config.telegram.pairing_store_path);
    let payload = match load_pairing_file(&pairing_path) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    (0, format_pairing_pending_lines(&payload))
}

pub(super) fn run_pairing_approve(code: &str) -> (i32, String) {
    if code.is_empty() {
        return (2, "pairing code is required".to_string());
    }

    let config_path = match default_config_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };
    let config: ConfigFile = match read_toml_file(&config_path) {
        Ok(cfg) => cfg,
        Err(err) => return (2, err),
    };

    let pairing_path = PathBuf::from(&config.telegram.pairing_store_path);
    match approve_pairing_code(&pairing_path, code) {
        Ok(Some(sender_id)) => (
            0,
            format!("Approved telegram sender {} for code {}", sender_id, code),
        ),
        Ok(None) => (1, format!("pairing code not found: {code}")),
        Err(err) => (2, err),
    }
}

async fn execute_command(command: AppCommand) -> (i32, String) {
    match command {
        AppCommand::Onboard => run_onboard().await,
        AppCommand::Gateway => run_gateway().await,
        AppCommand::GatewayCore => run_gateway_core().await,
        AppCommand::ConfigCheck => run_config_check(),
        AppCommand::PairingList => run_pairing_list(),
        AppCommand::PairingApprove(code) => run_pairing_approve(&code),
        AppCommand::Tui => {
            let model = TuiModel::default();
            (0, model.render_text())
        }
    }
}

pub async fn run(args: Vec<String>) -> i32 {
    if let Err(err) = seed_profile_files_if_missing() {
        eprintln!("warning: profile seed skipped: {err}");
    }

    let command = match parse_command(&args) {
        Ok(command) => command,
        Err(err) => {
            eprintln!("{err}");
            return 2;
        }
    };

    let (code, output) = execute_command(command).await;
    println!("{output}");
    code
}
