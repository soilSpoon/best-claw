//! LLM driver trait definition.

use std::pin::Pin;

use async_trait::async_trait;

use super::error::LlmError;
use super::tools::ToolsPayload;
use super::types::{CompletionRequest, CompletionResponse, StreamEvent};

/// Stream result type for streaming completions.
pub type StreamResult = Pin<Box<dyn futures::Stream<Item = Result<StreamEvent, LlmError>> + Send>>;

/// Trait for LLM provider drivers.
#[async_trait]
pub trait LlmDriver: Send + Sync {
    /// Send a completion request and get a response.
    async fn complete(
        &self,
        request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
    ) -> Result<CompletionResponse, LlmError>;

    /// Stream a completion request, returning a stream of events.
    async fn stream(
        &self,
        request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
    ) -> Result<StreamResult, LlmError>;

    /// Check if driver supports native tool calling.
    fn supports_tools(&self) -> bool {
        true
    }

    /// Check if driver supports vision/image inputs.
    fn supports_vision(&self) -> bool {
        false
    }

    /// Get the provider name for logging/debugging.
    fn provider_name(&self) -> &str;
}

/// Configuration for creating a driver.
#[derive(Debug, Clone)]
pub struct DriverConfig {
    pub provider: String,
    pub api_key: Option<String>,
    pub base_url: Option<String>,
    pub client: Option<reqwest::Client>,
}

impl DriverConfig {
    pub fn new(provider: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            api_key: None,
            base_url: None,
            client: None,
        }
    }

    pub fn with_api_key(mut self, key: impl Into<String>) -> Self {
        self.api_key = Some(key.into());
        self
    }

    pub fn with_base_url(mut self, url: impl Into<String>) -> Self {
        self.base_url = Some(url.into());
        self
    }

    pub fn with_client(mut self, client: reqwest::Client) -> Self {
        self.client = Some(client);
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::provider::types::{
        CompletionRequest, CompletionResponse, StopReason, TokenUsage,
    };

    struct DummyDriver;

    #[async_trait]
    impl LlmDriver for DummyDriver {
        async fn complete(
            &self,
            request: &CompletionRequest,
            _tools: Option<&ToolsPayload>,
        ) -> Result<CompletionResponse, LlmError> {
            Ok(CompletionResponse {
                id: "id".to_string(),
                model: request.model.clone(),
                content: "ok".to_string(),
                tool_calls: vec![],
                stop_reason: StopReason::Stop,
                usage: TokenUsage::default(),
            })
        }

        async fn stream(
            &self,
            _request: &CompletionRequest,
            _tools: Option<&ToolsPayload>,
        ) -> Result<StreamResult, LlmError> {
            Err(LlmError::Http("not-implemented".to_string()))
        }

        fn provider_name(&self) -> &str {
            "dummy"
        }
    }

    #[test]
    fn test_driver_config() {
        let config = DriverConfig::new("openai")
            .with_api_key("sk-test")
            .with_base_url("https://api.example.com");

        assert_eq!(config.provider, "openai");
        assert_eq!(config.api_key, Some("sk-test".to_string()));
        assert_eq!(config.base_url, Some("https://api.example.com".to_string()));

        let minimal = DriverConfig::new("ollama");
        assert_eq!(minimal.provider, "ollama");
        assert!(minimal.api_key.is_none());
        assert!(minimal.base_url.is_none());
    }

    #[test]
    fn test_trait_default_capabilities_and_provider_name() {
        let driver = DummyDriver;
        assert!(driver.supports_tools());
        assert!(!driver.supports_vision());
        assert_eq!(driver.provider_name(), "dummy");
    }
}
