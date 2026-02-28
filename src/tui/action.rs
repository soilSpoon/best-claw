#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Quit,
    RotateFocus,
    EnterCommandMode,
    CancelCommandMode,
    SubmitCommand,
    InputChar(char),
    DeleteChar,
    RefreshResources,
    Tick,
    LogLine(String),
    Noop,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    SendControl(String),
}
