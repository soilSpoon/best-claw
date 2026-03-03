use async_trait::async_trait;

use crate::{
    core::{
        app::{CommandOutput, ExtensionHandler, HandlerContext},
        command::{Command, CommandKind},
    },
    runtime::entry,
};

pub struct ConfigExtension;

#[async_trait]
impl ExtensionHandler for ConfigExtension {
    fn command_kinds(&self) -> &'static [CommandKind] {
        &[CommandKind::ConfigCheck]
    }

    async fn handle(&self, command: Command, _ctx: HandlerContext<'_>) -> CommandOutput {
        match command {
            Command::ConfigCheck => entry::run_config_check(),
            _ => (1, "unsupported command for config extension".to_string()),
        }
    }
}
