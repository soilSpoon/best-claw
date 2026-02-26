use super::ports::{ChannelPort, ChannelTurn, ModelRequest};

pub struct TelegramChannelPort;

impl TelegramChannelPort {
    pub fn new() -> Self {
        Self
    }
}

impl ChannelPort for TelegramChannelPort {
    fn channel_name(&self) -> &str {
        "telegram"
    }

    fn to_model_request(&self, turn: &ChannelTurn, dm_policy: &str) -> ModelRequest {
        ModelRequest {
            sender_id: turn.sender_id,
            chat_id: turn.chat_id.clone(),
            dm_policy: dm_policy.to_string(),
            user_text: turn.text.clone(),
        }
    }
}
