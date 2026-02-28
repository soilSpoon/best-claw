use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};

use async_trait::async_trait;
use tokio::{runtime::Handle, task::block_in_place};

use crate::{
    app::{
        memory::{
            CompactConfig, SqliteMemoryStore, build_turn_text_with_history, estimate_tokens,
            keep_recent_tokens_for_window, resolve_context_window,
        },
        oauth::run_auth_login_for_tui,
        skills::SkillDescriptor,
    },
    core::{gateway_control::GatewayControlCommand, profile::compose_turn_input},
    extensions::telegram_gateway::parse_gateway_control_command,
    kernel::{
        CompletionRequest, GatewayRuntimeContext, LlmDriver, Message as LlmMessage,
        SecurityPolicyPort, SystemPromptPort, ToolRegistryPort, ToolSpec, ToolsPayload,
    },
};

pub(crate) fn build_gateway_completion_request(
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
}

impl SkillToolRegistry {
    pub fn from_skills(skills: &[SkillDescriptor]) -> Self {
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
    fn status_reply(&self, chat_id: &str) -> String {
        let model = self.runtime.model_config.current_model();
        let context_window = resolve_context_window(&model);
        let thread_id = format!("tg:chat:{chat_id}");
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

    async fn handle_control_command(
        &mut self,
        command: GatewayControlCommand,
        chat_id: &str,
    ) -> BasicGatewayControlResult {
        if let Some(result) = handle_basic_gateway_control(&self.runtime, &command).await {
            return result;
        }

        match command {
            GatewayControlCommand::Status => {
                let reply = self.status_reply(chat_id);
                BasicGatewayControlResult {
                    logs: Vec::new(),
                    reply,
                }
            }
            _ => unreachable!("non-status command should be handled by basic control handler"),
        }
    }

    pub async fn handle_turn(&mut self, turn: ConversationTurn) -> ConversationTurnResult {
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
            let control_result = self.handle_control_command(control_command, &turn.chat_id).await;
            return ConversationTurnResult {
                blocked: false,
                user_notice: None,
                reply: Some(control_result.reply),
                logs: control_result.logs,
                compaction_notice: None,
            };
        }

        let model = self.runtime.model_config.current_model();
        let mut logs = vec![format!("incoming from {}: {}", turn.sender_text_id, turn.text)];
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

        let context_window = resolve_context_window(&model);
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
            &model,
            self.prompt.system_prompt(),
            turn.sender_id,
            &turn.chat_id,
            self.runtime.dm_policy(),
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
            let estimated_input =
                estimate_tokens(self.prompt.system_prompt()).saturating_add(estimate_tokens(&turn_input));
            let _ = store.update_usage(
                tid,
                estimated_input,
                prompt_tokens,
                completion_tokens,
                now_epoch_secs(),
            );
            let keep_recent = keep_recent_tokens_for_window(resolve_context_window(&model));
            let context_window = resolve_context_window(&model);
            let summarizer_driver = Arc::clone(&self.driver);
            let summarizer_model = model.clone();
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

                        match Handle::current()
                            .block_on(async { summarizer_driver.complete(&request, None).await })
                        {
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
