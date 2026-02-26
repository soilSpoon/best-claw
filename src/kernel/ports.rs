use async_trait::async_trait;

#[derive(Debug, Clone)]
pub struct ModelRequest {
    pub sender_id: i64,
    pub chat_id: String,
    pub dm_policy: String,
    pub user_text: String,
}

#[derive(Debug, Clone)]
pub struct ModelResponse {
    pub text: String,
}

#[async_trait]
pub trait ProviderPort: Send + Sync {
    fn provider_name(&self) -> &str;
    fn model_name(&self) -> &str;
    async fn complete(&mut self, request: &ModelRequest) -> Result<ModelResponse, String>;
}

#[derive(Debug, Clone)]
pub struct AccessDecision {
    pub allowed: bool,
    pub user_notice: Option<String>,
    pub event_log: Option<String>,
}

pub trait SecurityPolicyPort: Send + Sync {
    fn evaluate_sender(
        &self,
        sender_id: i64,
        sender_text_id: &str,
        chat_id: &str,
    ) -> Result<AccessDecision, String>;
}

#[derive(Debug, Clone)]
pub struct ChannelTurn {
    pub sender_id: i64,
    pub sender_text_id: String,
    pub chat_id: String,
    pub text: String,
}

pub trait ChannelPort: Send + Sync {
    fn channel_name(&self) -> &str;
    fn to_model_request(&self, turn: &ChannelTurn, dm_policy: &str) -> ModelRequest;
}
