use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{Arc, mpsc},
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use teloxide::{
    prelude::*,
    respond,
    types::{ChatAction, Message as TgMessage, ParseMode},
};
use tokio::{runtime::Handle, task::block_in_place};

use crate::{
    domain::{
        GatewayControlCommand, compose_profile_system_prompt, compose_turn_input,
        format_pairing_pending_lines, parse_gateway_control_command,
    },
    kernel::{
        ChannelPort, CompletionRequest, DriverConfig, LlmDriver, Message as LlmMessage,
        PairingStorePort, SecurityPolicyPort, SystemPromptPort, TelegramChannelPort,
        TelegramSecurityPolicy, ToolRegistryPort, ToolSpec, ToolsPayload, create_driver,
    },
    tui::run_gateway_tui,
};

use super::{
    config_files::{
        ConfigFile, SecretsFile, default_config_path, default_secrets_path, profile_dir_path,
        read_toml_file,
    },
    memory::{
        CompactConfig, SqliteMemoryStore, build_turn_text_with_history, estimate_tokens,
        keep_recent_tokens_for_window, resolve_context_window,
    },
    oauth::{resolve_oauth_access_token, run_auth_login_for_tui},
    pairing_store::{FilePairingStore, load_pairing_file},
    run_pairing_approve,
    skills::load_profile_skills,
};

async fn run_typing_loop(bot: Bot, chat_id: ChatId) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(6));
    loop {
        interval.tick().await;
        let _ = bot.send_chat_action(chat_id, ChatAction::Typing).await;
    }
}

fn now_epoch_secs() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(_) => 0,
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

