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
    Skills {
        #[command(subcommand)]
        command: SkillsCommand,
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

#[derive(Subcommand)]
enum SkillsCommand {
    List {
        #[arg(long)]
        json: bool,
    },
    Find {
        query: String,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        json: bool,
    },
    Add {
        name: String,
        path: Option<String>,
        #[arg(long)]
        template: bool,
    },
    Pending,
    Approve {
        code: String,
    },
    Remove {
        name: String,
    },
    Show {
        name: String,
    },
    Update {
        name: String,
        path: String,
    },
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
        Some(CliCommand::Skills {
            command: SkillsCommand::List { json },
        }) => Ok(AppCommand::SkillsList { json }),
        Some(CliCommand::Skills {
            command: SkillsCommand::Find { query, limit, json },
        }) => Ok(AppCommand::SkillsFind {
            query: query.trim().to_string(),
            limit,
            json,
        }),
        Some(CliCommand::Skills {
            command:
                SkillsCommand::Add {
                    name,
                    path,
                    template,
                },
        }) => Ok(AppCommand::SkillsAdd {
            name: name.trim().to_string(),
            path: path.map(|value| value.trim().to_string()),
            template,
        }),
        Some(CliCommand::Skills {
            command: SkillsCommand::Pending,
        }) => Ok(AppCommand::SkillsPending),
        Some(CliCommand::Skills {
            command: SkillsCommand::Approve { code },
        }) => Ok(AppCommand::SkillsApprove {
            code: code.trim().to_string(),
        }),
        Some(CliCommand::Skills {
            command: SkillsCommand::Remove { name },
        }) => Ok(AppCommand::SkillsRemove {
            name: name.trim().to_string(),
        }),
        Some(CliCommand::Skills {
            command: SkillsCommand::Show { name },
        }) => Ok(AppCommand::SkillsShow {
            name: name.trim().to_string(),
        }),
        Some(CliCommand::Skills {
            command: SkillsCommand::Update { name, path },
        }) => Ok(AppCommand::SkillsUpdate {
            name: name.trim().to_string(),
            path: path.trim().to_string(),
        }),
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
    fn parses_skills_list() {
        let args = vec![
            "best-claw".to_string(),
            "skills".to_string(),
            "list".to_string(),
        ];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::SkillsList { json: false });
    }

    #[test]
    fn parses_skills_add() {
        let args = vec![
            "best-claw".to_string(),
            "skills".to_string(),
            "add".to_string(),
            "calendar".to_string(),
            "/tmp/calendar.md".to_string(),
        ];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(
            command,
            AppCommand::SkillsAdd {
                name: "calendar".to_string(),
                path: Some("/tmp/calendar.md".to_string()),
                template: false,
            }
        );
    }

    #[test]
    fn parses_skills_add_template() {
        let args = vec![
            "best-claw".to_string(),
            "skills".to_string(),
            "add".to_string(),
            "calendar".to_string(),
            "--template".to_string(),
        ];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(
            command,
            AppCommand::SkillsAdd {
                name: "calendar".to_string(),
                path: None,
                template: true,
            }
        );
    }

    #[test]
    fn parses_skills_pending() {
        let args = vec![
            "best-claw".to_string(),
            "skills".to_string(),
            "pending".to_string(),
        ];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::SkillsPending);
    }

    #[test]
    fn parses_skills_approve() {
        let args = vec![
            "best-claw".to_string(),
            "skills".to_string(),
            "approve".to_string(),
            "a1b2c3d4".to_string(),
        ];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(
            command,
            AppCommand::SkillsApprove {
                code: "a1b2c3d4".to_string(),
            }
        );
    }

    #[test]
    fn parses_skills_list_json() {
        let args = vec![
            "best-claw".to_string(),
            "skills".to_string(),
            "list".to_string(),
            "--json".to_string(),
        ];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(command, AppCommand::SkillsList { json: true });
    }

    #[test]
    fn parses_skills_find() {
        let args = vec![
            "best-claw".to_string(),
            "skills".to_string(),
            "find".to_string(),
            "calendar automation".to_string(),
            "--limit".to_string(),
            "7".to_string(),
            "--json".to_string(),
        ];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(
            command,
            AppCommand::SkillsFind {
                query: "calendar automation".to_string(),
                limit: Some(7),
                json: true,
            }
        );
    }

    #[test]
    fn parses_skills_find_without_limit() {
        let args = vec![
            "best-claw".to_string(),
            "skills".to_string(),
            "find".to_string(),
            "github".to_string(),
        ];
        let command = parse_command(&args).expect("command parse");
        assert_eq!(
            command,
            AppCommand::SkillsFind {
                query: "github".to_string(),
                limit: None,
                json: false,
            }
        );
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
