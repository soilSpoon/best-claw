mod config_files;
mod gateway;
pub(crate) mod memory;
pub(crate) mod oauth;
mod onboard;
pub(crate) mod pairing_store;
pub(crate) mod skills;

use std::{path::PathBuf, sync::Arc};

use crate::{
    core::{pairing::format_pairing_pending_lines, session::SessionStore},
    domain::{AppCommand, parse_command},
    kernel::registry::AppBuilder,
    tui::AppState,
};
use config_files::{
    ConfigFile, SecretsFile, default_config_path, default_secrets_path, read_toml_file,
    seed_profile_files_if_missing,
};
use pairing_store::{approve_pairing_code, load_pairing_file};

fn validate_config(config: &ConfigFile, secrets: &SecretsFile) -> Result<(), String> {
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

pub(crate) fn run_config_check() -> (i32, String) {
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

pub(crate) fn run_pairing_list() -> (i32, String) {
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

fn render_pairing_approve_result(
    code: &str,
    result: Result<Option<String>, String>,
) -> (i32, String) {
    match result {
        Ok(Some(sender_id)) => (
            0,
            format!("Approved telegram sender {} for code {}", sender_id, code),
        ),
        Ok(None) => (1, format!("pairing code not found: {code}")),
        Err(err) => (2, err),
    }
}

pub(crate) fn run_pairing_approve(code: &str) -> (i32, String) {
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

pub(crate) async fn run_onboard_command() -> (i32, String) {
    onboard::run_onboard().await
}

pub(crate) async fn run_auth_login_command() -> (i32, String) {
    oauth::run_auth_login().await
}

pub(crate) async fn run_gateway_command(sessions: Arc<dyn SessionStore>) -> (i32, String) {
    gateway::run_gateway(sessions).await
}

pub(crate) async fn run_gateway_core_command(sessions: Arc<dyn SessionStore>) -> (i32, String) {
    gateway::run_gateway_core(sessions).await
}

pub(crate) async fn run_tui_command() -> (i32, String) {
    let state = AppState::default();
    (0, state.render_text())
}

async fn execute_command(command: AppCommand) -> (i32, String) {
    let core = AppBuilder::new().build();
    core.dispatch(command).await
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

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsString,
        fs,
        path::{Path, PathBuf},
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::{
        config_files::{
            CodexFileConfig, ConfigFile, HttpFileConfig, SecretsFile, TelegramFileConfig,
            TelegramSecretsFileConfig, TokenStoreFileConfig, TokenStoreSecretsFileConfig,
            default_config_path, default_pairing_store_path, default_secrets_path,
        },
        execute_command, render_pairing_approve_result, run, run_config_check, run_pairing_approve,
        run_pairing_list, validate_config,
    };
    use crate::{core::pairing::PairingFile, domain::AppCommand};

    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!("best-claw-{name}-{}-{nanos}", std::process::id()))
    }

    fn with_temp_home<T>(name: &str, f: impl FnOnce(&Path) -> T) -> T {
        let lock = crate::test_support::env_lock();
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

    fn config(dm_policy: &str, pairing_store_path: &str) -> ConfigFile {
        ConfigFile {
            http: HttpFileConfig {
                bind_host: "127.0.0.1".to_string(),
                bind_port: 8080,
            },
            codex: CodexFileConfig {
                provider: "openai".to_string(),
                model: "gpt-4.1-mini".to_string(),
            },
            token_store: TokenStoreFileConfig {
                path: "/tmp/oauth.token.enc".to_string(),
            },
            telegram: TelegramFileConfig {
                allow_from: vec![],
                dm_policy: dm_policy.to_string(),
                pairing_store_path: pairing_store_path.to_string(),
            },
        }
    }

    fn secrets(bot_token: &str) -> SecretsFile {
        SecretsFile {
            telegram: TelegramSecretsFileConfig {
                bot_token: bot_token.to_string(),
            },
            token_store: TokenStoreSecretsFileConfig {
                key_base64: "abcd".to_string(),
            },
        }
    }

    fn write_test_config_with_dm_policy(path: &Path, dm_policy: &str, pairing_store_path: &str) {
        let content =
            toml::to_string(&config(dm_policy, pairing_store_path)).expect("serialize config");
        fs::write(path, content).expect("write config");
    }

    fn write_test_config(path: &Path, pairing_store_path: &str) {
        write_test_config_with_dm_policy(path, "pairing", pairing_store_path);
    }

    fn write_test_secrets(path: &Path, bot_token: &str) {
        let content = toml::to_string(&secrets(bot_token)).expect("serialize secrets");
        fs::write(path, content).expect("write secrets");
    }

    #[test]
    fn validate_config_success() {
        let result = validate_config(
            &config("pairing", "/tmp/telegram-pairing.toml"),
            &secrets("token"),
        );
        assert!(result.is_ok());
    }

    #[test]
    fn validate_config_fails_when_bot_token_is_empty() {
        let result = validate_config(
            &config("pairing", "/tmp/telegram-pairing.toml"),
            &secrets("  "),
        );
        assert_eq!(
            result,
            Err("telegram bot token is empty in secrets.toml".to_string())
        );
    }

    #[test]
    fn validate_config_fails_when_dm_policy_is_not_pairing() {
        let result = validate_config(
            &config("allow", "/tmp/telegram-pairing.toml"),
            &secrets("token"),
        );
        assert_eq!(
            result,
            Err("telegram.dm_policy must be 'pairing'".to_string())
        );
    }

    #[test]
    fn validate_config_fails_when_pairing_store_path_is_empty() {
        let result = validate_config(&config("pairing", "  "), &secrets("token"));
        assert_eq!(
            result,
            Err("telegram.pairing_store_path is required".to_string())
        );
    }

    #[test]
    fn run_config_check_early_branch_missing_files() {
        with_temp_home("app-run-config-check-missing", |_| {
            let (code, output) = run_config_check();
            assert_eq!(code, 2);
            assert!(output.contains("failed reading"));
            assert!(output.contains("config.toml"));
        });
    }

    #[test]
    fn run_config_check_real_branch_reads_temp_home_files() {
        with_temp_home("app-run-config-check-real", |_| {
            let config_path = default_config_path().expect("default config path");
            let secrets_path = default_secrets_path().expect("default secrets path");
            let pairing_path = default_pairing_store_path().expect("default pairing path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, &pairing_path);
            write_test_secrets(&secrets_path, "bot-token");

            let (code, output) = run_config_check();
            assert_eq!(code, 0);
            assert_eq!(output, "configuration is valid");
        });
    }

    #[test]
    fn run_pairing_list_early_branch_missing_config() {
        with_temp_home("app-run-pairing-list-missing", |_| {
            let (code, output) = run_pairing_list();
            assert_eq!(code, 2);
            assert!(output.contains("failed reading"));
            assert!(output.contains("config.toml"));
        });
    }

    #[test]
    fn run_pairing_list_real_branch_reads_temp_home_files() {
        with_temp_home("app-run-pairing-list-real", |_| {
            let config_path = default_config_path().expect("default config path");
            let pairing_path = default_pairing_store_path().expect("default pairing path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, &pairing_path);
            fs::write(
                &pairing_path,
                "[telegram]\napproved_ids = []\n\n[[telegram.pending]]\ncode = \"ABC123\"\nsender_id = 42\nchat_id = \"chat-42\"\ncreated_at_epoch_secs = 1\n",
            )
            .expect("write pairing file");

            let (code, output) = run_pairing_list();
            assert_eq!(code, 0);
            assert_eq!(output, "code=ABC123 sender_id=42 chat_id=chat-42");
        });
    }

    #[test]
    fn run_config_check_invalid_dm_policy_returns_validation_error() {
        with_temp_home("app-run-config-check-invalid-dm-policy", |_| {
            let config_path = default_config_path().expect("default config path");
            let secrets_path = default_secrets_path().expect("default secrets path");
            let pairing_path = default_pairing_store_path().expect("default pairing path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config_with_dm_policy(&config_path, "allow", &pairing_path);
            write_test_secrets(&secrets_path, "bot-token");

            let (code, output) = run_config_check();
            assert_eq!(code, 2);
            assert_eq!(output, "telegram.dm_policy must be 'pairing'");
        });
    }

    #[test]
    fn run_config_check_invalid_pairing_store_path_returns_validation_error() {
        with_temp_home("app-run-config-check-invalid-pairing-path", |_| {
            let config_path = default_config_path().expect("default config path");
            let secrets_path = default_secrets_path().expect("default secrets path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, " ");
            write_test_secrets(&secrets_path, "bot-token");

            let (code, output) = run_config_check();
            assert_eq!(code, 2);
            assert_eq!(output, "telegram.pairing_store_path is required");
        });
    }

    #[test]
    fn run_config_check_empty_bot_token_returns_validation_error() {
        with_temp_home("app-run-config-check-empty-token", |_| {
            let config_path = default_config_path().expect("default config path");
            let secrets_path = default_secrets_path().expect("default secrets path");
            let pairing_path = default_pairing_store_path().expect("default pairing path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, &pairing_path);
            write_test_secrets(&secrets_path, "  ");

            let (code, output) = run_config_check();
            assert_eq!(code, 2);
            assert_eq!(output, "telegram bot token is empty in secrets.toml");
        });
    }

    #[test]
    fn run_pairing_list_invalid_pairing_file_parse_error() {
        with_temp_home("app-run-pairing-list-invalid-pairing", |_| {
            let config_path = default_config_path().expect("default config path");
            let pairing_path = default_pairing_store_path().expect("default pairing path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, &pairing_path);
            fs::write(&pairing_path, "[telegram\n").expect("write invalid pairing file");

            let (code, output) = run_pairing_list();
            assert_eq!(code, 2);
            assert!(output.contains("failed parsing"));
            assert!(output.contains("telegram-pairing.toml"));
        });
    }

    #[test]
    fn run_pairing_approve_success_updates_real_pairing_file() {
        with_temp_home("app-run-pairing-approve-success", |_| {
            let config_path = default_config_path().expect("default config path");
            let pairing_path = default_pairing_store_path().expect("default pairing path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, &pairing_path);
            fs::write(
                &pairing_path,
                "[telegram]\napproved_ids = []\n\n[[telegram.pending]]\ncode = \"ABC123\"\nsender_id = 42\nchat_id = \"chat-42\"\ncreated_at_epoch_secs = 1\n",
            )
            .expect("write pairing file");

            let (code, output) = run_pairing_approve("ABC123");
            assert_eq!(code, 0);
            assert_eq!(output, "Approved telegram sender 42 for code ABC123");

            let updated: PairingFile =
                toml::from_str(&fs::read_to_string(&pairing_path).expect("read pairing file"))
                    .expect("parse pairing file");
            assert_eq!(updated.telegram.approved_ids, vec![42]);
            assert!(updated.telegram.pending.is_empty());
        });
    }

    #[test]
    fn run_pairing_approve_code_not_found_returns_not_found() {
        with_temp_home("app-run-pairing-approve-not-found", |_| {
            let config_path = default_config_path().expect("default config path");
            let pairing_path = default_pairing_store_path().expect("default pairing path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, &pairing_path);
            fs::write(
                &pairing_path,
                "[telegram]\napproved_ids = [42]\npending = []\n",
            )
            .expect("write pairing file");

            let (code, output) = run_pairing_approve("MISSING");
            assert_eq!(code, 1);
            assert_eq!(output, "pairing code not found: MISSING");
        });
    }

    #[test]
    fn run_pairing_approve_invalid_pairing_file_parse_error() {
        with_temp_home("app-run-pairing-approve-invalid-pairing", |_| {
            let config_path = default_config_path().expect("default config path");
            let pairing_path = default_pairing_store_path().expect("default pairing path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, &pairing_path);
            fs::write(&pairing_path, "[telegram\n").expect("write invalid pairing file");

            let (code, output) = run_pairing_approve("ABC123");
            assert_eq!(code, 2);
            assert!(output.contains("failed parsing"));
            assert!(output.contains("telegram-pairing.toml"));
        });
    }

    #[test]
    fn execute_command_config_check_happy_path() {
        with_temp_home("app-exec-config-check-ok", |_| {
            let config_path = default_config_path().expect("default config path");
            let secrets_path = default_secrets_path().expect("default secrets path");
            let pairing_path = default_pairing_store_path().expect("default pairing path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, &pairing_path);
            write_test_secrets(&secrets_path, "bot-token");

            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let (code, output) = runtime.block_on(execute_command(AppCommand::ConfigCheck));
            assert_eq!(code, 0);
            assert_eq!(output, "configuration is valid");
        });
    }

    #[test]
    fn execute_command_pairing_list_happy_path() {
        with_temp_home("app-exec-pairing-list-ok", |_| {
            let config_path = default_config_path().expect("default config path");
            let pairing_path = default_pairing_store_path().expect("default pairing path");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, &pairing_path);
            fs::write(
                &pairing_path,
                "[telegram]\napproved_ids = []\n\n[[telegram.pending]]\ncode = \"ABC123\"\nsender_id = 42\nchat_id = \"chat-42\"\ncreated_at_epoch_secs = 1\n",
            )
            .expect("write pairing file");

            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let (code, output) = runtime.block_on(execute_command(AppCommand::PairingList));
            assert_eq!(code, 0);
            assert_eq!(output, "code=ABC123 sender_id=42 chat_id=chat-42");
        });
    }

    #[test]
    fn run_returns_exit_code_2_on_parse_error_missing_pairing_approve_code() {
        with_temp_home("app-run-parse-error-pairing-approve", |_| {
            let args = vec![
                "best-claw".to_string(),
                "pairing".to_string(),
                "approve".to_string(),
            ];
            let runtime = tokio::runtime::Runtime::new().expect("runtime");
            let code = runtime.block_on(run(args));
            assert_eq!(code, 2);
        });
    }

    #[test]
    fn render_pairing_approve_result_ok_some() {
        let result = render_pairing_approve_result("ABC123", Ok(Some("42".to_string())));
        assert_eq!(
            result,
            (0, "Approved telegram sender 42 for code ABC123".to_string())
        );
    }

    #[test]
    fn render_pairing_approve_result_ok_none() {
        let result = render_pairing_approve_result("ABC123", Ok(None));
        assert_eq!(result, (1, "pairing code not found: ABC123".to_string()));
    }

    #[test]
    fn render_pairing_approve_result_err() {
        let result = render_pairing_approve_result("ABC123", Err("load failed".to_string()));
        assert_eq!(result, (2, "load failed".to_string()));
    }

    #[test]
    fn run_pairing_approve_rejects_empty_code() {
        let result = run_pairing_approve("");
        assert_eq!(result, (2, "pairing code is required".to_string()));
    }

    #[tokio::test]
    async fn execute_command_tui_returns_success_and_output() {
        let (code, output) = execute_command(AppCommand::Tui).await;
        assert_eq!(code, 0);
        assert!(!output.trim().is_empty());
    }

    #[tokio::test]
    async fn execute_command_pairing_approve_empty_returns_required_message() {
        let (code, output) = execute_command(AppCommand::PairingApprove("".into())).await;
        assert_eq!(code, 2);
        assert_eq!(output, "pairing code is required");
    }
}
