use std::{
    fs,
    io::{self, BufRead},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
};

use async_trait::async_trait;
#[cfg(not(test))]
use std::io::Write;
use crate::{
    core::{
        pairing::format_pairing_pending_lines, profile::compose_profile_system_prompt,
    },
    extensions::telegram_gateway::parse_gateway_control_command,
    kernel::{

        ChannelPort, DriverConfig, GatewayRuntimeContext, ModelConfigPort, PairingControlPort,
        SecurityPolicyPort, SystemPromptPort, TelegramChannelPort,
        TelegramSecurityPolicy, ToolRegistryPort,
        conversation::{
            ConversationKernel, GatewayControlPort, SkillToolRegistry, StaticSystemPrompt,
            handle_basic_gateway_control,
        },
        create_driver,
    },
};

use super::{
    deps::{
        GatewayConfigFile, GatewaySecretsFile, create_gateway_pairing_store,
        default_gateway_config_path, default_gateway_secrets_path, gateway_profile_dir_path,
        load_gateway_pairing_file, load_gateway_skills, open_gateway_memory_store,
        read_gateway_startup_files as read_gateway_startup_files_from_deps,
        resolve_gateway_oauth_access_token, run_gateway_pairing_approve,
    },
    formatting::{format_gateway_started_log, format_unknown_control_command},
};

use teloxide::Bot;

#[derive(Clone)]
struct SharedModelConfig {
    value: Arc<std::sync::RwLock<String>>,
}

impl SharedModelConfig {
    fn new(initial: String) -> Self {
        Self {
            value: Arc::new(std::sync::RwLock::new(initial)),
        }
    }
}

impl ModelConfigPort for SharedModelConfig {
    fn current_model(&self) -> String {
        self.value
            .read()
            .expect("model config read lock")
            .clone()
    }

    fn update_model(&self, next_model: String) {
        *self.value.write().expect("model config write lock") = next_model;
    }
}

struct FilePairingControl {
    pairing_path: PathBuf,
}

impl FilePairingControl {
    fn new(pairing_path: PathBuf) -> Self {
        Self { pairing_path }
    }
}

#[async_trait]
impl PairingControlPort for FilePairingControl {
    async fn list_pending(&self) -> Result<String, String> {
        load_gateway_pairing_file(&self.pairing_path)
            .map(|payload| format_pairing_pending_lines(&payload))
            .map_err(|err| format!("failed to load pairing requests: {err}"))
    }

    async fn approve(&self, code: &str) -> Result<String, String> {
        Ok(run_gateway_pairing_approve(code))
    }
}

#[cfg(test)]
pub(super) fn now_epoch_secs() -> i64 {
    crate::kernel::conversation::now_epoch_secs()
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

pub(super) struct DefaultGatewayControlHandler {
    runtime: GatewayRuntimeContext,
}

impl DefaultGatewayControlHandler {
    fn new(runtime: GatewayRuntimeContext) -> Self {
        Self { runtime }
    }
}

#[async_trait]
impl GatewayControlPort for DefaultGatewayControlHandler {
    async fn handle_control_command(&self, command: &str) -> Vec<String> {
        match parse_gateway_control_command(command) {
            Some(parsed) => {
                if let Some(result) = handle_basic_gateway_control(&self.runtime, &parsed).await {
                    result.logs
                } else {
                    vec!["status is available via telegram /status command".to_string()]
                }
            }
            None => vec![format_unknown_control_command(command)],
        }
    }
}

pub(super) fn read_control_commands<R: BufRead>(
    reader: R,
    mut on_command: impl FnMut(String) -> bool,
) -> bool {
    for line in reader.lines() {
        match line {
            Ok(command) => {
                if !on_command(command) {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    true
}

#[async_trait]
pub(super) trait GatewayCoreExecutor: Send + Sync {
    fn spawn_log_writer(&self, log_rx: mpsc::Receiver<String>) -> thread::JoinHandle<()>;

    fn spawn_stdin_reader(
        &self,
        control_tx: tokio::sync::mpsc::Sender<String>,
        shutdown_tx: tokio::sync::mpsc::Sender<()>,
    ) -> thread::JoinHandle<()>;

    async fn run_telegram_adapter(
        &self,
        adapter: super::telegram_adapter::TelegramGatewayAdapter,
        kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    );
}

pub(super) struct DefaultGatewayCoreExecutor;

#[async_trait]
impl GatewayCoreExecutor for DefaultGatewayCoreExecutor {
    #[cfg(not(test))]
    fn spawn_log_writer(&self, log_rx: mpsc::Receiver<String>) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let mut stdout = io::stdout();
            for line in log_rx {
                let _ = writeln!(stdout, "{line}");
                let _ = stdout.flush();
            }
        })
    }

    #[cfg(test)]
    fn spawn_log_writer(&self, _log_rx: mpsc::Receiver<String>) -> thread::JoinHandle<()> {
        thread::spawn(|| {})
    }

    #[cfg(not(test))]
    fn spawn_stdin_reader(
        &self,
        control_tx: tokio::sync::mpsc::Sender<String>,
        shutdown_tx: tokio::sync::mpsc::Sender<()>,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let stdin = io::stdin();
            let _ = read_control_commands(stdin.lock(), |command| control_tx.blocking_send(command).is_ok());
            let _ = shutdown_tx.blocking_send(());
        })
    }

    #[cfg(test)]
    fn spawn_stdin_reader(
        &self,
        _control_tx: tokio::sync::mpsc::Sender<String>,
        _shutdown_tx: tokio::sync::mpsc::Sender<()>,
    ) -> thread::JoinHandle<()> {
        thread::spawn(|| {})
    }

    #[cfg(not(test))]
    async fn run_telegram_adapter(
        &self,
        adapter: super::telegram_adapter::TelegramGatewayAdapter,
        kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    ) {
        adapter.run(kernel_state).await;
    }

    #[cfg(test)]
    async fn run_telegram_adapter(
        &self,
        _adapter: super::telegram_adapter::TelegramGatewayAdapter,
        _kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    ) {
    }
}

