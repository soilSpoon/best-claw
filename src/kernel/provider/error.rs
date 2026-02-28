//! Error types for LLM provider operations.

use std::fmt;

/// Errors that can occur during LLM operations.
#[derive(Debug)]
pub enum LlmError {
    /// HTTP request failed.
    Http(String),
    /// Network error during request.
    Network(String),
    /// API returned an error response.
    Api { status: u16, message: String },
    /// Rate limited - should retry after delay.
    RateLimited { retry_after_ms: u64 },
    /// Rate limited due to quota/plan - retries won't help.
    QuotaExceeded { message: String },
    /// Request exceeds model's context window.
    ContextOverflow,
    /// Missing API key.
    MissingApiKey(String),
    /// Invalid provider base URL.
    InvalidBaseUrl(String),
    /// Failed to parse response.
    Parse(String),
    /// Stream was interrupted.
    StreamInterrupted(String),
    /// All providers/models failed.
    AllFailed { attempts: Vec<String> },
}

impl LlmError {
    /// Check if this error is non-retryable (client errors that won't resolve).
    pub fn is_non_retryable(&self) -> bool {
        matches!(
            self,
            Self::Api { status, .. } if (400..500).contains(status) && *status != 429 && *status != 408
        ) || matches!(
            self,
            Self::ContextOverflow
                | Self::QuotaExceeded { .. }
                | Self::MissingApiKey(_)
                | Self::InvalidBaseUrl(_)
        )
    }

    /// Check if this is a rate limit error.
    pub fn is_rate_limited(&self) -> bool {
        matches!(self, Self::RateLimited { .. })
    }

    /// Check if this is a quota/plan error (non-retryable rate limit).
    pub fn is_quota_exceeded(&self) -> bool {
        matches!(self, Self::QuotaExceeded { .. })
    }

    /// Get retry-after duration in milliseconds, if applicable.
    pub fn retry_after_ms(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after_ms } => Some(*retry_after_ms),
            _ => None,
        }
    }

    /// Create an API error from HTTP status and body.
    pub fn from_api_response(status: u16, body: &str) -> Self {
        let lower = body.to_lowercase();

        // Check for context overflow
        let overflow_hints = [
            "context length exceeded",
            "maximum context length",
            "too many tokens",
            "context window",
        ];
        if overflow_hints.iter().any(|h| lower.contains(h)) {
            return Self::ContextOverflow;
        }

        // Check for quota/plan errors (non-retryable 429s)
        if status == 429 {
            let quota_hints = [
                "quota exceeded",
                "insufficient balance",
                "plan does not include",
                "out of credits",
            ];
            if quota_hints.iter().any(|h| lower.contains(h)) {
                return Self::QuotaExceeded {
                    message: body.to_string(),
                };
            }
            // Parse retry-after if present
            let retry_after = parse_retry_after(body).unwrap_or(1000);
            return Self::RateLimited {
                retry_after_ms: retry_after,
            };
        }

        Self::Api {
            status,
            message: sanitize_error(body),
        }
    }
}

impl fmt::Display for LlmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http(msg) => write!(f, "HTTP error: {msg}"),
            Self::Network(msg) => write!(f, "Network error: {msg}"),
            Self::Api { status, message } => write!(f, "API error ({status}): {message}"),
            Self::RateLimited { retry_after_ms } => {
                write!(f, "Rate limited, retry after {retry_after_ms}ms")
            }
            Self::QuotaExceeded { message } => write!(f, "Quota exceeded: {message}"),
            Self::ContextOverflow => write!(f, "Request exceeds model context window"),
            Self::MissingApiKey(provider) => write!(f, "Missing API key for {provider}"),
            Self::InvalidBaseUrl(message) => write!(f, "Invalid base URL: {message}"),
            Self::Parse(msg) => write!(f, "Parse error: {msg}"),
            Self::StreamInterrupted(msg) => write!(f, "Stream interrupted: {msg}"),
            Self::AllFailed { attempts } => {
                writeln!(f, "All providers/models failed:")?;
                for attempt in attempts {
                    writeln!(f, "  - {attempt}")?;
                }
                Ok(())
            }
        }
    }
}

impl std::error::Error for LlmError {}

