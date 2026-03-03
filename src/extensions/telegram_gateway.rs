use async_trait::async_trait;

use crate::{
    core::{
        app::{CommandOutput, ExtensionHandler, HandlerContext},
        command::{Command, CommandKind},
        events::Event,
    },
    runtime::entry,
};

pub struct TelegramGatewayExtension;

#[async_trait]
impl ExtensionHandler for TelegramGatewayExtension {
    fn command_kinds(&self) -> &'static [CommandKind] {
        &[CommandKind::Gateway, CommandKind::GatewayCore]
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
        session::InMemorySessionStore,
        state::CoreState,
    };

    use super::TelegramGatewayExtension;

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
