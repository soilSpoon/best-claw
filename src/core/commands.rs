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
}
