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

pub struct TuiExtension;

#[async_trait]
impl ExtensionHandler for TuiExtension {
    fn handles(&self, command: &Command) -> bool {
        matches!(command, Command::Tui)
    }

    async fn handle(
        &self,
        command: Command,
        _event_bus: &EventBus,
        _state: &tokio::sync::Mutex<AppState>,
    ) -> CommandOutput {
        match command {
            Command::Tui => app::run_tui_command().await,
            _ => (1, "unsupported command for tui extension".to_string()),
        }
    }
}
