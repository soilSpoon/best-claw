use crate::runtime::oauth;

pub async fn run_auth_login_command() -> (i32, String) {
    oauth::run_auth_login().await
}
