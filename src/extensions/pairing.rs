use async_trait::async_trait;

use crate::{
    core::{
        app::{CommandOutput, ExtensionHandler, HandlerContext},
        command::{Command, CommandKind},
        events::Event,
    },
    runtime::entry,
};

pub struct PairingExtension;

fn approved_sender_id_from_output(output: &str) -> Option<String> {
    output
        .strip_prefix("Approved telegram sender ")
        .and_then(|value| value.split(" for code ").next())
        .map(ToString::to_string)
}

#[async_trait]
impl ExtensionHandler for PairingExtension {
    fn command_kinds(&self) -> &'static [CommandKind] {
        &[CommandKind::PairingList, CommandKind::PairingApprove]
    }

    async fn handle(&self, command: Command, ctx: HandlerContext<'_>) -> CommandOutput {
        match command {
            Command::PairingList => entry::run_pairing_list(),
            Command::PairingApprove(code) => {
                let (exit_code, output) = entry::run_pairing_approve(&code);
                if exit_code == 0
                    && let Some(sender_id) = approved_sender_id_from_output(&output)
                {
                    ctx.event_bus
                        .emit(Event::PairingApproved { sender_id, code });
                }
                (exit_code, output)
            }
            _ => (1, "unsupported command for pairing extension".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{
        ffi::OsString,
        fs,
        path::{Path, PathBuf},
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

    use super::{PairingExtension, approved_sender_id_from_output};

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

    fn write_test_config(path: &Path, pairing_store_path: &str) {
        fs::write(
            path,
            format!(
                "[http]\nbind_host = \"127.0.0.1\"\nbind_port = 8080\n\n[codex]\nprovider = \"openai\"\nmodel = \"gpt-4.1-mini\"\n\n[token_store]\npath = \"/tmp/oauth.token.enc\"\n\n[telegram]\nallow_from = []\ndm_policy = \"pairing\"\npairing_store_path = \"{pairing_store_path}\"\n"
            ),
        )
        .expect("write config");
    }

    #[test]
    fn parses_sender_id_from_approve_output() {
        assert_eq!(
            approved_sender_id_from_output("Approved telegram sender 42 for code ABC123"),
            Some("42".to_string())
        );
    }

    #[test]
    fn returns_none_for_non_matching_output() {
        assert_eq!(
            approved_sender_id_from_output("pairing code not found"),
            None
        );
    }

    #[test]
    fn pairing_approve_success_emits_pairing_approved_event() {
        with_temp_home("pairing-extension-approve-event", || {
            let config_path = PathBuf::from(std::env::var("HOME").expect("home env"))
                .join(".best-claw")
                .join("config.toml");
            let pairing_path = PathBuf::from(std::env::var("HOME").expect("home env"))
                .join(".best-claw")
                .join("telegram-pairing.toml");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, pairing_path.to_string_lossy().as_ref());
            fs::write(
                &pairing_path,
                "[telegram]\napproved_ids = []\n\n[[telegram.pending]]\ncode = \"ABC123\"\nsender_id = 42\nchat_id = \"chat-42\"\ncreated_at_epoch_secs = 4102444800\n",
            )
            .expect("write pairing file");

            let extension = PairingExtension;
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
                Command::PairingApprove("ABC123".to_string()),
                HandlerContext {
                    event_bus: &event_bus,
                    state: &state,
                    sessions: InMemorySessionStore::shared(),
                },
            ));

            assert_eq!(code, 0);
            assert_eq!(output, "Approved telegram sender 42 for code ABC123");
            assert_eq!(
                *seen.lock().expect("seen lock"),
                vec![Event::PairingApproved {
                    sender_id: "42".to_string(),
                    code: "ABC123".to_string(),
                }]
            );
        });
    }

    #[test]
    fn pairing_approve_not_found_does_not_emit_pairing_approved_event() {
        with_temp_home("pairing-extension-approve-no-event", || {
            let config_path = PathBuf::from(std::env::var("HOME").expect("home env"))
                .join(".best-claw")
                .join("config.toml");
            let pairing_path = PathBuf::from(std::env::var("HOME").expect("home env"))
                .join(".best-claw")
                .join("telegram-pairing.toml");
            let parent = config_path.parent().expect("config parent");
            fs::create_dir_all(parent).expect("create config dir");
            write_test_config(&config_path, pairing_path.to_string_lossy().as_ref());
            fs::write(
                &pairing_path,
                "[telegram]\napproved_ids = [42]\npending = []\n",
            )
            .expect("write pairing file");

            let extension = PairingExtension;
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
                Command::PairingApprove("MISSING".to_string()),
                HandlerContext {
                    event_bus: &event_bus,
                    state: &state,
                    sessions: InMemorySessionStore::shared(),
                },
            ));

            assert_eq!(code, 1);
            assert_eq!(output, "pairing code invalid or expired: MISSING");
            assert!(seen.lock().expect("seen lock").is_empty());
        });
    }
}
