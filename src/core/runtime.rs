use std::sync::Arc;

use async_trait::async_trait;

use crate::{
    core::{commands::Command, events::EventBus, state::AppState},
    extensions::{
        auth::AuthExtension, config::ConfigExtension, onboard::OnboardExtension,
        pairing::PairingExtension, telegram_gateway::TelegramGatewayExtension, tui::TuiExtension,
    },
};

pub type CommandOutput = (i32, String);

#[async_trait]
pub trait ExtensionHandler: Send + Sync {
    fn handles(&self, command: &Command) -> bool;

    async fn handle(
        &self,
        command: Command,
        event_bus: &EventBus,
        state: &tokio::sync::Mutex<AppState>,
    ) -> CommandOutput;
}

pub struct AppCore {
    pub event_bus: EventBus,
    pub state: tokio::sync::Mutex<AppState>,
    handlers: Vec<Arc<dyn ExtensionHandler>>,
}

impl AppCore {
    pub fn new() -> Self {
        Self {
            event_bus: EventBus::new(),
            state: tokio::sync::Mutex::new(AppState::default()),
            handlers: vec![
                Arc::new(AuthExtension),
                Arc::new(ConfigExtension),
                Arc::new(OnboardExtension),
                Arc::new(PairingExtension),
                Arc::new(TelegramGatewayExtension),
                Arc::new(TuiExtension),
            ],
        }
    }
}

impl Default for AppCore {
    fn default() -> Self {
        Self::new()
    }
}

impl AppCore {
    pub async fn dispatch(&self, command: Command) -> CommandOutput {
        {
            let mut state = self.state.lock().await;
            state.last_command = Some(command.clone());
        }

        for handler in &self.handlers {
            if handler.handles(&command) {
                return handler
                    .handle(command.clone(), &self.event_bus, &self.state)
                    .await;
            }
        }

        (1, format!("unhandled command: {command:?}"))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use async_trait::async_trait;

    use crate::core::{commands::Command, events::Event};

    use super::{AppCore, CommandOutput, EventBus, ExtensionHandler};

    struct TestHandler;

    #[async_trait]
    impl ExtensionHandler for TestHandler {
        fn handles(&self, command: &Command) -> bool {
            matches!(command, Command::AuthLogin)
        }

        async fn handle(
            &self,
            _command: Command,
            _event_bus: &EventBus,
            _state: &tokio::sync::Mutex<crate::core::state::AppState>,
        ) -> CommandOutput {
            (0, "handled".to_string())
        }
    }

    #[tokio::test]
    async fn dispatch_routes_to_matching_extension_handler() {
        let core = AppCore {
            event_bus: EventBus::new(),
            state: tokio::sync::Mutex::new(crate::core::state::AppState::default()),
            handlers: vec![Arc::new(TestHandler)],
        };

        let result = core.dispatch(Command::AuthLogin).await;
        assert_eq!(result, (0, "handled".to_string()));
    }

    #[tokio::test]
    async fn dispatch_tracks_last_command_in_state() {
        let core = AppCore {
            event_bus: EventBus::new(),
            state: tokio::sync::Mutex::new(crate::core::state::AppState::default()),
            handlers: vec![Arc::new(TestHandler)],
        };

        let _ = core.dispatch(Command::AuthLogin).await;

        let state = core.state.lock().await;
        assert_eq!(state.last_command, Some(Command::AuthLogin));
    }

    #[tokio::test]
    async fn event_bus_subscription_works_from_core() {
        let core = AppCore::new();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen_clone = Arc::clone(&seen);

        core.event_bus.subscribe(Arc::new(move |event| {
            seen_clone.lock().expect("seen lock").push(event);
        }));

        core.event_bus.emit(Event::GatewayStarted);

        assert_eq!(
            *seen.lock().expect("seen lock"),
            vec![Event::GatewayStarted]
        );
    }

    #[tokio::test]
    async fn dispatch_returns_unhandled_when_no_handler_matches() {
        let core = AppCore {
            event_bus: EventBus::new(),
            state: tokio::sync::Mutex::new(crate::core::state::AppState::default()),
            handlers: vec![],
        };

        let result = core.dispatch(Command::ConfigCheck).await;
        assert_eq!(result, (1, "unhandled command: ConfigCheck".to_string()));
    }

    struct FirstMatchHandler {
        calls: Arc<Mutex<Vec<&'static str>>>,
    }

    #[async_trait]
    impl ExtensionHandler for FirstMatchHandler {
        fn handles(&self, command: &Command) -> bool {
            matches!(command, Command::AuthLogin)
        }

        async fn handle(
            &self,
            _command: Command,
            _event_bus: &EventBus,
            _state: &tokio::sync::Mutex<crate::core::state::AppState>,
        ) -> CommandOutput {
            self.calls.lock().expect("calls lock").push("first");
            (0, "first".to_string())
        }
    }

    struct SecondMatchHandler {
        calls: Arc<Mutex<Vec<&'static str>>>,
    }

    #[async_trait]
    impl ExtensionHandler for SecondMatchHandler {
        fn handles(&self, command: &Command) -> bool {
            matches!(command, Command::AuthLogin)
        }

        async fn handle(
            &self,
            _command: Command,
            _event_bus: &EventBus,
            _state: &tokio::sync::Mutex<crate::core::state::AppState>,
        ) -> CommandOutput {
            self.calls.lock().expect("calls lock").push("second");
            (0, "second".to_string())
        }
    }

    #[tokio::test]
    async fn dispatch_uses_first_matching_handler_only() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let core = AppCore {
            event_bus: EventBus::new(),
            state: tokio::sync::Mutex::new(crate::core::state::AppState::default()),
            handlers: vec![
                Arc::new(FirstMatchHandler {
                    calls: Arc::clone(&calls),
                }),
                Arc::new(SecondMatchHandler {
                    calls: Arc::clone(&calls),
                }),
            ],
        };

        let result = core.dispatch(Command::AuthLogin).await;
        assert_eq!(result, (0, "first".to_string()));
        assert_eq!(*calls.lock().expect("calls lock"), vec!["first"]);
    }
}
