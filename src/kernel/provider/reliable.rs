//! Reliable driver wrapper with 3-level fallback strategy.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;

use super::error::LlmError;
use super::tools::ToolsPayload;
use super::traits::{LlmDriver, StreamResult};
use super::types::{CompletionRequest, CompletionResponse};

/// Provider wrapper with retry, fallback, and model failover.
///
/// Implements a 3-level fallback strategy:
/// 1. **Model chain**: Try original model, then fallback models
/// 2. **Provider chain**: Try each provider in order
/// 3. **Retry loop**: Retry with exponential backoff
pub struct ReliableDriver {
    drivers: Vec<(String, Arc<dyn LlmDriver>)>,
    model_fallbacks: HashMap<String, Vec<String>>,
    max_retries: u32,
    base_backoff_ms: u64,
}

impl ReliableDriver {
    pub fn new(drivers: Vec<(String, Arc<dyn LlmDriver>)>) -> Self {
        Self {
            drivers,
            model_fallbacks: HashMap::new(),
            max_retries: 3,
            base_backoff_ms: 500,
        }
    }

    pub fn with_model_fallbacks(mut self, fallbacks: HashMap<String, Vec<String>>) -> Self {
        self.model_fallbacks = fallbacks;
        self
    }

    pub fn with_max_retries(mut self, max_retries: u32) -> Self {
        self.max_retries = max_retries;
        self
    }

    pub fn with_base_backoff_ms(mut self, base_backoff_ms: u64) -> Self {
        self.base_backoff_ms = base_backoff_ms;
        self
    }

    fn get_model_chain(&self, model: &str) -> Vec<String> {
        let mut chain = vec![model.to_string()];
        if let Some(fallbacks) = self.model_fallbacks.get(model) {
            chain.extend(fallbacks.iter().cloned());
        }
        chain
    }

    async fn try_complete_with_retries(
        &self,
        driver: &Arc<dyn LlmDriver>,
        request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
    ) -> Result<CompletionResponse, LlmError> {
        let mut last_error: Option<LlmError> = None;

        for attempt in 0..self.max_retries {
            match driver.complete(request, tools).await {
                Ok(response) => return Ok(response),
                Err(err) => {
                    if err.is_non_retryable() {
                        return Err(err);
                    }

                    let backoff_ms = err
                        .retry_after_ms()
                        .unwrap_or(self.base_backoff_ms * 2u64.pow(attempt));

                    last_error = Some(err);

                    if attempt + 1 < self.max_retries {
                        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                    }
                }
            }
        }

        Err(last_error.unwrap_or_else(|| LlmError::Http("no attempts made".to_string())))
    }

    async fn try_stream_with_retries(
        &self,
        driver: &Arc<dyn LlmDriver>,
        request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
    ) -> Result<StreamResult, LlmError> {
        let mut last_error: Option<LlmError> = None;

        for attempt in 0..self.max_retries {
            match driver.stream(request, tools).await {
                Ok(stream) => return Ok(stream),
                Err(err) => {
                    if err.is_non_retryable() {
                        return Err(err);
                    }

                    let backoff_ms = err
                        .retry_after_ms()
                        .unwrap_or(self.base_backoff_ms * 2u64.pow(attempt));

                    last_error = Some(err);

                    if attempt + 1 < self.max_retries {
                        tokio::time::sleep(Duration::from_millis(backoff_ms)).await;
                    }
                }
            }
        }

        Err(last_error.unwrap_or_else(|| LlmError::Http("no attempts made".to_string())))
    }
}

#[async_trait]
impl LlmDriver for ReliableDriver {
    async fn complete(
        &self,
        request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
    ) -> Result<CompletionResponse, LlmError> {
        let model_chain = self.get_model_chain(&request.model);
        let mut attempts = Vec::new();

        for (provider_name, driver) in &self.drivers {
            for model in &model_chain {
                let req = request.with_model(model);

                match self.try_complete_with_retries(driver, &req, tools).await {
                    Ok(response) => return Ok(response),
                    Err(err) => {
                        attempts.push(format!("{}/{}: {}", provider_name, model, err));

                        if matches!(err, LlmError::ContextOverflow) {
                            break;
                        }
                    }
                }
            }
        }

        Err(LlmError::AllFailed { attempts })
    }

