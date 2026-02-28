use crate::runtime::command::Command;

#[derive(Debug, Clone, Default)]
pub struct CoreState {
    pub last_command: Option<Command>,
}
