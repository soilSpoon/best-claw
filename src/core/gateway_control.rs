#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GatewayControlCommand {
    PairingList,
    PairingApprove(String),
    ModelSet(String),
    AuthLogin,
    Status,
    PendingList,
    SkillsAddTemplate(String),
    SkillsPending,
    SkillsApprove(String),
}
