use std::collections::HashMap;

use async_trait::async_trait;

use crate::{
    kernel::{ToolRegistryPort, ToolSpec, ToolsPayload},
    runtime::{
        command::Command,
        core::{CommandOutput, ExtensionHandler, HandlerContext},
        entry,
        skills::SkillDescriptor,
        skills_registry::search_registry_skills,
    },
};

enum SkillToolHandler {
    Local {
        skill: SkillDescriptor,
        body: String,
    },
    FindSkills,
}

pub(crate) struct SkillToolRegistry {
    tools: Vec<ToolSpec>,
    handlers: HashMap<String, SkillToolHandler>,
}

impl SkillToolRegistry {
    pub fn from_skills(skills: &[SkillDescriptor]) -> Self {
        let mut tools = Vec::new();
        let mut handlers = HashMap::new();

        tools.push(ToolSpec::new(
            "find_skills",
            "Search skills registry by capability keywords and return install candidates.",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Capability query like 'calendar', 'github issues', 'jira automation'."
                    },
                    "limit": {
                        "type": "integer",
                        "description": "Maximum results (1-20, default 5)."
                    }
                },
                "required": ["query"]
            }),
        ));
        handlers.insert("find_skills".to_string(), SkillToolHandler::FindSkills);

        for skill in skills {
            let tool_name = format!("skill_{}", skill.name.replace('-', "_"));
            tools.push(ToolSpec::new(
                tool_name.clone(),
                format!(
                    "Run skill {} (version {}, source {}).",
                    skill.name, skill.version, skill.source
                ),
                serde_json::json!({
                    "type": "object",
                    "properties": {
                        "input": {
                            "type": "string",
                            "description": format!("Input for skill {}", skill.name)
                        }
                    },
                    "required": ["input"]
                }),
            ));

            let body = if let Some(inline) = &skill.inline_body {
                inline.clone()
            } else {
                std::fs::read_to_string(&skill.source)
                    .unwrap_or_else(|err| format!("failed loading skill {}: {err}", skill.name))
            };
            handlers.insert(
                tool_name,
                SkillToolHandler::Local {
                    skill: skill.clone(),
                    body,
                },
            );
        }

        Self { tools, handlers }
    }

    pub(crate) fn execute_skill_call(
        &self,
        tool_name: &str,
        arguments: &serde_json::Value,
    ) -> String {
        match self.handlers.get(tool_name) {
            Some(SkillToolHandler::Local { skill, body }) => {
                let input = arguments
                    .get("input")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default();
                serde_json::json!({
                    "ok": true,
                    "skill": {
                        "name": skill.name,
                        "version": skill.version,
                        "source": skill.source,
                    },
                    "input": input,
                    "content_markdown": body,
                })
                .to_string()
            }
            Some(SkillToolHandler::FindSkills) => {
                let query = arguments
                    .get("query")
                    .and_then(|value| value.as_str())
                    .unwrap_or_default()
                    .trim()
                    .to_string();
                if query.is_empty() {
                    return serde_json::json!({
                        "ok": false,
                        "error": "query is required"
                    })
                    .to_string();
                }

                let limit = arguments
                    .get("limit")
                    .and_then(|value| value.as_u64())
                    .map(|value| value as u32);
                match search_registry_skills(&query, limit) {
                    Ok(results) => {
                        let payload = results
                            .iter()
                            .map(|skill| {
                                serde_json::json!({
                                    "name": skill.name,
                                    "version": skill.version,
                                    "author": skill.author,
                                    "summary": skill.summary,
                                    "source": skill.source_url,
                                    "install_hint": format!("download source then run: best-claw skills add {} <path>", skill.name),
                                })
                            })
                            .collect::<Vec<serde_json::Value>>();
                        serde_json::json!({
                            "ok": true,
                            "query": query,
                            "results": payload,
                        })
                        .to_string()
                    }
                    Err(err) => serde_json::json!({
                        "ok": false,
                        "error": format!("failed searching skills registry: {err}"),
                    })
                    .to_string(),
                }
            }
            None => serde_json::json!({
                "ok": false,
                "error": format!("unknown skill tool '{tool_name}'")
            })
            .to_string(),
        }
    }
}

impl ToolRegistryPort for SkillToolRegistry {
    fn tools_for_message(
        &self,
        _sender_id: i64,
        _sender_text_id: &str,
        _chat_id: &str,
        _text: &str,
    ) -> ToolsPayload {
        ToolsPayload::new(self.tools.clone())
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

pub struct SkillsExtension;

#[async_trait]
impl ExtensionHandler for SkillsExtension {
    fn handles(&self, command: &Command) -> bool {
        matches!(
            command,
            Command::SkillsList { .. }
                | Command::SkillsFind { .. }
                | Command::SkillsAdd { .. }
                | Command::SkillsPending
                | Command::SkillsApprove { .. }
                | Command::SkillsRemove { .. }
                | Command::SkillsShow { .. }
                | Command::SkillsUpdate { .. }
        )
    }

    async fn handle(&self, command: Command, _ctx: HandlerContext<'_>) -> CommandOutput {
        match command {
            Command::SkillsList { json } => entry::run_skills_list(json),
            Command::SkillsFind { query, limit, json } => {
                entry::run_skills_find(&query, limit, json)
            }
            Command::SkillsAdd {
                name,
                path,
                template,
            } => entry::run_skills_add(&name, path.as_deref(), template),
            Command::SkillsPending => entry::run_skills_pending(),
            Command::SkillsApprove { code } => entry::run_skills_approve(&code),
            Command::SkillsRemove { name } => entry::run_skills_remove(&name),
            Command::SkillsShow { name } => entry::run_skills_show(&name),
            Command::SkillsUpdate { name, path } => entry::run_skills_update(&name, &path),
            _ => (1, "unsupported command for skills extension".to_string()),
        }
    }
}
