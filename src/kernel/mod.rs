//! Kernel module - core abstractions for the runtime.

pub mod channel;
pub mod provider;
pub mod security;

pub use channel::TelegramChannelPort;
pub use provider::{
    CompletionRequest, CompletionResponse, ContentBlock, DriverConfig, LlmDriver, LlmError,
    Message, Role, StreamEvent, ToolSpec, ToolsPayload, create_driver,
};
pub use security::TelegramSecurityPolicy;

#[derive(Debug, Clone)]
pub struct AccessDecision {
    pub allowed: bool,
    pub user_notice: Option<String>,
    pub event_log: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ChannelTurn {
    pub sender_id: i64,
    pub sender_text_id: String,
    pub chat_id: String,
    pub text: String,
}

pub trait SecurityPolicyPort: Send + Sync {
    fn evaluate_sender(
        &self,
        sender_id: i64,
        sender_text_id: &str,
        chat_id: &str,
    ) -> Result<AccessDecision, String>;
}

pub trait PairingStorePort: Send + Sync {
    fn is_sender_approved(&self, sender_id: i64) -> Result<bool, String>;

    fn get_or_create_pending_pairing_code(
        &self,
        sender_id: i64,
        chat_id: &str,
    ) -> Result<String, String>;
}

pub trait ChannelPort: Send + Sync {
    fn channel_name(&self) -> &str;
}

pub trait SystemPromptPort: Send + Sync {
    fn system_prompt(&self) -> &str;
}

pub trait ToolRegistryPort: Send + Sync {
    fn tools_for_message(
        &self,
        sender_id: i64,
        sender_text_id: &str,
        chat_id: &str,
        text: &str,
    ) -> ToolsPayload;
}
