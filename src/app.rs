use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use clap::{Parser, Subcommand};
use pi::{
    auth::{AuthStorage, complete_openai_codex_oauth, start_openai_codex_oauth},
    config::Config,
    sdk::{ContentBlock, SessionOptions, SessionTransport},
};
use rand::RngCore;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use teloxide::{prelude::*, respond, types::ChatAction};

use crate::tui::{TuiModel, run_gateway_tui};

const DEFAULT_CODEX_MODEL: &str = "gpt-5.3-codex";

#[derive(Debug, Clone, PartialEq, Eq)]
enum AppCommand {
    Onboard,
    ConfigCheck,
    PairingList,
    PairingApprove(String),
    Gateway,
    GatewayCore,
    Tui,
}

#[derive(Parser)]
#[command(name = "best-claw")]
struct Cli {
    #[command(subcommand)]
    command: Option<CliCommand>,
}

#[derive(Subcommand)]
enum CliCommand {
    Onboard,
    Gateway,
    GatewayCore,
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommand>,
    },
    Pairing {
        #[command(subcommand)]
        command: PairingCommand,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    Check,
}

#[derive(Subcommand)]
enum PairingCommand {
    List,
    Approve { code: String },
}

#[derive(Debug, Serialize, Deserialize)]
struct ConfigFile {
    http: HttpFileConfig,
    codex: CodexFileConfig,
    token_store: TokenStoreFileConfig,
    telegram: TelegramFileConfig,
}

#[derive(Debug, Serialize, Deserialize)]
struct HttpFileConfig {
    bind_host: String,
    bind_port: u16,
}

