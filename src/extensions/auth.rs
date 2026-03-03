use async_trait::async_trait;

use crate::{
    core::{
        app::{CommandOutput, ExtensionHandler, HandlerContext},
        command::{Command, CommandKind},
    },
    runtime::entry,
};

pub struct AuthExtension;

#[async_trait]
impl ExtensionHandler for AuthExtension {
    fn command_kinds(&self) -> &'static [CommandKind] {
        &[CommandKind::AuthLogin]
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
    use crate::core::{
        command::CommandKind, events::EventBus, session::InMemorySessionStore, state::CoreState,
    };

    use super::*;

    #[test]
    fn declares_only_auth_login_kind() {
        let extension = AuthExtension;
        assert_eq!(extension.command_kinds(), &[CommandKind::AuthLogin]);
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
