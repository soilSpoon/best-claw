#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GatewayControlCommand {
    PairingList,
    PairingApprove(String),
    ModelSet(String),
    AuthLogin,
    Status,
    SkillsAddTemplate(String),
    SkillsPending,
    SkillsApprove(String),
}
