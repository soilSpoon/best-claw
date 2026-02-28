use std::sync::Arc;

use crate::{
    core::session::SessionStore,
    kernel::{ModelConfigPort, PairingControlPort},
};

#[derive(Clone)]
pub struct GatewayRuntimeContext {
    pub model_config: Arc<dyn ModelConfigPort>,
    pub pairing_control: Arc<dyn PairingControlPort>,
    pub dm_policy: String,
    pub sessions: Arc<dyn SessionStore>,
}

impl GatewayRuntimeContext {
    pub fn dm_policy(&self) -> &str {
        &self.dm_policy
    }

    pub fn sessions(&self) -> Arc<dyn SessionStore> {
        Arc::clone(&self.sessions)
    }
}

#[cfg(test)]
mod tests {
    use crate::{
        core::session::InMemorySessionStore,
        kernel::{ModelConfigPort, PairingControlPort},
    };
    use std::sync::{Arc, Mutex};

    use super::GatewayRuntimeContext;

    struct DummyModelConfig {
        model: Mutex<String>,
    }

    impl DummyModelConfig {
        fn new(initial: &str) -> Self {
            Self {
                model: Mutex::new(initial.to_string()),
            }
        }
    }

    impl ModelConfigPort for DummyModelConfig {
        fn current_model(&self) -> String {
            self.model.lock().expect("model lock").clone()
        }

        fn update_model(&self, next_model: String) {
            *self.model.lock().expect("model lock") = next_model;
        }
    }

    #[derive(Default)]
    struct DummyPairingControl {
        approved: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl PairingControlPort for DummyPairingControl {
        async fn list_pending(&self) -> Result<String, String> {
            Ok(self.approved.lock().expect("approved lock").join(","))
        }

        async fn approve(&self, code: &str) -> Result<String, String> {
            self.approved
                .lock()
                .expect("approved lock")
                .push(code.to_string());
            Ok(format!("approved:{code}"))
        }
    }

    #[test]
    fn gateway_runtime_context_dm_policy_returns_inner_reference() {
        let ctx = GatewayRuntimeContext {
            model_config: Arc::new(DummyModelConfig::new("dummy")),
            pairing_control: Arc::new(DummyPairingControl::default()),
            dm_policy: "pairing".to_string(),
            sessions: InMemorySessionStore::shared(),
        };

        assert_eq!(ctx.dm_policy(), "pairing");
    }

    #[test]
    fn gateway_runtime_context_clone_shares_ports() {
        let ctx = GatewayRuntimeContext {
            model_config: Arc::new(DummyModelConfig::new("gpt-1")),
            pairing_control: Arc::new(DummyPairingControl::default()),
            dm_policy: "allow".to_string(),
            sessions: InMemorySessionStore::shared(),
        };
        let cloned = ctx.clone();

        cloned.model_config.update_model("gpt-2".to_string());
        assert_eq!(ctx.model_config.current_model(), "gpt-2");

        let approve = futures::executor::block_on(cloned.pairing_control.approve("abc123"));
        assert_eq!(approve.expect("approve result"), "approved:abc123");

        let list = futures::executor::block_on(ctx.pairing_control.list_pending());
        assert_eq!(list.expect("list result"), "abc123");
    }
}
