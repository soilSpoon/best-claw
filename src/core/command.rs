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
