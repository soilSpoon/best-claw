use async_trait::async_trait;

use crate::{
    app,
    core::{
        commands::Command,
        runtime::{CommandOutput, ExtensionHandler, HandlerContext},
    },
};

pub struct TuiExtension;

#[async_trait]
impl ExtensionHandler for TuiExtension {
    fn handles(&self, command: &Command) -> bool {
        matches!(command, Command::Tui)
    }

    async fn handle(&self, command: Command, _ctx: HandlerContext<'_>) -> CommandOutput {
        match command {
            Command::Tui => app::run_tui_command().await,
            _ => (1, "unsupported command for tui extension".to_string()),
        }
    }
}
