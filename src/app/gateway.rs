use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, mpsc},
    thread,
    time::Duration,
};

use pi::resources::{LoadSkillsOptions, format_skills_for_prompt, load_skills};
use teloxide::{prelude::*, respond, types::ChatAction};

use crate::{
    domain::{
        GatewayControlCommand, compose_profile_system_prompt, format_pairing_pending_lines,
        parse_gateway_control_command,
    },
    kernel::{
        channel::TelegramChannelPort,
        ports::{ChannelPort, ChannelTurn, ProviderPort, SecurityPolicyPort},
        provider::PiSessionProvider,
        provider_registry::{ProviderBootstrap, ProviderRegistry},
        security::TelegramSecurityPolicy,
    },
    tui::run_gateway_tui,
};

use super::{
    config_files::{
        ConfigFile, SecretsFile, default_allowed_tools, default_config_path, default_secrets_path,
        profile_dir_path, read_toml_file,
    },
    pairing_store::load_pairing_file,
    run_pairing_approve,
};

async fn run_typing_loop(bot: Bot, chat_id: ChatId) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(6));
    loop {
        interval.tick().await;
        let _ = bot.send_chat_action(chat_id, ChatAction::Typing).await;
    }
}

fn read_profile_markdown(path: &Path) -> Result<String, String> {
    if !path.exists() {
        return Ok(String::new());
    }
    fs::read_to_string(path)
        .map(|content| content.trim().to_string())
        .map_err(|err| format!("failed reading {}: {err}", path.display()))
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


struct GatewayKernelState {
    provider: PiSessionProvider,
    channel: TelegramChannelPort,
    security_policy: TelegramSecurityPolicy,
}

impl GatewayKernelState {
    fn new(
        provider: PiSessionProvider,
        channel: TelegramChannelPort,
        security_policy: TelegramSecurityPolicy,
    ) -> Self {
        Self {
            provider,
            channel,
            security_policy,
        }
    }
}

pub(super) async fn run_gateway() -> (i32, String) {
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

    let tui_result =
        match tokio::task::spawn_blocking(move || run_gateway_tui(log_rx, control_tx)).await {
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

pub(super) async fn run_gateway_core() -> (i32, String) {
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
    let mut profile_system_prompt = match load_profile_system_prompt(&profile_dir) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    let workspace_dir = match std::env::current_dir() {
        Ok(path) => path,
        Err(err) => return (2, format!("failed to resolve workspace dir: {err}")),
    };
    let skills_result = load_skills(LoadSkillsOptions {
        cwd: workspace_dir.clone(),
        agent_dir: profile_dir
            .parent()
            .map_or_else(|| profile_dir.clone(), Path::to_path_buf),
        skill_paths: vec![workspace_dir.join(".agents/skills")],
        include_defaults: false,
    });
    let skills_prompt = format_skills_for_prompt(&skills_result.skills);
    if !skills_prompt.is_empty() {
        profile_system_prompt.push_str(&skills_prompt);
    }

    let model = config.codex.model.clone();
    let provider_name = "openai-codex".to_string();
    let enabled_tools = default_allowed_tools();
    let extension_paths = Vec::new();

    let provider_registry = ProviderRegistry::new();
    let provider = match provider_registry
        .create(ProviderBootstrap {
            provider_name: provider_name.clone(),
            model: model.clone(),
            system_prompt: profile_system_prompt.clone(),
            enabled_tools,
            extension_paths: extension_paths.clone(),
        })
        .await
    {
        Ok(provider) => provider,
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

    let channel = TelegramChannelPort::new();
    let security_policy = TelegramSecurityPolicy::new(
        dm_policy_value.clone(),
        allowlist_users.clone(),
        pairing_path.clone(),
    );
    let kernel_state = Arc::new(tokio::sync::Mutex::new(GatewayKernelState::new(
        provider,
        channel,
        security_policy,
    )));
    let kernel_for_bot = Arc::clone(&kernel_state);
    let kernel_for_control = Arc::clone(&kernel_state);
    let bot = Bot::new(secrets.telegram.bot_token);
    let _ = log_tx.send(format!(
        "gateway started (provider: {provider_name}, model: {model})"
    ));
    let _ = log_tx.send("session mode: eager init".to_string());

    let control_logs = log_tx.clone();
    let control_pairing_path = pairing_path.clone();
    let control_task = tokio::spawn(async move {
        while let Some(command) = control_rx.recv().await {
            match parse_gateway_control_command(&command) {
                Some(GatewayControlCommand::PairingList) => {
                    match load_pairing_file(&control_pairing_path) {
                        Ok(payload) => {
                            let _ = control_logs.send(format!(
                                "pairing pending:\n{}",
                                format_pairing_pending_lines(&payload)
                            ));
                        }
                        Err(err) => {
                            let _ =
                                control_logs.send(format!("failed to load pairing requests: {err}"));
                        }
                    }
                }
                Some(GatewayControlCommand::PairingApprove(code)) => {
                    let (_, message) = run_pairing_approve(&code);
                    let _ = control_logs.send(message);
                }
                Some(GatewayControlCommand::ModelSet(next_model)) => {
                    let mut guard = kernel_for_control.lock().await;
                    match guard.provider.switch_model(next_model.clone()).await {
                        Ok(()) => {
                            let _ = control_logs.send(format!("model switched to {next_model}"));
                        }
                        Err(err) => {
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
    let pairing_path_for_bot = pairing_path.clone();
    let mut bot_task = tokio::spawn(async move {
        teloxide::repl(bot, move |bot: Bot, msg: Message| {
            let tx = bot_logs.clone();
            let kernel = Arc::clone(&kernel_for_bot);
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

                let decision = {
                    let guard = kernel.lock().await;
                    guard
                        .security_policy
                        .evaluate_sender(sender_id, &from_id, &msg.chat.id.to_string())
                };

                match decision {
                    Ok(access) => {
                        if !access.allowed {
                            if let Some(notice) = access.user_notice {
                                let _ = bot.send_message(msg.chat.id, notice).await;
                            }
                            if let Some(event_log) = access.event_log {
                                let _ = tx.send(event_log);
                            }
                            return respond(());
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(format!("security policy error: {err}"));
                        return respond(());
                    }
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

                let typing_task = tokio::spawn(run_typing_loop(bot.clone(), msg.chat.id));
                let _ = tx.send("model request started".to_string());
                let prompt_started = std::time::Instant::now();
                let reply = {
                    let mut guard = kernel.lock().await;
                    let turn = ChannelTurn {
                        sender_id,
                        sender_text_id: from_id.clone(),
                        chat_id: msg.chat.id.to_string(),
                        text: text.to_string(),
                    };
                    let request = guard
                        .channel
                        .to_model_request(&turn, &guard.security_policy.dm_policy);
                    match guard.provider.complete(&request).await {
                        Ok(response) => response.text,
                        Err(err) => {
                            let _ = tx.send(err);
                            "model request failed".to_string()
                        }
                    }
                };
                let prompt_elapsed_ms = prompt_started.elapsed().as_millis();
                let _ = tx.send(format!("model request finished in {prompt_elapsed_ms}ms"));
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
    if let Ok(mut guard) = kernel_state.try_lock() {
        guard.provider.shutdown();
    }

    drop(log_tx);
    let _ = stdin_reader.join();
    let _ = log_writer.join();

    (0, "gateway stopped".to_string())
}
