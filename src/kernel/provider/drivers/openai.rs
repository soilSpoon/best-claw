//! OpenAI-compatible API driver.
//!
//! Works with OpenAI, Groq, DeepSeek, Together, Mistral, Fireworks, Ollama, vLLM, etc.

use std::pin::Pin;
use std::task::{Context, Poll};

use async_trait::async_trait;
use futures::Stream;
use serde::{Deserialize, Serialize};

use super::super::error::LlmError;
use super::super::tools::{ToolsFormat, ToolsPayload};
use super::super::traits::{LlmDriver, StreamResult};
use super::super::types::{
    CompletionRequest, CompletionResponse, ContentBlock, Message, Role, StopReason, StreamEvent,
    TokenUsage, ToolCall,
};

const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApiMode {
    ChatCompletions,
    Responses,
}

pub struct OpenAiDriver {
    client: reqwest::Client,
    api_key: String,
    base_url: String,
    mode: ApiMode,
}

impl OpenAiDriver {
    pub fn new(api_key: impl Into<String>, base_url: impl Into<String>) -> Self {
        let base = base_url.into();
        let normalized = if base.is_empty() {
            DEFAULT_BASE_URL.to_string()
        } else {
            base.trim_end_matches('/').to_string()
        };
        let mode = if normalized.ends_with("/responses") {
            ApiMode::Responses
        } else {
            ApiMode::ChatCompletions
        };
        Self {
            client: reqwest::Client::new(),
            api_key: api_key.into(),
            base_url: normalized,
            mode,
        }
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = client;
        self
    }

    fn build_request_body(
        &self,
        request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
        stream: bool,
    ) -> serde_json::Value {
        match self.mode {
            ApiMode::ChatCompletions => {
                let messages: Vec<OpenAiMessage> =
                    request.messages.iter().map(Into::into).collect();

                let mut body = serde_json::json!({
                    "model": request.model,
                    "messages": messages,
                    "stream": stream,
                });

                if let Some(max_tokens) = request.max_tokens {
                    body["max_tokens"] = serde_json::json!(max_tokens);
                }

                if let Some(temp) = request.temperature {
                    body["temperature"] = serde_json::json!(temp);
                }

                if let Some(tp) = tools
                    && !tp.is_empty()
                {
                    let format = ToolsFormat::to_openai(&tp.tools);
                    if let ToolsFormat::OpenAI { tools } = format {
                        body["tools"] = serde_json::json!(tools);
                    }
                }

                body
            }
            ApiMode::Responses => {
                let mut system_lines = Vec::new();
                let mut input = Vec::new();
                for msg in &request.messages {
                    match msg.role {
                        Role::System => {
                            let text = msg.text();
                            if !text.trim().is_empty() {
                                system_lines.push(text);
                            }
                        }
                        Role::User | Role::Assistant => {
                            let role = if msg.role == Role::User {
                                "user"
                            } else {
                                "assistant"
                            };
                            let text = msg.text();
                            input.push(serde_json::json!({
                                "role": role,
                                "content": [{
                                    "type": if msg.role == Role::User { "input_text" } else { "output_text" },
                                    "text": text,
                                }],
                            }));
                        }
                        Role::Tool => {}
                    }
                }

                let mut body = serde_json::json!({
                    "model": request.model,
                    "input": input,
                    "stream": true,
                    "store": false,
                });

                if !system_lines.is_empty() {
                    body["instructions"] = serde_json::json!(system_lines.join("\n\n"));
                }

                let _ = request.max_tokens;

                body
            }
        }
    }

    async fn send_request(&self, body: serde_json::Value) -> Result<reqwest::Response, LlmError> {
        let url = match self.mode {
            ApiMode::ChatCompletions => format!("{}/chat/completions", self.base_url),
            ApiMode::Responses => self.base_url.clone(),
        };

        self.client
            .post(&url)
            .header("Authorization", format!("Bearer {}", self.api_key))
            .header("Content-Type", "application/json")
            .json(&body)
            .send()
            .await
            .map_err(|e| LlmError::Http(e.to_string()))
    }
}

