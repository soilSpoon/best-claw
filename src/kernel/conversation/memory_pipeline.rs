use std::sync::Arc;

use tokio::{runtime::Handle, task::block_in_place};

use crate::{
    kernel::{
        CompletionRequest, LlmDriver, MemoryCompactionParams, MemoryHistorySlice, MemoryStorePort,
        Message as LlmMessage,
    },
    runtime::memory::{estimate_tokens, keep_recent_tokens_for_window, resolve_context_window},
};

use super::{ConversationTurn, now_epoch_secs};

pub(crate) struct MemoryContext {
    pub thread_id: Option<String>,
    pub history_slice: Option<MemoryHistorySlice>,
    pub logs: Vec<String>,
}

pub(crate) fn prepare_memory_context(
    store: Option<&dyn MemoryStorePort>,
    turn: &ConversationTurn,
    model: &str,
) -> MemoryContext {
    let mut logs = Vec::new();
    let thread_id = if let Some(store) = store {
        match store.get_or_create_thread(
            &turn.sender_text_id,
            "telegram",
            &turn.chat_id,
            turn.now_epoch_secs,
        ) {
            Ok(thread_id) => Some(thread_id),
            Err(err) => {
                logs.push(format!("memory disabled for this turn: {err}"));
                None
            }
        }
    } else {
        None
    };

    let keep_recent = keep_recent_tokens_for_window(resolve_context_window(model));
    let history_slice = if let (Some(store), Some(tid)) = (store, thread_id.as_ref()) {
        store.load_history_slice(tid, keep_recent).ok()
    } else {
        None
    };

    MemoryContext {
        thread_id,
        history_slice,
        logs,
    }
}

pub(crate) fn record_user_message(
    store: Option<&dyn MemoryStorePort>,
    thread_id: Option<&str>,
    turn: &ConversationTurn,
) {
    if let (Some(store), Some(tid)) = (store, thread_id) {
        let _ = store.insert_message(tid, "user", &turn.text, false, None, turn.now_epoch_secs);
    }
}

pub(crate) struct MemoryWriteInput<'a> {
    pub store: &'a dyn MemoryStorePort,
    pub thread_id: &'a str,
    pub system_prompt: &'a str,
    pub turn_input: &'a str,
    pub model: &'a str,
    pub reply: &'a str,
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub driver: Arc<dyn LlmDriver>,
}

pub(crate) struct MemoryWriteOutput {
    pub logs: Vec<String>,
    pub compaction_notice: Option<String>,
}

pub(crate) fn write_memory_and_maybe_compact(input: MemoryWriteInput<'_>) -> MemoryWriteOutput {
    let mut logs = Vec::new();
    let mut compaction_notice = None;

    let _ = input.store.insert_message(
        input.thread_id,
        "assistant",
        input.reply,
        false,
        None,
        now_epoch_secs(),
    );
    let estimated_input =
        estimate_tokens(input.system_prompt).saturating_add(estimate_tokens(input.turn_input));
    let _ = input.store.update_usage(
        input.thread_id,
        estimated_input,
        input.prompt_tokens,
        input.completion_tokens,
        now_epoch_secs(),
    );

    let keep_recent = keep_recent_tokens_for_window(resolve_context_window(input.model));
    let context_window = resolve_context_window(input.model);
    let summarizer_driver = Arc::clone(&input.driver);
    let summarizer_model = input.model.to_string();
    let compact_result = input.store.compact_thread_if_needed(
        input.thread_id,
        keep_recent,
        context_window,
        MemoryCompactionParams {
            max_history_messages: 200,
            token_threshold_ratio: 0.7,
            max_source_chars: 12_000,
            max_summary_chars: 2_000,
        },
        &mut move |source| {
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

                match Handle::current().block_on(async { summarizer_driver.complete(&request, None).await }) {
                    Ok(response) => Ok(response.text().to_string()),
                    Err(err) => Err(format!("summarizer unavailable: {err}")),
                }
            })
        },
    );

    match compact_result {
        Ok(true) => {
            logs.push(format!("compaction applied for thread {}", input.thread_id));
        }
        Ok(false) => {}
        Err(err) => {
            logs.push(format!(
                "compaction failed for thread {}: {err}; will retry next turn",
                input.thread_id
            ));
            compaction_notice = Some(
                "memory compaction failed this turn. I will retry automatically on your next message."
                    .to_string(),
            );
        }
    }

    MemoryWriteOutput {
        logs,
        compaction_notice,
    }
}
