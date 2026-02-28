//! Tool specification and payload conversion.

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Tool specification for LLM function calling.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

impl ToolSpec {
    pub fn new(name: impl Into<String>, description: impl Into<String>, parameters: Value) -> Self {
        Self {
            name: name.into(),
            description: description.into(),
            parameters,
        }
    }
}

/// Alias for ToolSpec for driver compatibility.
pub type ToolDefinition = ToolSpec;

/// Tool choice configuration.
#[derive(Debug, Clone)]
pub enum ToolChoice {
    Auto,
    None,
    Required,
    Function { name: String },
}

/// Tool parameters schema.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolParameters {
    #[serde(rename = "type")]
    pub schema_type: String,
    pub properties: Value,
    #[serde(default)]
    pub required: Vec<String>,
}

/// Structured tool payload for drivers.
#[derive(Debug, Clone, Default)]
pub struct ToolsPayload {
    pub tools: Vec<ToolSpec>,
    pub tool_choice: Option<ToolChoice>,
}

impl ToolsPayload {
    pub fn new(tools: Vec<ToolSpec>) -> Self {
        Self {
            tools,
            tool_choice: None,
        }
    }

    pub fn with_choice(mut self, choice: ToolChoice) -> Self {
        self.tool_choice = Some(choice);
        self
    }

    pub fn is_empty(&self) -> bool {
        self.tools.is_empty()
    }

