use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use chrono::{Local, Utc};

use crate::{
    core::{
        gateway_control::GatewayControlCommand, profile::compose_turn_input, session::SessionStore,
    },
    kernel::{
        CompletionRequest, LlmDriver, MemoryStorePort, Message as LlmMessage, ModelConfigPort,
        PairingControlPort, SecurityPolicyPort, SystemPromptPort, ToolRegistryPort,
    },
    runtime::oauth::run_auth_login_for_tui,
};

mod memory_pipeline;
pub(crate) mod pre_turn_pipeline;
mod prompt_pipeline;
mod tool_pipeline;
mod turn_pipeline;

pub(crate) fn build_gateway_completion_request(
    model: &str,
    static_system_prompt: &str,
    sender_id: i64,
    chat_id: &str,
    dm_policy: &str,
    text_with_history: &str,
) -> (CompletionRequest, String) {
    let turn_input = compose_turn_input(sender_id, chat_id, dm_policy, text_with_history);
    let request = CompletionRequest {
        model: model.to_string(),
        messages: vec![
            LlmMessage::system(static_system_prompt.to_string()),
            LlmMessage::system(compose_dynamic_time_system_prompt()),
            LlmMessage::user(turn_input.clone()),
        ],
        max_tokens: Some(4096),
        temperature: Some(0.7),
        stream: false,
    };
    (request, turn_input)
}

fn compose_dynamic_time_system_prompt() -> String {
    let utc = Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string();
    let local = Local::now();
    let timezone = local.format("%Z").to_string();
    let local_value = local.format("%Y-%m-%d %H:%M:%S %:z").to_string();
    format!("Current time: {utc} | Local ({timezone}): {local_value}")
}

pub(crate) struct ConversationTurn {
    pub sender_id: i64,
    pub sender_text_id: String,
    pub chat_id: String,
    pub text: String,
    pub now_epoch_secs: i64,
}

pub(crate) struct ConversationTurnResult {
    pub blocked: bool,
    pub user_notice: Option<String>,
    pub reply: Option<String>,
    pub logs: Vec<String>,
    pub compaction_notice: Option<String>,
}

pub(crate) struct StaticSystemPrompt {
    content: String,
}

impl StaticSystemPrompt {
    pub fn new(content: String) -> Self {
        Self { content }
    }
}

impl SystemPromptPort for StaticSystemPrompt {
    fn system_prompt(&self) -> &str {
        &self.content
    }
}

pub(crate) struct ConversationKernel {
    pub driver: Arc<dyn LlmDriver>,
    pub prompt: Arc<dyn SystemPromptPort>,
    pub security_policy: Arc<dyn SecurityPolicyPort>,
    pub tool_registry: Arc<dyn ToolRegistryPort>,
    pub memory_store: Option<Arc<dyn MemoryStorePort>>,
    pub model_config: Arc<dyn ModelConfigPort>,
    pub pairing_control: Arc<dyn PairingControlPort>,
    pub sessions: Arc<dyn SessionStore>,
    pub dm_policy: String,
}

#[async_trait]
pub(crate) trait GatewayControlPort: Send + Sync {
    async fn handle_control_command(&self, command: &str) -> Vec<String>;
}

pub(crate) fn now_epoch_secs() -> i64 {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(duration) => duration.as_secs() as i64,
        Err(_) => 0,
    }
}

pub(crate) struct BasicGatewayControlResult {
    pub logs: Vec<String>,
    pub reply: String,
}

pub(crate) async fn handle_basic_gateway_control(
    model_config: &dyn ModelConfigPort,
    pairing_control: &dyn PairingControlPort,
    command: &GatewayControlCommand,
) -> BasicGatewayControlResult {
    match command {
        GatewayControlCommand::PairingList => {
            let message = match pairing_control.list_pending().await {
                Ok(payload) => format!("pairing pending:\n{payload}"),
                Err(err) => err,
            };
            BasicGatewayControlResult {
                logs: vec![message.clone()],
                reply: message,
            }
        }
        GatewayControlCommand::PairingApprove(code) => {
            let message = match pairing_control.approve(code).await {
                Ok(message) => message,
                Err(err) => err,
            };
            BasicGatewayControlResult {
                logs: vec![message.clone()],
                reply: message,
            }
        }
        GatewayControlCommand::ModelSet(next_model) => {
            model_config.update_model(next_model.clone());
            let message = format!("model switched to {next_model}");
            BasicGatewayControlResult {
                logs: vec![message.clone()],
                reply: message,
            }
        }
        GatewayControlCommand::AuthLogin => {
            let (code, mut lines) = run_auth_login_for_tui().await;
            if code == 0 {
                lines.push("oauth login succeeded".to_string());
            }
            let reply = if code == 0 {
                "oauth login succeeded".to_string()
            } else {
                lines
                    .last()
                    .cloned()
                    .unwrap_or_else(|| "oauth login failed".to_string())
            };
            BasicGatewayControlResult { logs: lines, reply }
        }
        GatewayControlCommand::Status
        | GatewayControlCommand::PendingList
        | GatewayControlCommand::SkillsAddTemplate(_)
        | GatewayControlCommand::SkillsPending
        | GatewayControlCommand::SkillsApprove(_) => {
            unreachable!("non-basic command should not be routed to basic gateway control")
        }
    }
}

impl ConversationKernel {
    pub async fn handle_turn(&mut self, turn: ConversationTurn) -> ConversationTurnResult {
        if let Some(result) =
            pre_turn_pipeline::run_security_gate(self.security_policy.as_ref(), &turn)
        {
            return result;
        }

        if let Some(result) = pre_turn_pipeline::run_control_routing(
            self.model_config.as_ref(),
            self.pairing_control.as_ref(),
            self.sessions.as_ref(),
            self.memory_store.as_deref(),
            &turn,
        )
        .await
        {
            return result;
        }

        let model = self.model_config.current_model();

        let pipeline_result = turn_pipeline::run_turn_pipeline(turn_pipeline::TurnPipelineInput {
            driver: Arc::clone(&self.driver),
            system_prompt: self.prompt.as_ref(),
            tool_registry: self.tool_registry.as_ref(),
            memory_store: self.memory_store.as_deref(),
            model: &model,
            dm_policy: &self.dm_policy,
            turn: &turn,
        })
        .await;

        ConversationTurnResult {
            blocked: false,
            user_notice: None,
            reply: Some(pipeline_result.reply),
            logs: pipeline_result.logs,
            compaction_notice: pipeline_result.compaction_notice,
        }
    }
}
