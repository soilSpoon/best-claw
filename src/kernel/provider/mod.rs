//! LLM provider subsystem.

pub mod drivers;
pub mod error;
pub mod reliable;
pub mod tools;
pub mod traits;
pub mod types;

pub use drivers::OpenAiDriver;
pub use error::LlmError;
pub use reliable::ReliableDriver;
pub use tools::{ToolChoice, ToolDefinition, ToolParameters, ToolSpec, ToolsPayload};
pub use traits::{DriverConfig, LlmDriver, StreamResult};
pub use types::{
    CompletionRequest, CompletionResponse, ContentBlock, Message, Role, StopReason, StreamEvent,
    TokenUsage, ToolCall,
};

use std::sync::Arc;

struct ProviderDefaults {
    base_url: &'static str,
    api_key_env: &'static str,
    key_required: bool,
}

fn provider_defaults(provider: &str) -> Option<ProviderDefaults> {
    match provider {
        "openai" => Some(ProviderDefaults {
            base_url: "https://api.openai.com/v1",
            api_key_env: "OPENAI_API_KEY",
            key_required: true,
        }),
        "groq" => Some(ProviderDefaults {
            base_url: "https://api.groq.com/openai/v1",
            api_key_env: "GROQ_API_KEY",
            key_required: true,
        }),
        "deepseek" => Some(ProviderDefaults {
            base_url: "https://api.deepseek.com/v1",
            api_key_env: "DEEPSEEK_API_KEY",
            key_required: true,
        }),
        "together" => Some(ProviderDefaults {
            base_url: "https://api.together.xyz/v1",
            api_key_env: "TOGETHER_API_KEY",
            key_required: true,
        }),
        "mistral" => Some(ProviderDefaults {
            base_url: "https://api.mistral.ai/v1",
            api_key_env: "MISTRAL_API_KEY",
            key_required: true,
        }),
        "fireworks" => Some(ProviderDefaults {
            base_url: "https://api.fireworks.ai/inference/v1",
            api_key_env: "FIREWORKS_API_KEY",
            key_required: true,
        }),
        "ollama" => Some(ProviderDefaults {
            base_url: "http://localhost:11434/v1",
            api_key_env: "OLLAMA_API_KEY",
            key_required: false,
        }),
        "openrouter" => Some(ProviderDefaults {
            base_url: "https://openrouter.ai/api/v1",
            api_key_env: "OPENROUTER_API_KEY",
            key_required: true,
        }),
        _ => None,
    }
}

/// Create a driver from configuration.
pub fn create_driver(config: &DriverConfig) -> Result<Arc<dyn LlmDriver>, LlmError> {
    let defaults = provider_defaults(&config.provider);

    let base_url = config
        .base_url
        .clone()
        .or_else(|| defaults.as_ref().map(|d| d.base_url.to_string()))
        .unwrap_or_else(|| "https://api.openai.com/v1".to_string());

    let api_key = config.api_key.clone().or_else(|| {
        defaults
            .as_ref()
            .and_then(|d| std::env::var(d.api_key_env).ok())
    });

    let key_required = defaults.as_ref().map(|d| d.key_required).unwrap_or(true);

    if key_required && api_key.as_ref().map(|k| k.is_empty()).unwrap_or(true) {
        let env_var = defaults.map(|d| d.api_key_env).unwrap_or("API_KEY");
        return Err(LlmError::MissingApiKey(format!(
            "Set {} environment variable for provider '{}'",
            env_var, config.provider
        )));
    }

    Ok(Arc::new(OpenAiDriver::new(
        api_key.unwrap_or_default(),
        base_url,
    )))
}

#[cfg(test)]
mod tests {
    use super::{DriverConfig, LlmError, create_driver};
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    struct EnvVarGuard {
        key: &'static str,
        original: Option<String>,
    }

    impl EnvVarGuard {
        fn set(key: &'static str, value: Option<&str>) -> Self {
            let original = std::env::var(key).ok();
            unsafe {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
            Self { key, original }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            unsafe {
                match &self.original {
                    Some(value) => std::env::set_var(self.key, value),
                    None => std::env::remove_var(self.key),
                }
            }
        }
    }

    #[test]
    fn create_driver_known_provider_missing_key_env_returns_missing_api_key() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvVarGuard::set("OPENAI_API_KEY", None);

        let err = match create_driver(&DriverConfig::new("openai")) {
            Ok(_) => panic!("expected MissingApiKey"),
            Err(err) => err,
        };
        match err {
            LlmError::MissingApiKey(message) => {
                assert!(message.contains("OPENAI_API_KEY"));
                assert!(message.contains("openai"));
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn create_driver_known_provider_with_env_var_is_ok() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvVarGuard::set("OPENAI_API_KEY", Some("sk-test"));

        let driver = create_driver(&DriverConfig::new("openai"));
        assert!(driver.is_ok());
    }

    #[test]
    fn create_driver_ollama_without_key_is_ok() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvVarGuard::set("OLLAMA_API_KEY", None);

        let driver = create_driver(&DriverConfig::new("ollama"));
        assert!(driver.is_ok());
    }

    #[test]
    fn create_driver_unknown_provider_missing_key_uses_api_key_message() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvVarGuard::set("API_KEY", None);

        let err = match create_driver(&DriverConfig::new("unknown-provider")) {
            Ok(_) => panic!("expected MissingApiKey"),
            Err(err) => err,
        };
        match err {
            LlmError::MissingApiKey(message) => {
                assert!(message.contains("API_KEY"));
                assert!(message.contains("unknown-provider"));
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn create_driver_uses_explicit_config_over_defaults() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvVarGuard::set("OPENAI_API_KEY", Some("env-key"));

        let config = DriverConfig::new("openai")
            .with_api_key("explicit-key")
            .with_base_url("https://example.com/v1");
        let driver = create_driver(&config).expect("driver should be created");
        assert_eq!(driver.provider_name(), "openai-compatible");
    }

    #[test]
    fn create_driver_known_provider_empty_env_is_missing_key() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _guard = EnvVarGuard::set("GROQ_API_KEY", Some(""));

        let err = match create_driver(&DriverConfig::new("groq")) {
            Ok(_) => panic!("expected MissingApiKey"),
            Err(err) => err,
        };
        match err {
            LlmError::MissingApiKey(message) => {
                assert!(message.contains("GROQ_API_KEY"));
                assert!(message.contains("groq"));
            }
            other => panic!("unexpected error: {other}"),
        }
    }

    #[test]
    fn create_driver_supports_all_known_providers_with_env_keys() {
        let _lock = ENV_LOCK.lock().unwrap();
        let _openai = EnvVarGuard::set("OPENAI_API_KEY", Some("k"));
        let _groq = EnvVarGuard::set("GROQ_API_KEY", Some("k"));
        let _deepseek = EnvVarGuard::set("DEEPSEEK_API_KEY", Some("k"));
        let _together = EnvVarGuard::set("TOGETHER_API_KEY", Some("k"));
        let _mistral = EnvVarGuard::set("MISTRAL_API_KEY", Some("k"));
        let _fireworks = EnvVarGuard::set("FIREWORKS_API_KEY", Some("k"));
        let _openrouter = EnvVarGuard::set("OPENROUTER_API_KEY", Some("k"));

        for provider in [
            "openai",
            "groq",
            "deepseek",
            "together",
            "mistral",
            "fireworks",
            "openrouter",
            "ollama",
        ] {
            let driver = create_driver(&DriverConfig::new(provider));
            assert!(driver.is_ok(), "provider should be supported: {provider}");
        }
    }
}
