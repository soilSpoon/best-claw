use async_trait::async_trait;

use crate::{
    core::{
        app::{CommandOutput, ExtensionHandler, HandlerContext},
        command::{Command, CommandKind},
    },
    runtime::entry,
};

pub struct TuiExtension;

#[async_trait]
impl ExtensionHandler for TuiExtension {
    fn command_kinds(&self) -> &'static [CommandKind] {
        &[CommandKind::Tui]
    }

    async fn handle(&self, command: Command, _ctx: HandlerContext<'_>) -> CommandOutput {
        match command {
            Command::Tui => entry::run_tui_command().await,
            _ => (1, "unsupported command for tui extension".to_string()),
        }
    }
}
