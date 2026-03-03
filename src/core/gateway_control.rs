#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) enum GatewayControlKind {
    PairingList,
    PairingApprove,
    ModelSet,
    AuthLogin,
    Status,
    PendingList,
    SkillsAddTemplate,
    SkillsPending,
    SkillsApprove,
}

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

impl GatewayControlCommand {
    pub(crate) fn kind(&self) -> GatewayControlKind {
        match self {
            Self::PairingList => GatewayControlKind::PairingList,
            Self::PairingApprove(_) => GatewayControlKind::PairingApprove,
            Self::ModelSet(_) => GatewayControlKind::ModelSet,
            Self::AuthLogin => GatewayControlKind::AuthLogin,
            Self::Status => GatewayControlKind::Status,
            Self::PendingList => GatewayControlKind::PendingList,
            Self::SkillsAddTemplate(_) => GatewayControlKind::SkillsAddTemplate,
            Self::SkillsPending => GatewayControlKind::SkillsPending,
            Self::SkillsApprove(_) => GatewayControlKind::SkillsApprove,
        }
    }
}

impl GatewayControlKind {
    pub(crate) fn is_session_mutating(self) -> bool {
        matches!(
            self,
            Self::PairingList | Self::PairingApprove | Self::AuthLogin
        )
    }
}

pub(crate) fn parse_gateway_control_command(text: &str) -> Option<GatewayControlCommand> {
    let trimmed = text.trim();

    if trimmed == "/pairing list" || trimmed == "pairing list" {
        return Some(GatewayControlCommand::PairingList);
    }

    for prefix in ["/pairing approve ", "pairing approve "] {
        if let Some(code) = trimmed.strip_prefix(prefix) {
            let code = code.trim();
            if !code.is_empty() {
                return Some(GatewayControlCommand::PairingApprove(code.to_string()));
            }
        }
    }

    for prefix in ["/model set ", "model set "] {
        if let Some(model) = trimmed.strip_prefix(prefix) {
            let model = model.trim();
            if !model.is_empty() {
                return Some(GatewayControlCommand::ModelSet(model.to_string()));
            }
        }
    }

    if trimmed == "/auth" || trimmed == "auth" {
        return Some(GatewayControlCommand::AuthLogin);
    }

    if trimmed == "/status" || trimmed == "status" {
        return Some(GatewayControlCommand::Status);
    }

    if trimmed == "/pending list" || trimmed == "pending list" {
        return Some(GatewayControlCommand::PendingList);
    }

    for prefix in ["/skills add-template ", "skills add-template "] {
        if let Some(name) = trimmed.strip_prefix(prefix) {
            let name = name.trim();
            if !name.is_empty() {
                return Some(GatewayControlCommand::SkillsAddTemplate(name.to_string()));
            }
        }
    }

    if trimmed == "/skills pending" || trimmed == "skills pending" {
        return Some(GatewayControlCommand::SkillsPending);
    }

    for prefix in ["/skills approve ", "skills approve "] {
        if let Some(code) = trimmed.strip_prefix(prefix) {
            let code = code.trim();
            if !code.is_empty() {
                return Some(GatewayControlCommand::SkillsApprove(code.to_string()));
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::{GatewayControlCommand, parse_gateway_control_command};

    #[test]
    fn parses_pairing_commands() {
        assert_eq!(
            parse_gateway_control_command("/pairing list"),
            Some(GatewayControlCommand::PairingList)
        );
        assert_eq!(
            parse_gateway_control_command("pairing approve ABC123"),
            Some(GatewayControlCommand::PairingApprove("ABC123".to_string()))
        );
    }

    #[test]
    fn parses_model_auth_status_and_pending_commands() {
        assert_eq!(
            parse_gateway_control_command("/model set gpt-5"),
            Some(GatewayControlCommand::ModelSet("gpt-5".to_string()))
        );
        assert_eq!(
            parse_gateway_control_command("/auth"),
            Some(GatewayControlCommand::AuthLogin)
        );
        assert_eq!(
            parse_gateway_control_command("status"),
            Some(GatewayControlCommand::Status)
        );
        assert_eq!(
            parse_gateway_control_command("/pending list"),
            Some(GatewayControlCommand::PendingList)
        );
    }

    #[test]
    fn parses_skills_add_template_command() {
        assert_eq!(
            parse_gateway_control_command("/skills add-template planner"),
            Some(GatewayControlCommand::SkillsAddTemplate(
                "planner".to_string()
            ))
        );
    }

    #[test]
    fn parses_skills_pending_and_approve_commands() {
        assert_eq!(
            parse_gateway_control_command("/skills pending"),
            Some(GatewayControlCommand::SkillsPending)
        );
        assert_eq!(
            parse_gateway_control_command("skills approve abcd1234"),
            Some(GatewayControlCommand::SkillsApprove("abcd1234".to_string()))
        );
    }

    #[test]
    fn rejects_invalid_or_incomplete_commands() {
        assert_eq!(parse_gateway_control_command(""), None);
        assert_eq!(parse_gateway_control_command("/pairing approve   "), None);
        assert_eq!(parse_gateway_control_command("/model set   "), None);
        assert_eq!(parse_gateway_control_command("/skills approve   "), None);
    }
}
