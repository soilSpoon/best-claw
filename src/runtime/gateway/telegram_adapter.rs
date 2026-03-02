use std::sync::{Arc, mpsc};

use teloxide::{
    prelude::*,
    respond,
    types::{ChatAction, Message as TgMessage, ParseMode},
};

use super::formatting::{OutgoingTelegramMessage, collect_outgoing_messages, parse_sender_id};
use crate::kernel::conversation::{
    ConversationKernel, ConversationTurn, ConversationTurnResult, now_epoch_secs,
};

async fn run_typing_loop(bot: Bot, chat_id: ChatId) {
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(6));
    loop {
        interval.tick().await;
        let _ = bot.send_chat_action(chat_id, ChatAction::Typing).await;
    }
}

fn maybe_spawn_typing_loop(
    enable_typing_loop: bool,
    bot: &Bot,
    chat_id: ChatId,
) -> Option<tokio::task::JoinHandle<()>> {
    if enable_typing_loop {
        Some(tokio::spawn(run_typing_loop(bot.clone(), chat_id)))
    } else {
        None
    }
}

struct IncomingEnvelope {
    chat_id: ChatId,
    text: Option<String>,
    sender_text_id: String,
}

async fn handle_telegram_message_core_with_sender<F, Fut, S, SendFut>(
    bot: Bot,
    incoming: IncomingEnvelope,
    tx: mpsc::Sender<String>,
    enable_typing_loop: bool,
    handle_turn: F,
    mut send_outgoing: S,
) where
    F: FnOnce(ConversationTurn) -> Fut,
    Fut: std::future::Future<Output = ConversationTurnResult>,
    S: FnMut(OutgoingTelegramMessage) -> SendFut,
    SendFut: std::future::Future<Output = Result<(), String>>,
{
    let IncomingEnvelope {
        chat_id,
        text,
        sender_text_id,
    } = incoming;

    let Some(text) = text else {
        let _ = tx.send("ignored non-text message".to_string());
        return;
    };

    let Some(sender_id) = parse_sender_id(&sender_text_id) else {
        let _ = tx.send("blocked message from unknown sender".to_string());
        return;
    };

    let typing_task = maybe_spawn_typing_loop(enable_typing_loop, &bot, chat_id);

    let turn = ConversationTurn {
        sender_id,
        sender_text_id: sender_text_id.clone(),
        chat_id: chat_id.to_string(),
        text,
        now_epoch_secs: now_epoch_secs(),
    };
    let result = handle_turn(turn).await;

    if let Some(task) = typing_task {
        task.abort();
    }

    for line in &result.logs {
        let _ = tx.send(line.clone());
    }

    let outgoing_messages = collect_outgoing_messages(result);
    for outgoing in outgoing_messages {
        if let Err(err) = send_outgoing(outgoing).await {
            let _ = tx.send(format!("send failed: {err}"));
        }
    }
}

async fn handle_telegram_message_core<F, Fut>(
    bot: Bot,
    chat_id: ChatId,
    text: Option<String>,
    sender_text_id: String,
    tx: mpsc::Sender<String>,
    enable_typing_loop: bool,
    handle_turn: F,
) where
    F: FnOnce(ConversationTurn) -> Fut,
    Fut: std::future::Future<Output = ConversationTurnResult>,
{
    let send_bot = bot.clone();
    handle_telegram_message_core_with_sender(
        bot,
        IncomingEnvelope {
            chat_id,
            text,
            sender_text_id,
        },
        tx,
        enable_typing_loop,
        handle_turn,
        move |outgoing| {
            let bot = send_bot.clone();
            async move {
                match outgoing {
                    OutgoingTelegramMessage::Plain(text) => bot
                        .send_message(chat_id, text)
                        .await
                        .map(|_| ())
                        .map_err(|err| err.to_string()),
                    OutgoingTelegramMessage::Html(html) => bot
                        .send_message(chat_id, html)
                        .parse_mode(ParseMode::Html)
                        .await
                        .map(|_| ())
                        .map_err(|err| err.to_string()),
                }
            }
        },
    )
    .await;
}

