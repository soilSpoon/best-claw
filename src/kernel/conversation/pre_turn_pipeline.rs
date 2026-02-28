use crate::{
    app::memory::{SqliteMemoryStore, resolve_context_window},
    core::gateway_control::GatewayControlCommand,
    extensions::telegram_gateway::parse_gateway_control_command,
    kernel::{GatewayRuntimeContext, SecurityPolicyPort},
};

use super::{
    BasicGatewayControlResult, ConversationTurn, ConversationTurnResult,
    handle_basic_gateway_control,
};

pub(crate) fn run_security_gate(
    policy: &dyn SecurityPolicyPort,
    turn: &ConversationTurn,
) -> Option<ConversationTurnResult> {
    let decision = policy.evaluate_sender(turn.sender_id, &turn.sender_text_id, &turn.chat_id);

    match decision {
        Ok(access) => {
            if !access.allowed {
                let mut logs = Vec::new();
                if let Some(event_log) = access.event_log {
                    logs.push(event_log);
                }
                Some(ConversationTurnResult {
                    blocked: true,
                    user_notice: access.user_notice,
                    reply: None,
                    logs,
                    compaction_notice: None,
                })
            } else {
                None
            }
        }
        Err(err) => Some(ConversationTurnResult {
            blocked: true,
            user_notice: None,
            reply: None,
            logs: vec![format!("security policy error: {err}")],
            compaction_notice: None,
        }),
    }
}

fn status_reply(
    runtime: &GatewayRuntimeContext,
    memory_store: Option<&SqliteMemoryStore>,
    chat_id: &str,
) -> String {
    let model = runtime.model_config.current_model();
    let context_window = resolve_context_window(&model);
    let thread_id = format!("tg:chat:{chat_id}");
    match memory_store {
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
    runtime: &GatewayRuntimeContext,
    memory_store: Option<&SqliteMemoryStore>,
    command: GatewayControlCommand,
    chat_id: &str,
) -> BasicGatewayControlResult {
    if let Some(result) = handle_basic_gateway_control(runtime, &command).await {
        return result;
    }

    match command {
        GatewayControlCommand::Status => {
            let reply = status_reply(runtime, memory_store, chat_id);
            BasicGatewayControlResult {
                logs: Vec::new(),
                reply,
            }
        }
        _ => unreachable!("non-status command should be handled by basic control handler"),
    }
}

pub(crate) async fn run_runtime_control_command(
    runtime: &GatewayRuntimeContext,
    command_text: &str,
) -> Option<BasicGatewayControlResult> {
    let command = parse_gateway_control_command(command_text)?;
    match command {
        GatewayControlCommand::Status => Some(BasicGatewayControlResult {
            logs: vec!["status is available via telegram /status command".to_string()],
            reply: "status is available via telegram /status command".to_string(),
        }),
        _ => handle_basic_gateway_control(runtime, &command).await,
    }
}

pub(crate) async fn run_control_routing(
    runtime: &GatewayRuntimeContext,
    memory_store: Option<&SqliteMemoryStore>,
    turn: &ConversationTurn,
) -> Option<ConversationTurnResult> {
    let control_command = parse_gateway_control_command(&turn.text)?;
    let control_result =
        handle_control_command(runtime, memory_store, control_command, &turn.chat_id).await;

    Some(ConversationTurnResult {
        blocked: false,
        user_notice: None,
        reply: Some(control_result.reply),
        logs: control_result.logs,
        compaction_notice: None,
    })
}
