use crate::{kernel::{ToolRegistryPort, ToolSpec, ToolsPayload}, runtime::skills::SkillDescriptor};

pub(crate) struct SkillToolRegistry {
    tools: Vec<ToolSpec>,
    skills: Vec<SkillDescriptor>,
    skill_bodies: Vec<String>,
}

impl SkillToolRegistry {
    pub fn from_skills(skills: &[SkillDescriptor]) -> Self {
        let mut tools = Vec::new();
        let mut local_skills = Vec::new();
        let mut skill_bodies = Vec::new();

        for skill in skills {
            tools.push(ToolSpec::new(
                format!("skill_{}", skill.name.replace('-', "_")),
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

            local_skills.push(skill.clone());
            let body = std::fs::read_to_string(&skill.source)
                .unwrap_or_else(|err| format!("failed loading skill {}: {err}", skill.name));
            skill_bodies.push(body);
        }

        Self {
            tools,
            skills: local_skills,
            skill_bodies,
        }
    }

    pub(crate) fn execute_skill_call(&self, tool_name: &str, arguments: &serde_json::Value) -> String {
        let Some(idx) = self.tools.iter().position(|tool| tool.name == tool_name) else {
            return serde_json::json!({
                "ok": false,
                "error": format!("unknown skill tool '{tool_name}'")
            })
            .to_string();
        };

        let input = arguments
            .get("input")
            .and_then(|value| value.as_str())
            .unwrap_or_default();
        let skill = &self.skills[idx];
        let body = &self.skill_bodies[idx];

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
