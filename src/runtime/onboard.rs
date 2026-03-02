use std::{
    future::Future,
    io::{self, Write},
};

use crate::runtime::{
    config_files::{
        CodexFileConfig, ConfigFile, DEFAULT_CODEX_MODEL, DEFAULT_CODEX_PROVIDER, HttpFileConfig,
        SecretsFile, TelegramFileConfig, TelegramSecretsFileConfig, TokenStoreFileConfig,
        TokenStoreSecretsFileConfig, default_config_path, default_pairing_store_path,
        default_secrets_path, default_token_store_path, generate_token_store_key_base64,
        seed_profile_files_if_missing, write_file, write_secret_file,
    },
    oauth::run_auth_login,
};

fn resolve_prompt_value(label: &str, input: &str, default: Option<&str>) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return default
            .map(ToString::to_string)
            .ok_or_else(|| format!("{label} is required"));
    }

    Ok(trimmed.to_string())
}

fn prompt(label: &str, default: Option<&str>) -> Result<String, String> {
    match default {
        Some(value) => print!("{label} [{value}]: "),
        None => print!("{label}: "),
    }
    io::stdout()
        .flush()
        .map_err(|err| format!("failed to flush prompt: {err}"))?;

    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|err| format!("failed to read input: {err}"))?;

    resolve_prompt_value(label, &line, default)
}

fn build_onboard_config_file(
    codex_provider: String,
    codex_model: String,
    token_store_path: String,
    pairing_store_path: String,
) -> ConfigFile {
    ConfigFile {
        http: HttpFileConfig {
            bind_host: "127.0.0.1".to_string(),
            bind_port: 8787,
        },
        codex: CodexFileConfig {
            provider: codex_provider,
            model: codex_model,
        },
        token_store: TokenStoreFileConfig {
            path: token_store_path,
        },
        telegram: TelegramFileConfig {
            allow_from: Vec::new(),
            dm_policy: "pairing".to_string(),
            pairing_store_path,
        },
    }
}

fn build_onboard_secrets_file(bot_token: String) -> SecretsFile {
    SecretsFile {
        telegram: TelegramSecretsFileConfig { bot_token },
        token_store: TokenStoreSecretsFileConfig {
            key_base64: generate_token_store_key_base64(),
        },
    }
}

fn build_onboard_contents(
    bot_token: String,
    codex_provider: String,
    codex_model: String,
    token_store_path: String,
    pairing_store_path: String,
) -> Result<(String, String), String> {
    let config_file = build_onboard_config_file(
        codex_provider,
        codex_model,
        token_store_path,
        pairing_store_path,
    );
    let secrets_file = build_onboard_secrets_file(bot_token);

    let config_content = toml::to_string(&config_file)
        .map_err(|err| format!("failed serializing config.toml: {err}"))?;
    let secrets_content = toml::to_string(&secrets_file)
        .map_err(|err| format!("failed serializing secrets.toml: {err}"))?;
    Ok((config_content, secrets_content))
}

fn should_run_oauth(login_choice: &str) -> bool {
    let choice = login_choice.trim();
    choice.eq_ignore_ascii_case("y") || choice.eq_ignore_ascii_case("yes")
}

async fn run_onboard_with<FPrompt, FAuth, Fut>(
    prompt_fn: &mut FPrompt,
    auth_fn: &mut FAuth,
) -> (i32, String)
where
    FPrompt: FnMut(&str, Option<&str>) -> Result<String, String>,
    FAuth: FnMut() -> Fut,
    Fut: Future<Output = (i32, String)>,
{
    println!("best-claw onboarding");

    let config_path = match default_config_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };
    let secrets_path = match default_secrets_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };

    println!("writing config to {}", config_path.display());
    println!("writing secrets to {}", secrets_path.display());

    let bot_token = match prompt_fn("Telegram bot token", None) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    let codex_provider = match prompt_fn("LLM provider", Some(DEFAULT_CODEX_PROVIDER)) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    let codex_model = match prompt_fn("Codex model", Some(DEFAULT_CODEX_MODEL)) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    let token_store_path = match default_token_store_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };

    let pairing_store_path = match default_pairing_store_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };

    let (config_content, secrets_content) = match build_onboard_contents(
        bot_token,
        codex_provider,
        codex_model,
        token_store_path,
        pairing_store_path,
    ) {
        Ok(contents) => contents,
        Err(err) => return (2, err),
    };

    if let Err(err) = write_file(&config_path, &config_content) {
        return (2, err);
    }
    if let Err(err) = write_secret_file(&secrets_path, &secrets_content) {
        return (2, err);
    }
    if let Err(err) = seed_profile_files_if_missing() {
        return (2, err);
    }

    println!("onboarding setup complete");
    let login_choice = match prompt_fn("Run Codex OAuth login now? (y/N)", Some("y")) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    if should_run_oauth(&login_choice) {
        let (code, message) = auth_fn().await;
        if code != 0 {
            return (code, message);
        }
        println!("{message}");
    } else {
        println!("Skipping OAuth login. You can run `best-claw auth` anytime.");
    }

    (0, "onboarding complete".to_string())
}