#[derive(Debug, Serialize, Deserialize)]
struct CodexFileConfig {
    model: String,
    allowed_tools: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
struct TokenStoreFileConfig {
    path: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct TelegramFileConfig {
    allow_from: Vec<String>,
    dm_policy: String,
    pairing_store_path: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct SecretsFile {
    telegram: TelegramSecretsFileConfig,
    token_store: TokenStoreSecretsFileConfig,
}

#[derive(Debug, Serialize, Deserialize)]
struct TelegramSecretsFileConfig {
    bot_token: String,
}

#[derive(Debug, Serialize, Deserialize)]
struct TokenStoreSecretsFileConfig {
    key_base64: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PairingFile {
    telegram: PairingTelegramSection,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct PairingTelegramSection {
    #[serde(default)]
    approved_ids: Vec<i64>,
    #[serde(default)]
    pending: Vec<TelegramPendingPairing>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct TelegramPendingPairing {
    code: String,
    sender_id: i64,
    chat_id: String,
    created_at_epoch_secs: u64,
}

fn parse_command(args: &[String]) -> Result<AppCommand, String> {
    let Some(first) = args.get(1).map(String::as_str) else {
        return Ok(AppCommand::Tui);
    };

    if first != "onboard"
        && first != "gateway"
        && first != "gateway-core"
        && first != "config"
        && first != "pairing"
    {
        return Ok(AppCommand::Tui);
    }

    let cli = Cli::try_parse_from(args).map_err(|err| err.to_string())?;
    match cli.command {
        Some(CliCommand::Onboard) => Ok(AppCommand::Onboard),
        Some(CliCommand::Gateway) => Ok(AppCommand::Gateway),
        Some(CliCommand::GatewayCore) => Ok(AppCommand::GatewayCore),
        Some(CliCommand::Config {
            command: Some(ConfigCommand::Check),
        }) => Ok(AppCommand::ConfigCheck),
        Some(CliCommand::Config { command: None }) => Ok(AppCommand::Tui),
        Some(CliCommand::Pairing {
            command: PairingCommand::List,
        }) => Ok(AppCommand::PairingList),
        Some(CliCommand::Pairing {
            command: PairingCommand::Approve { code },
        }) => Ok(AppCommand::PairingApprove(code.trim().to_string())),
        None => Ok(AppCommand::Tui),
    }
}

fn default_best_claw_dir() -> Result<PathBuf, String> {
    let home = dirs::home_dir().ok_or_else(|| "HOME is not set".to_string())?;
    Ok(home.join(".best-claw"))
}

fn default_config_path() -> Result<PathBuf, String> {
    Ok(default_best_claw_dir()?.join("config.toml"))
}

fn default_secrets_path() -> Result<PathBuf, String> {
    Ok(default_best_claw_dir()?.join("secrets.toml"))
}

fn default_token_store_path() -> Result<String, String> {
    Ok(default_best_claw_dir()?
        .join("oauth.token.enc")
        .to_string_lossy()
        .to_string())
}

fn default_pairing_store_path() -> Result<String, String> {
    Ok(default_best_claw_dir()?
        .join("telegram-pairing.toml")
        .to_string_lossy()
        .to_string())
}

fn profile_dir_path() -> Result<PathBuf, String> {
    Ok(default_best_claw_dir()?.join("profile"))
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

fn write_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    fs::write(path, content).map_err(|err| format!("failed writing {}: {err}", path.display()))
}

fn seed_profile_files_if_missing() -> Result<(), String> {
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

fn generate_token_store_key_base64() -> String {
    let mut bytes = [0u8; 32];
    rand::thread_rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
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

async fn run_onboard() -> (i32, String) {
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
        codex: CodexFileConfig {
            model: codex_model,
            allowed_tools: vec!["read".to_string(), "grep".to_string(), "ls".to_string()],
        },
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

fn read_toml_file<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let content = fs::read_to_string(path)
        .map_err(|err| format!("failed reading {}: {err}", path.display()))?;
    toml::from_str(&content).map_err(|err| format!("failed parsing {}: {err}", path.display()))
}

fn write_private_file(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|err| format!("failed to create {}: {err}", parent.display()))?;
    }
    fs::write(path, content).map_err(|err| format!("failed writing {}: {err}", path.display()))
}

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0)
}

fn load_pairing_file(path: &Path) -> Result<PairingFile, String> {
    if !path.exists() {
        return Ok(PairingFile::default());
    }
    let raw = fs::read_to_string(path)
        .map_err(|err| format!("failed reading {}: {err}", path.display()))?;
    toml::from_str(&raw).map_err(|err| format!("failed parsing {}: {err}", path.display()))
}

fn save_pairing_file(path: &Path, payload: &PairingFile) -> Result<(), String> {
    let raw = toml::to_string(payload)
        .map_err(|err| format!("failed serializing pairing file: {err}"))?;
    write_private_file(path, &raw)
}

fn generate_pairing_code() -> String {
    let mut bytes = [0u8; 4];
    rand::thread_rng().fill_bytes(&mut bytes);
    format!("{:08x}", u32::from_le_bytes(bytes))
}

fn get_or_create_pending_pairing_code(
    path: &Path,
    sender_id: i64,
    chat_id: &str,
) -> Result<String, String> {
    let mut payload = load_pairing_file(path)?;
    if let Some(existing) = payload
        .telegram
        .pending
        .iter()
        .find(|entry| entry.sender_id == sender_id)
    {
        return Ok(existing.code.clone());
    }

    let code = generate_pairing_code();
    payload.telegram.pending.push(TelegramPendingPairing {
        code: code.clone(),
        sender_id,
        chat_id: chat_id.to_string(),
        created_at_epoch_secs: now_epoch_secs(),
    });
    save_pairing_file(path, &payload)?;
    Ok(code)
}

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

    if payload.telegram.pending.is_empty() {
        return (0, "No pending telegram pairing requests.".to_string());
    }

    let lines: Vec<String> = payload
        .telegram
        .pending
        .iter()
        .map(|entry| {
            format!(
                "code={} sender_id={} chat_id={}",
                entry.code, entry.sender_id, entry.chat_id
            )
        })
        .collect();

    (0, lines.join("\n"))
}

fn approve_pairing_code(path: &Path, code: &str) -> Result<Option<i64>, String> {
    let mut payload = load_pairing_file(path)?;
    let Some(index) = payload
        .telegram
        .pending
        .iter()
        .position(|entry| entry.code == code)
    else {
        return Ok(None);
    };

    let pending = payload.telegram.pending.remove(index);
    if !payload.telegram.approved_ids.contains(&pending.sender_id) {
        payload.telegram.approved_ids.push(pending.sender_id);
    }

    save_pairing_file(path, &payload)?;
    Ok(Some(pending.sender_id))
}

fn run_pairing_approve(code: &str) -> (i32, String) {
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

fn extract_assistant_text(message: &pi::sdk::AssistantMessage) -> String {
    let parts: Vec<String> = message
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text(text) => Some(text.text.clone()),
            _ => None,
        })
        .collect();

    if parts.is_empty() {
        "(no text response)".to_string()
    } else {
        parts.join("\n")
    }
}

async fn run_typing_loop(bot: Bot, chat_id: ChatId) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(6));
    loop {
        interval.tick().await;
        let _ = bot.send_chat_action(chat_id, ChatAction::Typing).await;
    }
}

