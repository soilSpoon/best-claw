use std::{
    sync::{Arc, Mutex, mpsc},
    thread,
};

use async_trait::async_trait;

use crate::{core::session::SessionStore, tui::run_gateway_tui};

use super::core::{self, GatewayCoreExecutor};

pub(super) fn map_tui_result_to_exit(tui_result: Result<(), String>) -> (i32, String) {
    match tui_result {
        Ok(()) => (0, "gateway stopped".to_string()),
        Err(err) => (2, err),
    }
}

struct InProcessGatewayExecutor {
    tui_log_tx: mpsc::Sender<String>,
    tui_control_rx: Mutex<Option<tokio::sync::mpsc::Receiver<String>>>,
}

impl InProcessGatewayExecutor {
    fn new(
        tui_log_tx: mpsc::Sender<String>,
        tui_control_rx: tokio::sync::mpsc::Receiver<String>,
    ) -> Self {
        Self {
            tui_log_tx,
            tui_control_rx: Mutex::new(Some(tui_control_rx)),
        }
    }
}

#[async_trait]
impl GatewayCoreExecutor for InProcessGatewayExecutor {
    fn spawn_log_writer(&self, log_rx: mpsc::Receiver<String>) -> thread::JoinHandle<()> {
        let tui_log_tx = self.tui_log_tx.clone();
        thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || {
                for line in log_rx {
                    if tui_log_tx.send(line).is_err() {
                        break;
                    }
                }
            })
            .expect("failed to spawn log writer thread")
    }

    fn spawn_stdin_reader(
        &self,
        control_tx: tokio::sync::mpsc::Sender<String>,
        shutdown_tx: tokio::sync::mpsc::Sender<()>,
    ) -> thread::JoinHandle<()> {
        let mut receiver = {
            let mut guard = self
                .tui_control_rx
                .lock()
                .expect("control rx mutex poisoned");
            guard.take()
        };

        thread::Builder::new()
            .stack_size(256 * 1024)
            .spawn(move || {
                let Some(mut command_rx) = receiver.take() else {
                    let _ = shutdown_tx.blocking_send(());
                    return;
                };

                while let Some(command) = command_rx.blocking_recv() {
                    if control_tx.blocking_send(command).is_err() {
                        break;
                    }
                }

                let _ = shutdown_tx.blocking_send(());
            })
            .expect("failed to spawn stdin reader thread")
    }

    async fn run_telegram_adapter(
        &self,
        adapter: super::telegram_adapter::TelegramGatewayAdapter,
        kernel_state: Arc<tokio::sync::Mutex<crate::kernel::conversation::ConversationKernel>>,
    ) {
        adapter.run(kernel_state).await;
    }
}

pub(super) async fn run_gateway(sessions: std::sync::Arc<dyn SessionStore>) -> (i32, String) {
    let (tui_log_tx, tui_log_rx) = mpsc::channel::<String>();
    let (tui_control_tx, tui_control_rx) = tokio::sync::mpsc::channel::<String>(64);

    let executor = InProcessGatewayExecutor::new(tui_log_tx, tui_control_rx);

    let tui_thread = thread::Builder::new()
        .stack_size(512 * 1024)
        .spawn(move || run_gateway_tui(tui_log_rx, tui_control_tx))
        .expect("failed to spawn gateway tui thread");

    let gateway_result = core::run_gateway_core_with_executor(&executor, sessions).await;

    let tui_result = match tui_thread.join() {
        Ok(result) => result,
        Err(_) => Err("gateway tui thread panicked".to_string()),
    };

    if gateway_result.0 != 0 {
        return gateway_result;
    }

    map_tui_result_to_exit(tui_result)
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn in_process_executor_spawn_log_writer_forwards_lines() {
        let (tui_log_tx, tui_log_rx) = mpsc::channel::<String>();
        let (_tui_control_tx, tui_control_rx) = tokio::sync::mpsc::channel::<String>(64);
        let executor = InProcessGatewayExecutor::new(tui_log_tx, tui_control_rx);

        let (log_tx, log_rx) = mpsc::channel::<String>();
        let handle = executor.spawn_log_writer(log_rx);

        log_tx.send("line-1".to_string()).expect("send line");
        drop(log_tx);

        handle.join().expect("join writer");
        let got = tui_log_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("recv line");
        assert_eq!(got, "line-1");
    }

    #[test]
    fn in_process_executor_spawn_log_writer_stops_when_tui_receiver_dropped() {
        let (tui_log_tx, tui_log_rx) = mpsc::channel::<String>();
        drop(tui_log_rx);
        let (_tui_control_tx, tui_control_rx) = tokio::sync::mpsc::channel::<String>(64);
        let executor = InProcessGatewayExecutor::new(tui_log_tx, tui_control_rx);

        let (log_tx, log_rx) = mpsc::channel::<String>();
        let handle = executor.spawn_log_writer(log_rx);

        log_tx.send("line-1".to_string()).expect("send line");
        drop(log_tx);
        handle.join().expect("join writer");
    }

    #[test]
    fn in_process_executor_spawn_stdin_reader_forwards_commands_and_shutdowns() {
        let (tui_log_tx, _tui_log_rx) = mpsc::channel::<String>();
        let (tui_control_tx, tui_control_rx) = tokio::sync::mpsc::channel::<String>(64);
        let executor = InProcessGatewayExecutor::new(tui_log_tx, tui_control_rx);

        let (control_tx, mut control_rx) = tokio::sync::mpsc::channel::<String>(64);
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);
        let handle = executor.spawn_stdin_reader(control_tx, shutdown_tx);

        tui_control_tx
            .blocking_send("pairing list".to_string())
            .expect("send command");
        drop(tui_control_tx);

        let forwarded = control_rx.blocking_recv().expect("forwarded command");
        assert_eq!(forwarded, "pairing list");
        assert!(shutdown_rx.blocking_recv().is_some());
        handle.join().expect("join reader");
    }

    #[test]
    fn in_process_executor_spawn_stdin_reader_without_receiver_signals_shutdown() {
        let (tui_log_tx, _tui_log_rx) = mpsc::channel::<String>();
        let (_tui_control_tx, tui_control_rx) = tokio::sync::mpsc::channel::<String>(64);
        let executor = InProcessGatewayExecutor::new(tui_log_tx, tui_control_rx);

        {
            let mut guard = executor
                .tui_control_rx
                .lock()
                .expect("control rx mutex poisoned");
            let _ = guard.take();
        }

        let (control_tx, _control_rx) = tokio::sync::mpsc::channel::<String>(64);
        let (shutdown_tx, mut shutdown_rx) = tokio::sync::mpsc::channel::<()>(1);
        let handle = executor.spawn_stdin_reader(control_tx, shutdown_tx);

        assert!(shutdown_rx.blocking_recv().is_some());
        handle.join().expect("join reader");
    }
}
