#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandKind {
    Onboard,
    AuthLogin,
    ConfigCheck,
    PairingList,
    PairingApprove,
    Gateway,
    GatewayCore,
    Tui,
    SkillsList,
    SkillsAdd,
    SkillsPending,
    SkillsApprove,
    SkillsRemove,
    SkillsShow,
    SkillsUpdate,
    SkillsFind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Onboard,
    AuthLogin,
    ConfigCheck,
    PairingList,
    PairingApprove(String),
    Gateway,
    GatewayCore,
    Tui,
    SkillsList {
        json: bool,
    },
    SkillsAdd {
        name: String,
        path: Option<String>,
        template: bool,
    },
    SkillsPending,
    SkillsApprove {
        code: String,
    },
    SkillsRemove {
        name: String,
    },
    SkillsShow {
        name: String,
    },
    SkillsUpdate {
        name: String,
        path: String,
    },
    SkillsFind {
        query: String,
        limit: Option<u32>,
        json: bool,
    },
}

impl Command {
    pub fn kind(&self) -> CommandKind {
        match self {
            Self::Onboard => CommandKind::Onboard,
            Self::AuthLogin => CommandKind::AuthLogin,
            Self::ConfigCheck => CommandKind::ConfigCheck,
            Self::PairingList => CommandKind::PairingList,
            Self::PairingApprove(_) => CommandKind::PairingApprove,
            Self::Gateway => CommandKind::Gateway,
            Self::GatewayCore => CommandKind::GatewayCore,
            Self::Tui => CommandKind::Tui,
            Self::SkillsList { .. } => CommandKind::SkillsList,
            Self::SkillsAdd { .. } => CommandKind::SkillsAdd,
            Self::SkillsPending => CommandKind::SkillsPending,
            Self::SkillsApprove { .. } => CommandKind::SkillsApprove,
            Self::SkillsRemove { .. } => CommandKind::SkillsRemove,
            Self::SkillsShow { .. } => CommandKind::SkillsShow,
            Self::SkillsUpdate { .. } => CommandKind::SkillsUpdate,
            Self::SkillsFind { .. } => CommandKind::SkillsFind,
        }
    }
}