pub(crate) async fn run_onboard() -> (i32, String) {
    run_onboard_with(&mut prompt, &mut run_auth_login).await
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsString,
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    use base64::Engine as _;

    use super::{
        DEFAULT_CODEX_MODEL, DEFAULT_CODEX_PROVIDER, build_onboard_config_file,
        build_onboard_contents, build_onboard_secrets_file, resolve_prompt_value, run_onboard_with,
        should_run_oauth,
    };

    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!("best-claw-{name}-{}-{nanos}", std::process::id()))
    }

    fn setup_temp_home(
        name: &str,
    ) -> (
        PathBuf,
        Option<OsString>,
        std::sync::MutexGuard<'static, ()>,
    ) {
        let lock = crate::test_support::env_lock();
        let home = unique_temp_path(name);
        fs::create_dir_all(&home).expect("create temp home");
        let previous: Option<OsString> = std::env::var_os("HOME");
        unsafe {
            std::env::set_var("HOME", &home);
        }
        (home, previous, lock)
    }

    fn teardown_temp_home(
        home: PathBuf,
        previous: Option<OsString>,
        lock: std::sync::MutexGuard<'static, ()>,
    ) {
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
    }

    #[test]
    fn resolve_prompt_value_uses_trimmed_input() {
        let value = resolve_prompt_value("Label", "  abc  ", Some("fallback")).unwrap();
        assert_eq!(value, "abc");
    }

    #[test]
    fn resolve_prompt_value_prefers_non_empty_input_over_default() {
        let value = resolve_prompt_value("Label", "provided", Some("fallback")).unwrap();
        assert_eq!(value, "provided");
    }

    #[test]
    fn resolve_prompt_value_uses_default_for_empty_input() {
        let value = resolve_prompt_value("Label", "   ", Some("fallback")).unwrap();
        assert_eq!(value, "fallback");
    }

    #[test]
    fn resolve_prompt_value_requires_value_when_empty_and_no_default() {
        let err = resolve_prompt_value("Telegram bot token", "\n", None).unwrap_err();
        assert_eq!(err, "Telegram bot token is required");
    }

    #[test]
    fn build_onboard_config_file_maps_fields_and_defaults() {
        let config = build_onboard_config_file(
            DEFAULT_CODEX_PROVIDER.to_string(),
            DEFAULT_CODEX_MODEL.to_string(),
            "/tmp/oauth.token.enc".to_string(),
            "/tmp/telegram-pairing.toml".to_string(),
        );

        assert_eq!(config.http.bind_host, "127.0.0.1");
        assert_eq!(config.http.bind_port, 8787);
        assert_eq!(config.codex.provider, DEFAULT_CODEX_PROVIDER);
        assert_eq!(config.codex.model, DEFAULT_CODEX_MODEL);
        assert_eq!(config.token_store.path, "/tmp/oauth.token.enc");
        assert!(config.telegram.allow_from.is_empty());
        assert_eq!(config.telegram.dm_policy, "pairing");
        assert_eq!(
            config.telegram.pairing_store_path,
            "/tmp/telegram-pairing.toml"
        );
    }

    #[test]
    fn build_onboard_secrets_file_maps_token_and_generates_key() {
        let secrets = build_onboard_secrets_file("bot-token".to_string());

        assert_eq!(secrets.telegram.bot_token, "bot-token");
        assert!(!secrets.token_store.key_base64.is_empty());
        let decoded = base64::engine::general_purpose::URL_SAFE_NO_PAD
            .decode(secrets.token_store.key_base64)
            .expect("decode token store key");
        assert_eq!(decoded.len(), 32);
    }

    #[test]
    fn build_onboard_contents_serializes_config_and_secrets() {
        let (config_content, secrets_content) = build_onboard_contents(
            "bot-token".to_string(),
            "provider-x".to_string(),
            "model-y".to_string(),
            "/tmp/oauth.token.enc".to_string(),
            "/tmp/telegram-pairing.toml".to_string(),
        )
        .expect("build onboarding content");

        assert!(config_content.contains("provider = \"provider-x\""));
        assert!(config_content.contains("model = \"model-y\""));
        assert!(config_content.contains("path = \"/tmp/oauth.token.enc\""));
        assert!(config_content.contains("pairing_store_path = \"/tmp/telegram-pairing.toml\""));
        assert!(secrets_content.contains("bot_token = \"bot-token\""));
        assert!(secrets_content.contains("key_base64 = \""));
    }

    #[test]
    fn should_run_oauth_accepts_yes_values() {
        assert!(should_run_oauth("y"));
        assert!(should_run_oauth("Y"));
        assert!(should_run_oauth("yes"));
        assert!(should_run_oauth(" YES "));
    }

    #[test]
    fn should_run_oauth_rejects_non_yes_values() {
        assert!(!should_run_oauth("n"));
        assert!(!should_run_oauth(""));
        assert!(!should_run_oauth("true"));
    }

    #[test]
    fn run_onboard_with_success_runs_auth_and_writes_files() {
        let (home, previous, lock) = setup_temp_home("onboard-success");

        let answers = ["bot-token", "provider-x", "model-y", "yes"];
        let mut idx = 0usize;
        let mut prompt_fn = |_: &str, _: Option<&str>| {
            let value = answers
                .get(idx)
                .map(|s| s.to_string())
                .ok_or_else(|| "missing test answer".to_string())?;
            idx += 1;
            Ok(value)
        };
        let mut auth_calls = 0usize;
        let mut auth_fn = || {
            auth_calls += 1;
            std::future::ready((0, "oauth ok".to_string()))
        };

        let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create runtime");
        let result = runtime.block_on(run_onboard_with(&mut prompt_fn, &mut auth_fn));

        let config_path = home.join(".best-claw/config.toml");
        let secrets_path = home.join(".best-claw/secrets.toml");
        let config_exists = config_path.exists();
        let secrets_exists = secrets_path.exists();
        teardown_temp_home(home, previous, lock);

        assert_eq!(result, (0, "onboarding complete".to_string()));
        assert_eq!(auth_calls, 1);
        assert!(config_exists);
        assert!(secrets_exists);
    }

    #[test]
    fn run_onboard_with_skip_auth_flow() {
        let (home, previous, lock) = setup_temp_home("onboard-skip-auth");

        let answers = ["bot-token", "provider-x", "model-y", "n"];
        let mut idx = 0usize;
        let mut prompt_fn = |_: &str, _: Option<&str>| {
            let value = answers
                .get(idx)
                .map(|s| s.to_string())
                .ok_or_else(|| "missing test answer".to_string())?;
            idx += 1;
            Ok(value)
        };
        let mut auth_calls = 0usize;
        let mut auth_fn = || {
            auth_calls += 1;
            std::future::ready((0, "oauth ok".to_string()))
        };

        let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create runtime");
        let result = runtime.block_on(run_onboard_with(&mut prompt_fn, &mut auth_fn));
        teardown_temp_home(home, previous, lock);

        assert_eq!(result, (0, "onboarding complete".to_string()));
        assert_eq!(auth_calls, 0);
    }

    #[test]
    fn run_onboard_with_auth_failure_is_returned() {
        let (home, previous, lock) = setup_temp_home("onboard-auth-fail");

        let answers = ["bot-token", "provider-x", "model-y", "y"];
        let mut idx = 0usize;
        let mut prompt_fn = |_: &str, _: Option<&str>| {
            let value = answers
                .get(idx)
                .map(|s| s.to_string())
                .ok_or_else(|| "missing test answer".to_string())?;
            idx += 1;
            Ok(value)
        };
        let mut auth_fn = || std::future::ready((9, "oauth failed".to_string()));

        let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create runtime");
        let result = runtime.block_on(run_onboard_with(&mut prompt_fn, &mut auth_fn));
        teardown_temp_home(home, previous, lock);

        assert_eq!(result, (9, "oauth failed".to_string()));
    }

    #[test]
    fn run_onboard_with_yes_with_spaces_runs_auth() {
        let (home, previous, lock) = setup_temp_home("onboard-yes-spaces");

        let answers = ["bot-token", "provider-x", "model-y", " YES "];
        let mut idx = 0usize;
        let mut prompt_fn = |_: &str, _: Option<&str>| {
            let value = answers
                .get(idx)
                .map(|s| s.to_string())
                .ok_or_else(|| "missing test answer".to_string())?;
            idx += 1;
            Ok(value)
        };
        let mut auth_calls = 0usize;
        let mut auth_fn = || {
            auth_calls += 1;
            std::future::ready((0, "oauth ok".to_string()))
        };

        let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create runtime");
        let result = runtime.block_on(run_onboard_with(&mut prompt_fn, &mut auth_fn));
        teardown_temp_home(home, previous, lock);

        assert_eq!(result, (0, "onboarding complete".to_string()));
        assert_eq!(auth_calls, 1);
    }

    #[test]
    fn run_onboard_with_provider_prompt_error_returns_early() {
        let (home, previous, lock) = setup_temp_home("onboard-provider-prompt-error");

        let mut prompt_calls = 0usize;
        let mut prompt_fn = |_: &str, _: Option<&str>| {
            prompt_calls += 1;
            match prompt_calls {
                1 => Ok("bot-token".to_string()),
                _ => Err("provider prompt failed".to_string()),
            }
        };
        let mut auth_calls = 0usize;
        let mut auth_fn = || {
            auth_calls += 1;
            std::future::ready((0, "oauth ok".to_string()))
        };

        let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create runtime");
        let result = runtime.block_on(run_onboard_with(&mut prompt_fn, &mut auth_fn));

        let config_path = home.join(".best-claw/config.toml");
        let secrets_path = home.join(".best-claw/secrets.toml");
        let config_exists = config_path.exists();
        let secrets_exists = secrets_path.exists();
        teardown_temp_home(home, previous, lock);

        assert_eq!(result, (2, "provider prompt failed".to_string()));
        assert_eq!(auth_calls, 0);
        assert!(!config_exists);
        assert!(!secrets_exists);
    }

    #[test]
    fn run_onboard_with_oauth_prompt_error_returns_after_writes() {
        let (home, previous, lock) = setup_temp_home("onboard-oauth-prompt-error");

        let answers = ["bot-token", "provider-x", "model-y"];
        let mut idx = 0usize;
        let mut prompt_fn = |_: &str, _: Option<&str>| {
            if let Some(answer) = answers.get(idx) {
                idx += 1;
                return Ok((*answer).to_string());
            }
            Err("oauth prompt failed".to_string())
        };
        let mut auth_calls = 0usize;
        let mut auth_fn = || {
            auth_calls += 1;
            std::future::ready((0, "oauth ok".to_string()))
        };

        let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create runtime");
        let result = runtime.block_on(run_onboard_with(&mut prompt_fn, &mut auth_fn));

        let config_path = home.join(".best-claw/config.toml");
        let secrets_path = home.join(".best-claw/secrets.toml");
        let config_exists = config_path.exists();
        let secrets_exists = secrets_path.exists();
        teardown_temp_home(home, previous, lock);

        assert_eq!(result, (2, "oauth prompt failed".to_string()));
        assert_eq!(auth_calls, 0);
        assert!(config_exists);
        assert!(secrets_exists);
    }

    #[test]
    fn run_onboard_with_bot_token_prompt_error_returns_early() {
        let (home, previous, lock) = setup_temp_home("onboard-bot-token-prompt-error");

        let mut prompt_calls = 0usize;
        let mut prompt_fn = |_: &str, _: Option<&str>| {
            prompt_calls += 1;
            Err("bot token prompt failed".to_string())
        };
        let mut auth_calls = 0usize;
        let mut auth_fn = || {
            auth_calls += 1;
            std::future::ready((0, "oauth ok".to_string()))
        };

        let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create runtime");
        let result = runtime.block_on(run_onboard_with(&mut prompt_fn, &mut auth_fn));

        let config_path = home.join(".best-claw/config.toml");
        let secrets_path = home.join(".best-claw/secrets.toml");
        let config_exists = config_path.exists();
        let secrets_exists = secrets_path.exists();
        teardown_temp_home(home, previous, lock);

        assert_eq!(result, (2, "bot token prompt failed".to_string()));
        assert_eq!(prompt_calls, 1);
        assert_eq!(auth_calls, 0);
        assert!(!config_exists);
        assert!(!secrets_exists);
    }
}
