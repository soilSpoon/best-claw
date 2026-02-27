//! Kernel module - core abstractions for the runtime.

pub mod channel;
pub mod provider;
pub mod security;

pub use channel::TelegramChannelPort;
pub use provider::{
    CompletionRequest, CompletionResponse, ContentBlock, DriverConfig, LlmDriver, LlmError,
    Message, Role, StreamEvent, ToolSpec, create_driver,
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

pub trait ChannelPort: Send + Sync {
    fn channel_name(&self) -> &str;
}
