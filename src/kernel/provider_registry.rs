use std::path::PathBuf;

use super::provider::PiSessionProvider;

pub struct ProviderBootstrap {
    pub provider_name: String,
    pub model: String,
    pub system_prompt: String,
    pub enabled_tools: Vec<String>,
    pub extension_paths: Vec<PathBuf>,
}

pub struct ProviderRegistry;

impl ProviderRegistry {
    pub fn new() -> Self {
        Self
    }

    pub async fn create(&self, config: ProviderBootstrap) -> Result<PiSessionProvider, String> {
        match config.provider_name.as_str() {
            "openai-codex" => {
                let session = PiSessionProvider::create_session(
                    &config.provider_name,
                    &config.model,
                    &config.system_prompt,
                    &config.enabled_tools,
                    &config.extension_paths,
                )
                .await?;

                Ok(PiSessionProvider::new(
                    config.provider_name,
                    config.model,
                    config.system_prompt,
                    config.enabled_tools,
                    config.extension_paths,
                    session,
                ))
            }
            other => Err(format!(
                "unsupported provider '{other}' (supported: openai-codex)"
            )),
        }
    }
}