fn message_envelope(msg: &TgMessage) -> (Option<String>, String, ChatId) {
    let text = msg.text().map(ToString::to_string);
    let sender_text_id = msg
        .from
        .as_ref()
        .map(|user| user.id.0.to_string())
        .unwrap_or_else(|| "unknown".to_string());
    let chat_id = msg.chat.id;
    (text, sender_text_id, chat_id)
}

async fn handle_telegram_message_with_typing(
    bot: Bot,
    msg: TgMessage,
    kernel: Arc<tokio::sync::Mutex<ConversationKernel>>,
    tx: mpsc::Sender<String>,
    enable_typing_loop: bool,
) {
    let (text, sender_text_id, chat_id) = message_envelope(&msg);

    handle_telegram_message_core(
        bot,
        chat_id,
        text,
        sender_text_id,
        tx,
        enable_typing_loop,
        move |turn| {
            let kernel = Arc::clone(&kernel);
            async move {
                let mut guard = kernel.lock().await;
                guard.handle_turn(turn).await
            }
        },
    )
    .await;
}

async fn handle_telegram_message(
    bot: Bot,
    msg: TgMessage,
    kernel: Arc<tokio::sync::Mutex<ConversationKernel>>,
    tx: mpsc::Sender<String>,
) {
    handle_telegram_message_with_typing(bot, msg, kernel, tx, true).await;
}

pub(super) struct TelegramGatewayAdapter {
    bot: Bot,
    log_tx: mpsc::Sender<String>,
    shutdown_rx: tokio::sync::mpsc::Receiver<()>,
}

impl TelegramGatewayAdapter {
    pub(super) fn new(
        bot: Bot,
        log_tx: mpsc::Sender<String>,
        shutdown_rx: tokio::sync::mpsc::Receiver<()>,
    ) -> Self {
        Self {
            bot,
            log_tx,
            shutdown_rx,
        }
    }

    pub(super) async fn run(self, kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>) {
        let TelegramGatewayAdapter {
            bot,
            log_tx,
            mut shutdown_rx,
        } = self;

        let kernel_for_bot = Arc::clone(&kernel_state);

        let bot_logs = log_tx.clone();
        let mut bot_task = tokio::spawn(async move {
            teloxide::repl(bot, move |bot: Bot, msg: TgMessage| {
                let tx = bot_logs.clone();
                let kernel = Arc::clone(&kernel_for_bot);
                async move {
                    handle_telegram_message(bot, msg, kernel, tx).await;
                    respond(())
                }
            })
            .await;
        });

        tokio::select! {
            _ = shutdown_rx.recv() => {}
            _ = &mut bot_task => {}
        }

        bot_task.abort();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    };

    use async_trait::async_trait;
    use teloxide::types::{ChatId, Message as TgMessage};

    use super::{
        OutgoingTelegramMessage, TelegramGatewayAdapter, handle_telegram_message,
        handle_telegram_message_core, handle_telegram_message_core_with_sender, message_envelope,
        parse_sender_id,
    };
    use crate::core::session::InMemorySessionStore;
    use crate::kernel::provider::{StopReason, StreamResult, TokenUsage};
    use crate::kernel::{
        AccessDecision, CompletionRequest, CompletionResponse, LlmDriver, LlmError,
        ModelConfigPort, PairingControlPort, SecurityPolicyPort, SystemPromptPort,
        ToolRegistryPort, ToolsPayload,
        conversation::{ConversationKernel, ConversationTurnResult},
    };

    struct StubPrompt;

    impl SystemPromptPort for StubPrompt {
        fn system_prompt(&self) -> &str {
            "system"
        }
    }

    struct AllowPolicy;

    impl SecurityPolicyPort for AllowPolicy {
        fn evaluate_sender(
            &self,
            _sender_id: i64,
            _sender_text_id: &str,
            _chat_id: &str,
        ) -> Result<AccessDecision, String> {
            Ok(AccessDecision {
                allowed: true,
                user_notice: None,
                event_log: None,
            })
        }
    }

    struct EmptyTools;

    impl ToolRegistryPort for EmptyTools {
        fn tools_for_message(
            &self,
            _sender_id: i64,
            _sender_text_id: &str,
            _chat_id: &str,
            _text: &str,
        ) -> ToolsPayload {
            ToolsPayload::default()
        }

        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    struct StubDriver;