enum GatewayControlCommand {
    PairingList,
    PairingApprove(String),
    ModelSet(String),
}

fn parse_gateway_control_command(text: &str) -> Option<GatewayControlCommand> {
    let trimmed = text.trim();

    if trimmed == "/pairing list" || trimmed == "pairing list" {
        return Some(GatewayControlCommand::PairingList);
    }

    for prefix in ["/pairing approve ", "pairing approve "] {
        if let Some(code) = trimmed.strip_prefix(prefix) {
            let code = code.trim();
            if !code.is_empty() {
                return Some(GatewayControlCommand::PairingApprove(code.to_string()));
            }
        }
    }

    for prefix in ["/model set ", "model set "] {
        if let Some(model) = trimmed.strip_prefix(prefix) {
            let model = model.trim();
            if !model.is_empty() {
                return Some(GatewayControlCommand::ModelSet(model.to_string()));
            }
        }
    }

    None
}

fn format_pairing_pending_lines(payload: &PairingFile) -> String {
    if payload.telegram.pending.is_empty() {
        return "No pending telegram pairing requests.".to_string();
    }

    payload
        .telegram
        .pending
        .iter()
        .map(|entry| {
            format!(
                "code={} sender_id={} chat_id={}",
                entry.code, entry.sender_id, entry.chat_id
            )
        })
        .collect::<Vec<String>>()
        .join("\n")
}

fn read_profile_markdown(path: &Path) -> Result<String, String> {
    if !path.exists() {
        return Ok(String::new());
    }
    fs::read_to_string(path)
        .map(|content| content.trim().to_string())
        .map_err(|err| format!("failed reading {}: {err}", path.display()))
}

fn compose_profile_system_prompt(agents: &str, soul: &str, user: &str, identity: &str) -> String {
    format!(
        "# Profile Context\n\n## AGENTS\n{agents}\n\n## SOUL\n{soul}\n\n## USER\n{user}\n\n## IDENTITY\n{identity}"
    )
}

fn load_profile_system_prompt(profile_dir: &Path) -> Result<String, String> {
    let agents = read_profile_markdown(&profile_dir.join("AGENTS.md"))?;
    let soul = read_profile_markdown(&profile_dir.join("SOUL.md"))?;
    let user = read_profile_markdown(&profile_dir.join("USER.md"))?;
    let identity = read_profile_markdown(&profile_dir.join("IDENTITY.md"))?;
    Ok(compose_profile_system_prompt(
        &agents, &soul, &user, &identity,
    ))
}

fn compose_turn_input(sender_id: i64, chat_id: &str, dm_policy: &str, text: &str) -> String {
    format!(
        "[turn_context]\nsender_id={sender_id}\nchat_id={chat_id}\ndm_policy={dm_policy}\n[/turn_context]\n\n[message]\n{text}"
    )
}

struct GatewaySessionState {
    session: Option<SessionTransport>,
    model: String,
    enabled_tools: Vec<String>,
}

impl GatewaySessionState {
    fn new(model: String, enabled_tools: Vec<String>, session: SessionTransport) -> Self {
        Self {
            session: Some(session),
            model,
            enabled_tools,
        }
    }
}

async fn create_gateway_session(
    provider: &str,
    model: &str,
    system_prompt: &str,
    enabled_tools: &[String],
) -> Result<SessionTransport, String> {
    SessionTransport::in_process(SessionOptions {
        provider: Some(provider.to_string()),
        model: Some(model.to_string()),
        system_prompt: Some(system_prompt.to_string()),
        enabled_tools: Some(enabled_tools.to_vec()),
        no_session: true,
        ..SessionOptions::default()
    })
    .await
    .map_err(|err| format!("failed to initialize pi session: {err}"))
}