/// Parse retry-after value from error message.
fn parse_retry_after(body: &str) -> Option<u64> {
    let lower = body.to_lowercase();
    for prefix in [
        "retry-after:",
        "retry_after:",
        "retry-after ",
        "retry_after ",
    ] {
        if let Some(pos) = lower.find(prefix) {
            let after = &body[pos + prefix.len()..];
            let num_str: String = after
                .trim()
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(secs) = num_str.parse::<f64>() {
                return Some((secs * 1000.0) as u64);
            }
        }
    }
    None
}

/// Sanitize error message by truncating and removing potential secrets.
fn sanitize_error(input: &str) -> String {
    const MAX_LEN: usize = 200;
    let mut result = input.to_string();

    // Scrub common secret patterns
    let secret_prefixes = ["sk-", "Bearer ", "api_key=", "token="];
    for prefix in secret_prefixes {
        while let Some(pos) = result.find(prefix) {
            let end = result[pos..]
                .find(|c: char| c.is_whitespace() || c == '"' || c == '\'')
                .map(|i| pos + i)
                .unwrap_or(result.len());
            result.replace_range(pos..end, "[REDACTED]");
        }
    }

    // Truncate
    if result.len() > MAX_LEN {
        result.truncate(MAX_LEN);
        result.push_str("...");
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_non_retryable() {
        assert!(LlmError::ContextOverflow.is_non_retryable());
        assert!(LlmError::MissingApiKey("test".into()).is_non_retryable());
        assert!(LlmError::InvalidBaseUrl("bad".into()).is_non_retryable());
        assert!(
            LlmError::Api {
                status: 401,
                message: "unauthorized".into()
            }
            .is_non_retryable()
        );
        assert!(
            !LlmError::Api {
                status: 500,
                message: "server error".into()
            }
            .is_non_retryable()
        );
    }

    #[test]
    fn test_from_api_response_rate_limit() {
        let err = LlmError::from_api_response(429, "Rate limited. Retry-After: 5");
        assert!(err.is_rate_limited());
        assert_eq!(err.retry_after_ms(), Some(5000));
    }

    #[test]
    fn test_from_api_response_context_overflow() {
        let err =
            LlmError::from_api_response(400, "This request exceeds the maximum context length");
        assert!(matches!(err, LlmError::ContextOverflow));
    }

    #[test]
    fn test_sanitize_secrets() {
        let sanitized = sanitize_error("API key sk-abc123xyz is invalid");
        assert!(sanitized.contains("[REDACTED]"));
        assert!(!sanitized.contains("sk-abc123xyz"));
    }

    #[test]
    fn test_from_api_response_quota_and_api_and_helpers() {
        let quota = LlmError::from_api_response(429, "quota exceeded for this account");
        assert!(quota.is_quota_exceeded());
        assert!(quota.is_non_retryable());

        let api = LlmError::from_api_response(500, "server blew up");
        match api {
            LlmError::Api { status, message } => {
                assert_eq!(status, 500);
                assert_eq!(message, "server blew up");
            }
            other => panic!("unexpected error: {other}"),
        }

        assert!(!LlmError::RateLimited { retry_after_ms: 1 }.is_non_retryable());
        assert!(!LlmError::Http("x".to_string()).is_rate_limited());
        assert!(!LlmError::Http("x".to_string()).is_quota_exceeded());
        assert_eq!(LlmError::Http("x".to_string()).retry_after_ms(), None);
    }

    #[test]
    fn test_parse_retry_after_and_sanitize_truncation() {
        assert_eq!(parse_retry_after("retry_after: 1.5"), Some(1500));
        assert_eq!(parse_retry_after("Retry-After 2"), Some(2000));
        assert_eq!(parse_retry_after("none"), None);

        let long = format!("{}{}", "a".repeat(250), " token=secret");
        let sanitized = sanitize_error(&long);
        assert!(sanitized.len() <= 203);
        assert!(!sanitized.contains("secret"));
    }

    #[test]
    fn test_display_variants() {
        assert!(format!("{}", LlmError::Network("down".to_string())).contains("Network error"));
        assert!(format!("{}", LlmError::Parse("bad".to_string())).contains("Parse error"));
        assert!(
            format!("{}", LlmError::StreamInterrupted("boom".to_string()))
                .contains("Stream interrupted")
        );
        let rendered = format!(
            "{}",
            LlmError::AllFailed {
                attempts: vec!["a".to_string(), "b".to_string()],
            }
        );
        assert!(rendered.contains("All providers/models failed:"));
        assert!(rendered.contains("- a"));
        assert!(rendered.contains("- b"));
    }
}
