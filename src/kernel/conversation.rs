use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use chrono::{Local, Utc};

use crate::{
    core::{gateway_control::GatewayControlCommand, profile::compose_turn_input},
    kernel::{
        CompletionRequest, LlmDriver, Message as LlmMessage, SecurityPolicyPort, SystemPromptPort,
        ToolRegistryPort, ToolSpec, ToolsPayload,
    },
    runtime::{
        gateway_context::GatewayRuntimeContext, memory::SqliteMemoryStore,
        oauth::run_auth_login_for_tui, skills::SkillDescriptor,
    },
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

pub(crate) struct SkillToolRegistry {
    tools: Vec<ToolSpec>,
    skills: Vec<SkillDescriptor>,
    skill_bodies: Vec<String>,
}

impl SkillToolRegistry {
    pub fn from_skills(skills: &[SkillDescriptor]) -> Self {
        let mut tools = Vec::new();
        let mut local_skills = Vec::new();
        let mut skill_bodies = Vec::new();

        for skill in skills {
            tools.push(ToolSpec::new(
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
            ));

            local_skills.push(skill.clone());
            let body = std::fs::read_to_string(&skill.source)
                .unwrap_or_else(|err| format!("failed loading skill {}: {err}", skill.name));
            skill_bodies.push(body);
        }

        Self {
            tools,
            skills: local_skills,
            skill_bodies,
        }
    }

    pub(crate) fn execute_skill_call(
        &self,
        tool_name: &str,
        arguments: &serde_json::Value,
    ) -> String {
        let Some(idx) = self.tools.iter().position(|tool| tool.name == tool_name) else {
            return serde_json::json!({
                "ok": false,
                "error": format!("unknown skill tool '{tool_name}'")
            })
            .to_string();
        };

        let input = arguments
            .get("input")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        let skill = &self.skills[idx];
        let body = &self.skill_bodies[idx];

        serde_json::json!({
            "ok": true,
            "skill": {
                "name": skill.name,
                "version": skill.version,
                "source": skill.source,
            },
            "input": input,
            "content_markdown": body,
        })
        .to_string()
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

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

pub(crate) struct ConversationKernel {
    pub driver: Arc<dyn LlmDriver>,
    pub prompt: Arc<dyn SystemPromptPort>,
    pub security_policy: Arc<dyn SecurityPolicyPort>,
    pub tool_registry: Arc<dyn ToolRegistryPort>,
    pub memory_store: Option<SqliteMemoryStore>,
    pub runtime: GatewayRuntimeContext,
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
    runtime: &GatewayRuntimeContext,
    command: &GatewayControlCommand,
) -> Option<BasicGatewayControlResult> {
    match command {
        GatewayControlCommand::PairingList => {
            let message = match runtime.pairing_control.list_pending().await {
                Ok(payload) => format!("pairing pending:\n{payload}"),
                Err(err) => err,
            };
            Some(BasicGatewayControlResult {
                logs: vec![message.clone()],
                reply: message,
            })
        }
        GatewayControlCommand::PairingApprove(code) => {
            let message = match runtime.pairing_control.approve(code).await {
                Ok(message) => message,
                Err(err) => err,
            };
            Some(BasicGatewayControlResult {
                logs: vec![message.clone()],
                reply: message,
            })
        }
        GatewayControlCommand::ModelSet(next_model) => {
            runtime.model_config.update_model(next_model.clone());
            let message = format!("model switched to {next_model}");
            Some(BasicGatewayControlResult {
                logs: vec![message.clone()],
                reply: message,
            })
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
            Some(BasicGatewayControlResult { logs: lines, reply })
        }
        GatewayControlCommand::Status => None,
    }
}

impl ConversationKernel {
    pub async fn handle_turn(&mut self, turn: ConversationTurn) -> ConversationTurnResult {
        if let Some(result) =
            pre_turn_pipeline::run_security_gate(self.security_policy.as_ref(), &turn)
        {
            return result;
        }

        if let Some(result) =
            pre_turn_pipeline::run_control_routing(&self.runtime, self.memory_store.as_ref(), &turn)
                .await
        {
            return result;
        }

        let model = self.runtime.model_config.current_model();

        let pipeline_result = turn_pipeline::run_turn_pipeline(turn_pipeline::TurnPipelineInput {
            driver: Arc::clone(&self.driver),
            system_prompt: self.prompt.as_ref(),
            tool_registry: self.tool_registry.as_ref(),
            memory_store: self.memory_store.as_ref(),
            model: &model,
            dm_policy: self.runtime.dm_policy(),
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