fn escape_html(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn render_telegram_html(text: &str) -> String {
    let escaped = escape_html(text);
    let chars: Vec<char> = escaped.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let mut strong = false;
    while i < chars.len() {
        if i + 1 < chars.len() && chars[i] == '*' && chars[i + 1] == '*' {
            if strong {
                out.push_str("</b>");
            } else {
                out.push_str("<b>");
            }
            strong = !strong;
            i += 2;
            continue;
        }
        out.push(chars[i]);
        i += 1;
    }
    if strong {
        out.push_str("</b>");
    }
    out
}

fn format_gateway_started_log(provider_name: &str, model: &str, channel_name: &str) -> String {
    format!("gateway started (provider: {provider_name}, model: {model}, channel: {channel_name})")
}

fn format_unknown_control_command(command: &str) -> String {
    format!(
        "unknown command: {command} (use: pairing list | pairing approve <code> | model set <name> | auth | status)"
    )
}

fn format_gateway_core_spawn_error(err: &io::Error) -> String {
    format!("failed to start gateway core: {err}")
}

fn spawn_gateway_core_process(exe_path: &Path) -> Result<Child, String> {
    Command::new(exe_path)
        .arg("gateway-core")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .map_err(|err| format_gateway_core_spawn_error(&err))
}

fn read_gateway_startup_files(
    config_path: &Path,
    secrets_path: &Path,
) -> Result<(ConfigFile, SecretsFile), String> {
    let config: ConfigFile = read_toml_file(config_path)?;
    let secrets: SecretsFile = read_toml_file(secrets_path)?;
    Ok((config, secrets))
}

fn validate_telegram_bot_token(token: &str) -> Result<(), String> {
    if token.trim().is_empty() {
        return Err("telegram bot token is empty in secrets.toml".to_string());
    }
    Ok(())
}

fn build_gateway_completion_request(
    model: &str,
    system_prompt: &str,
    sender_id: i64,
    chat_id: &str,
    dm_policy: &str,
    text_with_history: &str,
) -> (CompletionRequest, String) {
    let turn_input = compose_turn_input(sender_id, chat_id, dm_policy, text_with_history);
    let request = CompletionRequest {
        model: model.to_string(),
        messages: vec![
            LlmMessage::system(system_prompt.to_string()),
            LlmMessage::user(turn_input.clone()),
        ],
        max_tokens: Some(4096),
        temperature: Some(0.7),
        stream: false,
    };
    (request, turn_input)
}

struct ConversationTurn {
    sender_id: i64,
    sender_text_id: String,
    chat_id: String,
    text: String,
    now_epoch_secs: i64,
}

struct ConversationTurnResult {
    blocked: bool,
    user_notice: Option<String>,
    reply: Option<String>,
    logs: Vec<String>,
    compaction_notice: Option<String>,
}

struct StaticSystemPrompt {
    content: String,
}

impl StaticSystemPrompt {
    fn new(content: String) -> Self {
        Self { content }
    }
}

impl SystemPromptPort for StaticSystemPrompt {
    fn system_prompt(&self) -> &str {
        &self.content
    }
}

struct SkillToolRegistry {
    tools: Vec<ToolSpec>,
}

impl SkillToolRegistry {
    fn from_skills(skills: &[super::skills::SkillDescriptor]) -> Self {
        let tools = skills
            .iter()
            .map(|skill| {
                ToolSpec::new(
                    format!("skill_{}", skill.name.replace('-', "_")),
                    format!(
                        "Run skill {} (version {}, source {}).",
                        skill.name, skill.version, skill.source
                    ),
                    serde_json::json!({
                        "type": "object",
                        "properties": {
                            "input": {
                                "type": "string",
                                "description": format!("Input for skill {}", skill.name)
                            }
                        },
                        "required": ["input"]
                    }),
                )
            })
            .collect();
        Self { tools }
    }
}

impl ToolRegistryPort for SkillToolRegistry {
    fn tools_for_message(
        &self,
        _sender_id: i64,
        _sender_text_id: &str,
        _chat_id: &str,
        _text: &str,
    ) -> ToolsPayload {
        ToolsPayload::new(self.tools.clone())
    }
}

struct ConversationKernel {
    driver: Arc<dyn LlmDriver>,
    model: String,
    prompt: Arc<dyn SystemPromptPort>,
    security_policy: Arc<dyn SecurityPolicyPort>,
    tool_registry: Arc<dyn ToolRegistryPort>,
    memory_store: Option<SqliteMemoryStore>,
    pairing_path: PathBuf,
    dm_policy: String,
}

impl ConversationKernel {
    async fn handle_turn(&mut self, turn: ConversationTurn) -> ConversationTurnResult {
        let decision = self.security_policy.evaluate_sender(
            turn.sender_id,
            &turn.sender_text_id,
            &turn.chat_id,
        );

        match decision {
            Ok(access) => {
                if !access.allowed {
                    let mut logs = Vec::new();
                    if let Some(event_log) = access.event_log {
                        logs.push(event_log);
                    }
                    return ConversationTurnResult {
                        blocked: true,
                        user_notice: access.user_notice,
                        reply: None,
                        logs,
                        compaction_notice: None,
                    };
                }
            }
            Err(err) => {
                return ConversationTurnResult {
                    blocked: true,
                    user_notice: None,
                    reply: None,
                    logs: vec![format!("security policy error: {err}")],
                    compaction_notice: None,
                };
            }
        }

        if let Some(control_command) = parse_gateway_control_command(&turn.text) {
            let reply = match control_command {
                GatewayControlCommand::PairingList => match load_pairing_file(&self.pairing_path) {
                    Ok(payload) => format_pairing_pending_lines(&payload),
                    Err(err) => format!("failed to load pairing requests: {err}"),
                },
                GatewayControlCommand::PairingApprove(code) => {
                    let (_, message) = run_pairing_approve(&code);
                    message
                }
                GatewayControlCommand::ModelSet(_) => {
                    "model switch is available in gateway tui (`:model set <name>`).".to_string()
                }
                GatewayControlCommand::AuthLogin => {
                    let (code, lines) = run_auth_login_for_tui().await;
                    if code == 0 {
                        "oauth login succeeded".to_string()
                    } else {
                        lines
                            .last()
                            .cloned()
                            .unwrap_or_else(|| "oauth login failed".to_string())
                    }
                }
                GatewayControlCommand::Status => {
                    let context_window = resolve_context_window(&self.model);
                    let thread_id = format!("tg:chat:{}", turn.chat_id);
                    match &self.memory_store {
                        Some(store) => match store.thread_status(&thread_id, context_window) {
                            Ok(snapshot) => format!(
                                "status\nthread={}\ninput_tokens={}\noutput_tokens={}\ntotal_tokens={}\ncontext_window={}\npressure={} ({:.1}%)\ncompactions={}",
                                thread_id,
                                snapshot.input_tokens,
                                snapshot.output_tokens,
                                snapshot.total_tokens,
                                snapshot.context_window,
                                snapshot.pressure_label,
                                snapshot.pressure_percent,
                                snapshot.compaction_count,
                            ),
                            Err(err) => format!("status unavailable: {err}"),
                        },
                        None => "memory is disabled".to_string(),
                    }
                }
            };

            return ConversationTurnResult {
                blocked: false,
                user_notice: None,
                reply: Some(reply),
                logs: Vec::new(),
                compaction_notice: None,
            };
        }

        let mut logs = vec![format!(
            "incoming from {}: {}",
            turn.sender_text_id, turn.text
        )];
        logs.push("model request started".to_string());
        let prompt_started = std::time::Instant::now();

        let thread_id = if let Some(store) = &self.memory_store {
            match store.get_or_create_thread(
                &turn.sender_text_id,
                "telegram",
                &turn.chat_id,
                turn.now_epoch_secs,
            ) {
                Ok(thread) => Some(thread.thread_id),
                Err(err) => {
                    logs.push(format!("memory disabled for this turn: {err}"));
                    None
                }
            }
        } else {
            None
        };

        let context_window = resolve_context_window(&self.model);
        let keep_recent = keep_recent_tokens_for_window(context_window);

        let history_slice = if let (Some(store), Some(tid)) = (&self.memory_store, &thread_id) {
            store.load_history_slice(tid, keep_recent).ok()
        } else {
            None
        };

        let text_with_history = build_turn_text_with_history(
            history_slice.as_ref(),
            &turn.text,
            self.prompt.system_prompt(),
            context_window,
        );

        let (request, turn_input) = build_gateway_completion_request(
            &self.model,
            self.prompt.system_prompt(),
            turn.sender_id,
            &turn.chat_id,
            &self.dm_policy,
            &text_with_history,
        );

        if let (Some(store), Some(tid)) = (&self.memory_store, &thread_id) {
            let _ = store.insert_message(tid, "user", &turn.text, false, None, turn.now_epoch_secs);
        }

        let tools_payload = self.tool_registry.tools_for_message(
            turn.sender_id,
            &turn.sender_text_id,
            &turn.chat_id,
            &turn.text,
        );
        let tools_opt = if tools_payload.is_empty() {
            None
        } else {
            Some(&tools_payload)
        };

        let (reply, prompt_tokens, completion_tokens) =
            match self.driver.complete(&request, tools_opt).await {
                Ok(response) => (
                    response.text().to_string(),
                    response.usage.prompt_tokens,
                    response.usage.completion_tokens,
                ),
                Err(err) => {
                    logs.push(err.to_string());
                    ("model request failed".to_string(), 0, 0)
                }
            };

        let mut compaction_notice = None;
        if let (Some(store), Some(tid)) = (&self.memory_store, &thread_id) {
            let _ = store.insert_message(tid, "assistant", &reply, false, None, now_epoch_secs());
            let estimated_input = estimate_tokens(self.prompt.system_prompt())
                .saturating_add(estimate_tokens(&turn_input));
            let _ = store.update_usage(
                tid,
                estimated_input,
                prompt_tokens,
                completion_tokens,
                now_epoch_secs(),
            );
            let keep_recent = keep_recent_tokens_for_window(resolve_context_window(&self.model));
            let context_window = resolve_context_window(&self.model);
            let summarizer_driver = Arc::clone(&self.driver);
            let summarizer_model = self.model.clone();
            let compact_result = store.compact_thread_if_needed(
                tid,
                keep_recent,
                context_window,
                &CompactConfig::default(),
                move |source| {
                    block_in_place(|| {
                        let request = CompletionRequest {
                            model: summarizer_model.clone(),
                            messages: vec![
                                LlmMessage::system("You summarize older conversation history for compaction. Preserve user preferences, decisions, unresolved tasks, and critical facts in concise bullet points.".to_string()),
                                LlmMessage::user(source.to_string()),
                            ],
                            max_tokens: Some(1024),
                            temperature: Some(0.2),
                            stream: false,
                        };

                        match Handle::current().block_on(async {
                            summarizer_driver.complete(&request, None).await
                        }) {
                            Ok(response) => Ok(response.text().to_string()),
                            Err(err) => Err(format!("summarizer unavailable: {err}")),
                        }
                    })
                },
            );

            match compact_result {
                Ok(true) => {
                    logs.push(format!("compaction applied for thread {tid}"));
                }
                Ok(false) => {}
                Err(err) => {
                    logs.push(format!(
                        "compaction failed for thread {tid}: {err}; will retry next turn"
                    ));
                    compaction_notice = Some(
                        "memory compaction failed this turn. I will retry automatically on your next message."
                            .to_string(),
                    );
                }
            }
        }

        let prompt_elapsed_ms = prompt_started.elapsed().as_millis();
        logs.push(format!("model request finished in {prompt_elapsed_ms}ms"));
        logs.push(format!(
            "reply to {}: {}",
            turn.sender_text_id,
            reply.replace('\n', " ")
        ));

        ConversationTurnResult {
            blocked: false,
            user_notice: None,
            reply: Some(reply),
            logs,
            compaction_notice,
        }
    }
}

struct TelegramGatewayAdapter {
    bot: Bot,
    pairing_path: PathBuf,
    log_tx: mpsc::Sender<String>,
    control_rx: tokio::sync::mpsc::UnboundedReceiver<String>,
    shutdown_rx: tokio::sync::mpsc::UnboundedReceiver<()>,
}

impl TelegramGatewayAdapter {
    fn new(
        bot: Bot,
        pairing_path: PathBuf,
        log_tx: mpsc::Sender<String>,
        control_rx: tokio::sync::mpsc::UnboundedReceiver<String>,
        shutdown_rx: tokio::sync::mpsc::UnboundedReceiver<()>,
    ) -> Self {
        Self {
            bot,
            pairing_path,
            log_tx,
            control_rx,
            shutdown_rx,
        }
    }

    async fn run(self, kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>) {
        let TelegramGatewayAdapter {
            bot,
            pairing_path,
            log_tx,
            mut control_rx,
            mut shutdown_rx,
        } = self;

        let kernel_for_bot = Arc::clone(&kernel_state);
        let kernel_for_control = Arc::clone(&kernel_state);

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
                                let _ = control_logs
                                    .send(format!("failed to load pairing requests: {err}"));
                            }
                        }
                    }
                    Some(GatewayControlCommand::PairingApprove(code)) => {
                        let (_, message) = run_pairing_approve(&code);
                        let _ = control_logs.send(message);
                    }
                    Some(GatewayControlCommand::ModelSet(next_model)) => {
                        let mut guard = kernel_for_control.lock().await;
                        guard.model = next_model.clone();
                        let _ = control_logs.send(format!("model switched to {next_model}"));
                    }
                    Some(GatewayControlCommand::AuthLogin) => {
                        let (code, lines) = run_auth_login_for_tui().await;
                        for line in lines {
                            let _ = control_logs.send(line);
                        }
                        if code == 0 {
                            let _ = control_logs.send("oauth login succeeded".to_string());
                        }
                    }
                    Some(GatewayControlCommand::Status) => {
                        let _ = control_logs
                            .send("status is available via telegram /status command".to_string());
                    }
                    None => {
                        let _ = control_logs.send(format_unknown_control_command(&command));
                    }
                }
            }
        });

        let bot_logs = log_tx.clone();
        let mut bot_task = tokio::spawn(async move {
            teloxide::repl(bot, move |bot: Bot, msg: TgMessage| {
                let tx = bot_logs.clone();
                let kernel = Arc::clone(&kernel_for_bot);
                async move {
                    let Some(text) = msg.text() else {
                        let _ = tx.send("ignored non-text message".to_string());
                        return respond(());
                    };

                    let sender_text_id = msg
                        .from
                        .as_ref()
                        .map(|user| user.id.0.to_string())
                        .unwrap_or_else(|| "unknown".to_string());

                    let sender_id = match sender_text_id.parse::<i64>() {
                        Ok(value) => value,
                        Err(_) => {
                            let _ = tx.send("blocked message from unknown sender".to_string());
                            return respond(());
                        }
                    };

                    let typing_task = tokio::spawn(run_typing_loop(bot.clone(), msg.chat.id));
                    let turn = ConversationTurn {
                        sender_id,
                        sender_text_id: sender_text_id.clone(),
                        chat_id: msg.chat.id.to_string(),
                        text: text.to_string(),
                        now_epoch_secs: now_epoch_secs(),
                    };
                    let result = {
                        let mut guard = kernel.lock().await;
                        guard.handle_turn(turn).await
                    };
                    typing_task.abort();

                    for line in result.logs {
                        let _ = tx.send(line);
                    }

                    if result.blocked {
                        if let Some(notice) = result.user_notice {
                            let _ = bot.send_message(msg.chat.id, notice).await;
                        }
                        return respond(());
                    }

                    if let Some(notice) = result.compaction_notice {
                        let _ = bot
                            .send_message(msg.chat.id, render_telegram_html(&notice))
                            .parse_mode(ParseMode::Html)
                            .await;
                    }

                    if let Some(reply) = result.reply
                        && let Err(err) = bot
                            .send_message(msg.chat.id, render_telegram_html(&reply))
                            .parse_mode(ParseMode::Html)
                            .await
                    {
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
    }
}

pub(super) async fn run_gateway() -> (i32, String) {
    let exe_path = match std::env::current_exe() {
        Ok(path) => path,
        Err(err) => return (2, format!("failed to resolve current executable: {err}")),
    };

    let mut child = match spawn_gateway_core_process(&exe_path) {
        Ok(process) => process,
        Err(err) => return (2, err),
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

    let (config, secrets) = match read_gateway_startup_files(&config_path, &secrets_path) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    if let Err(err) = validate_telegram_bot_token(&secrets.telegram.bot_token) {
        return (2, err);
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

    let provider_name = config.codex.provider.clone();
    let model = config.codex.model.clone();
    let mut driver_config = DriverConfig::new(provider_name.clone());
    if let Ok(Some(token)) = resolve_oauth_access_token(&config, &secrets) {
        driver_config = driver_config
            .with_api_key(token)
            .with_base_url("https://chatgpt.com/backend-api/codex/responses");
    }
    let driver = match create_driver(&driver_config) {
        Ok(driver) => driver,
        Err(err) => return (2, err.to_string()),
    };

    let (log_tx, log_rx) = mpsc::channel::<String>();
    let log_writer = thread::spawn(move || {
        let mut stdout = io::stdout();
        for line in log_rx {
            let _ = writeln!(stdout, "{line}");
            let _ = stdout.flush();
        }
    });

    let (control_tx, control_rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    let (shutdown_tx, shutdown_rx) = tokio::sync::mpsc::unbounded_channel::<()>();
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

    let channel_name = TelegramChannelPort::new().channel_name().to_string();
    let pairing_store = if dm_policy_value.trim() == "pairing" {
        let path = PathBuf::from(&config.telegram.pairing_store_path);
        Some(Arc::new(FilePairingStore::new(path)) as Arc<dyn PairingStorePort>)
    } else {
        None
    };
    let security_policy = TelegramSecurityPolicy::new(
        dm_policy_value.clone(),
        allowlist_users.clone(),
        pairing_store,
    );
    let memory_store = match SqliteMemoryStore::open_default() {
        Ok(store) => {
            let _ = log_tx.send("memory sqlite initialized".to_string());

            match load_profile_skills(&profile_dir) {
                Ok(skills) => {
                    if let Err(err) = store.sync_skills_registry(&skills) {
                        let _ = log_tx.send(format!("skills registry sync warning: {err}"));
                    }
                    match store.enabled_skills() {
                        Ok(enabled) => {
                            if !enabled.is_empty() {
                                let names = enabled
                                    .iter()
                                    .map(|s| {
                                        let version = s
                                            .version
                                            .clone()
                                            .unwrap_or_else(|| "unknown".to_string());
                                        let source = s
                                            .source
                                            .clone()
                                            .unwrap_or_else(|| "unknown".to_string());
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
                }
                Err(err) => {
                    let _ = log_tx.send(format!("skills discovery warning: {err}"));
                }
            }

            Some(store)
        }
        Err(err) => {
            let _ = log_tx.send(format!("memory disabled: {err}"));
            None
        }
    };

    let prompt_plugin: Arc<dyn SystemPromptPort> =
        Arc::new(StaticSystemPrompt::new(profile_system_prompt));
    let policy_plugin: Arc<dyn SecurityPolicyPort> = Arc::new(security_policy);
    let tools_plugin: Arc<dyn ToolRegistryPort> = match load_profile_skills(&profile_dir) {
        Ok(skills) => Arc::new(SkillToolRegistry::from_skills(&skills)),
        Err(err) => {
            let _ = log_tx.send(format!("tool registry discovery warning: {err}"));
            Arc::new(SkillToolRegistry::from_skills(&[]))
        }
    };

    let kernel_state = Arc::new(tokio::sync::Mutex::new(ConversationKernel {
        driver,
        model: model.clone(),
        prompt: prompt_plugin,
        security_policy: policy_plugin,
        tool_registry: tools_plugin,
        memory_store,
        pairing_path: pairing_path.clone(),
        dm_policy: dm_policy_value.clone(),
    }));
    let bot = Bot::new(secrets.telegram.bot_token);
    let _ = log_tx.send(format_gateway_started_log(
        &provider_name,
        &model,
        &channel_name,
    ));

    let adapter = TelegramGatewayAdapter::new(
        bot,
        pairing_path.clone(),
        log_tx.clone(),
        control_rx,
        shutdown_rx,
    );
    adapter.run(kernel_state).await;

    drop(log_tx);
    let _ = stdin_reader.join();
    let _ = log_writer.join();

    (0, "gateway stopped".to_string())
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsString,
        fs, io,
        path::{Path, PathBuf},
        sync::{Mutex, OnceLock},
        time::{SystemTime, UNIX_EPOCH},
    };

    use super::*;
    use crate::kernel::Role;

    static ENV_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!("best-claw-{name}-{nanos}"))
    }

    struct TempHomeGuard {
        _lock: std::sync::MutexGuard<'static, ()>,
        home: PathBuf,
        previous: Option<OsString>,
    }

    impl TempHomeGuard {
        fn enter(name: &str) -> Self {
            let lock = ENV_LOCK
                .get_or_init(|| Mutex::new(()))
                .lock()
                .expect("lock HOME mutation");
            let home = unique_temp_path(name);
            fs::create_dir_all(&home).expect("create temp home");
            let previous: Option<OsString> = std::env::var_os("HOME");
            unsafe {
                std::env::set_var("HOME", &home);
            }
            Self {
                _lock: lock,
                home,
                previous,
            }
        }
    }

    impl Drop for TempHomeGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => unsafe {
                    std::env::set_var("HOME", value);
                },
                None => unsafe {
                    std::env::remove_var("HOME");
                },
            }
            let _ = fs::remove_dir_all(&self.home);
        }
    }

    fn write_gateway_config(path: &Path) {
        fs::write(
            path,
            "[http]\nbind_host = \"127.0.0.1\"\nbind_port = 8787\n\n[codex]\nprovider = \"openai\"\nmodel = \"gpt-4.1-mini\"\n\n[token_store]\npath = \"/tmp/oauth.token.enc\"\n\n[telegram]\nallow_from = []\ndm_policy = \"pairing\"\npairing_store_path = \"/tmp/telegram-pairing.toml\"\n",
        )
        .expect("write config");
    }

    fn write_gateway_secrets(path: &Path, bot_token: &str) {
        fs::write(
            path,
            format!(
                "[telegram]\nbot_token = \"{bot_token}\"\n\n[token_store]\nkey_base64 = \"ZmFrZS1rZXktYmFzZTY0\"\n"
            ),
        )
        .expect("write secrets");
    }

    #[test]
    fn escape_html_basic_escaping() {
        assert_eq!(escape_html("a&b<c>d"), "a&amp;b&lt;c&gt;d");
    }

    #[test]
    fn render_telegram_html_plain() {
        assert_eq!(render_telegram_html("hello"), "hello");
    }

    #[test]
    fn render_telegram_html_bold() {
        assert_eq!(render_telegram_html("**hello**"), "<b>hello</b>");
    }

    #[test]
    fn render_telegram_html_unclosed_bold() {
        assert_eq!(render_telegram_html("**hello"), "<b>hello</b>");
    }

    #[test]
    fn render_telegram_html_escaping_in_bold() {
        assert_eq!(render_telegram_html("**a&<b>**"), "<b>a&amp;&lt;b&gt;</b>");
    }

    #[test]
    fn render_telegram_html_multiple_bold_segments() {
        assert_eq!(
            render_telegram_html("hi **one** and **two**"),
            "hi <b>one</b> and <b>two</b>"
        );
    }

    #[test]
    fn render_telegram_html_single_asterisks_unchanged() {
        assert_eq!(render_telegram_html("*one*"), "*one*");
    }

    #[test]
    fn render_telegram_html_triple_asterisk_behavior() {
        assert_eq!(render_telegram_html("***x***"), "<b>*x</b>*");
    }

    #[test]
    fn read_profile_markdown_missing_file_returns_empty() {
        let path = unique_temp_path("missing-profile");
        assert_eq!(read_profile_markdown(&path).expect("ok"), "");
    }

    #[test]
    fn read_profile_markdown_existing_file_trimmed() {
        let path = unique_temp_path("profile-file");
        fs::write(&path, "  hello profile  \n").expect("write");
        let result = read_profile_markdown(&path).expect("ok");
        assert_eq!(result, "hello profile");
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn read_profile_markdown_directory_returns_error() {
        let dir = unique_temp_path("profile-dir-as-file");
        fs::create_dir_all(&dir).expect("mkdir");
        let err = read_profile_markdown(&dir).expect_err("dir should fail to read");
        assert!(err.contains("failed reading"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_profile_system_prompt_includes_all_sections() {
        let dir = unique_temp_path("profile-dir");
        fs::create_dir_all(&dir).expect("mkdir");
        fs::write(dir.join("AGENTS.md"), "agents section").expect("agents");
        fs::write(dir.join("SOUL.md"), "soul section").expect("soul");
        fs::write(dir.join("USER.md"), "user section").expect("user");
        fs::write(dir.join("IDENTITY.md"), "identity section").expect("identity");

        let loaded = load_profile_system_prompt(&dir).expect("load");
        let expected = compose_profile_system_prompt(
            "agents section",
            "soul section",
            "user section",
            "identity section",
        );
        assert_eq!(loaded, expected);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_profile_system_prompt_missing_files_uses_empty_sections() {
        let dir = unique_temp_path("profile-empty-dir");
        fs::create_dir_all(&dir).expect("mkdir");
        let loaded = load_profile_system_prompt(&dir).expect("load");
        let expected = compose_profile_system_prompt("", "", "", "");
        assert_eq!(loaded, expected);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn now_epoch_secs_is_non_negative_and_current() {
        let now = now_epoch_secs();
        let sys_now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_secs() as i64;
        assert!(now >= 0);
        assert!(now <= sys_now + 1);
    }

    #[test]
    fn format_gateway_started_log_preserves_output_shape() {
        assert_eq!(
            format_gateway_started_log("openai", "gpt-4.1-mini", "telegram"),
            "gateway started (provider: openai, model: gpt-4.1-mini, channel: telegram)"
        );
    }

    #[test]
    fn format_unknown_control_command_preserves_output_shape() {
        assert_eq!(
            format_unknown_control_command("wat"),
            "unknown command: wat (use: pairing list | pairing approve <code> | model set <name> | auth | status)"
        );
    }

    #[test]
    fn format_gateway_started_log_with_empty_fields() {
        assert_eq!(
            format_gateway_started_log("", "", ""),
            "gateway started (provider: , model: , channel: )"
        );
    }

    #[test]
    fn format_unknown_control_command_with_empty_command() {
        assert_eq!(
            format_unknown_control_command(""),
            "unknown command:  (use: pairing list | pairing approve <code> | model set <name> | auth | status)"
        );
    }

    #[test]
    fn format_gateway_core_spawn_error_preserves_shape() {
        let err = io::Error::new(io::ErrorKind::NotFound, "missing binary");
        assert_eq!(
            format_gateway_core_spawn_error(&err),
            "failed to start gateway core: missing binary"
        );
    }

    #[test]
    fn spawn_gateway_core_process_formats_spawn_error() {
        let missing = unique_temp_path("missing-gateway-core-exe");
        let err = spawn_gateway_core_process(&missing).expect_err("spawn should fail");
        assert!(err.starts_with("failed to start gateway core:"));
    }

    #[test]
    fn spawn_gateway_core_process_spawns_current_exe_with_piped_stdio() {
        let exe = std::env::current_exe().expect("current exe");
        let mut child = spawn_gateway_core_process(&exe).expect("spawn should succeed");
        assert!(child.stdout.is_some());
        assert!(child.stdin.is_some());

        let _ = child.kill();
        let _ = child.wait();
    }

    #[tokio::test]
    async fn run_gateway_smoke_returns_quickly_with_non_empty_message() {
        let result = tokio::time::timeout(Duration::from_secs(3), run_gateway()).await;
        let (code, message) = result.expect("run_gateway should not hang");
        assert!(code == 0 || code == 2);
        assert!(!message.trim().is_empty());
    }

    #[test]
    fn validate_telegram_bot_token_rejects_empty_and_whitespace() {
        assert_eq!(
            validate_telegram_bot_token("").expect_err("empty should fail"),
            "telegram bot token is empty in secrets.toml"
        );
        assert_eq!(
            validate_telegram_bot_token("   \n\t").expect_err("whitespace should fail"),
            "telegram bot token is empty in secrets.toml"
        );
    }

    #[test]
    fn validate_telegram_bot_token_accepts_non_empty() {
        assert!(validate_telegram_bot_token("abc123").is_ok());
    }

    #[test]
    fn read_gateway_startup_files_reads_config_and_secrets() {
        let root = unique_temp_path("gateway-startup-files-ok");
        fs::create_dir_all(&root).expect("mkdir");
        let config_path = root.join("config.toml");
        let secrets_path = root.join("secrets.toml");
        write_gateway_config(&config_path);
        write_gateway_secrets(&secrets_path, "bot-token");

        let (config, secrets) =
            read_gateway_startup_files(&config_path, &secrets_path).expect("read startup files");

        assert_eq!(config.codex.provider, "openai");
        assert_eq!(config.codex.model, "gpt-4.1-mini");
        assert_eq!(secrets.telegram.bot_token, "bot-token");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn read_gateway_startup_files_bubbles_config_error() {
        let root = unique_temp_path("gateway-startup-files-config-err");
        fs::create_dir_all(&root).expect("mkdir");
        let config_path = root.join("config.toml");
        let secrets_path = root.join("secrets.toml");
        fs::write(&config_path, "[telegram\ndm_policy = \"pairing\"\n").expect("invalid config");
        write_gateway_secrets(&secrets_path, "bot-token");

        let err = read_gateway_startup_files(&config_path, &secrets_path)
            .expect_err("invalid config should fail");

        assert!(err.contains("failed parsing"));
        assert!(err.contains("config.toml"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn read_gateway_startup_files_bubbles_secrets_error() {
        let root = unique_temp_path("gateway-startup-files-secrets-err");
        fs::create_dir_all(&root).expect("mkdir");
        let config_path = root.join("config.toml");
        let secrets_path = root.join("secrets.toml");
        write_gateway_config(&config_path);

        let err = read_gateway_startup_files(&config_path, &secrets_path)
            .expect_err("missing secrets should fail");

        assert!(err.contains("failed reading"));
        assert!(err.contains("secrets.toml"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn load_profile_system_prompt_with_mixed_present_and_missing_files() {
        let dir = unique_temp_path("profile-mixed-dir");
        fs::create_dir_all(&dir).expect("mkdir");
        fs::write(dir.join("AGENTS.md"), "  agents only  \n").expect("agents");
        fs::write(dir.join("IDENTITY.md"), "identity only").expect("identity");

        let loaded = load_profile_system_prompt(&dir).expect("load");
        let expected = compose_profile_system_prompt("agents only", "", "", "identity only");

        assert_eq!(loaded, expected);
        let _ = fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn run_gateway_core_fails_when_config_missing() {
        let _home = TempHomeGuard::enter("gateway-core-missing-config");
        let (code, message) = run_gateway_core().await;
        assert_eq!(code, 2);
        assert!(message.contains("failed reading"));
        assert!(message.contains("config.toml"));
    }

    #[tokio::test]
    async fn run_gateway_core_fails_when_config_invalid() {
        let home = TempHomeGuard::enter("gateway-core-invalid-config");
        let base = home.home.join(".best-claw");
        fs::create_dir_all(&base).expect("mkdir");
        fs::write(
            base.join("config.toml"),
            "[telegram\ndm_policy = \"pairing\"\n",
        )
        .expect("write invalid config");
        let (code, message) = run_gateway_core().await;
        assert_eq!(code, 2);
        assert!(message.contains("failed parsing"));
        assert!(message.contains("config.toml"));
    }

    #[tokio::test]
    async fn run_gateway_core_fails_when_secrets_missing() {
        let home = TempHomeGuard::enter("gateway-core-missing-secrets");
        let base = home.home.join(".best-claw");
        fs::create_dir_all(&base).expect("mkdir");
        write_gateway_config(&base.join("config.toml"));
        let (code, message) = run_gateway_core().await;
        assert_eq!(code, 2);
        assert!(message.contains("failed reading"));
        assert!(message.contains("secrets.toml"));
    }

    #[tokio::test]
    async fn run_gateway_core_fails_when_telegram_token_empty() {
        let home = TempHomeGuard::enter("gateway-core-empty-bot-token");
        let base = home.home.join(".best-claw");
        fs::create_dir_all(&base).expect("mkdir");
        write_gateway_config(&base.join("config.toml"));
        write_gateway_secrets(&base.join("secrets.toml"), "   ");
        let (code, message) = run_gateway_core().await;
        assert_eq!(code, 2);
        assert_eq!(message, "telegram bot token is empty in secrets.toml");
    }

    #[test]
    fn build_gateway_completion_request_preserves_shape_and_params() {
        let model = "test-model";
        let system_prompt = "system prompt";
        let sender_id = 42;
        let chat_id = "chat-1";
        let dm_policy = "pairing";
        let text_with_history = "message and history";

        let (request, turn_input) = build_gateway_completion_request(
            model,
            system_prompt,
            sender_id,
            chat_id,
            dm_policy,
            text_with_history,
        );

        let expected_turn_input =
            compose_turn_input(sender_id, chat_id, dm_policy, text_with_history);
        assert_eq!(turn_input, expected_turn_input);
        assert_eq!(request.model, model);
        assert_eq!(request.messages.len(), 2);
        assert!(matches!(request.messages[0].role, Role::System));
        assert!(matches!(request.messages[1].role, Role::User));
        assert_eq!(request.messages[0].text(), system_prompt);
        assert_eq!(request.messages[1].text(), expected_turn_input);
        assert_eq!(request.max_tokens, Some(4096));
        assert_eq!(request.temperature, Some(0.7));
        assert!(!request.stream);
    }
}