async fn run_gateway() -> (i32, String) {
    let exe_path = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => return (2, format!("failed to resolve current executable: {err}")),
    };

    let mut child = match Command::new(exe_path)
        .arg("gateway-core")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
    {
        Ok(process) => process,
        Err(err) => return (2, format!("failed to start gateway core: {err}")),
    };

    let Some(child_stdout) = child.stdout.take() else {
        return (2, "failed to capture gateway core stdout".to_string());
    };
    let Some(mut child_stdin) = child.stdin.take() else {
        return (2, "failed to capture gateway core stdin".to_string());
    };

    let (log_tx, log_rx) = mpsc::channel::<String>();
    let stdout_reader = thread::spawn(move || {
        let reader = BufReader::new(child_stdout);
        for line in reader.lines() {
            match line {
                Ok(entry) => {
                    let _ = log_tx.send(entry);
                }
                Err(_) => break,
            }
        }
    });

    let (control_tx, mut control_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let command_writer = thread::spawn(move || {
        while let Some(command) = control_rx.blocking_recv() {
            if writeln!(child_stdin, "{command}").is_err() {
                break;
            }
            if child_stdin.flush().is_err() {
                break;
            }
        }
    });

    let tui_result = match tokio::task::spawn_blocking(move || run_gateway_tui(log_rx, control_tx)).await {
        Ok(result) => result,
        Err(err) => Err(format!("gateway tui join failure: {err}")),
    };

    let _ = command_writer.join();

    let mut child_exited = false;
    for _ in 0..20 {
        match child.try_wait() {
            Ok(Some(_)) => {
                child_exited = true;
                break;
            }
            Ok(None) => tokio::time::sleep(Duration::from_millis(50)).await,
            Err(_) => break,
        }
    }

    if !child_exited {
        let _ = child.kill();
        let _ = child.wait();
    }

    let _ = stdout_reader.join();

    match tui_result {
        Ok(()) => (0, "gateway stopped".to_string()),
        Err(err) => (2, err),
    }
}

