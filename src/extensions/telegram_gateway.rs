use async_trait::async_trait;

use crate::{
    core::{
        app::{CommandOutput, ExtensionHandler, HandlerContext},
        command::Command,
        events::Event,
        gateway_control::GatewayControlCommand,
    },
    runtime::entry,
};

pub struct TelegramGatewayExtension;

pub(crate) fn parse_gateway_control_command(text: &str) -> Option<GatewayControlCommand> {
    let trimmed = text.trim();

    if trimmed == "/pairing list" || trimmed == "pairing list" {
        return Some(GatewayControlCommand::PairingList);
    }

    for prefix in ["/pairing approve ", "pairing approve "] {
        if let Some(code) = trimmed.strip_prefix(prefix) {
            let code = code.trim();
            if !code.is_empty() {
                return Some(GatewayControlCommand::PairingApprove(code.to_string()));
            }
        }
    }

    for prefix in ["/model set ", "model set "] {
        if let Some(model) = trimmed.strip_prefix(prefix) {
            let model = model.trim();
            if !model.is_empty() {
                return Some(GatewayControlCommand::ModelSet(model.to_string()));
            }
        }
    }

    if trimmed == "/auth" || trimmed == "auth" {
        return Some(GatewayControlCommand::AuthLogin);
    }

    if trimmed == "/status" || trimmed == "status" {
        return Some(GatewayControlCommand::Status);
    }

    if trimmed == "/pending list" || trimmed == "pending list" {
        return Some(GatewayControlCommand::PendingList);
    }

    for prefix in ["/skills add-template ", "skills add-template "] {
        if let Some(name) = trimmed.strip_prefix(prefix) {
            let name = name.trim();
            if !name.is_empty() {
                return Some(GatewayControlCommand::SkillsAddTemplate(name.to_string()));
            }
        }
    }

    if trimmed == "/skills pending" || trimmed == "skills pending" {
        return Some(GatewayControlCommand::SkillsPending);
    }

    for prefix in ["/skills approve ", "skills approve "] {
        if let Some(code) = trimmed.strip_prefix(prefix) {
            let code = code.trim();
            if !code.is_empty() {
                return Some(GatewayControlCommand::SkillsApprove(code.to_string()));
            }
        }
    }

    None
}

#[async_trait]
impl ExtensionHandler for TelegramGatewayExtension {
    fn handles(&self, command: &Command) -> bool {
        matches!(command, Command::Gateway | Command::GatewayCore)
    }

    async fn handle(&self, command: Command, ctx: HandlerContext<'_>) -> CommandOutput {
        ctx.event_bus.emit(Event::GatewayStarted);
        let result = match command {
            Command::Gateway => entry::run_gateway_command(ctx.sessions.clone()).await,
            Command::GatewayCore => entry::run_gateway_core_command(ctx.sessions.clone()).await,
            _ => (
                1,
                "unsupported command for telegram gateway extension".to_string(),
            ),
        };
        ctx.event_bus.emit(Event::GatewayStopped);
        result
    }
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsString,
        fs,
        path::PathBuf,
        sync::{Arc, Mutex},
        time::{SystemTime, UNIX_EPOCH},
    };

    use crate::core::{
        app::{ExtensionHandler, HandlerContext},
        command::Command,
        events::{Event, EventBus},
        gateway_control::GatewayControlCommand,
        session::InMemorySessionStore,
        state::CoreState,
    };

    use super::{TelegramGatewayExtension, parse_gateway_control_command};

    fn unique_temp_path(name: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!("best-claw-{name}-{}-{nanos}", std::process::id()))
    }

    fn with_temp_home<T>(name: &str, f: impl FnOnce() -> T) -> T {
        let lock = crate::test_support::env_lock();
        let home = unique_temp_path(name);
        fs::create_dir_all(&home).expect("create temp home");
        let previous: Option<OsString> = std::env::var_os("HOME");
        unsafe {
            std::env::set_var("HOME", &home);
        }
        let result = f();
        match previous {
            Some(value) => unsafe {
                std::env::set_var("HOME", value);
            },
            None => unsafe {
                std::env::remove_var("HOME");
            },
        }
        let _ = fs::remove_dir_all(home);
        drop(lock);
        result
    }

    #[test]
    fn parses_pairing_commands() {
        assert_eq!(
            parse_gateway_control_command("/pairing list"),
            Some(GatewayControlCommand::PairingList)
        );
        assert_eq!(
            parse_gateway_control_command("pairing approve ABC123"),
            Some(GatewayControlCommand::PairingApprove("ABC123".to_string()))
        );
    }

    #[test]
    fn parses_model_auth_status_and_pending_commands() {
        assert_eq!(
            parse_gateway_control_command("/model set gpt-5"),
            Some(GatewayControlCommand::ModelSet("gpt-5".to_string()))
        );
        assert_eq!(
            parse_gateway_control_command("/auth"),
            Some(GatewayControlCommand::AuthLogin)
        );
        assert_eq!(
            parse_gateway_control_command("status"),
            Some(GatewayControlCommand::Status)
        );
        assert_eq!(
            parse_gateway_control_command("/pending list"),
            Some(GatewayControlCommand::PendingList)
        );
    }

    #[test]
    fn parses_skills_add_template_command() {
        assert_eq!(
            parse_gateway_control_command("/skills add-template planner"),
            Some(GatewayControlCommand::SkillsAddTemplate(
                "planner".to_string()
            ))
        );
    }

    #[test]
    fn parses_skills_pending_and_approve_commands() {
        assert_eq!(
            parse_gateway_control_command("/skills pending"),
            Some(GatewayControlCommand::SkillsPending)
        );
        assert_eq!(
            parse_gateway_control_command("skills approve abcd1234"),
            Some(GatewayControlCommand::SkillsApprove("abcd1234".to_string()))
        );
    }

    #[test]
    fn rejects_invalid_or_incomplete_commands() {
        assert_eq!(parse_gateway_control_command(""), None);
        assert_eq!(parse_gateway_control_command("/pairing approve   "), None);
        assert_eq!(parse_gateway_control_command("/model set   "), None);
        assert_eq!(parse_gateway_control_command("/skills approve   "), None);
    }

    #[test]
    fn gateway_core_emits_started_and_stopped_events_on_failure_path() {
        with_temp_home("telegram-gateway-extension-events", || {
            let extension = TelegramGatewayExtension;
            let event_bus = EventBus::new();
            let state = tokio::sync::Mutex::new(CoreState::default());
            let seen = Arc::new(Mutex::new(Vec::new()));
            let seen_clone = Arc::clone(&seen);
            event_bus.subscribe(Arc::new(move |event| {
                seen_clone.lock().expect("seen lock").push(event);
            }));

            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            let (code, output) = runtime.block_on(extension.handle(
                Command::GatewayCore,
                HandlerContext {
                    event_bus: &event_bus,
                    state: &state,
                    sessions: InMemorySessionStore::shared(),
                },
            ));

            assert_eq!(code, 2);
            assert!(output.contains("config.toml"));
            assert_eq!(
                *seen.lock().expect("seen lock"),
                vec![Event::GatewayStarted, Event::GatewayStopped]
            );
        });
    }
}