pub(super) fn read_gateway_startup_files(
    config_path: &Path,
    secrets_path: &Path,
) -> Result<(GatewayConfigFile, GatewaySecretsFile), String> {
    read_gateway_startup_files_from_deps(config_path, secrets_path)
}

pub(super) fn validate_telegram_bot_token(token: &str) -> Result<(), String> {
    if token.trim().is_empty() {
        return Err("telegram bot token is empty in secrets.toml".to_string());
    }
    Ok(())
}

async fn run_control_loop(
    mut control_rx: tokio::sync::mpsc::Receiver<String>,
    control_handler: Arc<dyn GatewayControlPort>,
    log_tx: mpsc::Sender<String>,
) {
    while let Some(command) = control_rx.recv().await {
        let logs = control_handler.handle_control_command(&command).await;
        for line in logs {
            let _ = log_tx.send(line);
        }
    }
}

fn join_runtime_thread(handle: thread::JoinHandle<()>) -> bool {
    match handle.join() {
        Ok(()) => true,
        Err(_) => false,
    }
}

async fn await_control_task(handle: tokio::task::JoinHandle<()>) -> bool {
    match handle.await {
        Ok(()) => true,
        Err(_) => false,
    }
}

type GatewayExit = (i32, String);

struct RuntimeState {
    log_tx: mpsc::Sender<String>,
    log_writer: thread::JoinHandle<()>,
    stdin_reader: thread::JoinHandle<()>,
    control_rx: tokio::sync::mpsc::Receiver<String>,
    shutdown_rx: tokio::sync::mpsc::Receiver<()>,
    runtime: GatewayRuntimeContext,
    kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    bot: Bot,
    provider_name: String,
    model: String,
    channel_name: String,
}

impl RuntimeState {
    async fn run(self, executor: &dyn GatewayCoreExecutor) -> GatewayExit {
        let RuntimeState {
            log_tx,
            log_writer,
            stdin_reader,
            control_rx,
            shutdown_rx,
            runtime,
            kernel_state,
            bot,
            provider_name,
            model,
            channel_name,
        } = self;

        let _ = log_tx.send(format_gateway_started_log(
            &provider_name,
            &model,
            &channel_name,
        ));

        let control_handler: Arc<dyn GatewayControlPort> =
            Arc::new(DefaultGatewayControlHandler::new(runtime));
        let control_task = tokio::spawn(run_control_loop(control_rx, Arc::clone(&control_handler), log_tx.clone()));
        let adapter = super::telegram_adapter::TelegramGatewayAdapter::new(bot, log_tx.clone(), shutdown_rx);
        executor.run_telegram_adapter(adapter, kernel_state).await;
        control_task.abort();
        let _ = await_control_task(control_task).await;

        drop(log_tx);
        let _ = join_runtime_thread(stdin_reader);
        let _ = join_runtime_thread(log_writer);

        (0, "gateway stopped".to_string())
    }
}

