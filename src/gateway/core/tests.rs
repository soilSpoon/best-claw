use super::*;
use std::{
    ffi::OsString,
    fs,
    io::{Cursor, Read},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use teloxide::Bot;

struct TestAdapterRunner;

#[async_trait]
impl GatewayAdapterRunner for TestAdapterRunner {
    async fn run(
        &self,
        _adapter: super::super::telegram_adapter::TelegramGatewayAdapter,
        _kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    ) {
    }
}

use crate::core::session::{InMemorySessionStore, SessionKey};
use crate::kernel::provider::{StopReason, StreamResult, TokenUsage};
use crate::{
    extensions::skill_tools::SkillToolRegistry,
    gateway::formatting::format_unknown_control_command,
    kernel::{
        AccessDecision, CompletionRequest, CompletionResponse, LlmDriver, LlmError,
        MemoryStorePort, ModelConfigPort, PairingControlPort, SecurityPolicyPort, StreamEvent,
        SystemPromptPort, ToolRegistryPort, ToolSpec, ToolsPayload,
        conversation::{ConversationKernel, ConversationTurn, GatewayControlPort},
    },
    runtime::{memory::SqliteMemoryStore, skills::SkillDescriptor},
};

fn unique_temp_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    std::env::temp_dir().join(format!("best-claw-core-{name}-{nanos}"))
}

struct TempEnvGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
    home: PathBuf,
    previous_home: Option<OsString>,
    previous_openai_key: Option<OsString>,
}

impl TempEnvGuard {
    fn enter(name: &str, openai_key: Option<&str>) -> Self {
        let lock = crate::test_support::env_lock();
        let home = unique_temp_path(name);
        fs::create_dir_all(&home).expect("create temp home");

        let previous_home = std::env::var_os("HOME");
        let previous_openai_key = std::env::var_os("OPENAI_API_KEY");
        unsafe {
            std::env::set_var("HOME", &home);
            match openai_key {
                Some(value) => std::env::set_var("OPENAI_API_KEY", value),
                None => std::env::remove_var("OPENAI_API_KEY"),
            }
        }
        Self {
            _lock: lock,
            home,
            previous_home,
            previous_openai_key,
        }
    }
}

impl Drop for TempEnvGuard {
    fn drop(&mut self) {
        unsafe {
            match &self.previous_home {
                Some(value) => std::env::set_var("HOME", value),
                None => std::env::remove_var("HOME"),
            }
            match &self.previous_openai_key {
                Some(value) => std::env::set_var("OPENAI_API_KEY", value),
                None => std::env::remove_var("OPENAI_API_KEY"),
            }
        }
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn write_gateway_config(path: &Path) {
    write_gateway_config_with_pairing_path(path, "/tmp/telegram-pairing.toml");
}

fn write_gateway_config_with_pairing_path(path: &Path, pairing_store_path: &str) {
    fs::write(
        path,
        format!(
            "[http]\nbind_host = \"127.0.0.1\"\nbind_port = 8787\n\n[codex]\nprovider = \"openai\"\nmodel = \"gpt-4.1-mini\"\n\n[token_store]\npath = \"/tmp/oauth.token.enc\"\n\n[telegram]\nallow_from = []\ndm_policy = \"pairing\"\npairing_store_path = \"{pairing_store_path}\"\n"
        ),
    )
    .expect("write config");
}

fn write_gateway_secrets(path: &Path, bot_token: &str) {
    fs::write(
        path,
        format!(
            "[telegram]\nbot_token = \"{bot_token}\"\n\n[token_store]\nkey_base64 = \"ZmFrZS1rZXktYmFzZTY0\"\n"
        ),
    )
    .expect("write secrets");
}

struct FailingReader;

impl Read for FailingReader {
    fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Err(io::Error::other("boom"))
    }
}

impl BufRead for FailingReader {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        Err(io::Error::other("boom"))
    }

    fn consume(&mut self, _amt: usize) {}
}

#[derive(Clone)]
struct TestPrompt {
    text: String,
}

