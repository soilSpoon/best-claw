//! Kernel module - core abstractions for the runtime.

use crate::core::session::SessionStore;

pub mod channel;
pub mod conversation;
pub mod provider;
pub mod registry;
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

#[derive(Debug, Clone)]
pub struct MemoryHistorySlice {
    pub summary: Option<String>,
    pub recent: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct MemoryStatusSnapshot {
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub total_tokens: i64,
    pub context_window: u32,
    pub pressure_percent: f64,
    pub pressure_label: String,
    pub compaction_count: i64,
}

#[derive(Debug, Clone)]
pub struct MemorySkillDescriptor {
    pub name: String,
    pub version: String,
    pub source: String,
}

#[derive(Debug, Clone)]
pub struct MemorySkillRecord {
    pub skill_name: String,
    pub version: Option<String>,
    pub source: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct MemoryCompactionParams {
    pub max_history_messages: usize,
    pub token_threshold_ratio: f64,
    pub max_source_chars: usize,
    pub max_summary_chars: usize,
}

pub trait MemoryStorePort: Send + Sync {
    fn get_or_create_thread(
        &self,
        user_id: &str,
        channel: &str,
        external_thread_id: &str,
        now_epoch: i64,
    ) -> Result<String, String>;

    fn insert_message(
        &self,
        thread_id: &str,
        role: &str,
        content: &str,
        is_summary: bool,
        metadata_json: Option<&str>,
        created_at: i64,
    ) -> Result<(), String>;

    fn load_history_slice(
        &self,
        thread_id: &str,
        keep_recent_tokens: u32,
    ) -> Result<MemoryHistorySlice, String>;

    fn update_usage(
        &self,
        thread_id: &str,
        estimated_input_tokens: u32,
        provider_prompt_tokens: u32,
        provider_completion_tokens: u32,
        now_epoch: i64,
    ) -> Result<(), String>;

    fn sync_skills_registry(&self, skills: &[MemorySkillDescriptor]) -> Result<(), String>;

    fn enabled_skills(&self) -> Result<Vec<MemorySkillRecord>, String>;

    fn compact_thread_if_needed(
        &self,
        thread_id: &str,
        keep_recent_tokens: u32,
        context_window: u32,
        params: MemoryCompactionParams,
        summarizer: &mut dyn FnMut(&str) -> Result<String, String>,
    ) -> Result<bool, String>;

    fn thread_status(
        &self,
        thread_id: &str,
        context_window: u32,
    ) -> Result<MemoryStatusSnapshot, String>;
}

pub trait ClockPort: Send + Sync {
    fn now_epoch_secs(&self) -> i64;
}

pub trait ModelConfigPort: Send + Sync {
    fn current_model(&self) -> String;
    fn update_model(&self, next_model: String);
}

#[async_trait::async_trait]
pub trait PairingControlPort: Send + Sync {
    async fn list_pending(&self) -> Result<String, String>;
    async fn approve(&self, code: &str) -> Result<String, String>;
}

#[derive(Clone)]
pub struct GatewayRuntimeContext {
    pub model_config: std::sync::Arc<dyn ModelConfigPort>,
    pub pairing_control: std::sync::Arc<dyn PairingControlPort>,
    pub dm_policy: String,
    pub sessions: std::sync::Arc<dyn SessionStore>,
}

impl GatewayRuntimeContext {
    pub fn dm_policy(&self) -> &str {
        &self.dm_policy
    }

    pub fn sessions(&self) -> std::sync::Arc<dyn SessionStore> {
        std::sync::Arc::clone(&self.sessions)
    }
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

    fn as_any(&self) -> &dyn std::any::Any;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::session::InMemorySessionStore;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::sync::{Arc, Mutex};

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
            self.model.lock().unwrap().clone()
        }

        fn update_model(&self, next_model: String) {
            *self.model.lock().unwrap() = next_model;
        }
    }

    #[derive(Default)]
    struct DummyPairingControl {
        approved: Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl PairingControlPort for DummyPairingControl {
        async fn list_pending(&self) -> Result<String, String> {
            Ok(self.approved.lock().unwrap().join(","))
        }

        async fn approve(&self, code: &str) -> Result<String, String> {
            self.approved.lock().unwrap().push(code.to_string());
            Ok(format!("approved:{code}"))
        }
    }

