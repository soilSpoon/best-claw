use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use crate::{
    core::{
        profile::compose_profile_system_prompt, profile::compose_turn_input,
        session::InMemorySessionStore,
    },
    kernel::{
        Role,
        conversation::{ConversationTurnResult, build_gateway_completion_request},
    },
    gateway::{
        core::{
            load_profile_system_prompt, now_epoch_secs, read_gateway_startup_files,
            read_profile_markdown, run_gateway_core, validate_telegram_bot_token,
        },
        formatting::{
            OutgoingTelegramMessage, collect_outgoing_messages, escape_html,
            format_gateway_started_log, format_unknown_control_command, parse_sender_id,
            render_telegram_html,
        },
        process_bridge::map_tui_result_to_exit,
        run_gateway,
    },
};

fn unique_temp_path(name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_nanos();
    std::env::temp_dir().join(format!("best-claw-{name}-{nanos}"))
}

struct TempHomeGuard {
    _lock: std::sync::MutexGuard<'static, ()>,
    home: PathBuf,
    previous: Option<OsString>,
}

impl TempHomeGuard {
    fn enter(name: &str) -> Self {
        let lock = crate::test_support::env_lock();
        let home = unique_temp_path(name);
        fs::create_dir_all(&home).expect("create temp home");
        let previous: Option<OsString> = std::env::var_os("HOME");
        unsafe {
            std::env::set_var("HOME", &home);
        }
        Self {
            _lock: lock,
            home,
            previous,
        }
    }
}

impl Drop for TempHomeGuard {
    fn drop(&mut self) {
        match &self.previous {
            Some(value) => unsafe {
                std::env::set_var("HOME", value);
            },
            None => unsafe {
                std::env::remove_var("HOME");
            },
        }
        let _ = fs::remove_dir_all(&self.home);
    }
}

