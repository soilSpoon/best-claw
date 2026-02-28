mod bootstrap;
mod core;
mod deps;
mod formatting;
mod harness;
mod process_bridge;
mod runtime;
mod state;
mod telegram_adapter;

pub(super) async fn run_gateway() -> (i32, String) {
    process_bridge::run_gateway().await
}

pub(super) async fn run_gateway_core() -> (i32, String) {
    core::run_gateway_core().await
}

#[cfg(test)]
mod tests;
