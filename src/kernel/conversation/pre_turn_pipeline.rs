use crate::{
    core::{
        gateway_control::GatewayControlCommand,
        session::{Session, SessionKey, SessionStore},
    },
    extensions::telegram_gateway::parse_gateway_control_command,
    kernel::{MemoryStorePort, ModelConfigPort, PairingControlPort, SecurityPolicyPort},
    runtime::{
        config_files::profile_dir_path, memory::resolve_context_window,
        secure_actions_store::FileSecureActionsStore,
    },
};

use serde_json::{Map, Value};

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
    model_config: &dyn ModelConfigPort,
    memory_store: Option<&dyn MemoryStorePort>,
    chat_id: &str,
) -> String {
    let model = model_config.current_model();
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
    model_config: &dyn ModelConfigPort,
    pairing_control: &dyn PairingControlPort,
    memory_store: Option<&dyn MemoryStorePort>,
    command: GatewayControlCommand,
    chat_id: &str,
) -> BasicGatewayControlResult {
    if let Some(result) =
        handle_basic_gateway_control(model_config, pairing_control, &command).await
    {
        return result;
    }

    match command {
        GatewayControlCommand::Status => {
            let status = status_reply(model_config, memory_store, chat_id);
            let pending = unified_pending_reply(model_config, pairing_control).await;
            let reply = format!("{status}\n\n{pending}");
            BasicGatewayControlResult {
                logs: Vec::new(),
                reply,
            }
        }
        GatewayControlCommand::PendingList => {
            let reply = unified_pending_reply(model_config, pairing_control).await;
            BasicGatewayControlResult {
                logs: vec![reply.clone()],
                reply,
            }
        }
        _ => unreachable!("non-status/pending command should be handled by basic control handler"),
    }
}

pub(crate) async fn run_runtime_control_command(
    model_config: &dyn ModelConfigPort,
    pairing_control: &dyn PairingControlPort,
    command_text: &str,
) -> Option<BasicGatewayControlResult> {
    let command = parse_gateway_control_command(command_text)?;
    match command {
        GatewayControlCommand::Status => Some(BasicGatewayControlResult {
            logs: vec!["status is available via telegram /status command".to_string()],
            reply: "status is available via telegram /status command".to_string(),
        }),
        GatewayControlCommand::PendingList => {
            let reply = unified_pending_reply(model_config, pairing_control).await;
            Some(BasicGatewayControlResult {
                logs: vec![reply.clone()],
                reply,
            })
        }
        _ => handle_basic_gateway_control(model_config, pairing_control, &command).await,
    }
}

fn turn_session_key(turn: &ConversationTurn) -> SessionKey {
    SessionKey {
        channel: "telegram".to_string(),
        user_id: turn.sender_text_id.clone(),
    }
}

fn object_at(root: &mut Map<String, Value>, key: &str) -> Map<String, Value> {
    root.remove(key)
        .and_then(|value| match value {
            Value::Object(map) => Some(map),
            _ => None,
        })
        .unwrap_or_default()
}

fn update_gateway_session_for_control(
    session: &mut Session,
    command: &GatewayControlCommand,
    result: &BasicGatewayControlResult,
    now_epoch_secs: i64,
) {
    let mut root = match std::mem::take(&mut session.data) {
        Value::Object(map) => map,
        _ => Map::new(),
    };
    root.insert("version".to_string(), Value::from(1));

    let mut gateway = object_at(&mut root, "gateway");

    match command {
        GatewayControlCommand::AuthLogin => {
            let mut auth = object_at(&mut gateway, "auth");
            let success = result.reply.trim() == "oauth login succeeded";
            auth.insert(
                "status".to_string(),
                Value::from(if success { "logged_in" } else { "error" }),
            );
            auth.insert("last_login_at".to_string(), Value::from(now_epoch_secs));
            auth.insert(
                "last_error".to_string(),
                if success {
                    Value::Null
                } else {
                    Value::from(
                        result
                            .logs
                            .last()
                            .cloned()
                            .unwrap_or_else(|| result.reply.clone()),
                    )
                },
            );
            gateway.insert("auth".to_string(), Value::Object(auth));
        }
        GatewayControlCommand::PairingList => {
            let mut pairing = object_at(&mut gateway, "pairing");
            pairing.insert("last_listed_at".to_string(), Value::from(now_epoch_secs));
            pairing.insert(
                "last_pending_snapshot".to_string(),
                Value::from(result.reply.clone()),
            );
            let is_error = result.reply.starts_with("failed to load pairing requests:");
            pairing.insert(
                "last_error".to_string(),
                if is_error {
                    Value::from(result.reply.clone())
                } else {
                    Value::Null
                },
            );
            gateway.insert("pairing".to_string(), Value::Object(pairing));
        }
        GatewayControlCommand::PairingApprove(code) => {
            let mut pairing = object_at(&mut gateway, "pairing");
            pairing.insert("last_approved_at".to_string(), Value::from(now_epoch_secs));
            pairing.insert("last_approved_code".to_string(), Value::from(code.clone()));
            pairing.insert(
                "last_approved_result".to_string(),
                Value::from(result.reply.clone()),
            );
            let is_success = result.reply.starts_with("Approved telegram sender")
                || result.reply.starts_with("approved:");
            pairing.insert(
                "last_error".to_string(),
                if is_success {
                    Value::Null
                } else {
                    Value::from(result.reply.clone())
                },
            );
            gateway.insert("pairing".to_string(), Value::Object(pairing));
        }
        _ => {}
    }

    root.insert("gateway".to_string(), Value::Object(gateway));
    session.data = Value::Object(root);
}

