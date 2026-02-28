//! Core types for LLM provider interactions.

use serde::{Deserialize, Serialize};

/// Message role in a conversation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    System,
    User,
    Assistant,
    Tool,
}

/// A block of content within a message.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    Text {
        text: String,
    },
    ToolUse {
        id: String,
        name: String,
        input: serde_json::Value,
    },
    ToolResult {
        tool_use_id: String,
        content: String,
        is_error: bool,
    },
    Thinking {
        thinking: String,
    },
}

impl ContentBlock {
    pub fn text(s: impl Into<String>) -> Self {
        Self::Text { text: s.into() }
    }

    pub fn tool_use(
        id: impl Into<String>,
        name: impl Into<String>,
        input: serde_json::Value,
    ) -> Self {
        Self::ToolUse {
            id: id.into(),
            name: name.into(),
            input,
        }
    }

    pub fn tool_result(
        tool_use_id: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self::ToolResult {
            tool_use_id: tool_use_id.into(),
            content: content.into(),
            is_error,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::Text { text } => Some(text),
            _ => None,
        }
    }
}

/// A message in a conversation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Message {
    pub role: Role,
    pub content: Vec<ContentBlock>,
}

impl Message {
    pub fn new(role: Role, content: Vec<ContentBlock>) -> Self {
        Self { role, content }
    }

    pub fn system(text: impl Into<String>) -> Self {
        Self {
            role: Role::System,
            content: vec![ContentBlock::text(text)],
        }
    }

    pub fn user(text: impl Into<String>) -> Self {
        Self {
            role: Role::User,
            content: vec![ContentBlock::text(text)],
        }
    }

    pub fn assistant(text: impl Into<String>) -> Self {
        Self {
            role: Role::Assistant,
            content: vec![ContentBlock::text(text)],
        }
    }

    pub fn assistant_tool_use(
        id: impl Into<String>,
        name: impl Into<String>,
        input: serde_json::Value,
    ) -> Self {
        Self {
            role: Role::Assistant,
            content: vec![ContentBlock::tool_use(id, name, input)],
        }
    }

    pub fn tool_result(
        tool_use_id: impl Into<String>,
        content: impl Into<String>,
        is_error: bool,
    ) -> Self {
        Self {
            role: Role::Tool,
            content: vec![ContentBlock::tool_result(tool_use_id, content, is_error)],
        }
    }

    /// Extract all text content from message.
    pub fn text(&self) -> String {
        self.content
            .iter()
            .filter_map(|b| b.as_text())
            .collect::<Vec<_>>()
            .join("")
    }
}

/// A tool call requested by the model.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: serde_json::Value,
}

/// Token usage statistics.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TokenUsage {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
}

impl TokenUsage {
    pub fn total(&self) -> u32 {
        self.prompt_tokens + self.completion_tokens
    }
}

/// Reason why the model stopped generating.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    #[default]
    Stop,
    Length,
    ToolUse,
    ContentFilter,
    Unknown,
}

/// Request for LLM completion.
#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub model: String,
    pub messages: Vec<Message>,
    pub max_tokens: Option<u32>,
    pub temperature: Option<f32>,
    pub stream: bool,
}

impl CompletionRequest {
    pub fn with_model(&self, model: &str) -> Self {
        let mut req = self.clone();
        req.model = model.to_string();
        req
    }
}

/// Response from LLM completion.
#[derive(Debug, Clone)]
pub struct CompletionResponse {
    pub id: String,
    pub model: String,
    pub content: String,
    pub tool_calls: Vec<ToolCall>,
    pub stop_reason: StopReason,
    pub usage: TokenUsage,
}

impl CompletionResponse {
    /// Extract text content from response.
    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn has_tool_calls(&self) -> bool {
        !self.tool_calls.is_empty()
    }
}

/// Events emitted during streaming completion.
#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// Stream started with response metadata.
    Start { id: String, model: String },
    /// Incremental text content.
    Delta { content: String },
    /// Tool call started.
    ToolCallStart { id: String, name: String },
    /// Incremental arguments for tool call.
    ToolCallDelta { arguments: String },
    /// Stream completed.
    Done {
        stop_reason: StopReason,
        usage: Option<TokenUsage>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_message_constructors() {
        let sys = Message::system("You are helpful");
        assert_eq!(sys.role, Role::System);
        assert_eq!(sys.text(), "You are helpful");

        let user = Message::user("Hello");
        assert_eq!(user.role, Role::User);
    }

    #[test]
    fn test_token_usage() {
        let usage = TokenUsage {
            prompt_tokens: 100,
            completion_tokens: 50,
        };
        assert_eq!(usage.total(), 150);
    }

    #[test]
    fn test_content_block_text() {
        let block = ContentBlock::text("hello");
        assert_eq!(block.as_text(), Some("hello"));

        let tool = ContentBlock::tool_use("1", "search", serde_json::json!({}));
        assert_eq!(tool.as_text(), None);
    }

    #[test]
    fn test_message_and_response_helpers() {
        let assistant = Message::assistant("reply");
        assert_eq!(assistant.role, Role::Assistant);
        assert_eq!(assistant.text(), "reply");

        let tool_use = Message::assistant_tool_use("t1", "search", serde_json::json!({"q": "x"}));
        assert_eq!(tool_use.role, Role::Assistant);
        assert_eq!(tool_use.text(), "");

        let tool_result = Message::tool_result("t1", "ok", false);
        assert_eq!(tool_result.role, Role::Tool);
        assert_eq!(tool_result.text(), "");

        let mixed = Message::new(
            Role::User,
            vec![ContentBlock::text("a"), ContentBlock::text("b")],
        );
        assert_eq!(mixed.text(), "ab");

        let response = CompletionResponse {
            id: "id".to_string(),
            model: "m".to_string(),
            content: "done".to_string(),
            tool_calls: vec![],
            stop_reason: StopReason::Stop,
            usage: TokenUsage::default(),
        };
        assert_eq!(response.text(), "done");
        assert!(!response.has_tool_calls());

        let response_with_tool = CompletionResponse {
            tool_calls: vec![ToolCall {
                id: "1".to_string(),
                name: "search".to_string(),
                arguments: serde_json::json!({"q": "x"}),
            }],
            ..response
        };
        assert!(response_with_tool.has_tool_calls());
    }

    #[test]
    fn test_completion_request_with_model_and_stream_event_variants() {
        let request = CompletionRequest {
            model: "m1".to_string(),
            messages: vec![Message::user("hi")],
            max_tokens: Some(32),
            temperature: Some(0.1),
            stream: true,
        };
        let switched = request.with_model("m2");
        assert_eq!(switched.model, "m2");
        assert_eq!(request.model, "m1");

        let _ = StreamEvent::Start {
            id: "id".to_string(),
            model: "m".to_string(),
        };
        let _ = StreamEvent::Delta {
            content: "x".to_string(),
        };
        let _ = StreamEvent::ToolCallStart {
            id: "1".to_string(),
            name: "search".to_string(),
        };
        let _ = StreamEvent::ToolCallDelta {
            arguments: "{}".to_string(),
        };
        let _ = StreamEvent::Done {
            stop_reason: StopReason::Length,
            usage: Some(TokenUsage {
                prompt_tokens: 1,
                completion_tokens: 2,
            }),
        };
    }
}