    struct DummySecurityPolicy;

    impl SecurityPolicyPort for DummySecurityPolicy {
        fn evaluate_sender(
            &self,
            sender_id: i64,
            sender_text_id: &str,
            chat_id: &str,
        ) -> Result<AccessDecision, String> {
            Ok(AccessDecision {
                allowed: sender_id > 0,
                user_notice: Some(format!("{sender_text_id}:{chat_id}")),
                event_log: Some(sender_id.to_string()),
            })
        }
    }

    struct DummyPairingStore;

    impl PairingStorePort for DummyPairingStore {
        fn is_sender_approved(&self, sender_id: i64) -> Result<bool, String> {
            Ok(sender_id == 42)
        }

        fn get_or_create_pending_pairing_code(
            &self,
            sender_id: i64,
            chat_id: &str,
        ) -> Result<String, String> {
            Ok(format!("{sender_id}-{chat_id}"))
        }
    }

    struct DummyMemoryStore;

    impl MemoryStorePort for DummyMemoryStore {
        fn get_or_create_thread(
            &self,
            user_id: &str,
            channel: &str,
            external_thread_id: &str,
            _now_epoch: i64,
        ) -> Result<String, String> {
            Ok(format!("{user_id}:{channel}:{external_thread_id}"))
        }

        fn insert_message(
            &self,
            _thread_id: &str,
            _role: &str,
            _content: &str,
            _is_summary: bool,
            _metadata_json: Option<&str>,
            _created_at: i64,
        ) -> Result<(), String> {
            Ok(())
        }

        fn load_history_slice(
            &self,
            thread_id: &str,
            _keep_recent_tokens: u32,
        ) -> Result<MemoryHistorySlice, String> {
            Ok(MemoryHistorySlice {
                summary: Some(format!("summary:{thread_id}")),
                recent: vec![
                    ("user".to_string(), "hello".to_string()),
                    ("assistant".to_string(), "hi".to_string()),
                ],
            })
        }

        fn update_usage(
            &self,
            _thread_id: &str,
            _estimated_input_tokens: u32,
            _provider_prompt_tokens: u32,
            _provider_completion_tokens: u32,
            _now_epoch: i64,
        ) -> Result<(), String> {
            Ok(())
        }

        fn sync_skills_registry(&self, _skills: &[MemorySkillDescriptor]) -> Result<(), String> {
            Ok(())
        }

        fn enabled_skills(&self) -> Result<Vec<MemorySkillRecord>, String> {
            Ok(vec![MemorySkillRecord {
                skill_name: "pairing".to_string(),
                version: Some("1.0.0".to_string()),
                source: Some("builtin".to_string()),
                enabled: true,
            }])
        }

        fn compact_thread_if_needed(
            &self,
            _thread_id: &str,
            _keep_recent_tokens: u32,
            _context_window: u32,
            _params: MemoryCompactionParams,
            summarizer: &mut dyn FnMut(&str) -> Result<String, String>,
        ) -> Result<bool, String> {
            let _ = summarizer("source")?;
            Ok(true)
        }

        fn thread_status(
            &self,
            _thread_id: &str,
            context_window: u32,
        ) -> Result<MemoryStatusSnapshot, String> {
            Ok(MemoryStatusSnapshot {
                input_tokens: 5,
                output_tokens: 7,
                total_tokens: 12,
                context_window,
                pressure_percent: 10.0,
                pressure_label: "low".to_string(),
                compaction_count: 1,
            })
        }
    }

    struct DummyClock {
        now: AtomicI64,
    }

    impl ClockPort for DummyClock {
        fn now_epoch_secs(&self) -> i64 {
            self.now.load(Ordering::SeqCst)
        }
    }

    struct DummyChannel;

    impl ChannelPort for DummyChannel {
        fn channel_name(&self) -> &str {
            "telegram"
        }
    }

    struct DummySystemPrompt;

    impl SystemPromptPort for DummySystemPrompt {
        fn system_prompt(&self) -> &str {
            "system"
        }
    }

    struct DummyToolRegistry;