    async fn stream(
        &self,
        request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
    ) -> Result<StreamResult, LlmError> {
        let model_chain = self.get_model_chain(&request.model);
        let mut attempts = Vec::new();

        for (provider_name, driver) in &self.drivers {
            for model in &model_chain {
                let req = request.with_model(model);

                match self.try_stream_with_retries(driver, &req, tools).await {
                    Ok(stream) => return Ok(stream),
                    Err(err) => {
                        attempts.push(format!("{}/{}: {}", provider_name, model, err));

                        if matches!(err, LlmError::ContextOverflow) {
                            break;
                        }
                    }
                }
            }
        }

        Err(LlmError::AllFailed { attempts })
    }

    fn supports_tools(&self) -> bool {
        self.drivers
            .first()
            .map(|(_, d)| d.supports_tools())
            .unwrap_or(false)
    }

    fn supports_vision(&self) -> bool {
        self.drivers
            .first()
            .map(|(_, d)| d.supports_vision())
            .unwrap_or(false)
    }

    fn provider_name(&self) -> &str {
        "reliable"
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::kernel::provider::types::{StopReason, TokenUsage};
    use std::sync::atomic::{AtomicU32, Ordering};

    struct MockDriver {
        name: String,
        fail_count: AtomicU32,
        max_fails: u32,
    }

    impl MockDriver {
        fn new(name: &str, max_fails: u32) -> Self {
            Self {
                name: name.to_string(),
                fail_count: AtomicU32::new(0),
                max_fails,
            }
        }
    }

    #[async_trait]
    impl LlmDriver for MockDriver {
        async fn complete(
            &self,
            request: &CompletionRequest,
            _tools: Option<&ToolsPayload>,
        ) -> Result<CompletionResponse, LlmError> {
            let count = self.fail_count.fetch_add(1, Ordering::SeqCst);
            if count < self.max_fails {
                return Err(LlmError::RateLimited { retry_after_ms: 10 });
            }

            Ok(CompletionResponse {
                id: "test".to_string(),
                model: request.model.clone(),
                content: format!("response from {} model {}", self.name, request.model),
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
            Err(LlmError::Http(
                "streaming not implemented in mock".to_string(),
            ))
        }

        fn provider_name(&self) -> &str {
            &self.name
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_retry_on_rate_limit() {
        let driver = Arc::new(MockDriver::new("test", 2));
        let reliable = ReliableDriver::new(vec![("test".to_string(), driver)])
            .with_max_retries(3)
            .with_base_backoff_ms(10);

        let request = CompletionRequest {
            model: "gpt-4".to_string(),
            messages: vec![],
            max_tokens: Some(1024),
            temperature: Some(0.7),
            stream: false,
        };

        let result = reliable.complete(&request, None).await;
        assert!(result.is_ok());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_fallback_to_next_provider() {
        let failing = Arc::new(MockDriver::new("failing", 100));
        let working = Arc::new(MockDriver::new("working", 0));

        let reliable = ReliableDriver::new(vec![
            ("failing".to_string(), failing as Arc<dyn LlmDriver>),
            ("working".to_string(), working as Arc<dyn LlmDriver>),
        ])
        .with_max_retries(2)
        .with_base_backoff_ms(10);

        let request = CompletionRequest {
            model: "gpt-4".to_string(),
            messages: vec![],
            max_tokens: Some(1024),
            temperature: Some(0.7),
            stream: false,
        };

        let result = reliable.complete(&request, None).await;
        assert!(result.is_ok());
        let response = result.unwrap();
        assert!(response.content.contains("working"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_model_fallback_chain() {
        let driver = Arc::new(MockDriver::new("test", 0));
        let mut fallbacks = HashMap::new();
        fallbacks.insert("gpt-4".to_string(), vec!["gpt-3.5-turbo".to_string()]);

        let reliable =
            ReliableDriver::new(vec![("test".to_string(), driver)]).with_model_fallbacks(fallbacks);

        let chain = reliable.get_model_chain("gpt-4");
        assert_eq!(chain, vec!["gpt-4", "gpt-3.5-turbo"]);

        let no_fallback = reliable.get_model_chain("claude-3");
        assert_eq!(no_fallback, vec!["claude-3"]);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_all_providers_fail() {
        let failing1 = Arc::new(MockDriver::new("failing1", 100));
        let failing2 = Arc::new(MockDriver::new("failing2", 100));

        let reliable = ReliableDriver::new(vec![
            ("failing1".to_string(), failing1 as Arc<dyn LlmDriver>),
            ("failing2".to_string(), failing2 as Arc<dyn LlmDriver>),
        ])
        .with_max_retries(2)
        .with_base_backoff_ms(10);

        let request = CompletionRequest {
            model: "gpt-4".to_string(),
            messages: vec![],
            max_tokens: Some(1024),
            temperature: Some(0.7),
            stream: false,
        };

        let result = reliable.complete(&request, None).await;
        assert!(result.is_err());
        if let Err(LlmError::AllFailed { attempts }) = result {
            assert_eq!(attempts.len(), 2);
        } else {
            panic!("Expected AllFailed error");
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_stream_all_failed_and_capabilities() {
        let failing = Arc::new(MockDriver::new("failing-stream", 0));
        let reliable = ReliableDriver::new(vec![(
            "failing-stream".to_string(),
            failing as Arc<dyn LlmDriver>,
        )])
        .with_max_retries(1)
        .with_base_backoff_ms(1);

        let request = CompletionRequest {
            model: "gpt-4".to_string(),
            messages: vec![],
            max_tokens: Some(64),
            temperature: Some(0.0),
            stream: true,
        };

        let err = match reliable.stream(&request, None).await {
            Ok(_) => panic!("stream should fail"),
            Err(err) => err,
        };
        match err {
            LlmError::AllFailed { attempts } => {
                assert_eq!(attempts.len(), 1);
                assert!(attempts[0].contains("failing-stream/gpt-4"));
            }
            other => panic!("unexpected error: {other}"),
        }

        assert!(reliable.supports_tools());
        assert!(!reliable.supports_vision());
        assert_eq!(reliable.provider_name(), "reliable");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn test_context_overflow_short_circuits_model_chain() {
        struct OverflowDriver;
        #[async_trait]
        impl LlmDriver for OverflowDriver {
            async fn complete(
                &self,
                _request: &CompletionRequest,
                _tools: Option<&ToolsPayload>,
            ) -> Result<CompletionResponse, LlmError> {
                Err(LlmError::ContextOverflow)
            }
            async fn stream(
                &self,
                _request: &CompletionRequest,
                _tools: Option<&ToolsPayload>,
            ) -> Result<StreamResult, LlmError> {
                Err(LlmError::ContextOverflow)
            }
            fn provider_name(&self) -> &str {
                "overflow"
            }
        }

        let mut fallbacks = HashMap::new();
        fallbacks.insert("gpt-4".to_string(), vec!["gpt-3.5".to_string()]);
        let reliable = ReliableDriver::new(vec![(
            "overflow".to_string(),
            Arc::new(OverflowDriver) as Arc<dyn LlmDriver>,
        )])
        .with_model_fallbacks(fallbacks)
        .with_max_retries(1)
        .with_base_backoff_ms(1);

        let request = CompletionRequest {
            model: "gpt-4".to_string(),
            messages: vec![],
            max_tokens: Some(1),
            temperature: Some(0.0),
            stream: false,
        };

        let err = reliable
            .complete(&request, None)
            .await
            .expect_err("must fail");
        if let LlmError::AllFailed { attempts } = err {
            assert_eq!(attempts.len(), 1);
            assert!(attempts[0].contains("overflow/gpt-4"));
        } else {
            panic!("expected AllFailed");
        }
    }
}
