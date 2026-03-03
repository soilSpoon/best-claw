use std::{
    io::{self, BufRead, Write},
    sync::{Arc, mpsc},
    thread,
};

use async_trait::async_trait;

use crate::{
    core::{gateway_control::parse_gateway_control_command, session::SessionStore},
    gateway::formatting::format_unknown_control_command,
    kernel::conversation::{
        ConversationKernel, GatewayControlPort, pre_turn_pipeline::run_runtime_control_command,
    },
};

use super::{
    runtime::{GatewayExit, RuntimeBuilder},
    state::RuntimeState,
    telegram_adapter::TelegramGatewayAdapter,
};

pub(super) struct DefaultGatewayControlHandler {
    runtime: crate::runtime::gateway_context::GatewayRuntimeContext,
}

impl DefaultGatewayControlHandler {
    pub(super) fn new(runtime: crate::runtime::gateway_context::GatewayRuntimeContext) -> Self {
        Self { runtime }
    }
}

pub(super) async fn handle_control_command_core(
    runtime: &crate::runtime::gateway_context::GatewayRuntimeContext,
    command_text: &str,
) -> Vec<String> {
    match parse_gateway_control_command(command_text) {
        Some(command) => {
            run_runtime_control_command(
                runtime.model_config.as_ref(),
                runtime.pairing_control.as_ref(),
                command,
            )
            .await
            .logs
        }
        None => vec![format_unknown_control_command(command_text)],
    }
}

#[async_trait]
impl GatewayControlPort for DefaultGatewayControlHandler {
    async fn handle_control_command(&self, command: &str) -> Vec<String> {
        handle_control_command_core(&self.runtime, command).await
    }
}

pub(super) fn read_control_commands<R: BufRead>(
    reader: R,
    mut on_command: impl FnMut(String) -> bool,
) -> bool {
    for line in reader.lines() {
        match line {
            Ok(command) => {
                if !on_command(command) {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
    true
}

pub(super) fn log_writer_loop<W: Write>(log_rx: mpsc::Receiver<String>, mut out: W) {
    for line in log_rx {
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

pub(super) fn stdin_reader_loop<R: BufRead>(
    reader: R,
    control_tx: tokio::sync::mpsc::Sender<String>,
    shutdown_tx: tokio::sync::mpsc::Sender<()>,
) {
    let _ = read_control_commands(reader, |command| control_tx.blocking_send(command).is_ok());
    let _ = shutdown_tx.blocking_send(());
}

#[async_trait]
pub(super) trait GatewayAdapterRunner: Send + Sync {
    async fn run(
        &self,
        adapter: TelegramGatewayAdapter,
        kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    );
}

pub(super) struct RealGatewayAdapterRunner;

#[async_trait]
impl GatewayAdapterRunner for RealGatewayAdapterRunner {
    async fn run(
        &self,
        adapter: TelegramGatewayAdapter,
        kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    ) {
        adapter.run(kernel_state).await;
    }
}

#[async_trait]
pub(super) trait GatewayCoreExecutor: Send + Sync {
    fn spawn_log_writer(&self, log_rx: mpsc::Receiver<String>) -> thread::JoinHandle<()>;

    fn spawn_stdin_reader(
        &self,
        control_tx: tokio::sync::mpsc::Sender<String>,
        shutdown_tx: tokio::sync::mpsc::Sender<()>,
    ) -> thread::JoinHandle<()>;

    async fn run_telegram_adapter(
        &self,
        adapter: TelegramGatewayAdapter,
        kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    );
}

pub(super) struct DefaultGatewayCoreExecutor {
    adapter_runner: Arc<dyn GatewayAdapterRunner>,
}

impl DefaultGatewayCoreExecutor {
    pub(super) fn new(adapter_runner: Arc<dyn GatewayAdapterRunner>) -> Self {
        Self { adapter_runner }
    }
}

impl Default for DefaultGatewayCoreExecutor {
    fn default() -> Self {
        Self::new(Arc::new(RealGatewayAdapterRunner))
    }
}

#[async_trait]
impl GatewayCoreExecutor for DefaultGatewayCoreExecutor {
    fn spawn_log_writer(&self, log_rx: mpsc::Receiver<String>) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let stdout = io::stdout();
            let mut handle = stdout.lock();
            log_writer_loop(log_rx, &mut handle);
        })
    }

    fn spawn_stdin_reader(
        &self,
        control_tx: tokio::sync::mpsc::Sender<String>,
        shutdown_tx: tokio::sync::mpsc::Sender<()>,
    ) -> thread::JoinHandle<()> {
        thread::spawn(move || {
            let stdin = io::stdin();
            stdin_reader_loop(stdin.lock(), control_tx, shutdown_tx);
        })
    }

    async fn run_telegram_adapter(
        &self,
        adapter: TelegramGatewayAdapter,
        kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    ) {
        self.adapter_runner.run(adapter, kernel_state).await;
    }
}

pub(super) async fn run_control_loop(
    mut control_rx: tokio::sync::mpsc::Receiver<String>,
    control_handler: Arc<dyn GatewayControlPort>,
    log_tx: mpsc::Sender<String>,
) {
    while let Some(command) = control_rx.recv().await {
        let logs = control_handler.handle_control_command(&command).await;
        for line in logs {
            let _ = log_tx.send(line);
        }
    }
}

pub(super) async fn run_gateway_harness(
    executor: &dyn GatewayCoreExecutor,
    sessions: std::sync::Arc<dyn SessionStore>,
) -> GatewayExit {
    let components = match RuntimeBuilder::new(executor).build(sessions) {
        Ok(state) => state,
        Err(exit) => return exit,
    };
    RuntimeState::from(components).run(executor).await
}