fn secure_actions_store_from_profile() -> Result<FileSecureActionsStore, String> {
    Ok(FileSecureActionsStore::new(
        profile_dir_path()?.join("skills-secure-actions.toml"),
    ))
}

fn render_skills_pending_action(
    action: &crate::core::secure_actions::SecureGatewayAction,
) -> String {
    let requested = match &action.kind {
        crate::core::secure_actions::SecureGatewayActionKind::SkillAddTemplate { name } => {
            format!("skills add {name} --template")
        }
    };

    format!(
        "code={} sender_id={} chat_id={} requested_at={} command={}",
        action.code,
        action.requested_by_sender_id,
        action.requested_in_chat_id,
        action.created_at_epoch_secs,
        requested,
    )
}

fn load_skills_pending_lines() -> Result<Vec<String>, String> {
    let store = secure_actions_store_from_profile()?;
    let pending = store
        .list_pending()
        .map_err(|err| format!("failed reading secure actions: {err}"))?;
    Ok(pending.iter().map(render_skills_pending_action).collect())
}

async fn unified_pending_reply(
    model_config: &dyn ModelConfigPort,
    pairing_control: &dyn PairingControlPort,
) -> String {
    let pairing_reply = match handle_basic_gateway_control(
        model_config,
        pairing_control,
        &GatewayControlCommand::PairingList,
    )
    .await
    {
        Some(result) => result.reply,
        None => "pairing pending:\nNo pending telegram pairing requests.".to_string(),
    };

    let skills_lines = match load_skills_pending_lines() {
        Ok(value) => value,
        Err(err) => return format!("failed to load pending approvals: {err}"),
    };

    let mut lines = Vec::new();
    lines.push("pending approvals:".to_string());
    for line in pairing_reply.lines() {
        lines.push(format!("[pairing] {line}"));
    }
    if skills_lines.is_empty() {
        lines.push("[skills] no pending security approvals".to_string());
    } else {
        for line in skills_lines {
            lines.push(format!("[skills] {line}"));
        }
    }

    lines.join("\n")
}

fn secure_skills_pending_result() -> ConversationTurnResult {
    let lines = match load_skills_pending_lines() {
        Ok(value) => value,
        Err(err) => {
            return ConversationTurnResult {
                blocked: false,
                user_notice: None,
                reply: Some(format!("failed to load skills approvals: {err}")),
                logs: vec![err],
                compaction_notice: None,
            };
        }
    };

    let reply = if lines.is_empty() {
        "no pending security approvals".to_string()
    } else {
        lines.join("\n")
    };

    ConversationTurnResult {
        blocked: false,
        user_notice: None,
        reply: Some(reply.clone()),
        logs: vec![reply],
        compaction_notice: None,
    }
}