#[async_trait]
impl LlmDriver for OpenAiDriver {
    async fn complete(
        &self,
        request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
    ) -> Result<CompletionResponse, LlmError> {
        let body = self.build_request_body(request, tools, false);

        let response = self.send_request(body).await?;
        let status = response.status().as_u16();

        let text = response
            .text()
            .await
            .map_err(|e| LlmError::Http(e.to_string()))?;

        if status != 200 {
            return Err(LlmError::from_api_response(status, &text));
        }

        match self.mode {
            ApiMode::ChatCompletions => {
                let api_response: OpenAiResponse =
                    serde_json::from_str(&text).map_err(|e| LlmError::Parse(e.to_string()))?;
                parse_completion_response(api_response)
            }
            ApiMode::Responses => parse_responses_completion_response(&text),
        }
    }

    async fn stream(
        &self,
        request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
    ) -> Result<StreamResult, LlmError> {
        let body = self.build_request_body(request, tools, true);

        let response = self.send_request(body).await?;
        let status = response.status().as_u16();

        if status != 200 {
            let text = response
                .text()
                .await
                .map_err(|e| LlmError::Http(e.to_string()))?;
            return Err(LlmError::from_api_response(status, &text));
        }

        let byte_stream = response.bytes_stream();
        let event_stream = OpenAiEventStream::new(byte_stream);

        Ok(Box::pin(event_stream))
    }

    fn provider_name(&self) -> &str {
        "openai-compatible"
    }
}

fn parse_completion_response(resp: OpenAiResponse) -> Result<CompletionResponse, LlmError> {
    let choice = resp
        .choices
        .into_iter()
        .next()
        .ok_or_else(|| LlmError::Parse("no choices in response".to_string()))?;

    let content = choice.message.content.unwrap_or_default();

    let tool_calls: Vec<ToolCall> = choice
        .message
        .tool_calls
        .unwrap_or_default()
        .into_iter()
        .map(|tc| ToolCall {
            id: tc.id,
            name: tc.function.name,
            arguments: serde_json::from_str(&tc.function.arguments)
                .unwrap_or(serde_json::Value::Null),
        })
        .collect();

    let stop_reason = match choice.finish_reason.as_deref() {
        Some("stop") => StopReason::Stop,
        Some("length") => StopReason::Length,
        Some("tool_calls") => StopReason::ToolUse,
        Some("content_filter") => StopReason::ContentFilter,
        _ => StopReason::Unknown,
    };

    let usage = resp
        .usage
        .map(|u| TokenUsage {
            prompt_tokens: u.prompt_tokens,
            completion_tokens: u.completion_tokens,
        })
        .unwrap_or_default();

    Ok(CompletionResponse {
        id: resp.id,
        model: resp.model,
        content,
        tool_calls,
        stop_reason,
        usage,
    })
}

