use std::{sync::Arc, sync::mpsc, thread};

use crate::kernel::conversation::{ConversationKernel, GatewayControlPort};

use super::{
    formatting::format_gateway_started_log,
    harness::{DefaultGatewayControlHandler, GatewayCoreExecutor, run_control_loop},
    runtime::{GatewayExit, RuntimeComponents},
};

pub(super) fn join_runtime_thread(handle: thread::JoinHandle<()>) -> bool {
    match handle.join() {
        Ok(()) => true,
        Err(_) => false,
    }
}

pub(super) async fn await_control_task(handle: tokio::task::JoinHandle<()>) -> bool {
    match handle.await {
        Ok(()) => true,
        Err(_) => false,
    }
}

pub(super) struct RuntimeState {
    pub log_tx: mpsc::Sender<String>,
    pub log_writer: thread::JoinHandle<()>,
    pub stdin_reader: thread::JoinHandle<()>,
    pub control_rx: tokio::sync::mpsc::Receiver<String>,
    pub shutdown_rx: tokio::sync::mpsc::Receiver<()>,
    pub runtime: crate::runtime::gateway_context::GatewayRuntimeContext,
    pub kernel_state: Arc<tokio::sync::Mutex<ConversationKernel>>,
    pub bot: teloxide::Bot,
    pub provider_name: String,
    pub model: String,
    pub channel_name: String,
}

impl From<RuntimeComponents> for RuntimeState {
    fn from(components: RuntimeComponents) -> Self {
        Self {
            log_tx: components.log_tx,
            log_writer: components.log_writer,
            stdin_reader: components.stdin_reader,
            control_rx: components.control_rx,
            shutdown_rx: components.shutdown_rx,
            runtime: components.runtime,
            kernel_state: components.kernel_state,
            bot: components.bot,
            provider_name: components.provider_name,
            model: components.model,
            channel_name: components.channel_name,
        }
    }
}

impl RuntimeState {
    pub(super) async fn run(self, executor: &dyn GatewayCoreExecutor) -> GatewayExit {
        let RuntimeState {
            log_tx,
            log_writer,
            stdin_reader,
            control_rx,
            shutdown_rx,
            runtime,
            kernel_state,
            bot,
            provider_name,
            model,
            channel_name,
        } = self;

        let _ = log_tx.send(format_gateway_started_log(
            &provider_name,
            &model,
            &channel_name,
        ));

        let control_handler: Arc<dyn GatewayControlPort> =
            Arc::new(DefaultGatewayControlHandler::new(runtime));
        let control_task = tokio::spawn(run_control_loop(
            control_rx,
            Arc::clone(&control_handler),
            log_tx.clone(),
        ));
        let adapter =
            super::telegram_adapter::TelegramGatewayAdapter::new(bot, log_tx.clone(), shutdown_rx);
        executor.run_telegram_adapter(adapter, kernel_state).await;
        control_task.abort();
        let _ = await_control_task(control_task).await;

        drop(log_tx);
        let _ = join_runtime_thread(stdin_reader);
        let _ = join_runtime_thread(log_writer);

        (0, "gateway stopped".to_string())
    }
}
