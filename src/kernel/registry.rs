use std::sync::Arc;

use crate::{
    core::session::{InMemorySessionStore, SessionStore},
    extensions::{
        auth::AuthExtension, config::ConfigExtension, onboard::OnboardExtension,
        pairing::PairingExtension, skill_tools::SkillsExtension,
        telegram_gateway::TelegramGatewayExtension, tui::TuiExtension,
    },
    runtime::core::{AppCore, ExtensionHandler},
};

pub struct AppBuilder {
    handlers: Vec<Arc<dyn ExtensionHandler>>,
    sessions: Arc<dyn SessionStore>,
}

impl AppBuilder {
    pub fn new() -> Self {
        Self {
            handlers: default_handlers(),
            sessions: InMemorySessionStore::shared(),
        }
    }

    pub fn with_handlers(mut self, handlers: Vec<Arc<dyn ExtensionHandler>>) -> Self {
        self.handlers = handlers;
        self
    }

    pub fn with_sessions(mut self, sessions: Arc<dyn SessionStore>) -> Self {
        self.sessions = sessions;
        self
    }

    pub fn build(self) -> AppCore {
        AppCore::new(self.handlers, self.sessions)
    }
}

impl Default for AppBuilder {
    fn default() -> Self {
        Self::new()
    }
}

pub fn default_handlers() -> Vec<Arc<dyn ExtensionHandler>> {
    vec![
        Arc::new(AuthExtension),
        Arc::new(ConfigExtension),
        Arc::new(OnboardExtension),
        Arc::new(PairingExtension),
        Arc::new(TelegramGatewayExtension),
        Arc::new(TuiExtension),
        Arc::new(SkillsExtension),
    ]
}

#[cfg(test)]
mod tests {
    use crate::runtime::command::Command;

    use super::AppBuilder;

    #[tokio::test(flavor = "current_thread")]
    async fn app_builder_builds_dispatchable_core() {
        let core = AppBuilder::new().build();
        let result = core.dispatch(Command::Tui).await;
        assert_eq!(result.0, 0);
    }
}