async fn run_gateway_core() -> (i32, String) {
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

    let pairing_path = PathBuf::from(&config.telegram.pairing_store_path);
    let allowlist_users = config.telegram.allow_from.clone();
    let dm_policy_value = config.telegram.dm_policy.clone();

    let profile_dir = match profile_dir_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };
    let profile_system_prompt = match load_profile_system_prompt(&profile_dir) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    let model = config.codex.model.clone();
    let provider = "openai-codex".to_string();
    let enabled_tools = config.codex.allowed_tools.clone();
    let initial_session = match create_gateway_session(
        &provider,
        &model,
        &profile_system_prompt,
        &enabled_tools,
    )
    .await
    {
        Ok(session) => session,
        Err(err) => return (2, err),
    };

    let (log_tx, log_rx) = mpsc::channel::<String>();
    let log_writer = thread::spawn(move || {
        let mut stdout = io::stdout();
        for line in log_rx {
            let _ = writeln!(stdout, "{line}");
            let _ = stdout.flush();
        }
    });

    let (control_tx, mut control_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
    let stdin_reader = thread::spawn(move || {
        let stdin = io::stdin();
        for line in stdin.lock().lines() {
            match line {
                Ok(command) => {
                    if control_tx.send(command).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
        let _ = shutdown_tx.send(());
    });

    let session_state = Arc::new(tokio::sync::Mutex::new(GatewaySessionState::new(
        model.clone(),
        enabled_tools.clone(),
        initial_session,
    )));
    let session_for_bot = Arc::clone(&session_state);
    let session_for_control = Arc::clone(&session_state);
    let bot = Bot::new(secrets.telegram.bot_token);
    let _ = log_tx.send(format!(
        "gateway started (provider: {provider}, model: {model})"
    ));
    let _ = log_tx.send("session mode: eager init".to_string());

    let control_logs = log_tx.clone();
    let control_pairing_path = pairing_path.clone();
    let profile_prompt_for_control = profile_system_prompt.clone();
    let control_task = tokio::spawn(async move {
        while let Some(command) = control_rx.recv().await {
            match parse_gateway_control_command(&command) {
                Some(GatewayControlCommand::PairingList) => match load_pairing_file(&control_pairing_path)
                {
                    Ok(payload) => {
                        let _ = control_logs.send(format!(
                            "pairing pending:\n{}",
                            format_pairing_pending_lines(&payload)
                        ));
                    }
                    Err(err) => {
                        let _ = control_logs.send(format!("failed to load pairing requests: {err}"));
                    }
                },
                Some(GatewayControlCommand::PairingApprove(code)) => {
                    let (_, message) = run_pairing_approve(&code);
                    let _ = control_logs.send(message);
                }
                Some(GatewayControlCommand::ModelSet(next_model)) => {
                    let mut guard = session_for_control.lock().await;
                    if let Some(active) = guard.session.as_mut() {
                        let _ = active.shutdown();
                    }
                    match create_gateway_session(
                        "openai-codex",
                        &next_model,
                        &profile_prompt_for_control,
                        &guard.enabled_tools,
                    )
                    .await
                    {
                        Ok(new_session) => {
                            guard.session = Some(new_session);
                            guard.model = next_model.clone();
                            let _ = control_logs.send(format!("model switched to {next_model}"));
                        }
                        Err(err) => {
                            guard.session = None;
                            let _ = control_logs.send(format!("model switch failed: {err}"));
                        }
                    }
                }
                None => {
                    let _ = control_logs.send(format!(
                        "unknown command: {command} (use: pairing list | pairing approve <code> | model set <name>)"
                    ));
                }
            }
        }
    });

    let bot_logs = log_tx.clone();
    let dm_policy = dm_policy_value;
    let pairing_path_for_bot = pairing_path.clone();
    let mut bot_task = tokio::spawn(async move {
        teloxide::repl(bot, move |bot: Bot, msg: Message| {
            let tx = bot_logs.clone();
            let allowlist = allowlist_users.clone();
            let session = Arc::clone(&session_for_bot);
            let dm_policy = dm_policy.clone();
            let pairing_path = pairing_path_for_bot.clone();
            async move {
                let Some(text) = msg.text() else {
                    let _ = tx.send("ignored non-text message".to_string());
                    return respond(());
                };

                let from_id = msg
                    .from
                    .as_ref()
                    .map(|user| user.id.0.to_string())
                    .unwrap_or_else(|| "unknown".to_string());

                let sender_id = match from_id.parse::<i64>() {
                    Ok(value) => value,
                    Err(_) => {
                        let _ = tx.send("blocked message from unknown sender".to_string());
                        return respond(());
                    }
                };

                let sender_allowed = if dm_policy.trim() == "pairing" {
                    match load_pairing_file(&pairing_path) {
                        Ok(payload) => payload.telegram.approved_ids.contains(&sender_id),
                        Err(err) => {
                            let _ = tx.send(format!("pairing store error: {err}"));
                            return respond(());
                        }
                    }
                } else {
                    allowlist.iter().any(|id| id == &from_id)
                };

                if !sender_allowed && dm_policy.trim() == "pairing" {
                    let code = match get_or_create_pending_pairing_code(
                        &pairing_path,
                        sender_id,
                        &msg.chat.id.to_string(),
                    ) {
                        Ok(value) => value,
                        Err(err) => {
                            let _ = tx.send(format!("pairing store error: {err}"));
                            return respond(());
                        }
                    };
                    let notice = format!(
                        "best-claw: 아직 승인되지 않았어요.\n\nYour Telegram user id: {sender_id}\nPairing code: {code}\n\n관리자에게 아래 명령으로 승인 요청하세요:\nbest-claw pairing approve {code}"
                    );
                    let _ = bot.send_message(msg.chat.id, notice).await;
                    let _ = tx.send(format!("pairing requested from {from_id} with code {code}"));
                    return respond(());
                }

                if !sender_allowed && !allowlist.is_empty() {
                    let _ = tx.send(format!("blocked message from {from_id}"));
                    return respond(());
                }

                if let Some(control_command) = parse_gateway_control_command(text) {
                    let reply = match control_command {
                        GatewayControlCommand::PairingList => match load_pairing_file(&pairing_path) {
                            Ok(payload) => format_pairing_pending_lines(&payload),
                            Err(err) => format!("failed to load pairing requests: {err}"),
                        },
                        GatewayControlCommand::PairingApprove(code) => {
                            let (_, message) = run_pairing_approve(&code);
                            message
                        }
                        GatewayControlCommand::ModelSet(_) => {
                            "model switch is available in gateway tui (`:model set <name>`)."
                                .to_string()
                        }
                    };
                    let _ = bot.send_message(msg.chat.id, reply).await;
                    return respond(());
                }

                let _ = tx.send(format!("incoming from {from_id}: {text}"));

                let turn_input =
                    compose_turn_input(sender_id, &msg.chat.id.to_string(), &dm_policy, text);
                let typing_task = tokio::spawn(run_typing_loop(bot.clone(), msg.chat.id));
                let reply = {
                    let mut guard = session.lock().await;

                    let Some(active_session) = guard.session.as_mut() else {
                        let _ = tx.send("model session unavailable".to_string());
                        typing_task.abort();
                        return respond(());
                    };

                    match active_session.prompt(&turn_input, |_| {}).await {
                        Ok(pi::sdk::SessionPromptResult::InProcess(message)) => {
                            extract_assistant_text(&message)
                        }
                        Ok(pi::sdk::SessionPromptResult::RpcEvents(_)) => {
                            "unexpected rpc transport result".to_string()
                        }
                        Err(err) => {
                            let _ = tx.send(format!("model error: {err}"));
                            "model request failed".to_string()
                        }
                    }
                };
                typing_task.abort();

                let _ = tx.send(format!("reply to {from_id}: {}", reply.replace('\n', " ")));
                if let Err(err) = bot.send_message(msg.chat.id, reply).await {
                    let _ = tx.send(format!("send failed: {err}"));
                }
                respond(())
            }
        })
        .await;
    });

    tokio::select! {
        _ = shutdown_rx.recv() => {}
        _ = &mut bot_task => {}
    }

    bot_task.abort();
    control_task.abort();
    if let Ok(mut guard) = session_state.try_lock() {
        if let Some(active) = guard.session.as_mut() {
            let _ = active.shutdown();
        }
        guard.session = None;
    }

    drop(log_tx);
    let _ = stdin_reader.join();
    let _ = log_writer.join();

    (0, "gateway stopped".to_string())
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

#[cfg(test)]
mod tests {
    use super::{
        AppCommand, compose_profile_system_prompt, compose_turn_input, format_oauth_start_message,
        parse_command,
    };

    #[test]
    fn defaults_to_tui_without_subcommand() {
        let args = vec!["best-claw".to_string()];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::Tui);
    }

    #[test]
    fn parses_pairing_approve() {
        let args = vec![
            "best-claw".to_string(),
            "pairing".to_string(),
            "approve".to_string(),
            "ABCD1234".to_string(),
        ];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::PairingApprove("ABCD1234".to_string()));
    }

    #[test]
    fn parses_onboard() {
        let args = vec!["best-claw".to_string(), "onboard".to_string()];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::Onboard);
    }

    #[test]
    fn parses_gateway() {
        let args = vec!["best-claw".to_string(), "gateway".to_string()];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::Gateway);
    }

    #[test]
    fn parses_gateway_core() {
        let args = vec!["best-claw".to_string(), "gateway-core".to_string()];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::GatewayCore);
    }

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

    #[test]
    fn compose_profile_prompt_uses_fixed_order() {
        let rendered = compose_profile_system_prompt("A", "S", "U", "I");
        assert_eq!(
            rendered,
            "# Profile Context\n\n## AGENTS\nA\n\n## SOUL\nS\n\n## USER\nU\n\n## IDENTITY\nI"
        );
    }

    #[test]
    fn compose_turn_input_includes_dynamic_context() {
        let rendered = compose_turn_input(42, "chat-1", "pairing", "hello");
        assert!(rendered.contains("sender_id=42"));
        assert!(rendered.contains("chat_id=chat-1"));
        assert!(rendered.contains("dm_policy=pairing"));
        assert!(rendered.ends_with("[message]\nhello"));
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
