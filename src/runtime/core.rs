use std::sync::Arc;

use async_trait::async_trait;

use crate::{
    core::{session::SessionStore, state::CoreState},
    runtime::{command::Command, events::EventBus},
};

pub type CommandOutput = (i32, String);

pub struct HandlerContext<'a> {
    pub event_bus: &'a EventBus,
    pub state: &'a tokio::sync::Mutex<CoreState>,
    pub sessions: Arc<dyn SessionStore>,
}

#[async_trait]
pub trait ExtensionHandler: Send + Sync {
    fn handles(&self, command: &Command) -> bool;

    async fn handle(&self, command: Command, ctx: HandlerContext<'_>) -> CommandOutput;
}

pub struct AppCore {
    pub event_bus: EventBus,
    pub state: tokio::sync::Mutex<CoreState>,
    pub sessions: Arc<dyn SessionStore>,
    handlers: Vec<Arc<dyn ExtensionHandler>>,
}

impl AppCore {
    pub fn new(handlers: Vec<Arc<dyn ExtensionHandler>>, sessions: Arc<dyn SessionStore>) -> Self {
        Self {
            event_bus: EventBus::new(),
            state: tokio::sync::Mutex::new(CoreState::default()),
            sessions,
            handlers,
        }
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
                    .handle(
                        command.clone(),
                        HandlerContext {
                            event_bus: &self.event_bus,
                            state: &self.state,
                            sessions: Arc::clone(&self.sessions),
                        },
                    )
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

    use crate::{
        core::session::InMemorySessionStore,
        runtime::{command::Command, events::Event},
    };

    use super::{AppCore, CommandOutput, EventBus, ExtensionHandler, HandlerContext};

    struct TestHandler;

    #[async_trait]
    impl ExtensionHandler for TestHandler {
        fn handles(&self, command: &Command) -> bool {
            matches!(command, Command::AuthLogin)
        }

        async fn handle(&self, _command: Command, _ctx: HandlerContext<'_>) -> CommandOutput {
            (0, "handled".to_string())
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dispatch_routes_to_matching_extension_handler() {
        let core = AppCore {
            event_bus: EventBus::new(),
            state: tokio::sync::Mutex::new(crate::core::state::CoreState::default()),
            sessions: InMemorySessionStore::shared(),
            handlers: vec![Arc::new(TestHandler)],
        };

        let result = core.dispatch(Command::AuthLogin).await;
        assert_eq!(result, (0, "handled".to_string()));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dispatch_tracks_last_command_in_state() {
        let core = AppCore {
            event_bus: EventBus::new(),
            state: tokio::sync::Mutex::new(crate::core::state::CoreState::default()),
            sessions: InMemorySessionStore::shared(),
            handlers: vec![Arc::new(TestHandler)],
        };

        let _ = core.dispatch(Command::AuthLogin).await;

        let state = core.state.lock().await;
        assert_eq!(state.last_command, Some(Command::AuthLogin));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn event_bus_subscription_works_from_core() {
        let core = AppCore::new(vec![], InMemorySessionStore::shared());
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

    #[tokio::test(flavor = "current_thread")]
    async fn dispatch_returns_unhandled_when_no_handler_matches() {
        let core = AppCore {
            event_bus: EventBus::new(),
            state: tokio::sync::Mutex::new(crate::core::state::CoreState::default()),
            sessions: InMemorySessionStore::shared(),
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

        async fn handle(&self, _command: Command, _ctx: HandlerContext<'_>) -> CommandOutput {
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

        async fn handle(&self, _command: Command, _ctx: HandlerContext<'_>) -> CommandOutput {
            self.calls.lock().expect("calls lock").push("second");
            (0, "second".to_string())
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn dispatch_uses_first_matching_handler_only() {
        let calls = Arc::new(Mutex::new(Vec::new()));
        let core = AppCore {
            event_bus: EventBus::new(),
            state: tokio::sync::Mutex::new(crate::core::state::CoreState::default()),
            sessions: InMemorySessionStore::shared(),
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
