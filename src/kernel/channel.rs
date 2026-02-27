use super::ChannelPort;

#[derive(Default)]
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
}

#[cfg(test)]
mod tests {
    use crate::kernel::ChannelPort;

    use super::TelegramChannelPort;

    #[test]
    fn new_constructs_telegram_channel_port() {
        let channel = TelegramChannelPort::new();
        assert_eq!(channel.channel_name(), "telegram");
    }

    #[test]
    fn channel_name_returns_telegram() {
        let channel = TelegramChannelPort;
        assert_eq!(channel.channel_name(), "telegram");
    }
}
