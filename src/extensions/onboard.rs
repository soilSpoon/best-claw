use async_trait::async_trait;

use crate::runtime::{
    command::Command,
    core::{CommandOutput, ExtensionHandler, HandlerContext},
    entry,
};

pub struct OnboardExtension;

#[async_trait]
impl ExtensionHandler for OnboardExtension {
    fn handles(&self, command: &Command) -> bool {
        matches!(command, Command::Onboard)
    }

    async fn handle(&self, command: Command, _ctx: HandlerContext<'_>) -> CommandOutput {
        match command {
            Command::Onboard => entry::run_onboard_command().await,
            _ => (1, "unsupported command for onboard extension".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        core::{session::InMemorySessionStore, state::CoreState},
        runtime::events::EventBus,
    };

    use super::*;

    #[test]
    fn handles_only_onboard() {
        let extension = OnboardExtension;
        assert!(extension.handles(&Command::Onboard));
        assert!(!extension.handles(&Command::AuthLogin));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_unsupported_command_returns_error() {
        let extension = OnboardExtension;
        let event_bus = EventBus::new();
        let state = tokio::sync::Mutex::new(CoreState::default());

        let result = extension
            .handle(
                Command::AuthLogin,
                HandlerContext {
                    event_bus: &event_bus,
                    state: &state,
                    sessions: InMemorySessionStore::shared(),
                },
            )
            .await;

        assert_eq!(
            result,
            (1, "unsupported command for onboard extension".to_string())
        );
    }
}
