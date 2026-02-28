use crate::runtime::onboard;

pub async fn run_onboard_command() -> (i32, String) {
    onboard::run_onboard().await
}