fn write_gateway_config(path: &Path) {
    fs::write(
        path,
        "[http]\nbind_host = \"127.0.0.1\"\nbind_port = 8787\n\n[codex]\nprovider = \"openai\"\nmodel = \"gpt-4.1-mini\"\n\n[token_store]\npath = \"/tmp/oauth.token.enc\"\n\n[telegram]\nallow_from = []\ndm_policy = \"pairing\"\npairing_store_path = \"/tmp/telegram-pairing.toml\"\n",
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

#[test]
fn escape_html_basic_escaping() {
    assert_eq!(escape_html("a&b<c>d"), "a&amp;b&lt;c&gt;d");
}

#[test]
fn render_telegram_html_plain() {
    assert_eq!(render_telegram_html("hello"), "hello");
}

#[test]
fn render_telegram_html_bold() {
    assert_eq!(render_telegram_html("**hello**"), "<b>hello</b>");
}

#[test]
fn render_telegram_html_unclosed_bold() {
    assert_eq!(render_telegram_html("**hello"), "<b>hello</b>");
}

#[test]
fn render_telegram_html_escaping_in_bold() {
    assert_eq!(render_telegram_html("**a&<b>**"), "<b>a&amp;&lt;b&gt;</b>");
}

#[test]
fn render_telegram_html_multiple_bold_segments() {
    assert_eq!(
        render_telegram_html("hi **one** and **two**"),
        "hi <b>one</b> and <b>two</b>"
    );
}

#[test]
fn render_telegram_html_single_asterisks_unchanged() {
    assert_eq!(render_telegram_html("*one*"), "*one*");
}

#[test]
fn render_telegram_html_triple_asterisk_behavior() {
    assert_eq!(render_telegram_html("***x***"), "<b>*x</b>*");
}

#[test]
fn read_profile_markdown_missing_file_returns_empty() {
    let path = unique_temp_path("missing-profile");
    assert_eq!(read_profile_markdown(&path).expect("ok"), "");
}

#[test]
fn read_profile_markdown_existing_file_trimmed() {
    let path = unique_temp_path("profile-file");
    fs::write(&path, "  hello profile  \n").expect("write");
    let result = read_profile_markdown(&path).expect("ok");
    assert_eq!(result, "hello profile");
    let _ = fs::remove_file(&path);
}

#[test]
fn read_profile_markdown_directory_returns_error() {
    let dir = unique_temp_path("profile-dir-as-file");
    fs::create_dir_all(&dir).expect("mkdir");
    let err = read_profile_markdown(&dir).expect_err("dir should fail to read");
    assert!(err.contains("failed reading"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn load_profile_system_prompt_includes_all_sections() {
    let dir = unique_temp_path("profile-dir");
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(dir.join("AGENTS.md"), "agents section").expect("agents");
    fs::write(dir.join("SOUL.md"), "soul section").expect("soul");
    fs::write(dir.join("USER.md"), "user section").expect("user");
    fs::write(dir.join("IDENTITY.md"), "identity section").expect("identity");

    let loaded = load_profile_system_prompt(&dir).expect("load");
    let expected = compose_profile_system_prompt(
        "agents section",
        "soul section",
        "user section",
        "identity section",
    );
    assert_eq!(loaded, expected);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn load_profile_system_prompt_missing_files_uses_empty_sections() {
    let dir = unique_temp_path("profile-empty-dir");
    fs::create_dir_all(&dir).expect("mkdir");
    let loaded = load_profile_system_prompt(&dir).expect("load");
    let expected = compose_profile_system_prompt("", "", "", "");
    assert_eq!(loaded, expected);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn now_epoch_secs_is_non_negative_and_current() {
    let now = now_epoch_secs();
    let sys_now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("time")
        .as_secs() as i64;
    assert!(now >= 0);
    assert!(now <= sys_now + 1);
}

#[test]
fn format_gateway_started_log_preserves_output_shape() {
    assert_eq!(
        format_gateway_started_log("openai", "gpt-4.1-mini", "telegram"),
        "gateway started (provider: openai, model: gpt-4.1-mini, channel: telegram)"
    );
}

#[test]
fn format_unknown_control_command_preserves_output_shape() {
    assert_eq!(
        format_unknown_control_command("wat"),
        "unknown command: wat (use: pending list | pairing list | pairing approve <code> | model set <name> | auth | status | skills add-template <name> | skills pending | skills approve <code>)"
    );
}

#[test]
fn format_gateway_started_log_with_empty_fields() {
    assert_eq!(
        format_gateway_started_log("", "", ""),
        "gateway started (provider: , model: , channel: )"
    );
}

#[test]
fn format_unknown_control_command_with_empty_command() {
    assert_eq!(
        format_unknown_control_command(""),
        "unknown command:  (use: pending list | pairing list | pairing approve <code> | model set <name> | auth | status | skills add-template <name> | skills pending | skills approve <code>)"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_smoke_returns_quickly_with_non_empty_message() {
    let result = tokio::time::timeout(
        Duration::from_secs(3),
        run_gateway(InMemorySessionStore::shared()),
    )
    .await;
    let (code, message) = result.expect("run_gateway should not hang");
    assert!(code == 0 || code == 2);
    assert!(!message.trim().is_empty());
}

#[test]
fn validate_telegram_bot_token_rejects_empty_and_whitespace() {
    assert_eq!(
        validate_telegram_bot_token("").expect_err("empty should fail"),
        "telegram bot token is empty in secrets.toml"
    );
    assert_eq!(
        validate_telegram_bot_token("   \n\t").expect_err("whitespace should fail"),
        "telegram bot token is empty in secrets.toml"
    );
}

#[test]
fn validate_telegram_bot_token_accepts_non_empty() {
    assert!(validate_telegram_bot_token("abc123").is_ok());
}

#[test]
fn read_gateway_startup_files_reads_config_and_secrets() {
    let root = unique_temp_path("gateway-startup-files-ok");
    fs::create_dir_all(&root).expect("mkdir");
    let config_path = root.join("config.toml");
    let secrets_path = root.join("secrets.toml");
    write_gateway_config(&config_path);
    write_gateway_secrets(&secrets_path, "bot-token");

    let (config, secrets) =
        read_gateway_startup_files(&config_path, &secrets_path).expect("read startup files");

    assert_eq!(config.codex.provider, "openai");
    assert_eq!(config.codex.model, "gpt-4.1-mini");
    assert_eq!(secrets.telegram.bot_token, "bot-token");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn read_gateway_startup_files_bubbles_config_error() {
    let root = unique_temp_path("gateway-startup-files-config-err");
    fs::create_dir_all(&root).expect("mkdir");
    let config_path = root.join("config.toml");
    let secrets_path = root.join("secrets.toml");
    fs::write(&config_path, "[telegram\ndm_policy = \"pairing\"\n").expect("invalid config");
    write_gateway_secrets(&secrets_path, "bot-token");

    let err = read_gateway_startup_files(&config_path, &secrets_path)
        .expect_err("invalid config should fail");

    assert!(err.contains("failed parsing"));
    assert!(err.contains("config.toml"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn read_gateway_startup_files_bubbles_secrets_error() {
    let root = unique_temp_path("gateway-startup-files-secrets-err");
    fs::create_dir_all(&root).expect("mkdir");
    let config_path = root.join("config.toml");
    let secrets_path = root.join("secrets.toml");
    write_gateway_config(&config_path);

    let err = read_gateway_startup_files(&config_path, &secrets_path)
        .expect_err("missing secrets should fail");

    assert!(err.contains("failed reading"));
    assert!(err.contains("secrets.toml"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn load_profile_system_prompt_with_mixed_present_and_missing_files() {
    let dir = unique_temp_path("profile-mixed-dir");
    fs::create_dir_all(&dir).expect("mkdir");
    fs::write(dir.join("AGENTS.md"), "  agents only  \n").expect("agents");
    fs::write(dir.join("IDENTITY.md"), "identity only").expect("identity");

    let loaded = load_profile_system_prompt(&dir).expect("load");
    let expected = compose_profile_system_prompt("agents only", "", "", "identity only");

    assert_eq!(loaded, expected);
    let _ = fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_fails_when_config_missing() {
    let _home = TempHomeGuard::enter("gateway-core-missing-config");
    let (code, message) = run_gateway_core(InMemorySessionStore::shared()).await;
    assert_eq!(code, 2);
    assert!(message.contains("failed reading"));
    assert!(message.contains("config.toml"));
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_fails_when_config_invalid() {
    let home = TempHomeGuard::enter("gateway-core-invalid-config");
    let base = home.home.join(".best-claw");
    fs::create_dir_all(&base).expect("mkdir");
    fs::write(
        base.join("config.toml"),
        "[telegram\ndm_policy = \"pairing\"\n",
    )
    .expect("write invalid config");
    let (code, message) = run_gateway_core(InMemorySessionStore::shared()).await;
    assert_eq!(code, 2);
    assert!(message.contains("failed parsing"));
    assert!(message.contains("config.toml"));
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_fails_when_secrets_missing() {
    let home = TempHomeGuard::enter("gateway-core-missing-secrets");
    let base = home.home.join(".best-claw");
    fs::create_dir_all(&base).expect("mkdir");
    write_gateway_config(&base.join("config.toml"));
    let (code, message) = run_gateway_core(InMemorySessionStore::shared()).await;
    assert_eq!(code, 2);
    assert!(message.contains("failed reading"));
    assert!(message.contains("secrets.toml"));
}

#[tokio::test(flavor = "current_thread")]
async fn run_gateway_core_fails_when_telegram_token_empty() {
    let home = TempHomeGuard::enter("gateway-core-empty-bot-token");
    let base = home.home.join(".best-claw");
    fs::create_dir_all(&base).expect("mkdir");
    write_gateway_config(&base.join("config.toml"));
    write_gateway_secrets(&base.join("secrets.toml"), "   ");
    let (code, message) = run_gateway_core(InMemorySessionStore::shared()).await;
    assert_eq!(code, 2);
    assert_eq!(message, "telegram bot token is empty in secrets.toml");
}

#[test]
fn build_gateway_completion_request_preserves_shape_and_params() {
    let model = "test-model";
    let system_prompt = "system prompt";
    let sender_id = 42;
    let chat_id = "chat-1";
    let dm_policy = "pairing";
    let text_with_history = "message and history";

    let (request, turn_input) = build_gateway_completion_request(
        model,
        system_prompt,
        sender_id,
        chat_id,
        dm_policy,
        text_with_history,
    );

    let expected_turn_input = compose_turn_input(sender_id, chat_id, dm_policy, text_with_history);
    assert_eq!(turn_input, expected_turn_input);
    assert_eq!(request.model, model);
    assert_eq!(request.messages.len(), 3);
    assert!(matches!(request.messages[0].role, Role::System));
    assert!(matches!(request.messages[1].role, Role::System));
    assert!(matches!(request.messages[2].role, Role::User));
    assert_eq!(request.messages[0].text(), system_prompt);
    assert!(request.messages[1].text().starts_with("Current time: "));
    assert_eq!(request.messages[2].text(), expected_turn_input);
    assert_eq!(request.max_tokens, Some(4096));
    assert_eq!(request.temperature, Some(0.7));
    assert!(!request.stream);
}

#[test]
fn parse_sender_id_parses_valid_and_invalid() {
    assert_eq!(parse_sender_id("42"), Some(42));
    assert_eq!(parse_sender_id("not-a-number"), None);
}

#[test]
fn collect_outgoing_messages_for_blocked_and_normal_paths() {
    let blocked = ConversationTurnResult {
        blocked: true,
        user_notice: Some("blocked-notice".to_string()),
        reply: Some("reply".to_string()),
        logs: vec![],
        compaction_notice: None,
    };
    let blocked_msgs = collect_outgoing_messages(blocked);
    assert_eq!(blocked_msgs.len(), 1);
    match &blocked_msgs[0] {
        OutgoingTelegramMessage::Plain(text) => assert_eq!(text, "blocked-notice"),
        _ => panic!("expected plain notice"),
    }

    let normal = ConversationTurnResult {
        blocked: false,
        user_notice: None,
        reply: Some("**ok**".to_string()),
        logs: vec![],
        compaction_notice: Some("**compact**".to_string()),
    };
    let normal_msgs = collect_outgoing_messages(normal);
    assert_eq!(normal_msgs.len(), 2);
    match &normal_msgs[0] {
        OutgoingTelegramMessage::Html(text) => assert!(text.contains("<b>compact</b>")),
        _ => panic!("expected html compaction"),
    }
    match &normal_msgs[1] {
        OutgoingTelegramMessage::Html(text) => assert!(text.contains("<b>ok</b>")),
        _ => panic!("expected html reply"),
    }
}

#[test]
fn process_bridge_map_tui_result_to_exit_covers_branches() {
    let ok = map_tui_result_to_exit(Ok(()));
    assert_eq!(ok, (0, "gateway stopped".to_string()));
    let err = map_tui_result_to_exit(Err("boom".to_string()));
    assert_eq!(err, (2, "boom".to_string()));
}

#[tokio::test(flavor = "current_thread")]
async fn gateway_mod_run_gateway_core_path_is_callable() {
    let _home = TempHomeGuard::enter("gateway-mod-run-core-path");
    let (code, message) =
        crate::gateway::run_gateway_core(InMemorySessionStore::shared()).await;
    assert_eq!(code, 2);
    assert!(message.contains("config.toml"));
}