    /// Convert to OpenAI-compatible tools array.
    pub fn as_openai(&self) -> Vec<Value> {
        self.tools
            .iter()
            .map(|t| {
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect()
    }
}

/// Provider-specific tool payload formats (for serialization).
#[derive(Debug, Clone)]
pub enum ToolsFormat {
    /// OpenAI function calling format.
    OpenAI { tools: Vec<Value> },
    /// Anthropic tool format.
    Anthropic { tools: Vec<Value> },
    /// Gemini function declarations.
    Gemini { function_declarations: Vec<Value> },
    /// Prompt-guided fallback for providers without native tool support.
    PromptGuided { instructions: String },
}

impl ToolsFormat {
    /// Convert tools to OpenAI format.
    pub fn to_openai(tools: &[ToolSpec]) -> Self {
        let tools = tools
            .iter()
            .map(|t| {
                serde_json::json!({
                    "type": "function",
                    "function": {
                        "name": t.name,
                        "description": t.description,
                        "parameters": t.parameters,
                    }
                })
            })
            .collect();
        Self::OpenAI { tools }
    }

    /// Convert tools to Anthropic format.
    pub fn to_anthropic(tools: &[ToolSpec]) -> Self {
        let tools = tools
            .iter()
            .map(|t| {
                serde_json::json!({
                    "name": t.name,
                    "description": t.description,
                    "input_schema": t.parameters,
                })
            })
            .collect();
        Self::Anthropic { tools }
    }

    /// Convert tools to Gemini format.
    pub fn to_gemini(tools: &[ToolSpec]) -> Self {
        let declarations = tools
            .iter()
            .map(|t| {
                serde_json::json!({
                    "name": t.name,
                    "description": t.description,
                    "parameters": t.parameters,
                })
            })
            .collect();
        Self::Gemini {
            function_declarations: declarations,
        }
    }

    /// Generate prompt-guided instructions for providers without native tool support.
    pub fn to_prompt_guided(tools: &[ToolSpec]) -> Self {
        let mut instructions = String::from(
            "# Tool Use Protocol\n\n\
             You have access to the following tools. To use a tool, respond with a JSON block:\n\n\
             ```json\n\
             {\"tool\": \"tool_name\", \"arguments\": {\"param\": \"value\"}}\n\
             ```\n\n\
             ## Available Tools\n\n",
        );

        for tool in tools {
            instructions.push_str(&format!("### {}\n", tool.name));
            instructions.push_str(&format!("{}\n\n", tool.description));
            instructions.push_str(&format!("Parameters: `{}`\n\n", tool.parameters));
        }

        Self::PromptGuided { instructions }
    }

    /// Get as OpenAI tools array if applicable.
    pub fn as_openai(&self) -> Option<&[Value]> {
        match self {
            Self::OpenAI { tools } => Some(tools),
            _ => None,
        }
    }

    /// Get prompt instructions if applicable.
    pub fn as_prompt(&self) -> Option<&str> {
        match self {
            Self::PromptGuided { instructions } => Some(instructions),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tool() -> ToolSpec {
        ToolSpec::new(
            "search",
            "Search the web",
            serde_json::json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query" }
                },
                "required": ["query"]
            }),
        )
    }

    #[test]
    fn test_to_openai() {
        let tools = vec![sample_tool()];
        let payload = ToolsFormat::to_openai(&tools);

        if let ToolsFormat::OpenAI { tools } = payload {
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0]["type"], "function");
            assert_eq!(tools[0]["function"]["name"], "search");
        } else {
            panic!("Expected OpenAI payload");
        }
    }

    #[test]
    fn test_to_anthropic() {
        let tools = vec![sample_tool()];
        let payload = ToolsFormat::to_anthropic(&tools);

        if let ToolsFormat::Anthropic { tools } = payload {
            assert_eq!(tools.len(), 1);
            assert_eq!(tools[0]["name"], "search");
            assert!(tools[0].get("input_schema").is_some());
        } else {
            panic!("Expected Anthropic payload");
        }
    }

    #[test]
    fn test_to_prompt_guided() {
        let tools = vec![sample_tool()];
        let payload = ToolsFormat::to_prompt_guided(&tools);

        if let ToolsFormat::PromptGuided { instructions } = payload {
            assert!(instructions.contains("search"));
            assert!(instructions.contains("Tool Use Protocol"));
        } else {
            panic!("Expected PromptGuided payload");
        }
    }

    #[test]
    fn test_tools_payload() {
        let tools = vec![sample_tool()];
        let payload = ToolsPayload::new(tools);
        assert!(!payload.is_empty());

        let empty = ToolsPayload::default();
        assert!(empty.is_empty());
    }

    #[test]
    fn test_tools_payload_with_choice_and_as_openai() {
        let payload = ToolsPayload::new(vec![sample_tool()]).with_choice(ToolChoice::Required);
        let openai = payload.as_openai();
        assert_eq!(openai.len(), 1);
        assert_eq!(openai[0]["function"]["name"], "search");
    }

    #[test]
    fn test_tools_format_gemini_and_accessors() {
        let tools = vec![sample_tool()];
        let gemini = ToolsFormat::to_gemini(&tools);
        match gemini {
            ToolsFormat::Gemini {
                function_declarations,
            } => {
                assert_eq!(function_declarations.len(), 1);
                assert_eq!(function_declarations[0]["name"], "search");
            }
            _ => panic!("Expected Gemini payload"),
        }

        let openai = ToolsFormat::to_openai(&tools);
        assert!(openai.as_openai().is_some());
        assert!(openai.as_prompt().is_none());

        let prompt = ToolsFormat::to_prompt_guided(&tools);
        assert!(prompt.as_openai().is_none());
        assert!(prompt.as_prompt().is_some());
    }

    #[test]
    fn test_tool_choice_variants_constructible() {
        let auto = ToolChoice::Auto;
        let none = ToolChoice::None;
        let required = ToolChoice::Required;
        let function = ToolChoice::Function {
            name: "search".to_string(),
        };

        assert!(matches!(auto, ToolChoice::Auto));
        assert!(matches!(none, ToolChoice::None));
        assert!(matches!(required, ToolChoice::Required));
        if let ToolChoice::Function { name } = function {
            assert_eq!(name, "search");
        } else {
            panic!("Expected function variant");
        }
    }
}
