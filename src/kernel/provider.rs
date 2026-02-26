use std::path::PathBuf;

use async_trait::async_trait;
use pi::sdk::{SessionOptions, SessionPromptResult, SessionTransport};

use crate::domain::compose_turn_input;

use super::ports::{ModelRequest, ModelResponse, ProviderPort};

pub struct PiSessionProvider {
    provider: String,
    model: String,
    system_prompt: String,
    enabled_tools: Vec<String>,
    extension_paths: Vec<PathBuf>,
    session: Option<SessionTransport>,
}

impl PiSessionProvider {
    pub fn new(
        provider: String,
        model: String,
        system_prompt: String,
        enabled_tools: Vec<String>,
        extension_paths: Vec<PathBuf>,
        session: SessionTransport,
    ) -> Self {
        Self {
            provider,
            model,
            system_prompt,
            enabled_tools,
            extension_paths,
            session: Some(session),
        }
    }

    pub async fn create_session(
        provider: &str,
        model: &str,
        system_prompt: &str,
        enabled_tools: &[String],
        extension_paths: &[PathBuf],
    ) -> Result<SessionTransport, String> {
        SessionTransport::in_process(SessionOptions {
            provider: Some(provider.to_string()),
            model: Some(model.to_string()),
            system_prompt: Some(system_prompt.to_string()),
            enabled_tools: Some(enabled_tools.to_vec()),
            extension_paths: extension_paths.to_vec(),
            no_session: true,
            ..SessionOptions::default()
        })
        .await
        .map_err(|err| format!("failed to initialize pi session: {err}"))
    }

    pub async fn switch_model(&mut self, next_model: String) -> Result<(), String> {
        if let Some(active) = self.session.as_mut() {
            let _ = active.shutdown();
        }

        let new_session = Self::create_session(
            &self.provider,
            &next_model,
            &self.system_prompt,
            &self.enabled_tools,
            &self.extension_paths,
        )
        .await?;

        self.session = Some(new_session);
        self.model = next_model;
        Ok(())
    }

    pub fn shutdown(&mut self) {
        if let Some(active) = self.session.as_mut() {
            let _ = active.shutdown();
        }
        self.session = None;
    }
}

#[async_trait]
impl ProviderPort for PiSessionProvider {
    fn provider_name(&self) -> &str {
        &self.provider
    }

    fn model_name(&self) -> &str {
        &self.model
    }

    async fn complete(&mut self, request: &ModelRequest) -> Result<ModelResponse, String> {
        let turn_input = compose_turn_input(
            request.sender_id,
            &request.chat_id,
            &request.dm_policy,
            &request.user_text,
        );

        let Some(active_session) = self.session.as_mut() else {
            return Err("model session unavailable".to_string());
        };

        match active_session.prompt(&turn_input, |_| {}).await {
            Ok(SessionPromptResult::InProcess(message)) => {
                let parts: Vec<String> = message
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        pi::sdk::ContentBlock::Text(text) => Some(text.text.clone()),
                        _ => None,
                    })
                    .collect();

                let text = if parts.is_empty() {
                    "(no text response)".to_string()
                } else {
                    parts.join("\n")
                };

                Ok(ModelResponse { text })
            }
            Ok(SessionPromptResult::RpcEvents(_)) => {
                Err("unexpected rpc transport result".to_string())
            }
            Err(err) => Err(format!("model error: {err}")),
        }
    }
}
