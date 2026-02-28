use async_trait::async_trait;

use crate::runtime::{
    command::Command,
    core::{CommandOutput, ExtensionHandler, HandlerContext},
    entry,
};

pub struct ConfigExtension;

#[async_trait]
impl ExtensionHandler for ConfigExtension {
    fn handles(&self, command: &Command) -> bool {
        matches!(command, Command::ConfigCheck)
    }

    async fn handle(&self, command: Command, _ctx: HandlerContext<'_>) -> CommandOutput {
        match command {
            Command::ConfigCheck => entry::run_config_check(),
            _ => (1, "unsupported command for config extension".to_string()),
        }
    }
}
