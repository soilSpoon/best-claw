use async_trait::async_trait;

use crate::{
    core::{
        app::{CommandOutput, ExtensionHandler, HandlerContext},
        command::{Command, CommandKind},
    },
    runtime::entry,
};

pub struct OnboardExtension;

#[async_trait]
impl ExtensionHandler for OnboardExtension {
    fn command_kinds(&self) -> &'static [CommandKind] {
        &[CommandKind::Onboard]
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
    use crate::core::{
        command::CommandKind, events::EventBus, session::InMemorySessionStore, state::CoreState,
    };

    use super::*;

    #[test]
    fn declares_only_onboard_kind() {
        let extension = OnboardExtension;
        assert_eq!(extension.command_kinds(), &[CommandKind::Onboard]);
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
