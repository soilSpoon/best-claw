#[cfg(not(test))]
use std::process::Command;
#[cfg(test)]
use std::sync::{Mutex, OnceLock};
use std::{
    fs,
    io::{BufRead, Read, Write},
    net::TcpListener,
    path::PathBuf,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::{
    XChaCha20Poly1305, XNonce,
    aead::{Aead, KeyInit},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use zeroize::Zeroize;

use crate::{
    kernel::security::constant_time_eq_str,
    runtime::config_files::{
        ConfigFile, SecretsFile, default_config_path, default_secrets_path, read_toml_file,
        write_secret_file,
    },
};

const OPENAI_CODEX_OAUTH_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const OPENAI_CODEX_OAUTH_AUTHORIZE_URL: &str = "https://auth.openai.com/oauth/authorize";
const OPENAI_CODEX_OAUTH_TOKEN_URL: &str = "https://auth.openai.com/oauth/token";
const OPENAI_CODEX_OAUTH_REDIRECT_URI: &str = "http://localhost:1455/auth/callback";
const OPENAI_CODEX_OAUTH_SCOPES: &str = "openid profile email offline_access";

#[derive(Debug, Serialize, Deserialize, Zeroize)]
#[zeroize(drop)]
struct StoredToken {
    version: u8,
    provider: String,
    access_token: String,
    refresh_token: Option<String>,
    obtained_at_epoch_secs: u64,
    expires_at_epoch_secs: Option<u64>,
}

#[derive(Debug, Deserialize, Zeroize)]
#[zeroize(drop)]
struct TokenResponse {
    access_token: Option<String>,
    refresh_token: Option<String>,
    expires_in: Option<u64>,
}

fn now_epoch_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn token_store_path(config: &ConfigFile) -> PathBuf {
    PathBuf::from(&config.token_store.path)
}

fn generate_verifier() -> String {
    let bytes: [u8; 32] = rand::random();
    URL_SAFE_NO_PAD.encode(bytes)
}

fn generate_state() -> String {
    let bytes: [u8; 16] = rand::random();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn pkce_challenge(verifier: &str) -> String {
    let digest = Sha256::digest(verifier.as_bytes());
    URL_SAFE_NO_PAD.encode(digest)
}

fn decode_key(key_base64: &str) -> Result<[u8; 32], String> {
    let mut bytes = URL_SAFE_NO_PAD
        .decode(key_base64)
        .map_err(|err| format!("invalid token_store.key_base64: {err}"))?;
    if bytes.len() != 32 {
        bytes.zeroize();
        return Err("token_store.key_base64 must decode to exactly 32 bytes".to_string());
    }
    let mut key = [0u8; 32];
    key.copy_from_slice(&bytes);
    bytes.zeroize();
    Ok(key)
}

fn encrypt_token(token: &StoredToken, key_base64: &str) -> Result<String, String> {
    let mut key = decode_key(key_base64)?;
    let cipher = XChaCha20Poly1305::new((&key).into());

    let nonce_bytes: [u8; 24] = rand::random();
    let nonce = XNonce::from(nonce_bytes);

    let mut plaintext = serde_json::to_vec(token)
        .map_err(|err| format!("failed serializing oauth token: {err}"))?;
    let ciphertext = match cipher.encrypt(&nonce, plaintext.as_ref()) {
        Ok(value) => value,
        Err(err) => {
            plaintext.zeroize();
            key.zeroize();
            return Err(format!("failed encrypting oauth token: {err}"));
        }
    };
    plaintext.zeroize();
    key.zeroize();

    let mut blob = Vec::with_capacity(24 + ciphertext.len());
    blob.extend_from_slice(&nonce_bytes);
    blob.extend_from_slice(&ciphertext);

    Ok(format!("v1:{}", URL_SAFE_NO_PAD.encode(blob)))
}

fn decrypt_token(content: &str, key_base64: &str) -> Result<StoredToken, String> {
    let (version, payload_b64) = content
        .trim()
        .split_once(':')
        .ok_or_else(|| "invalid oauth token file format".to_string())?;
    if version != "v1" {
        return Err(format!("unsupported oauth token format: {version}"));
    }

    let payload = URL_SAFE_NO_PAD
        .decode(payload_b64)
        .map_err(|err| format!("invalid oauth token payload encoding: {err}"))?;
    if payload.len() < 24 {
        return Err("oauth token payload is too short".to_string());
    }

    let mut nonce_bytes = [0u8; 24];
    nonce_bytes.copy_from_slice(&payload[..24]);
    let ciphertext = &payload[24..];

    let mut key = decode_key(key_base64)?;
    let cipher = XChaCha20Poly1305::new((&key).into());
    let nonce = XNonce::from(nonce_bytes);

    let mut plaintext = match cipher.decrypt(&nonce, ciphertext) {
        Ok(value) => value,
        Err(err) => {
            key.zeroize();
            return Err(format!("failed decrypting oauth token: {err}"));
        }
    };
    key.zeroize();

    let parsed = serde_json::from_slice::<StoredToken>(&plaintext)
        .map_err(|err| format!("failed parsing oauth token payload: {err}"));
    plaintext.zeroize();
    parsed
}

fn parse_authorization_input(input: &str) -> (String, Option<String>) {
    let raw = input.trim();
    if raw.is_empty() {
        return (String::new(), None);
    }

    if let Ok(url) = reqwest::Url::parse(raw) {
        let code = url
            .query_pairs()
            .find(|(key, _)| key == "code")
            .map(|(_, value)| value.to_string())
            .unwrap_or_default();
        let state = url
            .query_pairs()
            .find(|(key, _)| key == "state")
            .map(|(_, value)| value.to_string());
        if !code.is_empty() {
            return (code, state);
        }
    }

    if raw.contains("code=") {
        let query = raw.trim_start_matches('?');
        let params = reqwest::Url::parse(&format!("https://example.invalid/?{query}"));
        if let Ok(parsed) = params {
            let code = parsed
                .query_pairs()
                .find(|(key, _)| key == "code")
                .map(|(_, value)| value.to_string())
                .unwrap_or_default();
            let state = parsed
                .query_pairs()
                .find(|(key, _)| key == "state")
                .map(|(_, value)| value.to_string());
            if !code.is_empty() {
                return (code, state);
            }
        }
    }

    (raw.to_string(), None)
}

fn read_request_path(buffer: &str) -> Option<String> {
    let first = buffer.lines().next()?;
    let mut parts = first.split_whitespace();
    let method = parts.next()?;
    if method != "GET" {
        return None;
    }
    parts.next().map(ToString::to_string)
}

fn build_http_response_string(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}

fn write_http_response(stream: &mut std::net::TcpStream, status: &str, body: &str) {
    let response = build_http_response_string(status, body);
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.flush();
}

#[derive(Debug, PartialEq, Eq)]
struct CallbackHttpOutcome {
    status: &'static str,
    body: &'static str,
    code: Option<String>,
}

fn handle_callback_http_request(request: &str, expected_state: &str) -> CallbackHttpOutcome {
    let Some(path) = read_request_path(request) else {
        return CallbackHttpOutcome {
            status: "405 Method Not Allowed",
            body: "invalid request",
            code: None,
        };
    };

    let url = reqwest::Url::parse(&format!("http://localhost{path}"));
    let Ok(parsed) = url else {
        return CallbackHttpOutcome {
            status: "400 Bad Request",
            body: "invalid callback path",
            code: None,
        };
    };

    let parsed_state = parsed
        .query_pairs()
        .find(|(key, _)| key == "state")
        .map(|(_, value)| value.to_string())
        .unwrap_or_default();
    if !constant_time_eq_str(&parsed_state, expected_state) {
        return CallbackHttpOutcome {
            status: "400 Bad Request",
            body: "state mismatch",
            code: None,
        };
    }

    let code = parsed
        .query_pairs()
        .find(|(key, _)| key == "code")
        .map(|(_, value)| value.to_string())
        .unwrap_or_default();
    if code.is_empty() {
        return CallbackHttpOutcome {
            status: "400 Bad Request",
            body: "missing code",
            code: None,
        };
    }

    CallbackHttpOutcome {
        status: "200 OK",
        body: "<html><body><h2>OAuth complete</h2><p>You can return to terminal.</p></body></html>",
        code: Some(code),
    }
}

fn wait_for_browser_callback(state: &str, timeout: Duration) -> Result<Option<String>, String> {
    let listener = TcpListener::bind("127.0.0.1:1455")
        .map_err(|err| format!("failed to listen on 127.0.0.1:1455: {err}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|err| format!("failed to set oauth listener nonblocking: {err}"))?;

    let started = SystemTime::now();
    loop {
        if started.elapsed().unwrap_or_default() > timeout {
            return Ok(None);
        }

        match listener.accept() {
            Ok((mut stream, _)) => {
                let mut buffer = [0u8; 8192];
                let size = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..size]);
                let outcome = handle_callback_http_request(&request, state);
                write_http_response(&mut stream, outcome.status, outcome.body);
                if let Some(code) = outcome.code {
                    return Ok(Some(code));
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(err) => return Err(format!("oauth callback listener failed: {err}")),
        }
    }
}

fn prompt_manual_code_from_io<R: BufRead, W: Write>(
    reader: &mut R,
    writer: &mut W,
) -> Result<String, String> {
    write!(writer, "Paste callback URL or code: ")
        .map_err(|err| format!("failed to write prompt: {err}"))?;
    writer
        .flush()
        .map_err(|err| format!("failed to flush prompt: {err}"))?;
    let mut line = String::new();
    reader
        .read_line(&mut line)
        .map_err(|err| format!("failed to read callback input: {err}"))?;
    Ok(line.trim().to_string())
}

pub(super) fn prompt_manual_code() -> Result<String, String> {
    let stdin = std::io::stdin();
    let mut reader = stdin.lock();
    let stdout = std::io::stdout();
    let mut writer = stdout.lock();
    prompt_manual_code_from_io(&mut reader, &mut writer)
}

async fn exchange_token_with_client(
    client: &reqwest::Client,
    token_url: &str,
    code: &str,
    verifier: &str,
) -> Result<TokenResponse, String> {
    let response = client
        .post(token_url)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", OPENAI_CODEX_OAUTH_CLIENT_ID),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", OPENAI_CODEX_OAUTH_REDIRECT_URI),
        ])
        .send()
        .await
        .map_err(|err| format!("oauth token exchange request failed: {err}"))?;

    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|err| format!("oauth token response read failed: {err}"))?;

    if !status.is_success() {
        return Err(format!(
            "oauth token exchange failed with status {status}: {body}"
        ));
    }

    serde_json::from_str::<TokenResponse>(&body)
        .map_err(|err| format!("oauth token response parse failed: {err}"))
}

async fn exchange_token(code: &str, verifier: &str) -> Result<TokenResponse, String> {
    let client = reqwest::Client::new();
    exchange_token_with_client(&client, OPENAI_CODEX_OAUTH_TOKEN_URL, code, verifier).await
}

fn build_authorize_url(verifier: &str, state: &str) -> Result<String, String> {
    let challenge = pkce_challenge(verifier);
    let mut auth_url = reqwest::Url::parse(OPENAI_CODEX_OAUTH_AUTHORIZE_URL)
        .map_err(|err| format!("failed building oauth authorize url: {err}"))?;
    auth_url
        .query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", OPENAI_CODEX_OAUTH_CLIENT_ID)
        .append_pair("redirect_uri", OPENAI_CODEX_OAUTH_REDIRECT_URI)
        .append_pair("scope", OPENAI_CODEX_OAUTH_SCOPES)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", state)
        .append_pair("id_token_add_organizations", "true")
        .append_pair("codex_cli_simplified_flow", "true")
        .append_pair("originator", "best-claw");
    Ok(auth_url.to_string())
}

#[cfg(all(not(test), target_os = "macos"))]
fn try_open_browser(url: &str) -> Result<(), String> {
    let status = Command::new("open")
        .arg(url)
        .status()
        .map_err(|err| format!("failed to execute 'open': {err}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("'open' exited with status {status}"))
    }
}

#[cfg(all(not(test), target_os = "windows"))]
fn try_open_browser(url: &str) -> Result<(), String> {
    let status = Command::new("rundll32")
        .arg("url.dll,FileProtocolHandler")
        .arg(url)
        .status()
        .map_err(|err| format!("failed to execute 'rundll32': {err}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("'rundll32' exited with status {status}"))
    }
}

#[cfg(all(not(test), unix, not(target_os = "macos")))]
fn try_open_browser(url: &str) -> Result<(), String> {
    let status = Command::new("xdg-open")
        .arg(url)
        .status()
        .map_err(|err| format!("failed to execute 'xdg-open': {err}"))?;

    if status.success() {
        Ok(())
    } else {
        Err(format!("'xdg-open' exited with status {status}"))
    }
}

#[cfg(all(not(test), not(any(target_os = "windows", unix))))]
fn try_open_browser(_url: &str) -> Result<(), String> {
    Err("automatic browser opening is not supported on this platform".to_string())
}

fn browser_launch_message(result: Result<(), String>) -> Option<String> {
    match result {
        Ok(()) => None,
        Err(err) => Some(format!(
            "Failed to open browser automatically: {err}. Open the URL above manually."
        )),
    }
}

fn maybe_open_browser<F>(log: &mut F, auth_url: &str)
where
    F: FnMut(String),
{
    #[cfg(not(test))]
    {
        if let Some(message) = browser_launch_message(try_open_browser(auth_url)) {
            log(message);
        }
    }
    #[cfg(test)]
    {
        let _ = log;
        let _ = auth_url;
    }
}

fn resolve_oauth_code<FLog, FWait, FPrompt>(
    state: &str,
    allow_manual_input: bool,
    log: &mut FLog,
    mut wait_for_callback: FWait,
    mut prompt_manual: FPrompt,
) -> Result<String, String>
where
    FLog: FnMut(String),
    FWait: FnMut() -> Result<Option<String>, String>,
    FPrompt: FnMut() -> Result<String, String>,
{
    let mut code = match wait_for_callback() {
        Ok(Some(value)) => value,
        Ok(None) => String::new(),
        Err(err) => {
            if !allow_manual_input {
                return Err(err);
            }
            log(err);
            String::new()
        }
    };

    if code.is_empty() && allow_manual_input {
        log(
            "Callback not received automatically. Paste callback URL or code in terminal."
                .to_string(),
        );
        let input = prompt_manual()?;
        let (parsed_code, parsed_state) = parse_authorization_input(&input);
        if parsed_code.is_empty() {
            return Err("failed to parse authorization code from input".to_string());
        }
        if let Some(found_state) = parsed_state
            && !constant_time_eq_str(&found_state, state)
        {
            return Err("oauth state mismatch; run login again".to_string());
        }
        code = parsed_code;
    }

    if code.is_empty() {
        return Err("oauth callback not received; run login again".to_string());
    }

    Ok(code)
}

fn build_stored_token(
    config: &ConfigFile,
    token_response: TokenResponse,
    now: u64,
) -> Result<StoredToken, String> {
    let mut token_response = token_response;
    let access_token = match token_response.access_token.take() {
        Some(token) if !token.trim().is_empty() => token,
        _ => return Err("oauth token response missing access_token".to_string()),
    };

    Ok(StoredToken {
        version: 1,
        provider: config.codex.provider.clone(),
        access_token,
        refresh_token: token_response.refresh_token.take(),
        obtained_at_epoch_secs: now,
        expires_at_epoch_secs: token_response
            .expires_in
            .take()
            .map(|value| now.saturating_add(value)),
    })
}

pub(crate) async fn run_oauth_login<F>(mut log: F, allow_manual_input: bool) -> (i32, String)
where
    F: FnMut(String),
{
    let config_path = match default_config_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };
    let secrets_path = match default_secrets_path() {
        Ok(path) => path,
        Err(err) => return (2, err),
    };

    let config: ConfigFile = match read_toml_file(&config_path) {
        Ok(cfg) => cfg,
        Err(err) => return (2, err),
    };
    let secrets: SecretsFile = match read_toml_file(&secrets_path) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    if secrets.token_store.key_base64.trim().is_empty() {
        return (
            2,
            "secrets.token_store.key_base64 is empty; rerun onboard or regenerate secrets"
                .to_string(),
        );
    }

    let verifier = generate_verifier();
    let state = generate_state();
    let auth_url = match build_authorize_url(&verifier, &state) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    log("Open this URL in your browser:".to_string());
    log(auth_url.clone());
    maybe_open_browser(&mut log, &auth_url);
    log("Waiting for callback on http://localhost:1455/auth/callback ...".to_string());

    let code = match resolve_oauth_code(
        &state,
        allow_manual_input,
        &mut log,
        || wait_for_browser_callback(&state, Duration::from_secs(300)),
        prompt_manual_code,
    ) {
        Ok(code) => code,
        Err(err) => return (2, err),
    };

    let token_response = match exchange_token(&code, &verifier).await {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    let now = now_epoch_secs();
    let stored = match build_stored_token(&config, token_response, now) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    let encrypted = match encrypt_token(&stored, &secrets.token_store.key_base64) {
        Ok(value) => value,
        Err(err) => return (2, err),
    };

    let token_path = token_store_path(&config);
    if let Err(err) = write_secret_file(&token_path, &encrypted) {
        return (2, err);
    }

    (
        0,
        format!(
            "oauth login complete; token stored at {}",
            token_path.display()
        ),
    )
}

pub(crate) fn resolve_oauth_access_token(
    config: &ConfigFile,
    secrets: &SecretsFile,
) -> Result<Option<String>, String> {
    let token_path = token_store_path(config);
    if !token_path.exists() {
        return Ok(None);
    }

    if secrets.token_store.key_base64.trim().is_empty() {
        return Err(
            "secrets.token_store.key_base64 is required for oauth token decryption".to_string(),
        );
    }

    let encrypted = fs::read_to_string(&token_path).map_err(|err| {
        format!(
            "failed reading oauth token store {}: {err}",
            token_path.display()
        )
    })?;
    let mut stored = decrypt_token(&encrypted, &secrets.token_store.key_base64)?;

    if let Some(exp) = stored.expires_at_epoch_secs
        && now_epoch_secs().saturating_add(60) >= exp
    {
        return Err("stored oauth token is expired; run oauth login again".to_string());
    }

    if stored.access_token.trim().is_empty() {
        return Err("stored oauth token is empty; run oauth login again".to_string());
    }

    Ok(Some(std::mem::take(&mut stored.access_token)))
}

pub(crate) async fn run_auth_login() -> (i32, String) {
    run_oauth_login(|line| println!("{line}"), true).await
}

#[cfg(test)]
type TestAuthLoginResult = Option<(i32, Vec<String>)>;
#[cfg(test)]
static TEST_AUTH_LOGIN_RESULT: OnceLock<Mutex<TestAuthLoginResult>> = OnceLock::new();

#[cfg(test)]
pub(crate) fn set_test_auth_login_result_for_tui(result: Option<(i32, Vec<String>)>) {
    let lock = TEST_AUTH_LOGIN_RESULT.get_or_init(|| Mutex::new(None));
    *lock.lock().expect("test auth login lock") = result;
}

pub(crate) async fn run_auth_login_for_tui() -> (i32, Vec<String>) {
    #[cfg(test)]
    {
        let lock = TEST_AUTH_LOGIN_RESULT.get_or_init(|| Mutex::new(None));
        if let Some(result) = lock.lock().expect("test auth login lock").clone() {
            return result;
        }
    }

    let mut logs = Vec::new();
    let result = run_oauth_login(|line| logs.push(line), false).await;
    let mut out = logs;
    out.push(result.1.clone());
    (result.0, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        env, fs,
        net::TcpListener,
        path::{Path, PathBuf},
        process, thread,
    };

    use base64::engine::general_purpose::URL_SAFE_NO_PAD;

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = env::temp_dir().join(format!("best_claw_{prefix}_{}_{}", process::id(), nonce));
        fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    fn with_temp_home<T>(prefix: &str, f: impl FnOnce(&Path) -> T) -> T {
        let _guard = crate::test_support::env_lock();
        let home = unique_temp_dir(prefix);
        let previous = env::var_os("HOME");
        unsafe {
            env::set_var("HOME", &home);
        }
        let result = f(&home);
        match previous {
            Some(value) => unsafe {
                env::set_var("HOME", value);
            },
            None => unsafe {
                env::remove_var("HOME");
            },
        }
        let _ = fs::remove_dir_all(&home);
        result
    }

    fn write_default_config(home: &Path) {
        let best_claw_dir = home.join(".best-claw");
        fs::create_dir_all(&best_claw_dir).expect("create .best-claw");
        let token_path = best_claw_dir.join("oauth.token.enc");
        let config = format!(
            "[http]\nbind_host = \"127.0.0.1\"\nbind_port = 1450\n\n[codex]\nprovider = \"openai\"\nmodel = \"gpt-4.1-mini\"\n\n[token_store]\npath = \"{}\"\n\n[telegram]\nallow_from = []\ndm_policy = \"allow\"\npairing_store_path = \"{}\"\n",
            token_path.display(),
            best_claw_dir.join("telegram-pairing.toml").display()
        );
        fs::write(best_claw_dir.join("config.toml"), config).expect("write config.toml");
    }

    fn write_secrets_with_key(home: &Path, key_base64: &str) {
        let best_claw_dir = home.join(".best-claw");
        fs::create_dir_all(&best_claw_dir).expect("create .best-claw");
        let secrets = format!(
            "[telegram]\nbot_token = \"dummy\"\n\n[token_store]\nkey_base64 = \"{key_base64}\"\n"
        );
        fs::write(best_claw_dir.join("secrets.toml"), secrets).expect("write secrets.toml");
    }

    fn start_single_response_test_server(
        status: &str,
        body: &str,
    ) -> (String, thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind test server");
        let addr = listener.local_addr().expect("local addr");
        let status_line = status.to_string();
        let body_text = body.to_string();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept test server request");
            let mut buffer = [0u8; 8192];
            let _ = stream.read(&mut buffer);
            let response = format!(
                "HTTP/1.1 {status_line}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body_text}",
                body_text.len()
            );
            stream
                .write_all(response.as_bytes())
                .expect("write test server response");
            stream.flush().expect("flush test server response");
        });
        (format!("http://{addr}"), handle)
    }

    fn test_config(token_path: &str) -> ConfigFile {
        ConfigFile {
            http: crate::runtime::config_files::HttpFileConfig {
                bind_host: "127.0.0.1".to_string(),
                bind_port: 0,
            },
            codex: crate::runtime::config_files::CodexFileConfig {
                provider: "openai".to_string(),
                model: "gpt-4.1-mini".to_string(),
            },
            token_store: crate::runtime::config_files::TokenStoreFileConfig {
                path: token_path.to_string(),
            },
            telegram: crate::runtime::config_files::TelegramFileConfig {
                allow_from: Vec::new(),
                dm_policy: "allow".to_string(),
                pairing_store_path: String::new(),
            },
        }
    }

    fn test_secrets(key_base64: &str) -> SecretsFile {
        SecretsFile {
            telegram: crate::runtime::config_files::TelegramSecretsFileConfig {
                bot_token: String::new(),
            },
            token_store: crate::runtime::config_files::TokenStoreSecretsFileConfig {
                key_base64: key_base64.to_string(),
            },
        }
    }

    fn sample_token(expires_at_epoch_secs: Option<u64>, access_token: &str) -> StoredToken {
        StoredToken {
            version: 1,
            provider: "openai".to_string(),
            access_token: access_token.to_string(),
            refresh_token: Some("refresh".to_string()),
            obtained_at_epoch_secs: now_epoch_secs(),
            expires_at_epoch_secs,
        }
    }

    #[test]
    fn decode_key_valid_invalid_and_wrong_length() {
        let valid = URL_SAFE_NO_PAD.encode([7u8; 32]);
        let decoded = decode_key(&valid).expect("decode valid key");
        assert_eq!(decoded, [7u8; 32]);

        let invalid = decode_key("***").expect_err("invalid base64 should fail");
        assert!(invalid.starts_with("invalid token_store.key_base64:"));

        let wrong_len = URL_SAFE_NO_PAD.encode([1u8; 31]);
        let err = decode_key(&wrong_len).expect_err("wrong length should fail");
        assert_eq!(
            err,
            "token_store.key_base64 must decode to exactly 32 bytes"
        );
    }

    #[test]
    fn generate_verifier_is_urlsafe_and_random() {
        let one = generate_verifier();
        let two = generate_verifier();

        assert!(one.len() >= 32);
        assert!(two.len() >= 32);
        assert_ne!(one, two);
        assert!(
            one.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        assert!(
            two.chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        assert!(!one.contains('='));
        assert!(!two.contains('='));
    }

    #[test]
    fn stored_token_zeroize_wipes_access_and_refresh_bytes() {
        let mut token = StoredToken {
            version: 1,
            provider: "openai".to_string(),
            access_token: "access-secret".to_string(),
            refresh_token: Some("refresh-secret".to_string()),
            obtained_at_epoch_secs: 1,
            expires_at_epoch_secs: Some(2),
        };

        token.zeroize();

        assert!(token.access_token.as_bytes().iter().all(|b| *b == 0));
        if let Some(refresh) = token.refresh_token.as_ref() {
            assert!(refresh.as_bytes().iter().all(|b| *b == 0));
        }
    }

    #[test]
    fn generate_state_is_lower_hex_32_chars() {
        let state = generate_state();
        assert_eq!(state.len(), 32);
        assert!(
            state
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let key = URL_SAFE_NO_PAD.encode([2u8; 32]);
        let input = sample_token(Some(now_epoch_secs().saturating_add(3600)), "access");

        let encrypted = encrypt_token(&input, &key).expect("encrypt");
        let output = decrypt_token(&encrypted, &key).expect("decrypt");

        assert_eq!(output.version, input.version);
        assert_eq!(output.provider, input.provider);
        assert_eq!(output.access_token, input.access_token);
        assert_eq!(output.refresh_token, input.refresh_token);
        assert_eq!(output.obtained_at_epoch_secs, input.obtained_at_epoch_secs);
        assert_eq!(output.expires_at_epoch_secs, input.expires_at_epoch_secs);
    }

    #[test]
    fn decrypt_token_error_branches() {
        let key = URL_SAFE_NO_PAD.encode([3u8; 32]);

        let unsupported = decrypt_token("v2:abc", &key).expect_err("unsupported version");
        assert_eq!(unsupported, "unsupported oauth token format: v2");

        let invalid_payload = decrypt_token("v1:**", &key).expect_err("invalid payload encoding");
        assert!(invalid_payload.starts_with("invalid oauth token payload encoding:"));

        let short_payload = format!("v1:{}", URL_SAFE_NO_PAD.encode([9u8; 8]));
        let short_err = decrypt_token(&short_payload, &key).expect_err("short payload");
        assert_eq!(short_err, "oauth token payload is too short");

        let encrypted = encrypt_token(&sample_token(None, "token"), &key).expect("encrypt");
        let wrong_key = URL_SAFE_NO_PAD.encode([4u8; 32]);
        let decrypt_err = decrypt_token(&encrypted, &wrong_key).expect_err("wrong key");
        assert!(decrypt_err.starts_with("failed decrypting oauth token:"));
    }

    #[test]
    fn parse_authorization_input_cases() {
        assert_eq!(parse_authorization_input(""), (String::new(), None));
        assert_eq!(
            parse_authorization_input("plain-code"),
            ("plain-code".to_string(), None)
        );
        assert_eq!(
            parse_authorization_input("code=inline"),
            ("inline".to_string(), None)
        );

        assert_eq!(
            parse_authorization_input("http://localhost:1455/auth/callback?code=abc&state=s1"),
            ("abc".to_string(), Some("s1".to_string()))
        );
        assert_eq!(
            parse_authorization_input("?code=abc2&state=s2"),
            ("abc2".to_string(), Some("s2".to_string()))
        );

        let fallback = "http://localhost:1455/auth/callback?state=only-state";
        assert_eq!(
            parse_authorization_input(fallback),
            (fallback.to_string(), None)
        );
    }

    #[test]
    fn parse_authorization_input_trims_and_decodes_values() {
        assert_eq!(
            parse_authorization_input(
                "  http://localhost:1455/auth/callback?code=a%2Bb%2Fc&state=s%20x  "
            ),
            ("a+b/c".to_string(), Some("s x".to_string()))
        );
    }

    #[test]
    fn parse_authorization_input_empty_inline_code_falls_back_to_raw() {
        assert_eq!(
            parse_authorization_input("?code=&state=s-empty"),
            ("?code=&state=s-empty".to_string(), None)
        );
    }

    #[test]
    fn parse_authorization_input_inline_code_preserves_invalid_percent_sequence() {
        assert_eq!(
            parse_authorization_input("code=%ZZ"),
            ("%ZZ".to_string(), None)
        );
    }

    #[test]
    fn parse_authorization_input_inline_code_decodes_plus_and_state() {
        assert_eq!(
            parse_authorization_input("?code=a+b&state=s+y"),
            ("a b".to_string(), Some("s y".to_string()))
        );
    }

    #[test]
    fn parse_authorization_input_inline_code_with_non_url_text_falls_back_to_raw() {
        let raw = "prefix code=abc";
        assert_eq!(parse_authorization_input(raw), (raw.to_string(), None));
    }

    #[test]
    fn browser_launch_message_maps_success_and_error() {
        assert_eq!(browser_launch_message(Ok(())), None);
        assert_eq!(
            browser_launch_message(Err("open failed".to_string())),
            Some(
                "Failed to open browser automatically: open failed. Open the URL above manually."
                    .to_string()
            )
        );
    }

    struct FailingWrite {
        fail_on_write: bool,
        fail_on_flush: bool,
    }

    impl Write for FailingWrite {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.fail_on_write {
                return Err(std::io::Error::other("write fail"));
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            if self.fail_on_flush {
                return Err(std::io::Error::other("flush fail"));
            }
            Ok(())
        }
    }

    struct FailingRead;

    impl Read for FailingRead {
        fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("read fail"))
        }
    }

    impl BufRead for FailingRead {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            Err(std::io::Error::other("read fail"))
        }

        fn consume(&mut self, _amt: usize) {}
    }

    #[test]
    fn prompt_manual_code_from_io_success_trims_input() {
        let mut reader = std::io::Cursor::new("  code-123  \n");
        let mut writer = Vec::new();

        let value =
            prompt_manual_code_from_io(&mut reader, &mut writer).expect("prompt should succeed");

        assert_eq!(value, "code-123");
        assert_eq!(
            String::from_utf8(writer).expect("writer utf8"),
            "Paste callback URL or code: "
        );
    }

    #[test]
    fn prompt_manual_code_from_io_write_error() {
        let mut reader = std::io::Cursor::new("code\n");
        let mut writer = FailingWrite {
            fail_on_write: true,
            fail_on_flush: false,
        };

        let err =
            prompt_manual_code_from_io(&mut reader, &mut writer).expect_err("write should fail");
        assert_eq!(err, "failed to write prompt: write fail");
    }

    #[test]
    fn prompt_manual_code_from_io_flush_error() {
        let mut reader = std::io::Cursor::new("code\n");
        let mut writer = FailingWrite {
            fail_on_write: false,
            fail_on_flush: true,
        };

        let err =
            prompt_manual_code_from_io(&mut reader, &mut writer).expect_err("flush should fail");
        assert_eq!(err, "failed to flush prompt: flush fail");
    }

    #[test]
    fn prompt_manual_code_from_io_read_error() {
        let mut reader = FailingRead;
        let mut writer = Vec::new();

        let err =
            prompt_manual_code_from_io(&mut reader, &mut writer).expect_err("read should fail");
        assert_eq!(err, "failed to read callback input: read fail");
    }

    #[test]
    fn read_request_path_cases() {
        let req = "GET /auth/callback?code=a HTTP/1.1\r\nHost: localhost\r\n\r\n";
        assert_eq!(
            read_request_path(req),
            Some("/auth/callback?code=a".to_string())
        );
        assert_eq!(
            read_request_path("POST /auth/callback HTTP/1.1\r\n\r\n"),
            None
        );
        assert_eq!(read_request_path(""), None);
        assert_eq!(read_request_path("GET"), None);
    }

    #[test]
    fn build_http_response_string_shape() {
        let body = "hello";
        let response = build_http_response_string("200 OK", body);

        assert!(response.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(response.contains("Content-Type: text/html; charset=utf-8\r\n"));
        assert!(response.contains("Content-Length: 5\r\n"));
        assert!(response.contains("Connection: close\r\n\r\n"));
        assert!(response.ends_with(body));
    }

    #[test]
    fn build_authorize_url_contains_required_params_and_pkce_challenge() {
        let verifier = "verifier-123";
        let state = "state-xyz";
        let url = build_authorize_url(verifier, state).expect("build authorize url");
        let parsed = reqwest::Url::parse(&url).expect("parse authorize url");
        let query: std::collections::HashMap<String, String> =
            parsed.query_pairs().into_owned().collect();

        assert_eq!(query.get("response_type"), Some(&"code".to_string()));
        assert_eq!(
            query.get("client_id"),
            Some(&OPENAI_CODEX_OAUTH_CLIENT_ID.to_string())
        );
        assert_eq!(
            query.get("redirect_uri"),
            Some(&OPENAI_CODEX_OAUTH_REDIRECT_URI.to_string())
        );
        assert_eq!(
            query.get("scope"),
            Some(&OPENAI_CODEX_OAUTH_SCOPES.to_string())
        );
        assert_eq!(
            query.get("code_challenge_method"),
            Some(&"S256".to_string())
        );
        assert_eq!(query.get("state"), Some(&state.to_string()));
        assert_eq!(query.get("code_challenge"), Some(&pkce_challenge(verifier)));
    }

    #[test]
    fn exchange_token_with_client_success_from_local_server() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("create tokio runtime");
        let client = reqwest::Client::new();
        let (url, handle) = start_single_response_test_server(
            "200 OK",
            r#"{"access_token":"token-a","refresh_token":"refresh-a","expires_in":3600}"#,
        );

        let result = runtime
            .block_on(exchange_token_with_client(
                &client,
                &url,
                "code-a",
                "verifier-a",
            ))
            .expect("exchange token should succeed");
        handle.join().expect("join test server");

        assert_eq!(result.access_token, Some("token-a".to_string()));
        assert_eq!(result.refresh_token, Some("refresh-a".to_string()));
        assert_eq!(result.expires_in, Some(3600));
    }

    #[test]
    fn exchange_token_with_client_non_success_status_returns_error() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("create tokio runtime");
        let client = reqwest::Client::new();
        let (url, handle) =
            start_single_response_test_server("400 Bad Request", r#"{"error":"invalid_grant"}"#);

        let err = runtime
            .block_on(exchange_token_with_client(
                &client,
                &url,
                "code-b",
                "verifier-b",
            ))
            .expect_err("exchange token should fail");
        handle.join().expect("join test server");

        assert_eq!(
            err,
            "oauth token exchange failed with status 400 Bad Request: {\"error\":\"invalid_grant\"}"
        );
    }

    #[test]
    fn exchange_token_with_client_invalid_json_returns_parse_error() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("create tokio runtime");
        let client = reqwest::Client::new();
        let (url, handle) = start_single_response_test_server("200 OK", "not-json");

        let err = runtime
            .block_on(exchange_token_with_client(
                &client,
                &url,
                "code-c",
                "verifier-c",
            ))
            .expect_err("exchange token should fail parse");
        handle.join().expect("join test server");

        assert!(err.starts_with("oauth token response parse failed:"));
    }

    #[test]
    fn handle_callback_http_request_success_returns_code() {
        let outcome = handle_callback_http_request(
            "GET /auth/callback?state=state-ok&code=code-ok HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "state-ok",
        );
        assert_eq!(
            outcome,
            CallbackHttpOutcome {
                status: "200 OK",
                body: "<html><body><h2>OAuth complete</h2><p>You can return to terminal.</p></body></html>",
                code: Some("code-ok".to_string()),
            }
        );
    }

    #[test]
    fn handle_callback_http_request_state_mismatch_returns_400() {
        let outcome = handle_callback_http_request(
            "GET /auth/callback?state=state-wrong&code=code-ignored HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "state-expected",
        );
        assert_eq!(
            outcome,
            CallbackHttpOutcome {
                status: "400 Bad Request",
                body: "state mismatch",
                code: None,
            }
        );
    }

    #[test]
    fn handle_callback_http_request_missing_state_returns_400() {
        let outcome = handle_callback_http_request(
            "GET /auth/callback?code=code-no-state HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "expected-state",
        );
        assert_eq!(
            outcome,
            CallbackHttpOutcome {
                status: "400 Bad Request",
                body: "state mismatch",
                code: None,
            }
        );
    }

    #[test]
    fn handle_callback_http_request_invalid_method_returns_405() {
        let outcome = handle_callback_http_request(
            "POST /auth/callback?state=state-method&code=ignored HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "state-method",
        );
        assert_eq!(
            outcome,
            CallbackHttpOutcome {
                status: "405 Method Not Allowed",
                body: "invalid request",
                code: None,
            }
        );
    }

    #[test]
    fn handle_callback_http_request_missing_code_returns_400() {
        let outcome = handle_callback_http_request(
            "GET /auth/callback?state=state-missing-code HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "state-missing-code",
        );
        assert_eq!(
            outcome,
            CallbackHttpOutcome {
                status: "400 Bad Request",
                body: "missing code",
                code: None,
            }
        );
    }

    #[test]
    fn handle_callback_http_request_empty_code_returns_400() {
        let outcome = handle_callback_http_request(
            "GET /auth/callback?state=state-empty-code&code= HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "state-empty-code",
        );
        assert_eq!(
            outcome,
            CallbackHttpOutcome {
                status: "400 Bad Request",
                body: "missing code",
                code: None,
            }
        );
    }

    #[test]
    fn handle_callback_http_request_duplicate_code_uses_first() {
        let outcome = handle_callback_http_request(
            "GET /auth/callback?state=state-dup&code=first&code=second HTTP/1.1\r\nHost: localhost\r\n\r\n",
            "state-dup",
        );
        assert_eq!(
            outcome,
            CallbackHttpOutcome {
                status: "200 OK",
                body: "<html><body><h2>OAuth complete</h2><p>You can return to terminal.</p></body></html>",
                code: Some("first".to_string()),
            }
        );
    }

    #[test]
    fn handle_callback_http_request_invalid_callback_path_returns_400() {
        let outcome =
            handle_callback_http_request("GET % HTTP/1.1\r\nHost: localhost\r\n\r\n", "state-x");
        assert_eq!(
            outcome,
            CallbackHttpOutcome {
                status: "400 Bad Request",
                body: "invalid callback path",
                code: None,
            }
        );
    }

    #[test]
    fn handle_callback_http_request_missing_path_returns_405() {
        let outcome = handle_callback_http_request("GET\r\nHost: localhost\r\n\r\n", "state-any");
        assert_eq!(
            outcome,
            CallbackHttpOutcome {
                status: "405 Method Not Allowed",
                body: "invalid request",
                code: None,
            }
        );
    }

    #[test]
    fn write_http_response_writes_full_http_message() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind listener");
        let addr = listener.local_addr().expect("listener local addr");

        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept client");
            write_http_response(&mut stream, "201 Created", "ok");
        });

        let mut client = std::net::TcpStream::connect(addr).expect("connect to listener");
        let mut response = String::new();
        client
            .read_to_string(&mut response)
            .expect("read server response");
        handle.join().expect("join writer");

        assert!(response.starts_with("HTTP/1.1 201 Created\r\n"));
        assert!(response.contains("Content-Length: 2\r\n"));
        assert!(response.ends_with("ok"));
    }

    #[test]
    fn oauth_openai_endpoints_are_https_and_pinned_host() {
        assert!(OPENAI_CODEX_OAUTH_AUTHORIZE_URL.starts_with("https://auth.openai.com/"));
        assert!(OPENAI_CODEX_OAUTH_TOKEN_URL.starts_with("https://auth.openai.com/"));
    }

    #[test]
    fn exchange_token_with_client_request_failure_returns_error() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("create tokio runtime");
        let client = reqwest::Client::new();
        let listener = TcpListener::bind("127.0.0.1:0").expect("reserve local port");
        let addr = listener.local_addr().expect("reserved local addr");
        drop(listener);
        let url = format!("http://{addr}");

        let err = runtime
            .block_on(exchange_token_with_client(
                &client,
                &url,
                "code-request-fail",
                "verifier-request-fail",
            ))
            .expect_err("exchange token should fail request");

        assert!(err.starts_with("oauth token exchange request failed:"));
    }

    #[test]
    fn run_oauth_login_missing_config_returns_read_error() {
        with_temp_home("oauth_missing_config", |_| {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create tokio runtime");
            let (code, message) = runtime.block_on(run_oauth_login(|_| {}, false));
            assert_eq!(code, 2);
            assert!(message.contains("failed reading"));
            assert!(message.contains("config.toml"));
        });
    }

    #[test]
    fn run_oauth_login_missing_secrets_returns_read_error() {
        with_temp_home("oauth_missing_secrets", |home| {
            write_default_config(home);
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create tokio runtime");
            let (code, message) = runtime.block_on(run_oauth_login(|_| {}, false));
            assert_eq!(code, 2);
            assert!(message.contains("failed reading"));
            assert!(message.contains("secrets.toml"));
        });
    }

    #[test]
    fn run_oauth_login_empty_key_base64_returns_exact_error() {
        with_temp_home("oauth_empty_key", |home| {
            write_default_config(home);
            write_secrets_with_key(home, "");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create tokio runtime");
            let (code, message) = runtime.block_on(run_oauth_login(|_| {}, false));
            assert_eq!(code, 2);
            assert_eq!(
                message,
                "secrets.token_store.key_base64 is empty; rerun onboard or regenerate secrets"
            );
        });
    }

    #[test]
    fn run_oauth_login_bind_failure_without_manual_input_returns_listener_error() {
        with_temp_home("oauth_bind_failure", |home| {
            write_default_config(home);
            write_secrets_with_key(home, &URL_SAFE_NO_PAD.encode([11u8; 32]));
            let occupied = TcpListener::bind("127.0.0.1:1455").expect("occupy oauth callback port");
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("create tokio runtime");
            let (code, message) = runtime.block_on(run_oauth_login(|_| {}, false));
            drop(occupied);
            assert_eq!(code, 2);
            assert!(
                message.starts_with("failed to listen on 127.0.0.1:1455:"),
                "unexpected message: {message}"
            );
        });
    }

    #[test]
    fn build_stored_token_rejects_missing_or_blank_access_token() {
        let config = test_config("/tmp/oauth.token.enc");
        let now = now_epoch_secs();

        let missing = build_stored_token(
            &config,
            TokenResponse {
                access_token: None,
                refresh_token: Some("refresh".to_string()),
                expires_in: Some(1),
            },
            now,
        )
        .expect_err("missing access token should fail");
        assert_eq!(missing, "oauth token response missing access_token");

        let blank = build_stored_token(
            &config,
            TokenResponse {
                access_token: Some("   ".to_string()),
                refresh_token: None,
                expires_in: None,
            },
            now,
        )
        .expect_err("blank access token should fail");
        assert_eq!(blank, "oauth token response missing access_token");
    }

    #[test]
    fn build_stored_token_maps_fields_and_expiry() {
        let config = test_config("/tmp/oauth.token.enc");
        let now = now_epoch_secs();
        let stored = build_stored_token(
            &config,
            TokenResponse {
                access_token: Some("access-1".to_string()),
                refresh_token: Some("refresh-1".to_string()),
                expires_in: Some(3600),
            },
            now,
        )
        .expect("build stored token");

        assert_eq!(stored.version, 1);
        assert_eq!(stored.provider, "openai");
        assert_eq!(stored.access_token, "access-1");
        assert_eq!(stored.refresh_token, Some("refresh-1".to_string()));
        assert_eq!(stored.obtained_at_epoch_secs, now);
        assert_eq!(stored.expires_at_epoch_secs, Some(now.saturating_add(3600)));
    }

    #[test]
    fn resolve_oauth_code_happy_path_uses_callback_code() {
        let mut logs = Vec::new();
        let code = resolve_oauth_code(
            "state-ok",
            true,
            &mut |line| logs.push(line),
            || Ok(Some("code-from-callback".to_string())),
            || Ok("manual-unused".to_string()),
        )
        .expect("resolve oauth code");

        assert_eq!(code, "code-from-callback");
        assert!(logs.is_empty());
    }

    #[test]
    fn resolve_oauth_code_callback_error_without_manual_input_returns_error() {
        let mut logs = Vec::new();
        let err = resolve_oauth_code(
            "state-a",
            false,
            &mut |line| logs.push(line),
            || Err("callback failed".to_string()),
            || Ok("manual".to_string()),
        )
        .expect_err("should fail without manual input");

        assert_eq!(err, "callback failed");
        assert!(logs.is_empty());
    }

    #[test]
    fn resolve_oauth_code_manual_fallback_and_state_validation_paths() {
        let mut logs = Vec::new();
        let code = resolve_oauth_code(
            "state-b",
            true,
            &mut |line| logs.push(line),
            || Ok(None),
            || Ok("?code=manual-code&state=state-b".to_string()),
        )
        .expect("manual fallback success");
        assert_eq!(code, "manual-code");
        assert_eq!(logs.len(), 1);

        let mismatch = resolve_oauth_code(
            "state-c",
            true,
            &mut |_| {},
            || Ok(None),
            || Ok("?code=manual-code&state=other".to_string()),
        )
        .expect_err("state mismatch should fail");
        assert_eq!(mismatch, "oauth state mismatch; run login again");

        let parse_fail = resolve_oauth_code(
            "state-d",
            true,
            &mut |_| {},
            || Ok(None),
            || Ok("   ".to_string()),
        )
        .expect_err("missing code should fail");
        assert_eq!(parse_fail, "failed to parse authorization code from input");
    }

    #[test]
    fn resolve_oauth_code_empty_without_manual_input_returns_callback_missing_error() {
        let err = resolve_oauth_code(
            "state-e",
            false,
            &mut |_| {},
            || Ok(None),
            || Ok("manual".to_string()),
        )
        .expect_err("empty callback should fail");
        assert_eq!(err, "oauth callback not received; run login again");
    }

    #[test]
    fn resolve_oauth_access_token_branches() {
        let dir = unique_temp_dir("oauth_resolve");
        let token_path = dir.join("oauth.token.enc");
        let token_path_str = token_path.to_string_lossy().to_string();
        let config = test_config(&token_path_str);

        let key = URL_SAFE_NO_PAD.encode([8u8; 32]);

        let none =
            resolve_oauth_access_token(&config, &test_secrets(&key)).expect("missing token file");
        assert_eq!(none, None);

        fs::write(&token_path, "v1:abc").expect("write token file");
        let missing_key = resolve_oauth_access_token(&config, &test_secrets(""))
            .expect_err("missing key should fail");
        assert_eq!(
            missing_key,
            "secrets.token_store.key_base64 is required for oauth token decryption"
        );

        let expired = sample_token(Some(now_epoch_secs().saturating_sub(1)), "token");
        let encrypted_expired = encrypt_token(&expired, &key).expect("encrypt expired token");
        fs::write(&token_path, encrypted_expired).expect("write expired token");
        let expired_err =
            resolve_oauth_access_token(&config, &test_secrets(&key)).expect_err("expired token");
        assert_eq!(
            expired_err,
            "stored oauth token is expired; run oauth login again"
        );

        let empty = sample_token(Some(now_epoch_secs().saturating_add(3600)), "   ");
        let encrypted_empty = encrypt_token(&empty, &key).expect("encrypt empty token");
        fs::write(&token_path, encrypted_empty).expect("write empty token");
        let empty_err =
            resolve_oauth_access_token(&config, &test_secrets(&key)).expect_err("empty token");
        assert_eq!(
            empty_err,
            "stored oauth token is empty; run oauth login again"
        );

        let valid = sample_token(Some(now_epoch_secs().saturating_add(3600)), "valid-token");
        let encrypted_valid = encrypt_token(&valid, &key).expect("encrypt valid token");
        fs::write(&token_path, encrypted_valid).expect("write valid token");
        let found = resolve_oauth_access_token(&config, &test_secrets(&key)).expect("valid token");
        assert_eq!(found, Some("valid-token".to_string()));

        let _ = fs::remove_dir_all(&dir);
    }
}
