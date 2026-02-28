use crate::core::commands::Command;

#[derive(Debug, Clone, Default)]
pub struct AppState {
    pub last_command: Option<Command>,
}
