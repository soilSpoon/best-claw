use std::path::PathBuf;

use crate::{
    core::pairing::format_pairing_pending_lines,
    runtime::{
        config_files::{ConfigFile, default_config_path, read_toml_file},
        pairing_store::{approve_pairing_code, load_pairing_file},
    },
};

pub fn run_pairing_list() -> (i32, String) {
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

pub(crate) fn render_pairing_approve_result(
    code: &str,
    result: Result<Option<String>, String>,
) -> (i32, String) {
    match result {
        Ok(Some(sender_id)) => (
            0,
            format!("Approved telegram sender {} for code {}", sender_id, code),
        ),
        Ok(None) => (1, format!("pairing code invalid or expired: {code}")),
        Err(err) => (2, err),
    }
}

pub fn run_pairing_approve(code: &str) -> (i32, String) {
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
    let result =
        approve_pairing_code(&pairing_path, code).map(|value| value.map(|id| id.to_string()));
    render_pairing_approve_result(code, result)
}
