#[cfg(test)]
use async_trait::async_trait;
#[cfg(test)]
use std::{
    io::{self, BufRead},
    sync::{Arc, mpsc},
    thread,
};

#[cfg(test)]
pub(super) use super::runtime::{
    FilePairingControl, SharedModelConfig, read_gateway_startup_files,
};
#[cfg(test)]
pub(super) use super::state::{await_control_task, join_runtime_thread};

#[cfg(test)]
pub(super) use super::harness::{
    DefaultGatewayControlHandler, GatewayAdapterRunner, handle_control_command_core,
    log_writer_loop, read_control_commands, run_control_loop, stdin_reader_loop,
};
pub(super) use super::harness::{DefaultGatewayCoreExecutor, GatewayCoreExecutor};

#[cfg(test)]
pub(super) fn now_epoch_secs() -> i64 {
    crate::kernel::conversation::now_epoch_secs()
}

#[cfg(test)]
pub(super) fn read_profile_markdown(path: &std::path::Path) -> Result<String, String> {
    super::bootstrap::read_profile_markdown(path)
}

#[cfg(test)]
pub(super) fn load_profile_system_prompt(path: &std::path::Path) -> Result<String, String> {
    super::bootstrap::load_profile_system_prompt(path)
}

#[cfg(test)]
pub(super) fn validate_telegram_bot_token(token: &str) -> Result<(), String> {
    super::bootstrap::validate_telegram_bot_token(token)
}

pub(super) async fn run_gateway_core(
    sessions: std::sync::Arc<dyn crate::core::session::SessionStore>,
) -> super::runtime::GatewayExit {
    run_gateway_core_with_executor(&DefaultGatewayCoreExecutor::default(), sessions).await
}

pub(super) async fn run_gateway_core_with_executor(
    executor: &dyn GatewayCoreExecutor,
    sessions: std::sync::Arc<dyn crate::core::session::SessionStore>,
) -> super::runtime::GatewayExit {
    super::harness::run_gateway_harness(executor, sessions).await
}

#[cfg(test)]
mod tests;