fn parse_responses_completion_response(raw: &str) -> Result<CompletionResponse, LlmError> {
    let trimmed = raw.trim();
    if trimmed.starts_with("event:") || trimmed.starts_with("data:") {
        let mut id = "responses_sse".to_string();
        let mut model = String::new();
        let mut content = String::new();
        for chunk in trimmed.split("\n\n") {
            let data_lines: Vec<&str> = chunk
                .lines()
                .map(str::trim)
                .filter_map(|line| line.strip_prefix("data:").map(str::trim))
                .collect();
            if data_lines.is_empty() {
                continue;
            }
            let payload = data_lines.join("\n");
            if payload.is_empty() || payload == "[DONE]" {
                continue;
            }
            let value: serde_json::Value = match serde_json::from_str(&payload) {
                Ok(v) => v,
                Err(_) => continue,
            };
            if value.get("type").and_then(|v| v.as_str()) == Some("error") {
                let message = value
                    .get("message")
                    .and_then(|v| v.as_str())
                    .unwrap_or("codex stream error")
                    .to_string();
                return Err(LlmError::Api {
                    status: 400,
                    message,
                });
            }
            if let Some(v) = value.get("response") {
                if let Some(next_id) = v.get("id").and_then(|v| v.as_str()) {
                    id = next_id.to_string();
                }
                if let Some(next_model) = v.get("model").and_then(|v| v.as_str()) {
                    model = next_model.to_string();
                }
            }
            if value.get("type").and_then(|v| v.as_str()) == Some("response.output_text.delta")
                && let Some(delta) = value.get("delta").and_then(|v| v.as_str())
            {
                content.push_str(delta);
            }
        }
        return Ok(CompletionResponse {
            id,
            model,
            content,
            tool_calls: Vec::new(),
            stop_reason: StopReason::Stop,
            usage: TokenUsage::default(),
        });
    }

    let resp: OpenAiResponsesResponse =
        serde_json::from_str(trimmed).map_err(|e| LlmError::Parse(e.to_string()))?;
    let content = if let Some(value) = resp.output_text {
        value
    } else {
        let parts: Vec<String> = resp
            .output
            .into_iter()
            .flat_map(|item| item.content)
            .filter_map(|item| {
                if item.kind.as_deref() == Some("output_text") {
                    item.text
                } else {
                    None
                }
            })
            .collect();
        parts.join("\n")
    };

    Ok(CompletionResponse {
        id: resp.id,
        model: resp.model,
        content,
        tool_calls: Vec::new(),
        stop_reason: StopReason::Stop,
        usage: TokenUsage::default(),
    })
}

// --- OpenAI API types ---

#[derive(Debug, Serialize)]
struct OpenAiMessage {
    role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_calls: Option<Vec<OpenAiToolCallRequest>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    tool_call_id: Option<String>,
}

impl From<&Message> for OpenAiMessage {
    fn from(msg: &Message) -> Self {
        let role = match msg.role {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::Tool => "tool",
        };

        let mut content_parts = Vec::new();
        let mut tool_calls = Vec::new();
        let mut tool_call_id = None;

        for block in &msg.content {
            match block {
                ContentBlock::Text { text } => {
                    content_parts.push(text.clone());
                }
                ContentBlock::ToolUse { id, name, input } => {
                    tool_calls.push(OpenAiToolCallRequest {
                        id: id.clone(),
                        r#type: "function".to_string(),
                        function: OpenAiFunctionCall {
                            name: name.clone(),
                            arguments: serde_json::to_string(input).unwrap_or_default(),
                        },
                    });
                }
                ContentBlock::ToolResult {
                    tool_use_id,
                    content,
                    ..
                } => {
                    tool_call_id = Some(tool_use_id.clone());
                    content_parts.push(content.clone());
                }
                ContentBlock::Thinking { .. } => {}
            }
        }

        let content = if content_parts.is_empty() {
            None
        } else {
            Some(content_parts.join(""))
        };

        let tool_calls = if tool_calls.is_empty() {
            None
        } else {
            Some(tool_calls)
        };

        Self {
            role,
            content,
            tool_calls,
            tool_call_id,
        }
    }
}

#[derive(Debug, Serialize)]
struct OpenAiToolCallRequest {
    id: String,
    r#type: String,
    function: OpenAiFunctionCall,
}

#[derive(Debug, Serialize, Deserialize)]
struct OpenAiFunctionCall {
    name: String,
    arguments: String,
}

#[derive(Debug, Deserialize)]
struct OpenAiResponse {
    id: String,
    model: String,
    choices: Vec<OpenAiChoice>,
    usage: Option<OpenAiUsage>,
}

