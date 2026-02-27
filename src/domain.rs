use clap::{Parser, Subcommand};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum AppCommand {
    Onboard,
    AuthLogin,
    ConfigCheck,
    PairingList,
    PairingApprove(String),
    Gateway,
    GatewayCore,
    Tui,
}

#[derive(Parser)]
#[command(name = "best-claw")]
struct Cli {
    #[command(subcommand)]
    command: Option<CliCommand>,
}

#[derive(Subcommand)]
enum CliCommand {
    Onboard,
    Auth,
    Gateway,
    GatewayCore,
    Config {
        #[command(subcommand)]
        command: Option<ConfigCommand>,
    },
    Pairing {
        #[command(subcommand)]
        command: PairingCommand,
    },
}

#[derive(Subcommand)]
enum ConfigCommand {
    Check,
}

#[derive(Subcommand)]
enum PairingCommand {
    List,
    Approve { code: String },
}

pub(crate) fn parse_command(args: &[String]) -> Result<AppCommand, String> {
    let Some(first) = args.get(1).map(String::as_str) else {
        return Ok(AppCommand::Tui);
    };

    if first != "onboard"
        && first != "auth"
        && first != "gateway"
        && first != "gateway-core"
        && first != "config"
        && first != "pairing"
    {
        return Ok(AppCommand::Tui);
    }

    let cli = Cli::try_parse_from(args).map_err(|err| err.to_string())?;
    match cli.command {
        Some(CliCommand::Onboard) => Ok(AppCommand::Onboard),
        Some(CliCommand::Auth) => Ok(AppCommand::AuthLogin),
        Some(CliCommand::Gateway) => Ok(AppCommand::Gateway),
        Some(CliCommand::GatewayCore) => Ok(AppCommand::GatewayCore),
        Some(CliCommand::Config {
            command: Some(ConfigCommand::Check),
        }) => Ok(AppCommand::ConfigCheck),
        Some(CliCommand::Config { command: None }) => Ok(AppCommand::Tui),
        Some(CliCommand::Pairing {
            command: PairingCommand::List,
        }) => Ok(AppCommand::PairingList),
        Some(CliCommand::Pairing {
            command: PairingCommand::Approve { code },
        }) => Ok(AppCommand::PairingApprove(code.trim().to_string())),
        None => Ok(AppCommand::Tui),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct PairingFile {
    pub telegram: PairingTelegramSection,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub(crate) struct PairingTelegramSection {
    #[serde(default)]
    pub approved_ids: Vec<i64>,
    #[serde(default)]
    pub pending: Vec<TelegramPendingPairing>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct TelegramPendingPairing {
    pub code: String,
    pub sender_id: i64,
    pub chat_id: String,
    pub created_at_epoch_secs: u64,
}

pub(crate) fn approve_pairing_code(payload: &mut PairingFile, code: &str) -> Option<i64> {
    let index = payload
        .telegram
        .pending
        .iter()
        .position(|entry| entry.code == code)?;

    let pending = payload.telegram.pending.remove(index);
    if !payload.telegram.approved_ids.contains(&pending.sender_id) {
        payload.telegram.approved_ids.push(pending.sender_id);
    }

    Some(pending.sender_id)
}

pub(crate) fn format_pairing_pending_lines(payload: &PairingFile) -> String {
    if payload.telegram.pending.is_empty() {
        return "No pending telegram pairing requests.".to_string();
    }

    payload
        .telegram
        .pending
        .iter()
        .map(|entry| {
            format!(
                "code={} sender_id={} chat_id={}",
                entry.code, entry.sender_id, entry.chat_id
            )
        })
        .collect::<Vec<String>>()
        .join("\n")
}

pub(crate) enum GatewayControlCommand {
    PairingList,
    PairingApprove(String),
    ModelSet(String),
    AuthLogin,
    Status,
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

    None
}

pub(crate) fn compose_profile_system_prompt(
    agents: &str,
    soul: &str,
    user: &str,
    identity: &str,
) -> String {
    format!(
        "# Profile Context\n\n## AGENTS\n{agents}\n\n## SOUL\n{soul}\n\n## USER\n{user}\n\n## IDENTITY\n{identity}"
    )
}

pub(crate) fn compose_turn_input(
    sender_id: i64,
    chat_id: &str,
    dm_policy: &str,
    text: &str,
) -> String {
    format!(
        "[turn_context]\nsender_id={sender_id}\nchat_id={chat_id}\ndm_policy={dm_policy}\n[/turn_context]\n\n[message]\n{text}"
    )
}

#[cfg(test)]
mod tests {
    use super::{
        AppCommand, GatewayControlCommand, PairingFile, PairingTelegramSection,
        TelegramPendingPairing, approve_pairing_code, compose_profile_system_prompt,
        compose_turn_input, format_pairing_pending_lines, parse_command,
        parse_gateway_control_command,
    };

    #[test]
    fn defaults_to_tui_without_subcommand() {
        let args = vec!["best-claw".to_string()];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::Tui);
    }

    #[test]
    fn parses_pairing_approve() {
        let args = vec![
            "best-claw".to_string(),
            "pairing".to_string(),
            "approve".to_string(),
            "ABCD1234".to_string(),
        ];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::PairingApprove("ABCD1234".to_string()));
    }

    #[test]
    fn parses_onboard() {
        let args = vec!["best-claw".to_string(), "onboard".to_string()];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::Onboard);
    }

    #[test]
    fn parses_auth_login() {
        let args = vec!["best-claw".to_string(), "auth".to_string()];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::AuthLogin);
    }

    #[test]
    fn parses_gateway() {
        let args = vec!["best-claw".to_string(), "gateway".to_string()];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::Gateway);
    }

    #[test]
    fn parses_gateway_core() {
        let args = vec!["best-claw".to_string(), "gateway-core".to_string()];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::GatewayCore);
    }

    #[test]
    fn compose_profile_prompt_uses_fixed_order() {
        let rendered = compose_profile_system_prompt("A", "S", "U", "I");
        assert_eq!(
            rendered,
            "# Profile Context\n\n## AGENTS\nA\n\n## SOUL\nS\n\n## USER\nU\n\n## IDENTITY\nI"
        );
    }

    #[test]
    fn compose_turn_input_includes_dynamic_context() {
        let rendered = compose_turn_input(42, "chat-1", "pairing", "hello");
        assert!(rendered.contains("sender_id=42"));
        assert!(rendered.contains("chat_id=chat-1"));
        assert!(rendered.contains("dm_policy=pairing"));
        assert!(rendered.ends_with("[message]\nhello"));
    }

    #[test]
    fn parses_gateway_control_pairing_approve() {
        let cmd = parse_gateway_control_command("/pairing approve CODE123").expect("command");
        match cmd {
            GatewayControlCommand::PairingApprove(code) => assert_eq!(code, "CODE123"),
            _ => panic!("unexpected command"),
        }
    }

    #[test]
    fn approve_pairing_promotes_sender_and_removes_pending() {
        let mut payload = PairingFile {
            telegram: PairingTelegramSection {
                approved_ids: vec![],
                pending: vec![TelegramPendingPairing {
                    code: "A1".to_string(),
                    sender_id: 7,
                    chat_id: "chat".to_string(),
                    created_at_epoch_secs: 1,
                }],
            },
        };

        let sender = approve_pairing_code(&mut payload, "A1");
        assert_eq!(sender, Some(7));
        assert!(payload.telegram.pending.is_empty());
        assert_eq!(payload.telegram.approved_ids, vec![7]);
    }

    #[test]
    fn pairing_lines_formats_pending_entries() {
        let payload = PairingFile {
            telegram: PairingTelegramSection {
                approved_ids: vec![],
                pending: vec![TelegramPendingPairing {
                    code: "A1".to_string(),
                    sender_id: 7,
                    chat_id: "chat".to_string(),
                    created_at_epoch_secs: 1,
                }],
            },
        };

        let rendered = format_pairing_pending_lines(&payload);
        assert!(rendered.contains("code=A1"));
        assert!(rendered.contains("sender_id=7"));
    }
}
