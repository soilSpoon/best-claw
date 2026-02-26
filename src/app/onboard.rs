use std::{
    io::{self, Write},
    process::Command,
};

use pi::{
    auth::{AuthStorage, complete_openai_codex_oauth, start_openai_codex_oauth},
    config::Config,
};

use super::config_files::{
    CodexFileConfig, ConfigFile, HttpFileConfig, SecretsFile, TelegramFileConfig,
    TelegramSecretsFileConfig, TokenStoreFileConfig, TokenStoreSecretsFileConfig,
    default_config_path, default_pairing_store_path, default_secrets_path,
    default_token_store_path, generate_token_store_key_base64, seed_profile_files_if_missing,
    write_file, DEFAULT_CODEX_MODEL,
};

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

    let trimmed = line.trim();
    if trimmed.is_empty() {
        return default
            .map(ToString::to_string)
            .ok_or_else(|| format!("{label} is required"));
    }

    Ok(trimmed.to_string())
}

fn read_yes_no_from_stdin(prompt_text: &str, default_yes: bool) -> Result<bool, String> {
    let suffix = if default_yes { "[Y/n]" } else { "[y/N]" };
    print!("{prompt_text} {suffix}: ");
    io::stdout()
        .flush()
        .map_err(|err| format!("failed to flush prompt: {err}"))?;

    let mut line = String::new();
    io::stdin()
        .read_line(&mut line)
        .map_err(|err| format!("failed to read yes/no input: {err}"))?;

    let trimmed = line.trim().to_ascii_lowercase();
    if trimmed.is_empty() {
        return Ok(default_yes);
    }
    if trimmed == "y" || trimmed == "yes" {
        return Ok(true);
    }
    if trimmed == "n" || trimmed == "no" {
        return Ok(false);
    }

    Err("answer must be y/yes or n/no".to_string())
}

fn launch_browser(url: &str) -> Result<(), String> {
    if url.trim().is_empty() {
        return Err("cannot launch browser with empty URL".to_string());
    }

    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(url)
            .spawn()
            .map_err(|err| format!("failed to launch browser: {err}"))?;
        return Ok(());
    }

    #[cfg(target_os = "linux")]
    {
        Command::new("xdg-open")
            .arg(url)
            .spawn()
            .map_err(|err| format!("failed to launch browser: {err}"))?;
        return Ok(());
    }

    #[cfg(target_os = "windows")]
    {
        Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn()
            .map_err(|err| format!("failed to launch browser: {err}"))?;
        return Ok(());
    }

    #[allow(unreachable_code)]
    Err("unsupported OS for auto browser launch".to_string())
}

fn read_code_input_from_stdin() -> Result<String, String> {
    print!("callback-url-or-code> ");
    io::stdout()
        .flush()
        .map_err(|err| format!("failed to flush prompt: {err}"))?;

    let mut code_input = String::new();
    io::stdin()
        .read_line(&mut code_input)
        .map_err(|err| format!("failed to read callback input: {err}"))?;

    let trimmed = code_input.trim().to_string();
    if trimmed.is_empty() {
        return Err("callback URL or authorization code is required".to_string());
    }

    Ok(trimmed)
}

fn format_oauth_start_message(url: &str) -> String {
    format!("Open this URL and sign in:\n{url}\n\nPaste callback URL or authorization code below.")
}

async fn run_oauth_login() -> Result<(), String> {
    let start =
        start_openai_codex_oauth().map_err(|err| format!("failed to start codex oauth: {err}"))?;

    println!("{}", format_oauth_start_message(&start.url));
    if let Err(err) = launch_browser(&start.url) {
        eprintln!("{err}");
    }

    let code_input = read_code_input_from_stdin()?;
    let credential = complete_openai_codex_oauth(&code_input, &start.verifier)
        .await
        .map_err(|err| format!("failed to complete codex oauth: {err}"))?;

    let mut auth = AuthStorage::load(Config::auth_path())
        .map_err(|err| format!("failed to load pi auth storage: {err}"))?;
    auth.set("openai-codex", credential);
    auth.save()
        .map_err(|err| format!("failed to save pi auth storage: {err}"))?;

    Ok(())
}

pub(super) async fn run_onboard() -> (i32, String) {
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

    let bot_token = match prompt("Telegram bot token", None) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    let dm_policy = "pairing".to_string();
    let allow_from: Vec<String> = Vec::new();
    let bind_host = "127.0.0.1".to_string();
    let bind_port: u16 = 8787;

    let codex_model = match prompt("Codex model", Some(DEFAULT_CODEX_MODEL)) {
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

    let config_file = ConfigFile {
        http: HttpFileConfig {
            bind_host,
            bind_port,
        },
        codex: CodexFileConfig { model: codex_model },
        token_store: TokenStoreFileConfig {
            path: token_store_path.clone(),
        },
        telegram: TelegramFileConfig {
            allow_from,
            dm_policy,
            pairing_store_path,
        },
    };

    let secrets_file = SecretsFile {
        telegram: TelegramSecretsFileConfig { bot_token },
        token_store: TokenStoreSecretsFileConfig {
            key_base64: generate_token_store_key_base64(),
        },
    };

    let config_content = match toml::to_string(&config_file) {
        Ok(value) => value,
        Err(err) => return (2, format!("failed serializing config.toml: {err}")),
    };
    let secrets_content = match toml::to_string(&secrets_file) {
        Ok(value) => value,
        Err(err) => return (2, format!("failed serializing secrets.toml: {err}")),
    };

    if let Err(err) = write_file(&config_path, &config_content) {
        return (2, err);
    }
    if let Err(err) = write_file(&secrets_path, &secrets_content) {
        return (2, err);
    }
    if let Err(err) = seed_profile_files_if_missing() {
        return (2, err);
    }

    println!("onboarding setup complete");

    let run_oauth = match read_yes_no_from_stdin("Run Codex OAuth login now?", true) {
        Ok(choice) => choice,
        Err(err) => return (2, err),
    };

    if !run_oauth {
        return (0, "onboarding complete (oauth skipped)".to_string());
    }

    if let Err(err) = run_oauth_login().await {
        return (2, err);
    }

    (0, "onboarding complete".to_string())
}

#[cfg(test)]
mod tests {
    use super::format_oauth_start_message;

    #[test]
    fn oauth_message_contains_paste_hint() {
        let output = format_oauth_start_message("https://example.com/oauth");
        assert!(output.contains("Paste callback URL or authorization code"));
        assert!(output.contains("https://example.com/oauth"));
    }

    #[test]
    fn launch_browser_handles_empty_url_as_error() {
        let result = super::launch_browser("");
        assert!(result.is_err());
    }

    #[test]
    fn yes_no_rejects_invalid_value() {
        let err = read_yes_no_from_stdin_test("maybe", true).expect_err("invalid answer");
        assert!(err.contains("answer must be y/yes or n/no"));
    }

    fn read_yes_no_from_stdin_test(input: &str, default_yes: bool) -> Result<bool, String> {
        let trimmed = input.trim().to_ascii_lowercase();
        if trimmed.is_empty() {
            return Ok(default_yes);
        }
        if trimmed == "y" || trimmed == "yes" {
            return Ok(true);
        }
        if trimmed == "n" || trimmed == "no" {
            return Ok(false);
        }
        Err("answer must be y/yes or n/no".to_string())
    }
}
