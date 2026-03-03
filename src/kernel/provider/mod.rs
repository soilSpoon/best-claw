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

use std::{net::IpAddr, sync::Arc};
#[cfg(not(test))]
use std::net::ToSocketAddrs;

use reqwest::Url;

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

fn is_private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
    }
}

fn is_local_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }

    match host.parse::<IpAddr>() {
        Ok(ip) => is_private_ip(ip),
        Err(_) => false,
    }
}

fn provider_allowed_hosts(provider: &str) -> Option<&'static [&'static str]> {
    match provider {
        "openai" => Some(&["api.openai.com"]),
        "groq" => Some(&["api.groq.com"]),
        "deepseek" => Some(&["api.deepseek.com"]),
        "together" => Some(&["api.together.xyz"]),
        "mistral" => Some(&["api.mistral.ai"]),
        "fireworks" => Some(&["api.fireworks.ai"]),
        "openrouter" => Some(&["openrouter.ai"]),
        _ => None,
    }
}

fn enforce_https_and_ssrf(provider: &str, base_url: &str) -> Result<(), LlmError> {
    let parsed = Url::parse(base_url).map_err(|err| {
        LlmError::InvalidBaseUrl(format!("invalid base_url for provider '{provider}': {err}"))
    })?;

    let scheme = parsed.scheme();
    let host = parsed
        .host_str()
        .ok_or_else(|| {
            LlmError::InvalidBaseUrl(format!(
                "base_url for provider '{provider}' is missing host"
            ))
        })?
        .to_string();

    if provider != "ollama" && scheme != "https" {
        return Err(LlmError::InvalidBaseUrl(format!(
            "provider '{provider}' requires an https base_url (got scheme '{scheme}')"
        )));
    }

    if provider != "ollama" && is_local_host(&host) {
        return Err(LlmError::InvalidBaseUrl(format!(
            "base_url for provider '{provider}' must not target localhost/private host '{host}'"
        )));
    }

    if provider != "ollama" {
        if let Some(allowed_hosts) = provider_allowed_hosts(provider) {
            if !allowed_hosts
                .iter()
                .any(|allowed| host.eq_ignore_ascii_case(allowed))
            {
                return Err(LlmError::InvalidBaseUrl(format!(
                    "base_url host '{host}' is not allowlisted for provider '{provider}'"
                )));
            }
        }
    }

    #[cfg(not(test))]
    if provider != "ollama" {
        let port = parsed.port_or_known_default().unwrap_or(443);
        let addrs = (host.as_str(), port).to_socket_addrs().map_err(|err| {
            LlmError::InvalidBaseUrl(format!(
                "failed to resolve base_url host '{host}' for provider '{provider}': {err}"
            ))
        })?;

        for addr in addrs {
            if is_private_ip(addr.ip()) {
                return Err(LlmError::InvalidBaseUrl(format!(
                    "base_url host '{host}' resolves to private/local address '{}' for provider '{provider}'",
                    addr.ip()
                )));
            }
        }
    }

    Ok(())
}

/// Create a driver from configuration.
pub fn create_driver(config: &DriverConfig) -> Result<Arc<dyn LlmDriver>, LlmError> {
    let defaults = provider_defaults(&config.provider);

    let base_url = config
        .base_url
        .clone()
        .or_else(|| defaults.as_ref().map(|d| d.base_url.to_string()))
        .unwrap_or_else(|| "https://api.openai.com/v1".to_string());

    enforce_https_and_ssrf(&config.provider, &base_url)?;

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

    let client = config.client.clone().unwrap_or_default();

    Ok(Arc::new(
        OpenAiDriver::new(api_key.unwrap_or_default(), base_url).with_client(client),
    ))
}

#[cfg(test)]
mod tests {
    use super::{DriverConfig, LlmError, create_driver, is_private_ip};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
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
            .with_base_url("https://api.openai.com/v1");
        let driver = create_driver(&config).expect("driver should be created");
        assert_eq!(driver.provider_name(), "openai-compatible");
    }

    #[test]
    fn create_driver_known_provider_rejects_unlisted_host() {
        let config = DriverConfig::new("openai")
            .with_api_key("explicit-key")
            .with_base_url("https://example.com/v1");
        let err = match create_driver(&config) {
            Ok(_) => panic!("unlisted host should fail"),
            Err(err) => err,
        };
        assert!(matches!(err, LlmError::InvalidBaseUrl(message) if message.contains("not allowlisted")));
    }

    #[test]
    fn create_driver_unknown_provider_https_host_is_ok() {
        let config = DriverConfig::new("unknown-provider")
            .with_api_key("explicit-key")
            .with_base_url("https://example.com/v1");
        let driver = create_driver(&config);
        assert!(driver.is_ok());
    }

    #[test]
    fn create_driver_rejects_non_https_for_non_ollama_provider() {
        let config = DriverConfig::new("openai")
            .with_api_key("explicit-key")
            .with_base_url("http://example.com/v1");
        let err = match create_driver(&config) {
            Ok(_) => panic!("non-https should fail"),
            Err(err) => err,
        };
        assert!(
            matches!(err, LlmError::InvalidBaseUrl(message) if message.contains("requires an https"))
        );
    }

    #[test]
    fn create_driver_rejects_localhost_for_non_ollama_provider() {
        let config = DriverConfig::new("openai")
            .with_api_key("explicit-key")
            .with_base_url("https://localhost:8443/v1");
        let err = match create_driver(&config) {
            Ok(_) => panic!("localhost should fail"),
            Err(err) => err,
        };
        assert!(
            matches!(err, LlmError::InvalidBaseUrl(message) if message.contains("must not target localhost/private"))
        );
    }

    #[test]
    fn create_driver_allows_local_http_for_ollama_provider() {
        let config = DriverConfig::new("ollama").with_base_url("http://localhost:11434/v1");
        let driver = create_driver(&config).expect("ollama localhost http should pass");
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

    #[test]
    fn is_private_ip_classifies_private_and_local_addresses() {
        assert!(is_private_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1))));
        assert!(is_private_ip(IpAddr::V4(Ipv4Addr::new(10, 0, 0, 1))));
        assert!(is_private_ip(IpAddr::V4(Ipv4Addr::new(169, 254, 0, 1))));
        assert!(is_private_ip(IpAddr::V6(Ipv6Addr::LOCALHOST)));
        assert!(is_private_ip(IpAddr::V6(
            "fc00::1".parse::<Ipv6Addr>().unwrap()
        )));
        assert!(is_private_ip(IpAddr::V6(
            "fe80::1".parse::<Ipv6Addr>().unwrap()
        )));
    }

    #[test]
    fn is_private_ip_allows_public_addresses() {
        assert!(!is_private_ip(IpAddr::V4(Ipv4Addr::new(8, 8, 8, 8))));
        assert!(!is_private_ip(IpAddr::V6(
            "2606:4700:4700::1111".parse::<Ipv6Addr>().unwrap()
        )));
    }
}