    #[async_trait]
    impl LlmDriver for StubDriver {
        async fn complete(
            &self,
            request: &CompletionRequest,
            _tools: Option<&ToolsPayload>,
        ) -> Result<CompletionResponse, LlmError> {
            Ok(CompletionResponse {
                id: "id".to_string(),
                model: request.model.clone(),
                content: "stub reply".to_string(),
                tool_calls: vec![],
                stop_reason: StopReason::Stop,
                usage: TokenUsage::default(),
            })
        }

        async fn stream(
            &self,
            _request: &CompletionRequest,
            _tools: Option<&ToolsPayload>,
        ) -> Result<StreamResult, LlmError> {
            Err(LlmError::Http("not-implemented".to_string()))
        }

        fn provider_name(&self) -> &str {
            "stub"
        }
    }

    struct StubModelConfig;

    impl ModelConfigPort for StubModelConfig {
        fn current_model(&self) -> String {
            "gpt-4.1-mini".to_string()
        }

        fn update_model(&self, _next_model: String) {}
    }

    struct StubPairingControl;

    #[async_trait]
    impl PairingControlPort for StubPairingControl {
        async fn list_pending(&self) -> Result<String, String> {
            Ok(String::new())
        }

        async fn approve(&self, _code: &str) -> Result<String, String> {
            Ok(String::new())
        }
    }