    impl ToolRegistryPort for DummyToolRegistry {
        fn tools_for_message(
            &self,
            sender_id: i64,
            sender_text_id: &str,
            chat_id: &str,
            text: &str,
        ) -> ToolsPayload {
            ToolsPayload::new(vec![ToolSpec::new(
                "inspect",
                format!("{sender_id}:{sender_text_id}:{chat_id}:{text}"),
                serde_json::json!({"type":"object","properties":{}}),
            )])
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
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
        assert_eq!(approve.unwrap(), "approved:abc123");

        let list = futures::executor::block_on(ctx.pairing_control.list_pending());
        assert_eq!(list.unwrap(), "abc123");
    }

    #[test]
    fn kernel_ports_and_structs_are_exercised_via_trait_objects() {
        let turn = ChannelTurn {
            sender_id: 42,
            sender_text_id: "u42".to_string(),
            chat_id: "chat-1".to_string(),
            text: "hello".to_string(),
        };
        assert_eq!(turn.sender_id, 42);
        assert_eq!(turn.text, "hello");

        let security: Arc<dyn SecurityPolicyPort> = Arc::new(DummySecurityPolicy);
        let decision = security
            .evaluate_sender(turn.sender_id, &turn.sender_text_id, &turn.chat_id)
            .unwrap();
        assert!(decision.allowed);
        assert_eq!(decision.user_notice.unwrap(), "u42:chat-1");
        assert_eq!(decision.event_log.unwrap(), "42");

        let pairing_store: Arc<dyn PairingStorePort> = Arc::new(DummyPairingStore);
        assert!(pairing_store.is_sender_approved(42).unwrap());
        assert_eq!(
            pairing_store
                .get_or_create_pending_pairing_code(42, "chat-1")
                .unwrap(),
            "42-chat-1"
        );

        let memory: Arc<dyn MemoryStorePort> = Arc::new(DummyMemoryStore);
        let thread_id = memory
            .get_or_create_thread("u42", "telegram", "ext-1", 100)
            .unwrap();
        memory
            .insert_message(&thread_id, "user", "hello", false, None, 101)
            .unwrap();
        memory.update_usage(&thread_id, 10, 20, 30, 102).unwrap();
        memory
            .sync_skills_registry(&[MemorySkillDescriptor {
                name: "pairing".to_string(),
                version: "1.0.0".to_string(),
                source: "builtin".to_string(),
            }])
            .unwrap();

        let history = memory.load_history_slice(&thread_id, 1000).unwrap();
        assert_eq!(history.summary.unwrap(), format!("summary:{thread_id}"));
        assert_eq!(history.recent.len(), 2);

        let enabled = memory.enabled_skills().unwrap();
        assert_eq!(enabled.len(), 1);
        assert!(enabled[0].enabled);

        let mut compact_calls = 0;
        let compacted = memory
            .compact_thread_if_needed(
                &thread_id,
                100,
                4096,
                MemoryCompactionParams {
                    max_history_messages: 20,
                    token_threshold_ratio: 0.8,
                    max_source_chars: 3000,
                    max_summary_chars: 800,
                },
                &mut |source| {
                    compact_calls += 1;
                    Ok(format!("summary:{source}"))
                },
            )
            .unwrap();
        assert!(compacted);
        assert_eq!(compact_calls, 1);

        let status = memory.thread_status(&thread_id, 8192).unwrap();
        assert_eq!(status.context_window, 8192);
        assert_eq!(status.total_tokens, 12);

        let clock: Arc<dyn ClockPort> = Arc::new(DummyClock {
            now: AtomicI64::new(12345),
        });
        assert_eq!(clock.now_epoch_secs(), 12345);

        let channel: Arc<dyn ChannelPort> = Arc::new(DummyChannel);
        assert_eq!(channel.channel_name(), "telegram");

        let prompt: Arc<dyn SystemPromptPort> = Arc::new(DummySystemPrompt);
        assert_eq!(prompt.system_prompt(), "system");

        let registry: Arc<dyn ToolRegistryPort> = Arc::new(DummyToolRegistry);
        let payload = registry.tools_for_message(42, "u42", "chat-1", "hello");
        assert!(!payload.is_empty());
        assert_eq!(payload.tools[0].name, "inspect");
    }
}