struct RuntimeBuilder<'a> {
    executor: &'a dyn GatewayCoreExecutor,
}

impl<'a> RuntimeBuilder<'a> {
    fn new(executor: &'a dyn GatewayCoreExecutor) -> Self {
        Self { executor }
    }

    fn build(self) -> Result<RuntimeState, GatewayExit> {
        let config_path = default_gateway_config_path().map_err(|err| (2, err))?;
        let secrets_path = default_gateway_secrets_path().map_err(|err| (2, err))?;

        let (config, secrets) =
            read_gateway_startup_files(&config_path, &secrets_path).map_err(|err| (2, err))?;

        validate_telegram_bot_token(&secrets.telegram.bot_token).map_err(|err| (2, err))?;

        let profile_dir = gateway_profile_dir_path().map_err(|err| (2, err))?;
        let profile_system_prompt = load_profile_system_prompt(&profile_dir).map_err(|err| (2, err))?;

        let provider_name = config.codex.provider.clone();
        let model = config.codex.model.clone();
        let mut driver_config = DriverConfig::new(provider_name.clone());
        if let Ok(Some(token)) = resolve_gateway_oauth_access_token(&config, &secrets) {
            driver_config = driver_config
                .with_api_key(token)
                .with_base_url("https://chatgpt.com/backend-api/codex/responses");
        }
        let driver = create_driver(&driver_config).map_err(|err| (2, err.to_string()))?;

        let (log_tx, log_rx) = mpsc::channel::<String>();
        let log_writer = self.executor.spawn_log_writer(log_rx);

        let (control_tx, control_rx) = tokio::sync::mpsc::channel::<String>(64);
        let (shutdown_tx, shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);
        let stdin_reader = self.executor.spawn_stdin_reader(control_tx, shutdown_tx);

        let pairing_path = PathBuf::from(&config.telegram.pairing_store_path);
        let allowlist_users = config.telegram.allow_from.clone();
        let dm_policy_value = config.telegram.dm_policy.clone();
        let channel_name = TelegramChannelPort::new().channel_name().to_string();
        let pairing_store = if dm_policy_value.trim() == "pairing" {
            let path = PathBuf::from(&config.telegram.pairing_store_path);
            Some(create_gateway_pairing_store(path))
        } else {
            None
        };
        let security_policy = TelegramSecurityPolicy::new(
            dm_policy_value.clone(),
            allowlist_users.clone(),
            pairing_store,
        );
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
                                    format!("{}@{} ({}, enabled={})", s.skill_name, version, source, s.enabled)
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

        let prompt_plugin: Arc<dyn SystemPromptPort> =
            Arc::new(StaticSystemPrompt::new(profile_system_prompt));
        let policy_plugin: Arc<dyn SecurityPolicyPort> = Arc::new(security_policy);
        let tools_plugin: Arc<dyn ToolRegistryPort> = Arc::new(SkillToolRegistry::from_skills(&discovered_skills));

        let runtime = GatewayRuntimeContext {
            model_config: Arc::new(SharedModelConfig::new(model.clone())),
            pairing_control: Arc::new(FilePairingControl::new(pairing_path)),
            dm_policy: dm_policy_value,
        };
        let kernel_state = Arc::new(tokio::sync::Mutex::new(ConversationKernel {
            driver,
            prompt: prompt_plugin,
            security_policy: policy_plugin,
            tool_registry: tools_plugin,
            memory_store,
            runtime: runtime.clone(),
        }));
        let bot = Bot::new(secrets.telegram.bot_token);

        Ok(RuntimeState {
            log_tx,
            log_writer,
            stdin_reader,
            control_rx,
            shutdown_rx,
            runtime,
            kernel_state,
            bot,
            provider_name,
            model,
            channel_name,
        })
    }
}

pub(super) async fn run_gateway_core() -> GatewayExit {
    run_gateway_core_with_executor(&DefaultGatewayCoreExecutor).await
}

pub(super) async fn run_gateway_core_with_executor(executor: &dyn GatewayCoreExecutor) -> GatewayExit {
    let state = match RuntimeBuilder::new(executor).build() {
        Ok(state) => state,
        Err(exit) => return exit,
    };
    state.run(executor).await
}

#[cfg(test)]
mod tests;
