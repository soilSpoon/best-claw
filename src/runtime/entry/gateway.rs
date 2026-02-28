use std::sync::Arc;

use crate::{core::session::SessionStore, runtime::gateway};

pub async fn run_gateway_command(sessions: Arc<dyn SessionStore>) -> (i32, String) {
    gateway::run_gateway(sessions).await
}

pub async fn run_gateway_core_command(sessions: Arc<dyn SessionStore>) -> (i32, String) {
    gateway::run_gateway_core(sessions).await
}