    fn kernel_for_adapter_tests() -> ConversationKernel {
        let model_config: Arc<dyn ModelConfigPort> = Arc::new(StubModelConfig);
        let pairing_control: Arc<dyn PairingControlPort> = Arc::new(StubPairingControl);
        ConversationKernel {
            driver: Arc::new(StubDriver),
            prompt: Arc::new(StubPrompt),
            security_policy: Arc::new(AllowPolicy),
            tool_registry: Arc::new(EmptyTools),
            memory_store: None,
            model_config,
            pairing_control,
            sessions: InMemorySessionStore::shared(),
            dm_policy: "pairing".to_string(),
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_core_non_text_logs_and_returns() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, rx) = mpsc::channel();

        handle_telegram_message_core(
            bot,
            ChatId(1),
            None,
            "42".to_string(),
            tx,
            false,
            |_| async {
                panic!("turn handler should not be called for non-text");
            },
        )
        .await;

        let logs: Vec<String> = rx.try_iter().collect();
        assert!(logs.iter().any(|line| line == "ignored non-text message"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_core_unknown_sender_logs_and_returns() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, rx) = mpsc::channel();

        handle_telegram_message_core(
            bot,
            ChatId(1),
            Some("hello".to_string()),
            "not-a-number".to_string(),
            tx,
            false,
            |_| async {
                panic!("turn handler should not be called for unknown sender");
            },
        )
        .await;

        let logs: Vec<String> = rx.try_iter().collect();
        assert!(
            logs.iter()
                .any(|line| line == "blocked message from unknown sender")
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_core_allowed_sender_invokes_turn_handler_and_forwards_logs_without_outgoing() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, rx) = mpsc::channel();
        let called = Arc::new(AtomicBool::new(false));
        let called_clone = Arc::clone(&called);

        handle_telegram_message_core(
            bot,
            ChatId(1),
            Some("hello".to_string()),
            "42".to_string(),
            tx,
            false,
            move |turn| {
                called_clone.store(true, Ordering::Relaxed);
                assert_eq!(turn.sender_id, 42);
                assert_eq!(turn.sender_text_id, "42");
                assert_eq!(turn.text, "hello");
                async {
                    ConversationTurnResult {
                        blocked: true,
                        user_notice: None,
                        reply: None,
                        logs: vec!["kernel-log-line".to_string()],
                        compaction_notice: None,
                    }
                }
            },
        )
        .await;

        assert!(called.load(Ordering::Relaxed));
        let logs: Vec<String> = rx.try_iter().collect();
        assert!(logs.iter().any(|line| line == "kernel-log-line"));
        assert!(!logs.iter().any(|line| line.starts_with("send failed:")));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_core_with_sender_reports_send_failure() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, rx) = mpsc::channel();

        handle_telegram_message_core_with_sender(
            bot,
            super::IncomingEnvelope {
                chat_id: ChatId(1),
                text: Some("hello".to_string()),
                sender_text_id: "42".to_string(),
            },
            tx,
            false,
            |_turn| async {
                ConversationTurnResult {
                    blocked: false,
                    user_notice: None,
                    reply: Some("reply".to_string()),
                    logs: vec!["kernel-log-line".to_string()],
                    compaction_notice: Some("compact".to_string()),
                }
            },
            |_outgoing| async { Err("boom".to_string()) },
        )
        .await;

        let logs: Vec<String> = rx.try_iter().collect();
        assert!(logs.iter().any(|line| line == "kernel-log-line"));
        assert!(logs.iter().any(|line| line == "send failed: boom"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_core_with_sender_sends_plain_and_html_outgoing() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, rx) = mpsc::channel();
        let sent = Arc::new(std::sync::Mutex::new(Vec::<OutgoingTelegramMessage>::new()));
        let sent_clone = Arc::clone(&sent);

        handle_telegram_message_core_with_sender(
            bot,
            super::IncomingEnvelope {
                chat_id: ChatId(1),
                text: Some("hello".to_string()),
                sender_text_id: "42".to_string(),
            },
            tx,
            false,
            |_turn| async {
                ConversationTurnResult {
                    blocked: true,
                    user_notice: Some("blocked notice".to_string()),
                    reply: None,
                    logs: vec![],
                    compaction_notice: None,
                }
            },
            move |outgoing| {
                let sent = Arc::clone(&sent_clone);
                async move {
                    sent.lock().expect("lock").push(outgoing);
                    Ok(())
                }
            },
        )
        .await;

        {
            let sent_blocked = sent.lock().expect("lock");
            assert_eq!(sent_blocked.len(), 1);
            match &sent_blocked[0] {
                OutgoingTelegramMessage::Plain(text) => assert_eq!(text, "blocked notice"),
                OutgoingTelegramMessage::Html(_) => panic!("expected plain outgoing message"),
            }
        }

        let (tx2, _rx2) = mpsc::channel();
        let _ = rx.try_iter().count();
        handle_telegram_message_core_with_sender(
            teloxide::Bot::new("dummy-token"),
            super::IncomingEnvelope {
                chat_id: ChatId(1),
                text: Some("hello".to_string()),
                sender_text_id: "42".to_string(),
            },
            tx2,
            false,
            |_turn| async {
                ConversationTurnResult {
                    blocked: false,
                    user_notice: None,
                    reply: Some("**reply**".to_string()),
                    logs: vec![],
                    compaction_notice: Some("**compact**".to_string()),
                }
            },
            {
                let sent = Arc::clone(&sent);
                move |outgoing| {
                    let sent = Arc::clone(&sent);
                    async move {
                        sent.lock().expect("lock").push(outgoing);
                        Ok(())
                    }
                }
            },
        )
        .await;

        let sent_all = sent.lock().expect("lock");
        assert_eq!(sent_all.len(), 3);
        match &sent_all[1] {
            OutgoingTelegramMessage::Html(text) => assert!(text.contains("<b>compact</b>")),
            OutgoingTelegramMessage::Plain(_) => panic!("expected html compaction message"),
        }
        match &sent_all[2] {
            OutgoingTelegramMessage::Html(text) => assert!(text.contains("<b>reply</b>")),
            OutgoingTelegramMessage::Plain(_) => panic!("expected html reply message"),
        }
    }

    #[test]
    fn message_envelope_extracts_text_and_sender_when_present() {
        let json = r#"{
            "message_id": 1,
            "from": {
                "id": 123456789,
                "is_bot": false,
                "first_name": "Test",
                "username": "test_user"
            },
            "chat": {
                "id": 987654321,
                "type": "private",
                "first_name": "Test"
            },
            "date": 0,
            "text": "hello from telegram"
        }"#;

        let msg: TgMessage = serde_json::from_str(json).expect("valid telegram message JSON");
        let (text, sender_text_id, chat_id) = message_envelope(&msg);

        assert_eq!(text.as_deref(), Some("hello from telegram"));
        assert_eq!(sender_text_id, "123456789");
        assert_eq!(chat_id, ChatId(987654321));
    }