#[derive(Debug, Deserialize)]
struct OpenAiChoice {
    message: OpenAiMessageResponse,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiMessageResponse {
    content: Option<String>,
    tool_calls: Option<Vec<OpenAiToolCallResponse>>,
}

#[derive(Debug, Deserialize)]
struct OpenAiToolCallResponse {
    id: String,
    function: OpenAiFunctionCall,
}

#[derive(Debug, Deserialize)]
struct OpenAiUsage {
    prompt_tokens: u32,
    completion_tokens: u32,
}

#[derive(Debug, Deserialize)]
struct OpenAiResponsesResponse {
    id: String,
    model: String,
    output_text: Option<String>,
    #[serde(default)]
    output: Vec<OpenAiResponsesOutput>,
}

#[derive(Debug, Deserialize)]
struct OpenAiResponsesOutput {
    #[serde(default)]
    content: Vec<OpenAiResponsesContent>,
}

#[derive(Debug, Deserialize)]
struct OpenAiResponsesContent {
    #[serde(rename = "type")]
    kind: Option<String>,
    text: Option<String>,
}

// --- SSE streaming ---

#[derive(Debug, Deserialize)]
struct OpenAiStreamChunk {
    id: String,
    model: String,
    choices: Vec<OpenAiStreamChoice>,
    usage: Option<OpenAiUsage>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamChoice {
    delta: OpenAiDelta,
    finish_reason: Option<String>,
}

#[derive(Debug, Deserialize)]
struct OpenAiDelta {
    content: Option<String>,
    tool_calls: Option<Vec<OpenAiStreamToolCall>>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamToolCall {
    id: Option<String>,
    function: Option<OpenAiStreamFunction>,
}

#[derive(Debug, Deserialize)]
struct OpenAiStreamFunction {
    name: Option<String>,
    arguments: Option<String>,
}

struct OpenAiEventStream<S> {
    inner: S,
    buffer: String,
    started: bool,
}

impl<S> OpenAiEventStream<S> {
    fn new(stream: S) -> Self {
        Self {
            inner: stream,
            buffer: String::new(),
            started: false,
        }
    }
}

impl<S> Stream for OpenAiEventStream<S>
where
    S: Stream<Item = Result<bytes::Bytes, reqwest::Error>> + Unpin,
{
    type Item = Result<StreamEvent, LlmError>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        loop {
            if let Some(event) = self.try_parse_event() {
                return Poll::Ready(Some(event));
            }

            match Pin::new(&mut self.inner).poll_next(cx) {
                Poll::Ready(Some(Ok(bytes))) => {
                    let text = String::from_utf8_lossy(&bytes);
                    self.buffer.push_str(&text);
                }
                Poll::Ready(Some(Err(e))) => {
                    return Poll::Ready(Some(Err(LlmError::Http(e.to_string()))));
                }
                Poll::Ready(None) => {
                    return Poll::Ready(None);
                }
                Poll::Pending => {
                    return Poll::Pending;
                }
            }
        }
    }
}

impl<S> OpenAiEventStream<S> {
    fn try_parse_event(&mut self) -> Option<Result<StreamEvent, LlmError>> {
        while let Some(line_end) = self.buffer.find('\n') {
            let line = self.buffer[..line_end].trim().to_string();
            self.buffer = self.buffer[line_end + 1..].to_string();

            if line.is_empty() {
                continue;
            }

            if let Some(data) = line.strip_prefix("data: ") {
                let data = data.trim();

                if data == "[DONE]" {
                    return Some(Ok(StreamEvent::Done {
                        stop_reason: StopReason::Stop,
                        usage: None,
                    }));
                }

                match serde_json::from_str::<OpenAiStreamChunk>(data) {
                    Ok(chunk) => {
                        if let Some(event) = self.process_chunk(chunk) {
                            return Some(Ok(event));
                        }
                    }
                    Err(e) => {
                        return Some(Err(LlmError::Parse(format!(
                            "failed to parse SSE chunk: {e}"
                        ))));
                    }
                }
            }
        }
        None
    }

