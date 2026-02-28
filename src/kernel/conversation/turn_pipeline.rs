use std::{sync::Arc, time::Instant};

use crate::{
    kernel::{ContentBlock, LlmDriver, Message, Role, SystemPromptPort, ToolRegistryPort},
    runtime::memory::SqliteMemoryStore,
};

use super::{ConversationTurn, memory_pipeline, prompt_pipeline, tool_pipeline};

pub(crate) struct TurnPipelineInput<'a> {
    pub driver: Arc<dyn LlmDriver>,
    pub system_prompt: &'a dyn SystemPromptPort,
    pub tool_registry: &'a dyn ToolRegistryPort,
    pub memory_store: Option<&'a SqliteMemoryStore>,
    pub model: &'a str,
    pub dm_policy: &'a str,
    pub turn: &'a ConversationTurn,
}

pub(crate) struct TurnPipelineOutput {
    pub reply: String,
    pub logs: Vec<String>,
    pub compaction_notice: Option<String>,
}

pub(crate) async fn run_turn_pipeline(input: TurnPipelineInput<'_>) -> TurnPipelineOutput {
    let mut logs = Vec::new();
    let prompt_started = Instant::now();

    let memory_ctx =
        memory_pipeline::prepare_memory_context(input.memory_store, input.turn, input.model);
    logs.extend(memory_ctx.logs);

    let prompt_out = prompt_pipeline::build_prompt(prompt_pipeline::PromptBuildInput {
        model: input.model,
        system_prompt: input.system_prompt.system_prompt(),
        dm_policy: input.dm_policy,
        turn: input.turn,
        history_slice: memory_ctx.history_slice.as_ref(),
    });
    logs.extend(prompt_out.logs);

    memory_pipeline::record_user_message(
        input.memory_store,
        memory_ctx.thread_id.as_deref(),
        input.turn,
    );

    let tool_out = tool_pipeline::build_tools(tool_pipeline::ToolPipelineInput {
        tool_registry: input.tool_registry,
        turn: input.turn,
    });

    let mut reply = "model request failed".to_string();
    let mut prompt_tokens = 0_u32;
    let mut completion_tokens = 0_u32;

    match input
        .driver
        .complete(&prompt_out.request, tool_out.tools_opt())
        .await
    {
        Ok(first_response) => {
            prompt_tokens = prompt_tokens.saturating_add(first_response.usage.prompt_tokens);
            completion_tokens =
                completion_tokens.saturating_add(first_response.usage.completion_tokens);

            if first_response.has_tool_calls() {
                let mut followup_request = prompt_out.request.clone();
                if !first_response.content.is_empty() || !first_response.tool_calls.is_empty() {
                    let mut assistant_content = Vec::new();
                    if !first_response.content.is_empty() {
                        assistant_content.push(ContentBlock::Text {
                            text: first_response.content.clone(),
                        });
                    }
                    assistant_content.extend(first_response.tool_calls.iter().map(|call| {
                        ContentBlock::ToolUse {
                            id: call.id.clone(),
                            name: call.name.clone(),
                            input: call.arguments.clone(),
                        }
                    }));
                    followup_request
                        .messages
                        .push(Message::new(Role::Assistant, assistant_content));
                }

                let tool_messages =
                    tool_pipeline::execute_tool_calls_once(tool_pipeline::ToolExecutionInput {
                        tool_registry: input.tool_registry,
                        turn: input.turn,
                        tool_calls: &first_response.tool_calls,
                    });
                followup_request.messages.extend(tool_messages);

                match input.driver.complete(&followup_request, None).await {
                    Ok(second_response) => {
                        prompt_tokens =
                            prompt_tokens.saturating_add(second_response.usage.prompt_tokens);
                        completion_tokens = completion_tokens
                            .saturating_add(second_response.usage.completion_tokens);
                        reply = second_response.text().to_string();
                    }
                    Err(err) => {
                        logs.push(err.to_string());
                    }
                }
            } else {
                reply = first_response.text().to_string();
            }
        }
        Err(err) => {
            logs.push(err.to_string());
        }
    }

    let mut compaction_notice = None;
    if let (Some(store), Some(tid)) = (input.memory_store, memory_ctx.thread_id.as_deref()) {
        let memory_out =
            memory_pipeline::write_memory_and_maybe_compact(memory_pipeline::MemoryWriteInput {
                store,
                thread_id: tid,
                system_prompt: input.system_prompt.system_prompt(),
                turn_input: &prompt_out.turn_input,
                model: input.model,
                reply: &reply,
                prompt_tokens,
                completion_tokens,
                driver: Arc::clone(&input.driver),
            });
        logs.extend(memory_out.logs);
        compaction_notice = memory_out.compaction_notice;
    }

    let prompt_elapsed_ms = prompt_started.elapsed().as_millis();
    logs.push(format!("model request finished in {prompt_elapsed_ms}ms"));
    logs.push(format!(
        "reply to {}: {}",
        input.turn.sender_text_id,
        reply.replace('\n', " ")
    ));

    TurnPipelineOutput {
        reply,
        logs,
        compaction_notice,
    }
}
