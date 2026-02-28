use async_trait::async_trait;

use crate::{
    app,
    core::{
        commands::Command,
        events::EventBus,
        runtime::{CommandOutput, ExtensionHandler},
        state::AppState,
    },
};

pub struct OnboardExtension;

#[async_trait]
impl ExtensionHandler for OnboardExtension {
    fn handles(&self, command: &Command) -> bool {
        matches!(command, Command::Onboard)
    }

    async fn handle(
        &self,
        command: Command,
        _event_bus: &EventBus,
        _state: &tokio::sync::Mutex<AppState>,
    ) -> CommandOutput {
        match command {
            Command::Onboard => app::run_onboard_command().await,
            _ => (1, "unsupported command for onboard extension".to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_only_onboard() {
        let extension = OnboardExtension;
        assert!(extension.handles(&Command::Onboard));
        assert!(!extension.handles(&Command::AuthLogin));
    }

    #[tokio::test]
    async fn handle_unsupported_command_returns_error() {
        let extension = OnboardExtension;
        let event_bus = EventBus::new();
        let state = tokio::sync::Mutex::new(AppState::default());

        let result = extension
            .handle(Command::AuthLogin, &event_bus, &state)
            .await;

        assert_eq!(
            result,
            (1, "unsupported command for onboard extension".to_string())
        );
    }
}