    fn process_chunk(&mut self, chunk: OpenAiStreamChunk) -> Option<StreamEvent> {
        if !self.started {
            self.started = true;
            return Some(StreamEvent::Start {
                id: chunk.id,
                model: chunk.model,
            });
        }

        let choice = chunk.choices.into_iter().next()?;

        if let Some(reason) = choice.finish_reason {
            let stop_reason = match reason.as_str() {
                "stop" => StopReason::Stop,
                "length" => StopReason::Length,
                "tool_calls" => StopReason::ToolUse,
                "content_filter" => StopReason::ContentFilter,
                _ => StopReason::Unknown,
            };
            return Some(StreamEvent::Done {
                stop_reason,
                usage: chunk.usage.map(|u| TokenUsage {
                    prompt_tokens: u.prompt_tokens,
                    completion_tokens: u.completion_tokens,
                }),
            });
        }

        if let Some(content) = choice.delta.content
            && !content.is_empty()
        {
            return Some(StreamEvent::Delta { content });
        }

        if let Some(tool_calls) = choice.delta.tool_calls {
            for tc in tool_calls {
                if let Some(id) = tc.id {
                    let name = tc
                        .function
                        .as_ref()
                        .and_then(|f| f.name.clone())
                        .unwrap_or_default();
                    return Some(StreamEvent::ToolCallStart { id, name });
                }
                if let Some(func) = tc.function
                    && let Some(args) = func.arguments
                    && !args.is_empty()
                {
                    return Some(StreamEvent::ToolCallDelta { arguments: args });
                }
            }
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    use futures::stream;

    use super::*;

    fn test_request(messages: Vec<Message>) -> CompletionRequest {
        CompletionRequest {
            model: "gpt-4o-mini".to_string(),
            messages,
            max_tokens: Some(256),
            temperature: Some(0.25),
            stream: false,
        }
    }

    fn start_single_response_test_server(
        status: &str,
        body: &str,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let status_line = status.to_string();
        let body_text = body.to_string();

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept test server request");
            let mut buffer = [0u8; 8192];
            let _ = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_text}",
                body_text.len()
            );
            stream
                .write_all(response.as_bytes())
                .expect("write test server response");
            stream.flush().expect("flush test server response");
        });

        (format!("http://{addr}/v1"), handle)
    }

