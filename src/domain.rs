use clap::{Parser, Subcommand};

pub(crate) type AppCommand = crate::runtime::command::Command;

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

#[cfg(test)]
mod tests {
    use super::{AppCommand, parse_command};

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
    fn defaults_to_tui_with_config_without_subcommand() {
        let args = vec!["best-claw".to_string(), "config".to_string()];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::Tui);
    }

    #[test]
    fn errors_on_unknown_subcommand() {
        let args = vec!["best-claw".to_string(), "unknown".to_string()];
        let result = parse_command(&args);
        assert!(result.is_err(), "expected error for unknown subcommand");
    }

    #[test]
    fn errors_on_unknown_config_subcommand() {
        let args = vec![
            "best-claw".to_string(),
            "config".to_string(),
            "unknown".to_string(),
        ];
        let result = parse_command(&args);
        assert!(
            result.is_err(),
            "expected error for unknown config subcommand"
        );
    }
}
