use std::{
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
    thread,
};

use async_trait::async_trait;
use teloxide::Bot;

use crate::{
    core::{pairing::format_pairing_pending_lines, session::SessionStore},
    extensions::skill_tools::SkillToolRegistry,
    kernel::{
        ChannelPort, DriverConfig, MemoryStorePort, ModelConfigPort, PairingControlPort,
        SecurityPolicyPort, SystemPromptPort, TelegramChannelPort, TelegramSecurityPolicy,
        ToolRegistryPort,
        conversation::{ConversationKernel, StaticSystemPrompt},
        create_driver,
    },
    runtime::gateway_context::GatewayRuntimeContext,
};

use super::{
    bootstrap::prepare_gateway_bootstrap,
    deps::{
        GatewayConfigFile, GatewaySecretsFile, create_gateway_pairing_store,
        default_gateway_config_path, default_gateway_secrets_path, load_gateway_pairing_file,
        read_gateway_startup_files as read_gateway_startup_files_from_deps,
        run_gateway_pairing_approve,
    },
};

use super::harness::GatewayCoreExecutor;

#[derive(Clone)]
pub(super) struct SharedModelConfig {
    value: Arc<std::sync::RwLock<String>>,
}

impl SharedModelConfig {
    pub(super) fn new(initial: String) -> Self {
        Self {
            value: Arc::new(std::sync::RwLock::new(initial)),
        }
    }
}

impl ModelConfigPort for SharedModelConfig {
    fn current_model(&self) -> String {
        self.value.read().expect("model config read lock").clone()
    }

    fn update_model(&self, next_model: String) {
        *self.value.write().expect("model config write lock") = next_model;
    }
}

pub(super) struct FilePairingControl {
    pairing_path: PathBuf,
}

impl FilePairingControl {
    pub(super) fn new(pairing_path: PathBuf) -> Self {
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
        let (_, message) = run_gateway_pairing_approve(&self.pairing_path, code);
        Ok(message)
    }
}

pub(super) fn read_gateway_startup_files(
    config_path: &Path,
    secrets_path: &Path,
) -> Result<(GatewayConfigFile, GatewaySecretsFile), String> {
    read_gateway_startup_files_from_deps(config_path, secrets_path)
}

pub(super) type GatewayExit = (i32, String);

pub(super) struct RuntimeComponents {
    pub log_tx: mpsc::Sender<String>,
    pub log_writer: thread::JoinHandle<()>,
    pub stdin_reader: thread::JoinHandle<()>,
    pub control_rx: tokio::sync::mpsc::Receiver<String>,
    pub shutdown_rx: tokio::sync::mpsc::Receiver<()>,
    pub runtime: GatewayRuntimeContext,
    pub kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    pub bot: Bot,
    pub provider_name: String,
    pub model: String,
    pub channel_name: String,
}

pub(super) struct RuntimeBuilder<'a> {
    executor: &'a dyn GatewayCoreExecutor,
}

impl<'a> RuntimeBuilder<'a> {
    pub(super) fn new(executor: &'a dyn GatewayCoreExecutor) -> Self {
        Self { executor }
    }

    pub(super) fn build(
        self,
        sessions: Arc<dyn SessionStore>,
    ) -> Result<RuntimeComponents, GatewayExit> {
        let config_path = default_gateway_config_path().map_err(|err| (2, err))?;
        let secrets_path = default_gateway_secrets_path().map_err(|err| (2, err))?;

        let (config, secrets) =
            read_gateway_startup_files(&config_path, &secrets_path).map_err(|err| (2, err))?;

        self.build_from_config(config, secrets, sessions)
    }

    fn build_from_config(
        self,
        config: GatewayConfigFile,
        secrets: GatewaySecretsFile,
        sessions: Arc<dyn SessionStore>,
    ) -> Result<RuntimeComponents, GatewayExit> {
        let (log_tx, log_rx) = mpsc::channel::<String>();
        let log_writer = self.executor.spawn_log_writer(log_rx);

        let bootstrap =
            prepare_gateway_bootstrap(&config, &secrets, &log_tx).map_err(|err| (2, err))?;

        let http_client = reqwest::Client::new();

        let mut driver_config =
            DriverConfig::new(bootstrap.provider_name.clone()).with_client(http_client.clone());
        if let Some(token) = bootstrap.oauth_access_token {
            driver_config = driver_config
                .with_api_key(token)
                .with_base_url("https://chatgpt.com/backend-api/codex/responses");
        }
        let driver = create_driver(&driver_config).map_err(|err| (2, err.to_string()))?;

        let (control_tx, control_rx) = tokio::sync::mpsc::channel::<String>(64);
        let (shutdown_tx, shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);
        let stdin_reader = self.executor.spawn_stdin_reader(control_tx, shutdown_tx);

        let pairing_store = if bootstrap.dm_policy.trim() == "pairing" {
            Some(create_gateway_pairing_store(bootstrap.pairing_path.clone()))
        } else {
            None
        };
        let security_policy = TelegramSecurityPolicy::new(
            bootstrap.dm_policy.clone(),
            bootstrap.allowlist_users.clone(),
            pairing_store,
        );

        let prompt_plugin: Arc<dyn SystemPromptPort> =
            Arc::new(StaticSystemPrompt::new(bootstrap.profile_system_prompt));
        let policy_plugin: Arc<dyn SecurityPolicyPort> = Arc::new(security_policy);
        let tools_plugin: Arc<dyn ToolRegistryPort> =
            Arc::new(SkillToolRegistry::from_skills(&bootstrap.discovered_skills));

        let model_config: Arc<dyn ModelConfigPort> =
            Arc::new(SharedModelConfig::new(bootstrap.model.clone()));
        let pairing_control: Arc<dyn PairingControlPort> =
            Arc::new(FilePairingControl::new(bootstrap.pairing_path));
        let memory_store: Option<Arc<dyn MemoryStorePort>> = bootstrap
            .memory_store
            .map(|store| Arc::new(store) as Arc<dyn MemoryStorePort>);

        let runtime = GatewayRuntimeContext {
            model_config: Arc::clone(&model_config),
            pairing_control: Arc::clone(&pairing_control),
            dm_policy: bootstrap.dm_policy.clone(),
            sessions: Arc::clone(&sessions),
        };
        let kernel_state = Arc::new(tokio::sync::Mutex::new(ConversationKernel {
            driver,
            prompt: prompt_plugin,
            security_policy: policy_plugin,
            tool_registry: tools_plugin,
            memory_store,
            model_config,
            pairing_control,
            sessions,
            dm_policy: bootstrap.dm_policy,
        }));
        let bot = Bot::new(bootstrap.telegram_bot_token);
        let channel_name = TelegramChannelPort::new().channel_name().to_string();

        Ok(RuntimeComponents {
            log_tx,
            log_writer,
            stdin_reader,
            control_rx,
            shutdown_rx,
            runtime,
            kernel_state,
            bot,
            provider_name: bootstrap.provider_name,
            model: bootstrap.model,
            channel_name,
        })
    }
}