    #[test]
    fn test_provider_name() {
        let driver = OpenAiDriver::new("key", "https://api.openai.com/v1");
        assert_eq!(driver.provider_name(), "openai-compatible");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_complete_success_via_local_server() {
        let body = r#"{"id":"c1","model":"gpt-4o-mini","choices":[{"message":{"content":"hello","tool_calls":null},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":2}}"#;
        let (base_url, handle) = start_single_response_test_server("200 OK", body);
        let driver = OpenAiDriver::new("test-key", base_url);
        let request = test_request(vec![Message::user("hi")]);

        let result = driver
            .complete(&request, None)
            .await
            .expect("completion success");
        handle.join().expect("join test server");

        assert_eq!(result.id, "c1");
        assert_eq!(result.model, "gpt-4o-mini");
        assert_eq!(result.content, "hello");
        assert_eq!(result.stop_reason, StopReason::Stop);
        assert_eq!(result.usage.prompt_tokens, 3);
        assert_eq!(result.usage.completion_tokens, 2);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_complete_non_200_maps_to_api_error() {
        let (base_url, handle) =
            start_single_response_test_server("400 Bad Request", r#"{"error":"bad"}"#);
        let driver = OpenAiDriver::new("test-key", base_url);
        let request = test_request(vec![Message::user("hi")]);

        let err = driver
            .complete(&request, None)
            .await
            .expect_err("completion should fail");
        handle.join().expect("join test server");

        assert!(matches!(
            err,
            LlmError::Api { status: 400, message } if message.contains("bad")
        ));
    }

    #[test]
    fn test_message_conversion() {
        let msg = Message::user("Hello");
        let openai_msg: OpenAiMessage = (&msg).into();
        assert_eq!(openai_msg.role, "user");
        assert_eq!(openai_msg.content, Some("Hello".to_string()));
    }

    #[test]
    fn test_driver_new_normalization_and_mode_selection() {
        let default_driver = OpenAiDriver::new("key", "");
        assert_eq!(default_driver.base_url, DEFAULT_BASE_URL);
        assert_eq!(default_driver.mode, ApiMode::ChatCompletions);

        let chat_driver = OpenAiDriver::new("key", "https://example.com/v1/");
        assert_eq!(chat_driver.base_url, "https://example.com/v1");
        assert_eq!(chat_driver.mode, ApiMode::ChatCompletions);

        let responses_driver = OpenAiDriver::new("key", "https://api.openai.com/v1/responses/");
        assert_eq!(
            responses_driver.base_url,
            "https://api.openai.com/v1/responses"
        );
        assert_eq!(responses_driver.mode, ApiMode::Responses);
    }

    #[test]
    fn test_build_request_body_chat_completions_fields() {
        let driver = OpenAiDriver::new("key", "https://api.openai.com/v1");
        let request = test_request(vec![Message::system("sys"), Message::user("hello")]);

        let body = driver.build_request_body(&request, None, true);
        assert_eq!(body["model"], serde_json::json!("gpt-4o-mini"));
        assert_eq!(body["stream"], serde_json::json!(true));
        assert_eq!(body["max_tokens"], serde_json::json!(256));
        assert_eq!(body["temperature"], serde_json::json!(0.25));
        assert_eq!(body["messages"].as_array().map(Vec::len), Some(2));
        assert_eq!(body["messages"][0]["role"], serde_json::json!("system"));
        assert_eq!(body["messages"][1]["content"], serde_json::json!("hello"));
    }

    #[test]
    fn test_build_request_body_responses_role_mapping_and_instructions() {
        let driver = OpenAiDriver::new("key", "https://api.openai.com/v1/responses");
        let request = test_request(vec![
            Message::system("first system"),
            Message::system("second system"),
            Message::user("u1"),
            Message::assistant("a1"),
            Message::tool_result("call_1", "tool output", false),
        ]);

        let body = driver.build_request_body(&request, None, false);
        assert_eq!(body["model"], serde_json::json!("gpt-4o-mini"));
        assert_eq!(body["stream"], serde_json::json!(true));
        assert_eq!(body["store"], serde_json::json!(false));
        assert_eq!(
            body["instructions"],
            serde_json::json!("first system\n\nsecond system")
        );

        let input = body["input"].as_array().unwrap();
        assert_eq!(input.len(), 2);
        assert_eq!(input[0]["role"], serde_json::json!("user"));
        assert_eq!(
            input[0]["content"][0]["type"],
            serde_json::json!("input_text")
        );
        assert_eq!(input[0]["content"][0]["text"], serde_json::json!("u1"));
        assert_eq!(input[1]["role"], serde_json::json!("assistant"));
        assert_eq!(
            input[1]["content"][0]["type"],
            serde_json::json!("output_text")
        );
        assert_eq!(input[1]["content"][0]["text"], serde_json::json!("a1"));
    }

    #[test]
    fn test_stop_reason_mapping() {
        let resp = OpenAiResponse {
            id: "test".to_string(),
            model: "gpt-4".to_string(),
            choices: vec![OpenAiChoice {
                message: OpenAiMessageResponse {
                    content: Some("Hi".to_string()),
                    tool_calls: None,
                },
                finish_reason: Some("stop".to_string()),
            }],
            usage: Some(OpenAiUsage {
                prompt_tokens: 10,
                completion_tokens: 5,
            }),
        };
        let result = parse_completion_response(resp).unwrap();
        assert_eq!(result.stop_reason, StopReason::Stop);
        assert_eq!(result.usage.prompt_tokens, 10);
        assert_eq!(result.usage.completion_tokens, 5);
    }

    #[test]
    fn test_parse_completion_response_edge_cases() {
        let no_choices = OpenAiResponse {
            id: "id".to_string(),
            model: "model".to_string(),
            choices: vec![],
            usage: None,
        };
        assert!(matches!(
            parse_completion_response(no_choices),
            Err(LlmError::Parse(msg)) if msg == "no choices in response"
        ));

        let unknown_finish = OpenAiResponse {
            id: "id2".to_string(),
            model: "model2".to_string(),
            choices: vec![OpenAiChoice {
                message: OpenAiMessageResponse {
                    content: None,
                    tool_calls: None,
                },
                finish_reason: Some("mystery".to_string()),
            }],
            usage: None,
        };
        let parsed = parse_completion_response(unknown_finish).unwrap();
        assert_eq!(parsed.stop_reason, StopReason::Unknown);
        assert_eq!(parsed.content, "");
        assert_eq!(parsed.usage.prompt_tokens, 0);
        assert_eq!(parsed.usage.completion_tokens, 0);
    }

    #[test]
    fn test_tool_call_parsing() {
        let resp = OpenAiResponse {
            id: "test".to_string(),
            model: "gpt-4".to_string(),
            choices: vec![OpenAiChoice {
                message: OpenAiMessageResponse {
                    content: None,
                    tool_calls: Some(vec![OpenAiToolCallResponse {
                        id: "call_123".to_string(),
                        function: OpenAiFunctionCall {
                            name: "search".to_string(),
                            arguments: r#"{"query":"rust"}"#.to_string(),
                        },
                    }]),
                },
                finish_reason: Some("tool_calls".to_string()),
            }],
            usage: None,
        };
        let result = parse_completion_response(resp).unwrap();
        assert_eq!(result.stop_reason, StopReason::ToolUse);
        assert_eq!(result.tool_calls.len(), 1);
        assert_eq!(result.tool_calls[0].name, "search");
    }

    #[test]
    fn test_parse_responses_completion_response_json_paths() {
        let with_output_text = r#"{"id":"r1","model":"gpt-4o","output_text":"hello"}"#;
        let parsed = parse_responses_completion_response(with_output_text).unwrap();
        assert_eq!(parsed.id, "r1");
        assert_eq!(parsed.model, "gpt-4o");
        assert_eq!(parsed.content, "hello");

        let with_output_fallback = r#"{
            "id":"r2",
            "model":"gpt-4o",
            "output":[
                {"content":[{"type":"output_text","text":"part1"},{"type":"other","text":"ignored"}]},
                {"content":[{"type":"output_text","text":"part2"}]}
            ]
        }"#;
        let parsed_fallback = parse_responses_completion_response(with_output_fallback).unwrap();
        assert_eq!(parsed_fallback.content, "part1\npart2");
    }

    #[test]
    fn test_parse_responses_completion_response_sse_paths() {
        let sse = "event: response.created\n\
data: {\"type\":\"response.created\",\"response\":{\"id\":\"resp_1\",\"model\":\"gpt-4.1\"}}\n\n\
event: response.output_text.delta\n\
data: {\"type\":\"response.output_text.delta\",\"delta\":\"hel\"}\n\n\
event: response.output_text.delta\n\
data: {\"type\":\"response.output_text.delta\",\"delta\":\"lo\"}\n\n\
data: [DONE]";
        let parsed = parse_responses_completion_response(sse).unwrap();
        assert_eq!(parsed.id, "resp_1");
        assert_eq!(parsed.model, "gpt-4.1");
        assert_eq!(parsed.content, "hello");

        let sse_error = "data: {\"type\":\"error\",\"message\":\"bad\"}\n\n";
        assert!(matches!(
            parse_responses_completion_response(sse_error),
            Err(LlmError::Api { status: 400, message }) if message == "bad"
        ));
    }

    #[test]
    fn test_assistant_with_tool_use() {
        let msg = Message::new(
            Role::Assistant,
            vec![ContentBlock::ToolUse {
                id: "call_1".to_string(),
                name: "search".to_string(),
                input: serde_json::json!({"q": "rust"}),
            }],
        );
        let openai_msg: OpenAiMessage = (&msg).into();
        assert_eq!(openai_msg.role, "assistant");
        assert!(openai_msg.tool_calls.is_some());
        let tcs = openai_msg.tool_calls.unwrap();
        assert_eq!(tcs.len(), 1);
        assert_eq!(tcs[0].function.name, "search");
    }

    #[test]
    fn test_tool_result_message() {
        let msg = Message::new(
            Role::Tool,
            vec![ContentBlock::ToolResult {
                tool_use_id: "call_1".to_string(),
                content: "result data".to_string(),
                is_error: false,
            }],
        );
        let openai_msg: OpenAiMessage = (&msg).into();
        assert_eq!(openai_msg.role, "tool");
        assert_eq!(openai_msg.tool_call_id, Some("call_1".to_string()));
        assert_eq!(openai_msg.content, Some("result data".to_string()));
    }

    #[test]
    fn test_openai_event_stream_done_and_parse_error_paths() {
        let mut done_stream =
            OpenAiEventStream::new(stream::empty::<Result<bytes::Bytes, reqwest::Error>>());
        done_stream.buffer = "data: [DONE]\n".to_string();
        let event = done_stream.try_parse_event().unwrap().unwrap();
        assert!(matches!(
            event,
            StreamEvent::Done {
                stop_reason: StopReason::Stop,
                usage: None
            }
        ));

        let mut err_stream =
            OpenAiEventStream::new(stream::empty::<Result<bytes::Bytes, reqwest::Error>>());
        err_stream.buffer = "data: {not-json}\n".to_string();
        assert!(matches!(
            err_stream.try_parse_event().unwrap(),
            Err(LlmError::Parse(msg)) if msg.contains("failed to parse SSE chunk")
        ));
    }

    #[test]
    fn test_openai_event_stream_start_then_delta_path() {
        let mut stream =
            OpenAiEventStream::new(stream::empty::<Result<bytes::Bytes, reqwest::Error>>());
        stream.buffer = concat!(
            "data: {\"id\":\"chunk_1\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":null}],\"usage\":null}\n",
            "data: {\"id\":\"chunk_2\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"content\":\"abc\"},\"finish_reason\":null}],\"usage\":null}\n"
        )
        .to_string();

        let first = stream.try_parse_event().unwrap().unwrap();
        assert!(matches!(
            first,
            StreamEvent::Start { id, model } if id == "chunk_1" && model == "gpt-4o"
        ));

        let second = stream.try_parse_event().unwrap().unwrap();
        assert!(matches!(second, StreamEvent::Delta { content } if content == "abc"));
    }