    #[test]
    fn message_envelope_uses_unknown_when_from_is_absent() {
        let json = r#"{
            "message_id": 1,
            "chat": {
                "id": 777,
                "type": "private",
                "first_name": "NoSender"
            },
            "date": 0,
            "text": "no sender here"
        }"#;

        let msg: TgMessage = serde_json::from_str(json).expect("valid telegram message JSON");
        let (text, sender_text_id, chat_id) = message_envelope(&msg);

        assert_eq!(text.as_deref(), Some("no sender here"));
        assert_eq!(sender_text_id, "unknown");
        assert_eq!(chat_id, ChatId(777));
    }

    #[test]
    fn telegram_gateway_adapter_new_initializes_fields() {
        let bot = teloxide::Bot::new("dummy-token");
        let (log_tx, log_rx) = mpsc::channel::<String>();
        let (_shutdown_tx, shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);

        let adapter = TelegramGatewayAdapter::new(bot, log_tx, shutdown_rx);

        adapter
            .log_tx
            .send("ping".to_string())
            .expect("send through adapter log channel");
        let received = log_rx.recv().expect("receive from log channel");
        assert_eq!(received, "ping");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_telegram_message_invokes_kernel_and_forwards_incoming_log() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, rx) = mpsc::channel();
        let kernel = Arc::new(tokio::sync::Mutex::new(kernel_for_adapter_tests()));