impl SystemPromptPort for TestPrompt {
    fn system_prompt(&self) -> &str {
        &self.text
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

struct DenyPolicy {
    user_notice: Option<String>,
    event_log: Option<String>,
}

impl SecurityPolicyPort for DenyPolicy {
    fn evaluate_sender(
        &self,
        _sender_id: i64,
        _sender_text_id: &str,
        _chat_id: &str,
    ) -> Result<AccessDecision, String> {
        Ok(AccessDecision {
            allowed: false,
            user_notice: self.user_notice.clone(),
            event_log: self.event_log.clone(),
        })
    }
}

struct ErrorPolicy;

impl SecurityPolicyPort for ErrorPolicy {
    fn evaluate_sender(
        &self,
        _sender_id: i64,
        _sender_text_id: &str,
        _chat_id: &str,
    ) -> Result<AccessDecision, String> {
        Err("policy boom".to_string())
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

#[derive(Clone)]
struct TestModelConfig {
    model: Arc<std::sync::RwLock<String>>,
}

impl TestModelConfig {
    fn new(model: &str) -> Self {
        Self {
            model: Arc::new(std::sync::RwLock::new(model.to_string())),
        }
    }
}

impl ModelConfigPort for TestModelConfig {
    fn current_model(&self) -> String {
        self.model.read().expect("model read").clone()
    }

    fn update_model(&self, next_model: String) {
        *self.model.write().expect("model write") = next_model;
    }
}

#[derive(Clone)]
struct TestPairingControl {
    pairing_path: PathBuf,
}

#[async_trait]
impl PairingControlPort for TestPairingControl {
    async fn list_pending(&self) -> Result<String, String> {
        crate::runtime::pairing_store::load_pairing_file(&self.pairing_path)
            .map(|payload| crate::core::pairing::format_pairing_pending_lines(&payload))
            .map_err(|err| format!("failed to load pairing requests: {err}"))
    }

    async fn approve(&self, code: &str) -> Result<String, String> {
        let (_, message) = crate::runtime::entry::run_pairing_approve(code);
        Ok(message)
    }
}

fn model_config_for_test(model: &str) -> Arc<dyn ModelConfigPort> {
    Arc::new(TestModelConfig::new(model))
}

fn pairing_control_for_test(pairing_path: PathBuf) -> Arc<dyn PairingControlPort> {
    Arc::new(TestPairingControl { pairing_path })
}

fn runtime_context(
    model: &str,
    pairing_path: PathBuf,
    dm_policy: &str,
) -> crate::runtime::gateway_context::GatewayRuntimeContext {
    crate::runtime::gateway_context::GatewayRuntimeContext {
        model_config: model_config_for_test(model),
        pairing_control: pairing_control_for_test(pairing_path),
        dm_policy: dm_policy.to_string(),
        sessions: InMemorySessionStore::shared(),
    }
}

fn kernel_no_memory_with_runtime(
    driver: Arc<dyn LlmDriver>,
    policy: Arc<dyn SecurityPolicyPort>,
    tools: Arc<dyn ToolRegistryPort>,
    runtime: crate::runtime::gateway_context::GatewayRuntimeContext,
) -> ConversationKernel {
    ConversationKernel {
        driver,
        prompt: Arc::new(TestPrompt {
            text: "system".to_string(),
        }),
        security_policy: policy,
        tool_registry: tools,
        memory_store: None,
        model_config: Arc::clone(&runtime.model_config),
        pairing_control: Arc::clone(&runtime.pairing_control),
        sessions: runtime.sessions(),
        dm_policy: runtime.dm_policy.clone(),
    }
}

struct OneTool;

impl ToolRegistryPort for OneTool {
    fn tools_for_message(
        &self,
        _sender_id: i64,
        _sender_text_id: &str,
        _chat_id: &str,
        _text: &str,
    ) -> ToolsPayload {
        ToolsPayload::new(vec![ToolSpec::new(
            "demo_tool",
            "demo",
            serde_json::json!({"type": "object"}),
        )])
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

struct RecordingDriver {
    reply: String,
    prompt_tokens: u32,
    completion_tokens: u32,
    tools_was_some: Arc<std::sync::Mutex<Option<bool>>>,
}

#[async_trait]
impl LlmDriver for RecordingDriver {
    async fn complete(
        &self,
        _request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
    ) -> Result<CompletionResponse, LlmError> {
        *self.tools_was_some.lock().expect("tools lock") = Some(tools.is_some());
        Ok(CompletionResponse {
            id: "id-1".to_string(),
            model: "test-model".to_string(),
            content: self.reply.clone(),
            tool_calls: Vec::new(),
            stop_reason: StopReason::Stop,
            usage: TokenUsage {
                prompt_tokens: self.prompt_tokens,
                completion_tokens: self.completion_tokens,
            },
        })
    }

    async fn stream(
        &self,
        _request: &CompletionRequest,
        _tools: Option<&ToolsPayload>,
    ) -> Result<StreamResult, LlmError> {
        let stream = futures::stream::empty::<Result<StreamEvent, LlmError>>();
        Ok(Box::pin(stream))
    }

    fn provider_name(&self) -> &str {
        "test"
    }
}

struct ToolLoopDriver {
    first_tools_was_some: Arc<std::sync::Mutex<Option<bool>>>,
    second_tools_was_some: Arc<std::sync::Mutex<Option<bool>>>,
    call_count: Arc<std::sync::Mutex<u32>>,
}

#[async_trait]
impl LlmDriver for ToolLoopDriver {
    async fn complete(
        &self,
        _request: &CompletionRequest,
        tools: Option<&ToolsPayload>,
    ) -> Result<CompletionResponse, LlmError> {
        let mut calls = self.call_count.lock().expect("call count lock");
        *calls += 1;
        if *calls == 1 {
            *self.first_tools_was_some.lock().expect("first tools lock") = Some(tools.is_some());
            Ok(CompletionResponse {
                id: "id-first".to_string(),
                model: "test-model".to_string(),
                content: "".to_string(),
                tool_calls: vec![crate::kernel::provider::ToolCall {
                    id: "call-1".to_string(),
                    name: "demo_tool".to_string(),
                    arguments: serde_json::json!({"input":"ping"}),
                }],
                stop_reason: StopReason::ToolUse,
                usage: TokenUsage {
                    prompt_tokens: 7,
                    completion_tokens: 3,
                },
            })
        } else {
            *self
                .second_tools_was_some
                .lock()
                .expect("second tools lock") = Some(tools.is_some());
            Ok(CompletionResponse {
                id: "id-second".to_string(),
                model: "test-model".to_string(),
                content: "final after tool".to_string(),
                tool_calls: Vec::new(),
                stop_reason: StopReason::Stop,
                usage: TokenUsage {
                    prompt_tokens: 11,
                    completion_tokens: 5,
                },
            })
        }
    }

    async fn stream(
        &self,
        _request: &CompletionRequest,
        _tools: Option<&ToolsPayload>,
    ) -> Result<StreamResult, LlmError> {
        let stream = futures::stream::empty::<Result<StreamEvent, LlmError>>();
        Ok(Box::pin(stream))
    }

    fn provider_name(&self) -> &str {
        "test"
    }
}

struct ErrorDriver;

#[async_trait]
impl LlmDriver for ErrorDriver {
    async fn complete(
        &self,
        _request: &CompletionRequest,
        _tools: Option<&ToolsPayload>,
    ) -> Result<CompletionResponse, LlmError> {
        Err(LlmError::Network("driver failed".to_string()))
    }

    async fn stream(
        &self,
        _request: &CompletionRequest,
        _tools: Option<&ToolsPayload>,
    ) -> Result<StreamResult, LlmError> {
        let stream = futures::stream::empty::<Result<StreamEvent, LlmError>>();
        Ok(Box::pin(stream))
    }

    fn provider_name(&self) -> &str {
        "test"
    }
}

struct MainOkSummaryErrDriver {
    called: Arc<std::sync::Mutex<u32>>,
}

#[async_trait]
impl LlmDriver for MainOkSummaryErrDriver {
    async fn complete(
        &self,
        _request: &CompletionRequest,
        _tools: Option<&ToolsPayload>,
    ) -> Result<CompletionResponse, LlmError> {
        let mut called = self.called.lock().expect("called lock");
        *called += 1;
        if *called == 1 {
            Ok(CompletionResponse {
                id: "id-main".to_string(),
                model: "test-model".to_string(),
                content: "ok reply".to_string(),
                tool_calls: Vec::new(),
                stop_reason: StopReason::Stop,
                usage: TokenUsage {
                    prompt_tokens: 10,
                    completion_tokens: 5,
                },
            })
        } else {
            Err(LlmError::Network("summarizer down".to_string()))
        }
    }

    async fn stream(
        &self,
        _request: &CompletionRequest,
        _tools: Option<&ToolsPayload>,
    ) -> Result<StreamResult, LlmError> {
        let stream = futures::stream::empty::<Result<StreamEvent, LlmError>>();
        Ok(Box::pin(stream))
    }

    fn provider_name(&self) -> &str {
        "test"
    }
}

fn kernel_no_memory(
    driver: Arc<dyn LlmDriver>,
    policy: Arc<dyn SecurityPolicyPort>,
    tools: Arc<dyn ToolRegistryPort>,
) -> ConversationKernel {
    kernel_no_memory_with_ports(
        driver,
        policy,
        tools,
        model_config_for_test("gpt-4.1-mini"),
        pairing_control_for_test(PathBuf::from("/tmp/pairing.toml")),
        "pairing",
    )
}

fn kernel_no_memory_with_ports(
    driver: Arc<dyn LlmDriver>,
    policy: Arc<dyn SecurityPolicyPort>,
    tools: Arc<dyn ToolRegistryPort>,
    model_config: Arc<dyn ModelConfigPort>,
    pairing_control: Arc<dyn PairingControlPort>,
    dm_policy: &str,
) -> ConversationKernel {
    ConversationKernel {
        driver,
        prompt: Arc::new(TestPrompt {
            text: "system".to_string(),
        }),
        security_policy: policy,
        tool_registry: tools,
        memory_store: None,
        model_config,
        pairing_control,
        sessions: InMemorySessionStore::shared(),
        dm_policy: dm_policy.to_string(),
    }
}

fn turn(text: &str) -> ConversationTurn {
    ConversationTurn {
        sender_id: 42,
        sender_text_id: "42".to_string(),
        chat_id: "chat-1".to_string(),
        text: text.to_string(),
        now_epoch_secs: 100,
    }
}

fn kernel_with_memory(
    driver: Arc<dyn LlmDriver>,
    policy: Arc<dyn SecurityPolicyPort>,
    tools: Arc<dyn ToolRegistryPort>,
    memory_store: SqliteMemoryStore,
) -> ConversationKernel {
    ConversationKernel {
        driver,
        prompt: Arc::new(TestPrompt {
            text: "system".to_string(),
        }),
        security_policy: policy,
        tool_registry: tools,
        memory_store: Some(Arc::new(memory_store) as Arc<dyn MemoryStorePort>),
        model_config: model_config_for_test("gpt-4.1-mini"),
        pairing_control: pairing_control_for_test(PathBuf::from("/tmp/pairing.toml")),
        sessions: InMemorySessionStore::shared(),
        dm_policy: "pairing".to_string(),
    }
}

fn temp_memory_store(_name: &str) -> SqliteMemoryStore {
    SqliteMemoryStore::open_default().expect("open memory store for test")
}

struct TestExecutor {
    logs: Arc<std::sync::Mutex<Vec<String>>>,
}

#[async_trait]
impl GatewayCoreExecutor for TestExecutor {
    fn spawn_log_writer(&self, log_rx: mpsc::Receiver<String>) -> thread::JoinHandle<()> {
        let logs = Arc::clone(&self.logs);
        thread::spawn(move || {
            for line in log_rx {
                logs.lock().expect("log lock").push(line);
            }
        })
    }

    fn spawn_stdin_reader(
        &self,
        _control_tx: tokio::sync::mpsc::Sender<String>,
        _shutdown_tx: tokio::sync::mpsc::Sender<()>,
    ) -> thread::JoinHandle<()> {
        thread::spawn(|| {})
    }

    async fn run_telegram_adapter(
        &self,
        _adapter: super::super::telegram_adapter::TelegramGatewayAdapter,
        _kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    ) {
    }
}

struct FixedLogsControlHandler {
    lines: Vec<String>,
}

#[async_trait]
impl GatewayControlPort for FixedLogsControlHandler {
    async fn handle_control_command(&self, _command: &str) -> Vec<String> {
        self.lines.clone()
    }
}

#[test]
fn read_control_commands_all_ok() {
    let input = "one\ntwo\n";
    let reader = Cursor::new(input.as_bytes());
    let mut seen = Vec::new();
    let result = read_control_commands(reader, |cmd| {
        seen.push(cmd);
        true
    });
    assert!(result);
    assert_eq!(seen, vec!["one".to_string(), "two".to_string()]);
}

#[test]
fn read_control_commands_stops_on_callback_false() {
    let input = "one\nstop\nthree\n";
    let reader = Cursor::new(input.as_bytes());
    let mut seen = Vec::new();
    let result = read_control_commands(reader, |cmd| {
        seen.push(cmd.clone());
        cmd != "stop"
    });
    assert!(!result);
    assert_eq!(seen, vec!["one".to_string(), "stop".to_string()]);
}

#[test]
fn read_control_commands_reader_error_returns_false() {
    let result = read_control_commands(FailingReader, |_cmd| true);
    assert!(!result);
}

#[test]
fn log_writer_loop_writes_lines_with_newlines() {
    let (log_tx, log_rx) = mpsc::channel::<String>();
    log_tx.send("line-1".to_string()).expect("send line1");
    log_tx.send("line-2".to_string()).expect("send line2");
    drop(log_tx);

    let mut out = Vec::<u8>::new();
    log_writer_loop(log_rx, &mut out);
    let rendered = String::from_utf8(out).expect("utf8");
    assert_eq!(rendered, "line-1\nline-2\n");
}

#[test]
fn stdin_reader_loop_forwards_commands_and_signals_shutdown() {
    let input = "one\ntwo\n";
    let reader = Cursor::new(input.as_bytes());
    let (control_tx, mut control_rx) = tokio::sync::mpsc::channel::<String>(8);
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);

    stdin_reader_loop(reader, control_tx, shutdown_tx);

    assert_eq!(control_rx.blocking_recv().as_deref(), Some("one"));
    assert_eq!(control_rx.blocking_recv().as_deref(), Some("two"));
    assert!(shutdown_rx.blocking_recv().is_some());
}

#[test]
fn now_epoch_secs_delegates_to_conversation_time_source() {
    let now = now_epoch_secs();
    let delegated = crate::kernel::conversation::now_epoch_secs();
    assert!(now > 0);
    assert!((now - delegated).abs() <= 1);
}

#[test]
fn join_runtime_thread_returns_true_on_clean_exit() {
    let handle = thread::spawn(|| {});
    assert!(join_runtime_thread(handle));
}

#[test]
fn join_runtime_thread_returns_false_on_panic() {
    let handle = thread::spawn(|| panic!("boom"));
    assert!(!join_runtime_thread(handle));
}

#[tokio::test(flavor = "current_thread")]
async fn await_control_task_returns_true_on_success() {
    let task = tokio::spawn(async {});
    assert!(await_control_task(task).await);
}

#[tokio::test(flavor = "current_thread")]
async fn await_control_task_returns_false_on_abort_or_panic() {
    let task = tokio::spawn(async {
        panic!("boom");
    });
    assert!(!await_control_task(task).await);
}

#[test]
fn default_executor_spawn_log_writer_returns_joinable_thread_in_tests() {
    let executor = DefaultGatewayCoreExecutor::default();
    let (tx, rx) = mpsc::channel::<String>();
    let handle = executor.spawn_log_writer(rx);
    drop(tx);
    assert!(join_runtime_thread(handle));
}

#[test]
fn default_executor_spawn_stdin_reader_returns_joinable_thread_in_tests() {
    let executor = DefaultGatewayCoreExecutor::default();
    let (control_tx, _control_rx) = tokio::sync::mpsc::channel::<String>(1);
    let (shutdown_tx, _shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);
    let handle = executor.spawn_stdin_reader(control_tx, shutdown_tx);
    assert!(join_runtime_thread(handle));
}

#[tokio::test(flavor = "current_thread")]
async fn default_executor_run_telegram_adapter_uses_injected_runner() {
    let (log_tx, _log_rx) = mpsc::channel::<String>();
    let (_shutdown_tx, shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);
    let adapter = super::super::telegram_adapter::TelegramGatewayAdapter::new(
        Bot::new("test-bot-token"),
        log_tx,
        shutdown_rx,
    );
    let kernel_state = Arc::new(tokio::sync::Mutex::new(kernel_no_memory(
        Arc::new(ErrorDriver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
    )));

    let executor = DefaultGatewayCoreExecutor::new(Arc::new(TestAdapterRunner));
    executor.run_telegram_adapter(adapter, kernel_state).await;
}

#[test]
fn read_profile_markdown_returns_empty_for_missing_file() {
    let path = unique_temp_path("profile-md-missing");
    let content = read_profile_markdown(&path).expect("read missing profile markdown");
    assert!(content.is_empty());
}

#[test]
fn read_profile_markdown_trims_content() {
    let path = unique_temp_path("profile-md-trim");
    fs::write(&path, "\n  hello profile  \n").expect("write profile markdown");
    let content = read_profile_markdown(&path).expect("read profile markdown");
    assert_eq!(content, "hello profile");
    let _ = fs::remove_file(&path);
}

#[test]
fn read_profile_markdown_returns_error_when_path_is_directory() {
    let path = unique_temp_path("profile-md-dir");
    fs::create_dir_all(&path).expect("mkdir profile markdown dir");
    let err = read_profile_markdown(&path).expect_err("directory path should fail");
    assert!(err.starts_with("failed reading"));
    let _ = fs::remove_dir_all(&path);
}

#[test]
fn load_profile_system_prompt_reads_all_profile_files() {
    let profile_dir = unique_temp_path("profile-system-prompt");
    fs::create_dir_all(&profile_dir).expect("mkdir profile dir");
    fs::write(profile_dir.join("AGENTS.md"), "agents section").expect("write agents");
    fs::write(profile_dir.join("SOUL.md"), "soul section").expect("write soul");
    fs::write(profile_dir.join("USER.md"), "user section").expect("write user");
    fs::write(profile_dir.join("IDENTITY.md"), "identity section").expect("write identity");

    let prompt = load_profile_system_prompt(&profile_dir).expect("load profile system prompt");

    assert!(prompt.contains("agents section"));
    assert!(prompt.contains("soul section"));
    assert!(prompt.contains("user section"));
    assert!(prompt.contains("identity section"));
    let _ = fs::remove_dir_all(&profile_dir);
}

#[test]
fn load_profile_system_prompt_propagates_read_error() {
    let profile_dir = unique_temp_path("profile-system-prompt-error");
    fs::create_dir_all(&profile_dir).expect("mkdir profile dir");
    fs::create_dir_all(profile_dir.join("SOUL.md")).expect("mkdir soul as dir");

    let err = load_profile_system_prompt(&profile_dir).expect_err("load should fail");
    assert!(err.contains("SOUL.md"));
    assert!(err.starts_with("failed reading"));

    let _ = fs::remove_dir_all(&profile_dir);
}

#[test]
fn validate_telegram_bot_token_rejects_blank_and_accepts_non_blank() {
    let err = validate_telegram_bot_token("  \n\t  ").expect_err("blank token should fail");
    assert_eq!(err, "telegram bot token is empty in secrets.toml");
    assert!(validate_telegram_bot_token("bot-token").is_ok());
}

#[test]
fn read_gateway_startup_files_reads_both_files_and_errors_on_missing_file() {
    let root = unique_temp_path("startup-files");
    fs::create_dir_all(&root).expect("mkdir startup root");

    let config_path = root.join("config.toml");
    let secrets_path = root.join("secrets.toml");
    write_gateway_config(&config_path);
    write_gateway_secrets(&secrets_path, "test-bot-token");

    let (config, secrets) =
        read_gateway_startup_files(&config_path, &secrets_path).expect("read startup files");
    assert_eq!(config.codex.provider, "openai");
    assert_eq!(config.codex.model, "gpt-4.1-mini");
    assert_eq!(secrets.telegram.bot_token, "test-bot-token");

    let missing_secrets_path = root.join("missing-secrets.toml");
    let err = read_gateway_startup_files(&config_path, &missing_secrets_path)
        .expect_err("missing secrets should fail");
    assert!(err.contains("missing-secrets.toml"));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn shared_model_config_roundtrip_updates_model() {
    let model = SharedModelConfig::new("gpt-4.1-mini".to_string());
    assert_eq!(model.current_model(), "gpt-4.1-mini");
    model.update_model("gpt-5".to_string());
    assert_eq!(model.current_model(), "gpt-5");
}

#[tokio::test(flavor = "current_thread")]
async fn file_pairing_control_list_pending_success_and_error_paths() {
    let ok_control = FilePairingControl::new(unique_temp_path("file-pairing-ok"));
    let pending = ok_control.list_pending().await.expect("list pending");
    assert!(pending.contains("No pending telegram pairing requests"));

    let dir_path = unique_temp_path("file-pairing-dir");
    fs::create_dir_all(&dir_path).expect("mkdir pairing dir");
    let err_control = FilePairingControl::new(dir_path.clone());
    let err = err_control
        .list_pending()
        .await
        .expect_err("list pending should fail for directory path");
    assert!(err.starts_with("failed to load pairing requests:"));
    let _ = fs::remove_dir_all(&dir_path);
}

#[tokio::test(flavor = "current_thread")]
async fn file_pairing_control_approve_returns_message() {
    let control = FilePairingControl::new(unique_temp_path("file-pairing-approve"));
    let message = control.approve("ABC123").await.expect("approve message");
    assert!(!message.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn run_control_loop_forwards_logs_and_stops_on_channel_close() {
    let runtime = runtime_context("gpt-4.1-mini", unique_temp_path("loop-forwards"), "pairing");
    let handler: Arc<dyn GatewayControlPort> = Arc::new(DefaultGatewayControlHandler::new(runtime));

    let (control_tx, control_rx) = tokio::sync::mpsc::channel::<String>(64);
    let (log_tx, log_rx) = mpsc::channel::<String>();

    let loop_task = tokio::spawn(run_control_loop(control_rx, handler, log_tx));

    control_tx
        .send("status".to_string())
        .await
        .expect("send status");
    control_tx
        .send("model set gpt-5".to_string())
        .await
        .expect("send model set");
    drop(control_tx);

    loop_task.await.expect("control loop join");

    let logs: Vec<String> = log_rx.try_iter().collect();
    assert!(logs.contains(&"status is available via telegram /status command".to_string()));
    assert!(logs.contains(&"model switched to gpt-5".to_string()));
}

#[tokio::test(flavor = "current_thread")]
async fn run_control_loop_ignores_log_send_failures_and_finishes() {
    let handler: Arc<dyn GatewayControlPort> = Arc::new(FixedLogsControlHandler {
        lines: vec!["line-a".to_string(), "line-b".to_string()],
    });
    let (control_tx, control_rx) = tokio::sync::mpsc::channel::<String>(4);
    let (log_tx, log_rx) = mpsc::channel::<String>();
    drop(log_rx);

    let loop_task = tokio::spawn(run_control_loop(control_rx, handler, log_tx));
    control_tx.send("anything".to_string()).await.expect("send");
    drop(control_tx);

    loop_task.await.expect("control loop join");
}

#[test]
fn skill_tool_registry_maps_skill_descriptors() {
    let skills = vec![SkillDescriptor {
        name: "calendar-sync".to_string(),
        version: "1".to_string(),
        source: "profile/skills/calendar-sync.md".to_string(),
        inline_body: None,
    }];
    let registry = SkillToolRegistry::from_skills(&skills);
    let payload = registry.tools_for_message(1, "1", "chat", "hi");
    assert_eq!(payload.tools.len(), 2);
    assert_eq!(payload.tools[0].name, "find_skills");
    assert_eq!(payload.tools[1].name, "skill_calendar_sync");
    assert!(
        payload.tools[1].description.contains(
            "Run skill calendar-sync (version 1, source profile/skills/calendar-sync.md)."
        )
    );
    assert_eq!(payload.tools[1].parameters["type"], "object");
    assert_eq!(
        payload.tools[1].parameters["required"],
        serde_json::json!(["input"])
    );
}

#[test]
fn skill_tool_registry_empty_still_exposes_find_skills() {
    let registry = SkillToolRegistry::from_skills(&[]);
    let payload = registry.tools_for_message(1, "1", "chat", "hi");
    assert_eq!(payload.tools.len(), 1);
    assert_eq!(payload.tools[0].name, "find_skills");
}

#[test]
fn build_gateway_completion_request_builds_expected_messages() {
    let (request, turn_input) = crate::kernel::conversation::build_gateway_completion_request(
        "gpt-4.1-mini",
        "system prompt",
        42,
        "chat-1",
        "pairing",
        "hello history",
    );

    assert_eq!(request.model, "gpt-4.1-mini");
    assert_eq!(request.messages.len(), 3);
    assert_eq!(request.messages[0].text(), "system prompt");
    assert_eq!(request.messages[1].role, crate::kernel::Role::System);
    let time_prompt = request.messages[1].text();
    assert!(time_prompt.starts_with("Current time: "));
    assert!(time_prompt.contains("UTC"));
    assert!(time_prompt.contains("Local ("));
    assert_eq!(request.messages[2].role, crate::kernel::Role::User);
    assert_eq!(request.messages[2].text(), turn_input);
    assert_eq!(request.max_tokens, Some(4096));
    assert_eq!(request.temperature, Some(0.7));
    assert!(!request.stream);
}

#[test]
fn static_system_prompt_returns_original_text() {
    let prompt = crate::kernel::conversation::StaticSystemPrompt::new("fixed prompt".to_string());
    assert_eq!(prompt.system_prompt(), "fixed prompt");
}

#[test]
fn skill_tool_registry_execute_skill_call_success_and_unknown_tool() {
    let skill_path = unique_temp_path("skill-registry-body");
    fs::write(&skill_path, "# skill body\nrun this").expect("write skill body");

    let skills = vec![SkillDescriptor {
        name: "calendar-sync".to_string(),
        version: "1".to_string(),
        source: skill_path.to_string_lossy().to_string(),
        inline_body: None,
    }];

    let registry = SkillToolRegistry::from_skills(&skills);

    let known_result: serde_json::Value = serde_json::from_str(&registry.execute_skill_call(
        "skill_calendar_sync",
        &serde_json::json!({ "input": "ping" }),
    ))
    .expect("known call json");

    assert_eq!(known_result["ok"], true);
    assert_eq!(known_result["skill"]["name"], "calendar-sync");
    assert_eq!(known_result["input"], "ping");
    assert_eq!(known_result["content_markdown"], "# skill body\nrun this");

    let unknown_result: serde_json::Value =
        serde_json::from_str(&registry.execute_skill_call("skill_missing", &serde_json::json!({})))
            .expect("unknown call json");
    assert_eq!(unknown_result["ok"], false);
    assert!(
        unknown_result["error"]
            .as_str()
            .unwrap_or_default()
            .contains("unknown skill tool 'skill_missing'")
    );

    let _ = fs::remove_file(skill_path);
}

#[test]
fn skill_tool_registry_uses_inline_body_when_present() {
    let skills = vec![SkillDescriptor {
        name: "planner".to_string(),
        version: "1".to_string(),
        source: "builtin:planner".to_string(),
        inline_body: Some("# inline planner".to_string()),
    }];

    let registry = SkillToolRegistry::from_skills(&skills);
    let result: serde_json::Value = serde_json::from_str(
        &registry.execute_skill_call("skill_planner", &serde_json::json!({ "input": "plan" })),
    )
    .expect("inline call json");

    assert_eq!(result["ok"], true);
    assert_eq!(result["content_markdown"], "# inline planner");
}

#[test]
fn skill_tool_registry_as_any_supports_downcast() {
    let registry = SkillToolRegistry::from_skills(&[]);
    let as_trait: &dyn ToolRegistryPort = &registry;
    let any = as_trait.as_any();
    assert!(any.downcast_ref::<SkillToolRegistry>().is_some());
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_model_set_updates_kernel_and_logs() {
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-model-set"),
        "pairing",
    );
    let handler = DefaultGatewayControlHandler::new(runtime.clone());
    let logs = GatewayControlPort::handle_control_command(&handler, "model set gpt-5").await;
    assert_eq!(runtime.model_config.current_model(), "gpt-5");
    assert_eq!(logs, vec!["model switched to gpt-5".to_string()]);
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_unknown_keeps_model_and_returns_unknown_log() {
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-unknown"),
        "pairing",
    );
    let handler = DefaultGatewayControlHandler::new(runtime.clone());
    let logs = GatewayControlPort::handle_control_command(&handler, "wat").await;
    assert_eq!(runtime.model_config.current_model(), "gpt-4.1-mini");
    assert_eq!(logs, vec![format_unknown_control_command("wat")]);
}

#[tokio::test(flavor = "current_thread")]
async fn handle_control_command_core_unknown_returns_unknown_log() {
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-core-unknown"),
        "pairing",
    );
    let logs = handle_control_command_core(&runtime, "wat").await;
    assert_eq!(logs, vec![format_unknown_control_command("wat")]);
}

#[tokio::test(flavor = "current_thread")]
async fn handle_control_command_core_skills_command_is_explicitly_unsupported() {
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-core-skills-unsupported"),
        "pairing",
    );
    let logs = handle_control_command_core(&runtime, "skills pending").await;
    assert_eq!(
        logs,
        vec!["unsupported control command in gateway-core".to_string()]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_status_returns_status_log() {
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-status"),
        "pairing",
    );
    let handler = DefaultGatewayControlHandler::new(runtime);
    let logs = GatewayControlPort::handle_control_command(&handler, "status").await;
    assert_eq!(
        logs,
        vec!["status is available via telegram /status command".to_string()]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_pending_list_returns_unified_pending_log() {
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-pending-list"),
        "pairing",
    );
    let handler = DefaultGatewayControlHandler::new(runtime);
    let logs = GatewayControlPort::handle_control_command(&handler, "pending list").await;
    assert_eq!(logs.len(), 1);
    assert!(logs[0].starts_with("pending approvals:\n[pairing] pairing pending:"));
    assert!(logs[0].contains("[skills] no pending security approvals"));
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_pairing_list_missing_file_returns_pending_message() {
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-pairing-list-missing"),
        "pairing",
    );
    let handler = DefaultGatewayControlHandler::new(runtime);
    let logs = GatewayControlPort::handle_control_command(&handler, "pairing list").await;
    assert_eq!(logs.len(), 1);
    assert!(logs[0].contains("pairing pending:"));
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_pairing_list_directory_returns_error_message() {
    let pairing_path = unique_temp_path("handler-pairing-list-dir");
    fs::create_dir_all(&pairing_path).expect("mkdir");
    let runtime = runtime_context("gpt-4.1-mini", pairing_path.clone(), "pairing");
    let handler = DefaultGatewayControlHandler::new(runtime);
    let logs = GatewayControlPort::handle_control_command(&handler, "pairing list").await;
    assert_eq!(logs.len(), 1);
    assert!(logs[0].starts_with("failed to load pairing requests:"));
    let _ = fs::remove_dir_all(&pairing_path);
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_pairing_approve_returns_message() {
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-pairing-approve"),
        "pairing",
    );
    let handler = DefaultGatewayControlHandler::new(runtime);
    let logs = GatewayControlPort::handle_control_command(&handler, "pairing approve abc").await;
    assert_eq!(logs.len(), 1);
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_auth_login_returns_failure_path_without_config() {
    let _guard = TempEnvGuard::enter("handler-auth-login-no-config", Some("test-key"));
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-pairing-auth"),
        "pairing",
    );
    let handler = DefaultGatewayControlHandler::new(runtime);
    let logs = GatewayControlPort::handle_control_command(&handler, "auth").await;
    assert!(!logs.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_blocks_when_policy_denies() {
    let mut kernel = kernel_no_memory(
        Arc::new(ErrorDriver),
        Arc::new(DenyPolicy {
            user_notice: Some("blocked".to_string()),
            event_log: Some("denied".to_string()),
        }),
        Arc::new(EmptyTools),
    );
    let result = kernel.handle_turn(turn("hello")).await;
    assert!(result.blocked);
    assert_eq!(result.user_notice.as_deref(), Some("blocked"));
    assert!(result.reply.is_none());
    assert_eq!(result.logs, vec!["denied".to_string()]);
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_blocks_on_policy_error() {
    let mut kernel = kernel_no_memory(
        Arc::new(ErrorDriver),
        Arc::new(ErrorPolicy),
        Arc::new(EmptyTools),
    );
    let result = kernel.handle_turn(turn("hello")).await;
    assert!(result.blocked);
    assert!(result.reply.is_none());
    assert_eq!(
        result.logs,
        vec!["security policy error: policy boom".to_string()]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_handles_status_control_without_memory() {
    let mut kernel = kernel_no_memory(
        Arc::new(ErrorDriver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
    );
    let result = kernel.handle_turn(turn("/status")).await;
    assert!(!result.blocked);
    let reply = result.reply.as_deref().unwrap_or_default();
    assert!(
        reply.starts_with("memory is disabled\n\npending approvals:\n[pairing] pairing pending:")
    );
    assert!(reply.contains("[skills] no pending security approvals"));
    assert!(result.logs.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_handles_pairing_list_control() {
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("kernel-pairing-list"),
        "pairing",
    );
    let sessions = runtime.sessions();
    let key = SessionKey {
        channel: "telegram".to_string(),
        user_id: "42".to_string(),
    };

    let mut kernel = kernel_no_memory_with_runtime(
        Arc::new(ErrorDriver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
        runtime,
    );
    let result = kernel.handle_turn(turn("pairing list")).await;
    assert!(!result.blocked);
    let reply = result.reply.as_deref().unwrap_or_default();
    assert!(reply.contains("No pending telegram pairing requests"));

    let session = sessions
        .load(&key)
        .await
        .expect("session load")
        .expect("session exists");
    assert_eq!(session.data["version"], serde_json::json!(1));
    assert_eq!(
        session.data["gateway"]["pairing"]["last_pending_snapshot"],
        serde_json::json!(reply)
    );
    assert_eq!(
        session.data["gateway"]["pairing"]["last_error"],
        serde_json::Value::Null
    );
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_handles_model_set_control() {
    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("kernel-model-set"),
        "pairing",
    );
    let mut kernel = kernel_no_memory_with_runtime(
        Arc::new(ErrorDriver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
        runtime.clone(),
    );
    let result = kernel.handle_turn(turn("model set gpt-test")).await;
    assert!(!result.blocked);
    assert_eq!(result.reply.as_deref(), Some("model switched to gpt-test"));
    assert_eq!(runtime.model_config.current_model(), "gpt-test");
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_llm_success_without_tools() {
    let tools_was_some = Arc::new(std::sync::Mutex::new(None));
    let driver = RecordingDriver {
        reply: "ok reply".to_string(),
        prompt_tokens: 10,
        completion_tokens: 5,
        tools_was_some: Arc::clone(&tools_was_some),
    };
    let mut kernel = kernel_no_memory(
        Arc::new(driver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
    );
    let result = kernel.handle_turn(turn("hello world")).await;
    assert!(!result.blocked);
    assert_eq!(result.reply.as_deref(), Some("ok reply"));
    assert_eq!(*tools_was_some.lock().expect("tools lock"), Some(false));
    assert!(result.logs.iter().any(|l| l.contains("incoming from 42")));
    assert!(
        result
            .logs
            .iter()
            .any(|l| l.starts_with("model request finished in "))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_llm_success_with_tools() {
    let tools_was_some = Arc::new(std::sync::Mutex::new(None));
    let driver = RecordingDriver {
        reply: "with tool".to_string(),
        prompt_tokens: 1,
        completion_tokens: 1,
        tools_was_some: Arc::clone(&tools_was_some),
    };
    let mut kernel = kernel_no_memory(Arc::new(driver), Arc::new(AllowPolicy), Arc::new(OneTool));
    let result = kernel.handle_turn(turn("hello")).await;
    assert_eq!(result.reply.as_deref(), Some("with tool"));
    assert_eq!(*tools_was_some.lock().expect("tools lock"), Some(true));
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_tool_loop_single_iteration_disables_tools_on_second_call() {
    let first_tools_was_some = Arc::new(std::sync::Mutex::new(None));
    let second_tools_was_some = Arc::new(std::sync::Mutex::new(None));
    let call_count = Arc::new(std::sync::Mutex::new(0_u32));
    let driver = ToolLoopDriver {
        first_tools_was_some: Arc::clone(&first_tools_was_some),
        second_tools_was_some: Arc::clone(&second_tools_was_some),
        call_count: Arc::clone(&call_count),
    };

    let mut kernel = kernel_no_memory(Arc::new(driver), Arc::new(AllowPolicy), Arc::new(OneTool));
    let result = kernel.handle_turn(turn("hello with tool loop")).await;

    assert_eq!(result.reply.as_deref(), Some("final after tool"));
    assert_eq!(*call_count.lock().expect("call count"), 2);
    assert_eq!(
        *first_tools_was_some.lock().expect("first tools lock"),
        Some(true)
    );
    assert_eq!(
        *second_tools_was_some.lock().expect("second tools lock"),
        Some(false)
    );
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_llm_error_uses_fallback_reply() {
    let mut kernel = kernel_no_memory(
        Arc::new(ErrorDriver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
    );
    let result = kernel.handle_turn(turn("hello")).await;
    assert_eq!(result.reply.as_deref(), Some("model request failed"));
    assert!(result.logs.iter().any(|l| l.contains("driver failed")));
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_status_with_memory_store_enabled() {
    let _guard = TempEnvGuard::enter("kernel-status-memory", Some("test-key"));
    let store = temp_memory_store("status-memory");
    let thread = store
        .get_or_create_thread("42", "telegram", "chat-1", 1)
        .expect("create thread");
    store
        .update_usage(&thread.thread_id, 100, 30, 20, 2)
        .expect("update usage");

    let mut kernel = kernel_with_memory(
        Arc::new(ErrorDriver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
        store,
    );
    let result = kernel.handle_turn(turn("/status")).await;
    assert!(!result.blocked);
    let reply = result.reply.expect("status reply");
    assert!(reply.starts_with("status\nthread=tg:chat:chat-1\n"));
    assert!(reply.contains("total_tokens="));
    assert!(reply.contains("\npending approvals:\n[pairing] pairing pending:"));
    assert!(reply.contains("[skills] no pending security approvals"));
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_llm_with_memory_no_compaction_notice() {
    let _guard = TempEnvGuard::enter("kernel-memory-no-compact", Some("test-key"));
    let tools_was_some = Arc::new(std::sync::Mutex::new(None));
    let driver = RecordingDriver {
        reply: "ok with memory".to_string(),
        prompt_tokens: 10,
        completion_tokens: 5,
        tools_was_some: Arc::clone(&tools_was_some),
    };
    let store = temp_memory_store("memory-no-compact");
    let mut kernel = kernel_with_memory(
        Arc::new(driver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
        store,
    );

    let result = kernel.handle_turn(turn("hello memory")).await;
    assert_eq!(result.reply.as_deref(), Some("ok with memory"));
    assert!(result.compaction_notice.is_none());
}

#[tokio::test(flavor = "multi_thread")]
async fn conversation_kernel_llm_with_memory_compaction_applied() {
    let _guard = TempEnvGuard::enter("kernel-memory-compact-ok", Some("test-key"));
    let tools_was_some = Arc::new(std::sync::Mutex::new(None));
    let driver = RecordingDriver {
        reply: "ok compact".to_string(),
        prompt_tokens: 10,
        completion_tokens: 5,
        tools_was_some: Arc::clone(&tools_was_some),
    };
    let store = temp_memory_store("memory-compact-ok");
    let thread = store
        .get_or_create_thread("42", "telegram", "chat-1", 1)
        .expect("create thread");
    for i in 0..250 {
        store
            .insert_message(
                &thread.thread_id,
                if i % 2 == 0 { "user" } else { "assistant" },
                &format!("msg-{i}-{}", "x".repeat(600)),
                false,
                None,
                10 + i,
            )
            .expect("insert history message");
    }

    let mut kernel = kernel_with_memory(
        Arc::new(driver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
        store,
    );

    let result = kernel.handle_turn(turn("trigger compaction")).await;
    assert_eq!(result.reply.as_deref(), Some("ok compact"));
    assert!(result.compaction_notice.is_none());
    assert!(
        result
            .logs
            .iter()
            .any(|line| line.starts_with("compaction applied for thread "))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn conversation_kernel_llm_with_memory_compaction_failure_sets_notice() {
    let _guard = TempEnvGuard::enter("kernel-memory-compact-fail", Some("test-key"));
    let called = Arc::new(std::sync::Mutex::new(0_u32));
    let driver = MainOkSummaryErrDriver {
        called: Arc::clone(&called),
    };
    let store = temp_memory_store("memory-compact-fail");
    let thread = store
        .get_or_create_thread("42", "telegram", "chat-1", 1)
        .expect("create thread");
    for i in 0..250 {
        store
            .insert_message(
                &thread.thread_id,
                if i % 2 == 0 { "user" } else { "assistant" },
                &format!("msg-{i}-{}", "x".repeat(600)),
                false,
                None,
                10 + i,
            )
            .expect("insert history message");
    }

    let mut kernel = kernel_with_memory(
        Arc::new(driver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
        store,
    );

    let result = kernel.handle_turn(turn("trigger compaction failure")).await;
    assert_eq!(result.reply.as_deref(), Some("ok reply"));
    assert_eq!(
        result.compaction_notice.as_deref(),
        Some(
            "memory compaction failed this turn. I will retry automatically on your next message."
        )
    );
    assert!(
        result
            .logs
            .iter()
            .any(|line| line.starts_with("compaction failed for thread "))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_auth_login_success_appends_success_log() {
    let _guard = TempEnvGuard::enter("auth-login-success", Some("test-key"));
    crate::runtime::oauth::set_test_auth_login_result_for_tui(Some((
        0,
        vec!["oauth login complete; token stored".to_string()],
    )));

    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-auth-success"),
        "pairing",
    );
    let handler = DefaultGatewayControlHandler::new(runtime);
    let logs = GatewayControlPort::handle_control_command(&handler, "auth").await;

    crate::runtime::oauth::set_test_auth_login_result_for_tui(None);

    assert_eq!(
        logs,
        vec![
            "oauth login complete; token stored".to_string(),
            "oauth login succeeded".to_string()
        ]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_auth_login_failure_does_not_append_success_log() {
    let _guard = TempEnvGuard::enter("auth-login-failure", Some("test-key"));
    crate::runtime::oauth::set_test_auth_login_result_for_tui(Some((
        1,
        vec!["oauth login failed".to_string()],
    )));

    let runtime = runtime_context(
        "gpt-4.1-mini",
        unique_temp_path("handler-auth-failure"),
        "pairing",
    );
    let handler = DefaultGatewayControlHandler::new(runtime);
    let logs = GatewayControlPort::handle_control_command(&handler, "auth").await;

    crate::runtime::oauth::set_test_auth_login_result_for_tui(None);

    assert_eq!(logs, vec!["oauth login failed".to_string()]);
}

#[tokio::test(flavor = "current_thread")]
async fn default_control_handler_pairing_approve_success_with_real_file() {
    let _guard = TempEnvGuard::enter("pairing-approve-success", Some("test-key"));
    let config_path = crate::runtime::config_files::default_config_path().expect("config path");
    let secrets_path = crate::runtime::config_files::default_secrets_path().expect("secrets path");
    let pairing_path = PathBuf::from(
        crate::runtime::config_files::default_pairing_store_path().expect("pairing path"),
    );

    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).expect("mkdir best-claw");
    }
    write_gateway_config_with_pairing_path(&config_path, pairing_path.to_string_lossy().as_ref());
    write_gateway_secrets(&secrets_path, "test-bot-token");
    fs::write(
        &pairing_path,
        "[telegram]\napproved_ids = []\n\n[[telegram.pending]]\ncode = \"ABC123\"\nsender_id = 42\nchat_id = \"chat-42\"\ncreated_at_epoch_secs = 4102444800\n",
    )
    .expect("write pairing file");

    let runtime = runtime_context("gpt-4.1-mini", pairing_path, "pairing");
    let handler = DefaultGatewayControlHandler::new(runtime);
    let logs = GatewayControlPort::handle_control_command(&handler, "pairing approve ABC123").await;
    assert_eq!(
        logs,
        vec!["Approved telegram sender 42 for code ABC123".to_string()]
    );
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_with_executor_success_path() {
    let guard = TempEnvGuard::enter("core-success", Some("test-key"));
    let base = guard.home.join(".best-claw");
    fs::create_dir_all(base.join("profile")).expect("mkdir profile");
    write_gateway_config(&base.join("config.toml"));
    write_gateway_secrets(&base.join("secrets.toml"), "test-bot-token");

    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let executor = TestExecutor {
        logs: Arc::clone(&logs),
    };

    let (code, message) =
        run_gateway_core_with_executor(&executor, InMemorySessionStore::shared()).await;
    assert_eq!(code, 0);
    assert_eq!(message, "gateway stopped");

    let captured = logs.lock().expect("logs lock");
    assert!(
        captured
            .iter()
            .any(|line| line.starts_with("gateway started (provider:"))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_with_executor_fails_when_driver_creation_fails() {
    let guard = TempEnvGuard::enter("core-driver-fail", None);
    let base = guard.home.join(".best-claw");
    fs::create_dir_all(base.join("profile")).expect("mkdir profile");
    write_gateway_config(&base.join("config.toml"));
    write_gateway_secrets(&base.join("secrets.toml"), "test-bot-token");

    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let executor = TestExecutor {
        logs: Arc::clone(&logs),
    };

    let (code, message) =
        run_gateway_core_with_executor(&executor, InMemorySessionStore::shared()).await;
    assert_eq!(code, 2);
    assert!(message.contains("Missing API key"));
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_with_executor_logs_skills_discovery_warnings_when_skills_path_is_file() {
    let guard = TempEnvGuard::enter("core-skills-discovery-warning", Some("test-key"));
    let base = guard.home.join(".best-claw");
    let profile_dir = base.join("profile");
    fs::create_dir_all(&profile_dir).expect("mkdir profile");
    write_gateway_config(&base.join("config.toml"));
    write_gateway_secrets(&base.join("secrets.toml"), "test-bot-token");
    fs::write(profile_dir.join("skills"), "not a directory").expect("write skills file");

    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let executor = TestExecutor {
        logs: Arc::clone(&logs),
    };

    let (code, message) =
        run_gateway_core_with_executor(&executor, InMemorySessionStore::shared()).await;
    assert_eq!(code, 0);
    assert_eq!(message, "gateway stopped");

    let captured = logs.lock().expect("logs lock");
    assert!(
        captured
            .iter()
            .any(|line| line.starts_with("skills discovery warning:"))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_with_executor_restores_enabled_skills() {
    let guard = TempEnvGuard::enter("core-skills-restored", Some("test-key"));
    let base = guard.home.join(".best-claw");
    let profile_dir = base.join("profile");
    let skills_dir = profile_dir.join("skills");
    fs::create_dir_all(&skills_dir).expect("mkdir skills");
    write_gateway_config(&base.join("config.toml"));
    write_gateway_secrets(&base.join("secrets.toml"), "test-bot-token");
    fs::write(skills_dir.join("calendar-sync.md"), "# calendar").expect("write skill file");

    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let executor = TestExecutor {
        logs: Arc::clone(&logs),
    };

    let (code, message) =
        run_gateway_core_with_executor(&executor, InMemorySessionStore::shared()).await;
    assert_eq!(code, 0);
    assert_eq!(message, "gateway stopped");

    let captured = logs.lock().expect("logs lock");
    assert!(
        captured
            .iter()
            .any(|line| line.starts_with("skills restored: calendar-sync@"))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_with_executor_fails_when_startup_files_missing() {
    let guard = TempEnvGuard::enter("core-startup-missing", Some("test-key"));
    let base = guard.home.join(".best-claw");
    fs::create_dir_all(base.join("profile")).expect("mkdir profile");

    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let executor = TestExecutor {
        logs: Arc::clone(&logs),
    };

    let (code, message) =
        run_gateway_core_with_executor(&executor, InMemorySessionStore::shared()).await;
    assert_eq!(code, 2);
    assert!(message.contains("config.toml"));
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_with_executor_fails_when_bot_token_empty() {
    let guard = TempEnvGuard::enter("core-empty-bot-token", Some("test-key"));
    let base = guard.home.join(".best-claw");
    fs::create_dir_all(base.join("profile")).expect("mkdir profile");
    write_gateway_config(&base.join("config.toml"));
    write_gateway_secrets(&base.join("secrets.toml"), "   ");

    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let executor = TestExecutor {
        logs: Arc::clone(&logs),
    };

    let (code, message) =
        run_gateway_core_with_executor(&executor, InMemorySessionStore::shared()).await;
    assert_eq!(code, 2);
    assert_eq!(message, "telegram bot token is empty in secrets.toml");
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_with_executor_fails_when_profile_markdown_is_unreadable() {
    let guard = TempEnvGuard::enter("core-profile-md-fail", Some("test-key"));
    let base = guard.home.join(".best-claw");
    let profile_dir = base.join("profile");
    fs::create_dir_all(&profile_dir).expect("mkdir profile");
    write_gateway_config(&base.join("config.toml"));
    write_gateway_secrets(&base.join("secrets.toml"), "test-bot-token");
    fs::create_dir_all(profile_dir.join("AGENTS.md")).expect("mkdir AGENTS.md dir");

    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let executor = TestExecutor {
        logs: Arc::clone(&logs),
    };

    let (code, message) =
        run_gateway_core_with_executor(&executor, InMemorySessionStore::shared()).await;
    assert_eq!(code, 2);
    assert!(message.contains("failed reading"));
    assert!(message.contains("AGENTS.md"));
}

fn write_gateway_config_non_pairing(path: &Path) {
    fs::write(
        path,
        "[http]\nbind_host = \"127.0.0.1\"\nbind_port = 8787\n\n[codex]\nprovider = \"openai\"\nmodel = \"gpt-4.1-mini\"\n\n[token_store]\npath = \"/tmp/oauth.token.enc\"\n\n[telegram]\nallow_from = []\ndm_policy = \"everyone\"\npairing_store_path = \"/tmp/telegram-pairing.toml\"\n",
    )
    .expect("write config");
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_with_executor_works_when_dm_policy_is_not_pairing() {
    let guard = TempEnvGuard::enter("core-no-pairing-store", Some("test-key"));
    let base = guard.home.join(".best-claw");
    fs::create_dir_all(base.join("profile")).expect("mkdir profile");
    write_gateway_config_non_pairing(&base.join("config.toml"));
    write_gateway_secrets(&base.join("secrets.toml"), "test-bot-token");

    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let executor = TestExecutor {
        logs: Arc::clone(&logs),
    };

    let (code, message) =
        run_gateway_core_with_executor(&executor, InMemorySessionStore::shared()).await;
    assert_eq!(code, 0);
    assert_eq!(message, "gateway stopped");
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_with_executor_logs_memory_disabled_when_db_path_is_directory() {
    let guard = TempEnvGuard::enter("core-memory-disabled", Some("test-key"));
    let base = guard.home.join(".best-claw");
    fs::create_dir_all(base.join("profile")).expect("mkdir profile");
    write_gateway_config(&base.join("config.toml"));
    write_gateway_secrets(&base.join("secrets.toml"), "test-bot-token");
    fs::create_dir_all(base.join("memory.db")).expect("mkdir memory db path as dir");

    let logs = Arc::new(std::sync::Mutex::new(Vec::new()));
    let executor = TestExecutor {
        logs: Arc::clone(&logs),
    };

    let (code, message) =
        run_gateway_core_with_executor(&executor, InMemorySessionStore::shared()).await;
    assert_eq!(code, 0);
    assert_eq!(message, "gateway stopped");

    let captured = logs.lock().expect("logs lock");
    assert!(
        captured
            .iter()
            .any(|line| line.starts_with("memory disabled:"))
    );
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_uses_default_executor_in_tests() {
    let _guard = TempEnvGuard::enter("core-default-executor", Some("test-key"));
    let (code, message) = run_gateway_core(InMemorySessionStore::shared()).await;
    assert_eq!(code, 2);
    assert!(message.contains("config.toml"));
}

#[tokio::test(flavor = "current_thread")]
async fn default_executor_default_constructor_is_callable() {
    let _executor = DefaultGatewayCoreExecutor::default();
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_handles_pairing_list_control_error() {
    let pairing_path = unique_temp_path("kernel-pairing-list-error");
    fs::create_dir_all(&pairing_path).expect("mkdir pairing path dir");
    let mut kernel = kernel_no_memory_with_runtime(
        Arc::new(ErrorDriver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
        runtime_context("gpt-4.1-mini", pairing_path.clone(), "pairing"),
    );
    let result = kernel.handle_turn(turn("pairing list")).await;
    assert!(!result.blocked);
    assert!(
        result
            .reply
            .as_deref()
            .unwrap_or_default()
            .starts_with("failed to load pairing requests:")
    );
    let _ = fs::remove_dir_all(&pairing_path);
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_handles_pairing_approve_control() {
    let _guard = TempEnvGuard::enter("kernel-pairing-approve", Some("test-key"));
    let config_path = crate::runtime::config_files::default_config_path().expect("config path");
    let secrets_path = crate::runtime::config_files::default_secrets_path().expect("secrets path");
    let pairing_path = PathBuf::from(
        crate::runtime::config_files::default_pairing_store_path().expect("pairing path"),
    );

    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).expect("mkdir best-claw");
    }
    write_gateway_config_with_pairing_path(&config_path, pairing_path.to_string_lossy().as_ref());
    write_gateway_secrets(&secrets_path, "test-bot-token");
    fs::write(
        &pairing_path,
        "[telegram]\napproved_ids = []\n\n[[telegram.pending]]\ncode = \"ABC123\"\nsender_id = 42\nchat_id = \"chat-42\"\ncreated_at_epoch_secs = 4102444800\n",
    )
    .expect("write pairing file");

    let runtime = runtime_context("gpt-4.1-mini", pairing_path, "pairing");
    let sessions = runtime.sessions();
    let mut kernel = kernel_no_memory_with_runtime(
        Arc::new(ErrorDriver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
        runtime,
    );

    let result = kernel.handle_turn(turn("pairing approve ABC123")).await;
    assert!(!result.blocked);
    let reply = result.reply.as_deref().unwrap_or_default();
    assert_eq!(reply, "Approved telegram sender 42 for code ABC123");

    let session = sessions
        .load(&SessionKey {
            channel: "telegram".to_string(),
            user_id: "42".to_string(),
        })
        .await
        .expect("session load")
        .expect("session exists");
    assert_eq!(
        session.data["gateway"]["pairing"]["last_approved_code"],
        serde_json::json!("ABC123")
    );
    assert_eq!(
        session.data["gateway"]["pairing"]["last_approved_result"],
        serde_json::json!(reply)
    );
    assert_eq!(
        session.data["gateway"]["pairing"]["last_error"],
        serde_json::Value::Null
    );
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_handles_auth_control_success() {
    let _guard = TempEnvGuard::enter("kernel-auth-control-success", Some("test-key"));
    crate::runtime::oauth::set_test_auth_login_result_for_tui(Some((
        0,
        vec!["oauth login complete; token stored".to_string()],
    )));

    let runtime = runtime_context(
        "gpt-4.1-mini",
        PathBuf::from("/tmp/pairing.toml"),
        "pairing",
    );
    let sessions = runtime.sessions();
    let mut kernel = kernel_no_memory_with_runtime(
        Arc::new(ErrorDriver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
        runtime,
    );
    let result = kernel.handle_turn(turn("auth")).await;

    crate::runtime::oauth::set_test_auth_login_result_for_tui(None);

    assert!(!result.blocked);
    assert_eq!(result.reply.as_deref(), Some("oauth login succeeded"));

    let session = sessions
        .load(&SessionKey {
            channel: "telegram".to_string(),
            user_id: "42".to_string(),
        })
        .await
        .expect("session load")
        .expect("session exists");
    assert_eq!(
        session.data["gateway"]["auth"]["status"],
        serde_json::json!("logged_in")
    );
    assert_eq!(
        session.data["gateway"]["auth"]["last_error"],
        serde_json::Value::Null
    );
}

#[tokio::test(flavor = "current_thread")]
async fn conversation_kernel_handles_auth_control_failure_uses_last_line() {
    let _guard = TempEnvGuard::enter("kernel-auth-control-fail", Some("test-key"));
    crate::runtime::oauth::set_test_auth_login_result_for_tui(Some((
        2,
        vec!["line one".to_string(), "line two".to_string()],
    )));

    let runtime = runtime_context(
        "gpt-4.1-mini",
        PathBuf::from("/tmp/pairing.toml"),
        "pairing",
    );
    let sessions = runtime.sessions();
    let mut kernel = kernel_no_memory_with_runtime(
        Arc::new(ErrorDriver),
        Arc::new(AllowPolicy),
        Arc::new(EmptyTools),
        runtime,
    );
    let result = kernel.handle_turn(turn("auth")).await;

    crate::runtime::oauth::set_test_auth_login_result_for_tui(None);

    assert!(!result.blocked);
    assert_eq!(result.reply.as_deref(), Some("line two"));

    let session = sessions
        .load(&SessionKey {
            channel: "telegram".to_string(),
            user_id: "42".to_string(),
        })
        .await
        .expect("session load")
        .expect("session exists");
    assert_eq!(
        session.data["gateway"]["auth"]["status"],
        serde_json::json!("error")
    );
    assert_eq!(
        session.data["gateway"]["auth"]["last_error"],
        serde_json::json!("line two")
    );
}
