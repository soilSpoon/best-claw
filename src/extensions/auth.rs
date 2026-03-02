use async_trait::async_trait;

use crate::runtime::{
    command::Command,
    core::{CommandOutput, ExtensionHandler, HandlerContext},
    entry,
};

pub struct AuthExtension;

#[async_trait]
impl ExtensionHandler for AuthExtension {
    fn handles(&self, command: &Command) -> bool {
        matches!(command, Command::AuthLogin)
    }

    async fn handle(&self, command: Command, _ctx: HandlerContext<'_>) -> CommandOutput {
        match command {
            Command::AuthLogin => entry::run_auth_login_command().await,
            _ => (1, "unsupported command for auth extension".to_string()),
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
    fn handles_only_auth_login() {
        let extension = AuthExtension;
        assert!(extension.handles(&Command::AuthLogin));
        assert!(!extension.handles(&Command::Onboard));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_unsupported_command_returns_error() {
        let extension = AuthExtension;
        let event_bus = EventBus::new();
        let state = tokio::sync::Mutex::new(CoreState::default());

        let result = extension
            .handle(
                Command::Onboard,
                HandlerContext {
                    event_bus: &event_bus,
                    state: &state,
                    sessions: InMemorySessionStore::shared(),
                },
            )
            .await;

        assert_eq!(
            result,
            (1, "unsupported command for auth extension".to_string())
        );
    }
}
