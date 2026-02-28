use crate::{
    kernel::{CompletionRequest, MemoryHistorySlice},
    runtime::memory::{HistorySlice, build_turn_text_with_history, resolve_context_window},
};

use super::{ConversationTurn, build_gateway_completion_request};

pub(crate) struct PromptBuildInput<'a> {
    pub model: &'a str,
    pub system_prompt: &'a str,
    pub dm_policy: &'a str,
    pub turn: &'a ConversationTurn,
    pub history_slice: Option<&'a MemoryHistorySlice>,
}

pub(crate) struct PromptBuildOutput {
    pub request: CompletionRequest,
    pub turn_input: String,
    pub logs: Vec<String>,
}

pub(crate) fn build_prompt(input: PromptBuildInput<'_>) -> PromptBuildOutput {
    let context_window = resolve_context_window(input.model);
    let history_slice = input.history_slice.map(|slice| HistorySlice {
        summary: slice.summary.clone(),
        recent: slice.recent.clone(),
    });
    let text_with_history = build_turn_text_with_history(
        history_slice.as_ref(),
        &input.turn.text,
        input.system_prompt,
        context_window,
    );

    let (request, turn_input) = build_gateway_completion_request(
        input.model,
        input.system_prompt,
        input.turn.sender_id,
        &input.turn.chat_id,
        input.dm_policy,
        &text_with_history,
    );

    PromptBuildOutput {
        request,
        turn_input,
        logs: vec![
            format!(
                "incoming from {}: {}",
                input.turn.sender_text_id, input.turn.text
            ),
            "model request started".to_string(),
        ],
    }
}