        let json = r#"{
            "message_id": 11,
            "from": {
                "id": 4242,
                "is_bot": false,
                "first_name": "User",
                "username": "u"
            },
            "chat": {
                "id": 999,
                "type": "private",
                "first_name": "User"
            },
            "date": 0,
            "text": "hello kernel"
        }"#;
        let msg: TgMessage = serde_json::from_str(json).expect("valid telegram message JSON");

        super::handle_telegram_message_with_typing(bot, msg, kernel, tx, false).await;

        let logs: Vec<String> = rx.try_iter().collect();
        assert!(
            logs.iter()
                .any(|line| line.contains("incoming from 4242: hello kernel"))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_telegram_message_entrypoint_processes_message() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, rx) = mpsc::channel();
        let kernel = Arc::new(tokio::sync::Mutex::new(kernel_for_adapter_tests()));

        let json = r#"{
            "message_id": 12,
            "from": {
                "id": 5252,
                "is_bot": false,
                "first_name": "User",
                "username": "u2"
            },
            "chat": {
                "id": 1001,
                "type": "private",
                "first_name": "User"
            },
            "date": 0,
            "text": "entrypoint"
        }"#;
        let msg: TgMessage = serde_json::from_str(json).expect("valid telegram message JSON");

        handle_telegram_message(bot, msg, kernel, tx).await;

        let logs: Vec<String> = rx.try_iter().collect();
        assert!(
            logs.iter()
                .any(|line| line.contains("incoming from 5252: entrypoint"))
        );
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_core_with_sender_without_messages_does_not_call_sender() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, _rx) = mpsc::channel();
        let sends = Arc::new(AtomicUsize::new(0));

        handle_telegram_message_core_with_sender(
            bot,
            super::IncomingEnvelope {
                chat_id: ChatId(1),
                text: Some("hello".to_string()),
                sender_text_id: "42".to_string(),
            },
            tx,
            false,
            |_turn| async {
                ConversationTurnResult {
                    blocked: false,
                    user_notice: None,
                    reply: None,
                    logs: vec![],
                    compaction_notice: None,
                }
            },
            {
                let sends = Arc::clone(&sends);
                move |_outgoing| {
                    let sends = Arc::clone(&sends);
                    async move {
                        sends.fetch_add(1, Ordering::Relaxed);
                        Ok(())
                    }
                }
            },
        )
        .await;

        assert_eq!(sends.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn parse_sender_id_accepts_numeric_and_rejects_edge_inputs() {
        assert_eq!(parse_sender_id("0"), Some(0));
        assert_eq!(parse_sender_id("-7"), Some(-7));
        assert_eq!(parse_sender_id(""), None);
        assert_eq!(parse_sender_id(" 42"), None);
        assert_eq!(parse_sender_id("42 "), None);
        assert_eq!(parse_sender_id("42x"), None);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn maybe_spawn_typing_loop_respects_toggle() {
        let bot = teloxide::Bot::new("dummy-token");
        let none = super::maybe_spawn_typing_loop(false, &bot, ChatId(100));
        assert!(none.is_none());

        let some = super::maybe_spawn_typing_loop(true, &bot, ChatId(100));
        assert!(some.is_some());
        if let Some(task) = some {
            task.abort();
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_core_with_sender_reports_partial_send_failure_after_success() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, rx) = mpsc::channel();
        let sends = Arc::new(AtomicUsize::new(0));

        handle_telegram_message_core_with_sender(
            bot,
            super::IncomingEnvelope {
                chat_id: ChatId(1),
                text: Some("hello".to_string()),
                sender_text_id: "42".to_string(),
            },
            tx,
            false,
            |_turn| async {
                ConversationTurnResult {
                    blocked: false,
                    user_notice: None,
                    reply: Some("**reply**".to_string()),
                    logs: vec![],
                    compaction_notice: Some("**compact**".to_string()),
                }
            },
            {
                let sends = Arc::clone(&sends);
                move |_outgoing| {
                    let sends = Arc::clone(&sends);
                    async move {
                        let call = sends.fetch_add(1, Ordering::Relaxed);
                        if call == 0 {
                            Ok(())
                        } else {
                            Err("second-fail".to_string())
                        }
                    }
                }
            },
        )
        .await;

        assert_eq!(sends.load(Ordering::Relaxed), 2);
        let logs: Vec<String> = rx.try_iter().collect();
        assert!(logs.iter().any(|line| line == "send failed: second-fail"));
    }

    #[test]
    fn message_envelope_returns_none_for_non_text_message() {
        let json = r#"{
            "message_id": 2,
            "from": {
                "id": 2468,
                "is_bot": false,
                "first_name": "PhotoUser"
            },
            "chat": {
                "id": 8642,
                "type": "private",
                "first_name": "PhotoUser"
            },
            "date": 0,
            "photo": [{
                "file_id": "abc",
                "file_unique_id": "def",
                "width": 1,
                "height": 1
            }]
        }"#;

        let msg: TgMessage = serde_json::from_str(json).expect("valid telegram message JSON");
        let (text, sender_text_id, chat_id) = message_envelope(&msg);

        assert!(text.is_none());
        assert_eq!(sender_text_id, "2468");
        assert_eq!(chat_id, ChatId(8642));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_telegram_message_with_typing_non_text_logs_ignored() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, rx) = mpsc::channel();
        let kernel = Arc::new(tokio::sync::Mutex::new(kernel_for_adapter_tests()));

        let json = r#"{
            "message_id": 13,
            "from": {
                "id": 6060,
                "is_bot": false,
                "first_name": "User"
            },
            "chat": {
                "id": 2001,
                "type": "private",
                "first_name": "User"
            },
            "date": 0,
            "photo": [{
                "file_id": "abc",
                "file_unique_id": "def",
                "width": 1,
                "height": 1
            }]
        }"#;
        let msg: TgMessage = serde_json::from_str(json).expect("valid telegram message JSON");

        super::handle_telegram_message_with_typing(bot, msg, kernel, tx, false).await;

        let logs: Vec<String> = rx.try_iter().collect();
        assert!(logs.iter().any(|line| line == "ignored non-text message"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn handle_telegram_message_with_typing_unknown_sender_logs_blocked() {
        let bot = teloxide::Bot::new("dummy-token");
        let (tx, rx) = mpsc::channel();
        let kernel = Arc::new(tokio::sync::Mutex::new(kernel_for_adapter_tests()));

        let json = r#"{
            "message_id": 14,
            "chat": {
                "id": 2002,
                "type": "private",
                "first_name": "NoSender"
            },
            "date": 0,
            "text": "hello"
        }"#;
        let msg: TgMessage = serde_json::from_str(json).expect("valid telegram message JSON");

        super::handle_telegram_message_with_typing(bot, msg, kernel, tx, false).await;

        let logs: Vec<String> = rx.try_iter().collect();
        assert!(
            logs.iter()
                .any(|line| line == "blocked message from unknown sender")
        );
    }
}
