mod bootstrap;
mod core;
mod deps;
mod formatting;
mod harness;
mod process_bridge;
mod runtime;
mod state;
mod telegram_adapter;

use std::sync::Arc;

use crate::core::session::SessionStore;

pub(super) async fn run_gateway(sessions: Arc<dyn SessionStore>) -> (i32, String) {
    process_bridge::run_gateway(sessions).await
}

pub(super) async fn run_gateway_core(sessions: Arc<dyn SessionStore>) -> (i32, String) {
    core::run_gateway_core(sessions).await
}

#[cfg(test)]
mod tests;
