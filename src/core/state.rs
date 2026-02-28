use crate::core::commands::Command;

#[derive(Debug, Clone, Default)]
pub struct CoreState {
    pub last_command: Option<Command>,
}
