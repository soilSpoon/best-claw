use crate::{
    extensions::skill_tools::SkillToolRegistry,
    kernel::{Message, ToolRegistryPort, ToolsPayload, provider::ToolCall},
};

use super::ConversationTurn;

pub(crate) struct ToolPipelineInput<'a> {
    pub tool_registry: &'a dyn ToolRegistryPort,
    pub turn: &'a ConversationTurn,
}

pub(crate) struct ToolExecutionInput<'a> {
    pub tool_registry: &'a dyn ToolRegistryPort,
    pub turn: &'a ConversationTurn,
    pub tool_calls: &'a [ToolCall],
}

pub(crate) struct ToolPipelineOutput {
    payload: ToolsPayload,
}

impl ToolPipelineOutput {
    pub(crate) fn tools_opt(&self) -> Option<&ToolsPayload> {
        if self.payload.is_empty() {
            None
        } else {
            Some(&self.payload)
        }
    }
}

pub(crate) fn build_tools(input: ToolPipelineInput<'_>) -> ToolPipelineOutput {
    let payload = input.tool_registry.tools_for_message(
        input.turn.sender_id,
        &input.turn.sender_text_id,
        &input.turn.chat_id,
        &input.turn.text,
    );
    ToolPipelineOutput { payload }
}

pub(crate) fn execute_tool_calls_once(input: ToolExecutionInput<'_>) -> Vec<Message> {
    let available = input.tool_registry.tools_for_message(
        input.turn.sender_id,
        &input.turn.sender_text_id,
        &input.turn.chat_id,
        &input.turn.text,
    );
    let skill_registry = input
        .tool_registry
        .as_any()
        .downcast_ref::<SkillToolRegistry>();

    let mut messages = Vec::new();
    for call in input.tool_calls {
        let is_registered = available.tools.iter().any(|tool| tool.name == call.name);
        let (result, is_error) = if is_registered {
            if let Some(registry) = skill_registry {
                (
                    registry.execute_skill_call(&call.name, &call.arguments),
                    false,
                )
            } else {
                (
                    format!(
                        "tool '{}' is registered but runtime execution is not wired",
                        call.name
                    ),
                    true,
                )
            }
        } else {
            (
                format!("unknown tool '{}': not registered for this turn", call.name),
                true,
            )
        };

        messages.push(Message::assistant_tool_use(
            call.id.clone(),
            call.name.clone(),
            call.arguments.clone(),
        ));
        messages.push(Message::tool_result(call.id.clone(), result, is_error));
    }

    messages
}