    #[test]
    fn test_openai_event_stream_tool_call_and_done_paths() {
        let mut stream =
            OpenAiEventStream::new(stream::empty::<Result<bytes::Bytes, reqwest::Error>>());
        stream.buffer = concat!(
            "data: {\"id\":\"chunk_1\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":null}],\"usage\":null}\n",
            "data: {\"id\":\"chunk_2\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"id\":\"call_1\",\"function\":{\"name\":\"search\"}}]},\"finish_reason\":null}],\"usage\":null}\n",
            "data: {\"id\":\"chunk_3\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{\"tool_calls\":[{\"function\":{\"arguments\":\"{\\\"q\\\":\\\"rust\\\"}\"}}]},\"finish_reason\":null}],\"usage\":null}\n",
            "data: {\"id\":\"chunk_4\",\"model\":\"gpt-4o\",\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":3}}\n"
        )
        .to_string();

        let _ = stream.try_parse_event().unwrap().unwrap();

        let tool_start = stream.try_parse_event().unwrap().unwrap();
        assert!(matches!(
            tool_start,
            StreamEvent::ToolCallStart { id, name } if id == "call_1" && name == "search"
        ));

        let tool_delta = stream.try_parse_event().unwrap().unwrap();
        assert!(matches!(
            tool_delta,
            StreamEvent::ToolCallDelta { arguments } if arguments == "{\"q\":\"rust\"}"
        ));

        let done = stream.try_parse_event().unwrap().unwrap();
        assert!(matches!(
            done,
            StreamEvent::Done {
                stop_reason: StopReason::Stop,
                usage: Some(TokenUsage {
                    prompt_tokens: 7,
                    completion_tokens: 3
                })
            }
        ));
    }
}