fn secure_skills_approve_result(turn: &ConversationTurn, code: &str) -> ConversationTurnResult {
    let store = match secure_actions_store_from_profile() {
        Ok(value) => value,
        Err(err) => {
            return ConversationTurnResult {
                blocked: false,
                user_notice: None,
                reply: Some(format!("failed to approve skills request: {err}")),
                logs: vec![format!("failed resolving profile dir: {err}")],
                compaction_notice: None,
            };
        }
    };

    let action = match store.take_pending_by_code(code) {
        Ok(Some(value)) => value,
        Ok(None) => {
            return ConversationTurnResult {
                blocked: false,
                user_notice: None,
                reply: Some(format!("pending approval not found: {code}")),
                logs: vec![format!("pending approval not found: {code}")],
                compaction_notice: None,
            };
        }
        Err(err) => {
            return ConversationTurnResult {
                blocked: false,
                user_notice: None,
                reply: Some(format!("failed to approve skills request: {err}")),
                logs: vec![format!("failed reading secure actions: {err}")],
                compaction_notice: None,
            };
        }
    };

    let reply = match action.kind {
        crate::core::secure_actions::SecureGatewayActionKind::SkillAddTemplate { name } => {
            let (exit_code, output) = crate::runtime::entry::run_skills_add(&name, None, true);
            if exit_code == 0 {
                format!(
                    "{}\napproved request {} requested_by={} approved_by={}",
                    output, action.code, action.requested_by_sender_id, turn.sender_id
                )
            } else {
                output
            }
        }
    };

    ConversationTurnResult {
        blocked: false,
        user_notice: None,
        reply: Some(reply.clone()),
        logs: vec![reply],
        compaction_notice: None,
    }
}

fn secure_skills_add_template_request_result(
    turn: &ConversationTurn,
    name: &str,
) -> ConversationTurnResult {
    let store = match secure_actions_store_from_profile() {
        Ok(value) => value,
        Err(err) => {
            return ConversationTurnResult {
                blocked: false,
                user_notice: None,
                reply: Some(format!("failed to queue skills add request: {err}")),
                logs: vec![format!("failed resolving profile dir: {err}")],
                compaction_notice: None,
            };
        }
    };
    let action = match store.queue_skill_add_template(name, turn.sender_id, &turn.chat_id) {
        Ok(value) => value,
        Err(err) => {
            return ConversationTurnResult {
                blocked: false,
                user_notice: None,
                reply: Some(format!("failed to queue skills add request: {err}")),
                logs: vec![format!("failed queueing secure action: {err}")],
                compaction_notice: None,
            };
        }
    };

    let reply = format!(
        "skills add request queued\nrequest code: {}\nrequested command: skills add {} --template\nlocal approval required: best-claw skills approve {}\nlist pending approvals: best-claw skills pending",
        action.code, name, action.code
    );

    ConversationTurnResult {
        blocked: false,
        user_notice: None,
        reply: Some(reply.clone()),
        logs: vec![reply],
        compaction_notice: None,
    }
}

pub(crate) async fn run_control_routing(
    model_config: &dyn ModelConfigPort,
    pairing_control: &dyn PairingControlPort,
    sessions: &dyn SessionStore,
    memory_store: Option<&dyn MemoryStorePort>,
    turn: &ConversationTurn,
) -> Option<ConversationTurnResult> {
    let control_command = parse_gateway_control_command(&turn.text)?;

    if let GatewayControlCommand::SkillsAddTemplate(name) = &control_command {
        return Some(secure_skills_add_template_request_result(turn, name));
    }

    if matches!(control_command, GatewayControlCommand::SkillsPending) {
        return Some(secure_skills_pending_result());
    }

    if let GatewayControlCommand::SkillsApprove(code) = &control_command {
        return Some(secure_skills_approve_result(turn, code));
    }

    if matches!(control_command, GatewayControlCommand::PendingList) {
        let reply = unified_pending_reply(model_config, pairing_control).await;
        return Some(ConversationTurnResult {
            blocked: false,
            user_notice: None,
            reply: Some(reply.clone()),
            logs: vec![reply],
            compaction_notice: None,
        });
    }

    let should_persist_session = matches!(
        control_command,
        GatewayControlCommand::PairingList
            | GatewayControlCommand::PairingApprove(_)
            | GatewayControlCommand::AuthLogin
    );

    let session_key = turn_session_key(turn);
    let mut session = if should_persist_session {
        match sessions.load(&session_key).await {
            Ok(Some(existing)) => existing,
            Ok(None) => Session::default(),
            Err(err) => {
                eprintln!("[session] load failed: {:?}", err);
                Session::default()
            }
        }
    } else {
        Session::default()
    };

    let control_result = handle_control_command(
        model_config,
        pairing_control,
        memory_store,
        control_command.clone(),
        &turn.chat_id,
    )
    .await;

    if should_persist_session {
        update_gateway_session_for_control(
            &mut session,
            &control_command,
            &control_result,
            turn.now_epoch_secs,
        );
        if let Err(err) = sessions.save(session_key, session).await {
            eprintln!("[session] save failed: {:?}", err);
        }
    }

    Some(ConversationTurnResult {
        blocked: false,
        user_notice: None,
        reply: Some(control_result.reply),
        logs: control_result.logs,
        compaction_notice: None,
    })
}
