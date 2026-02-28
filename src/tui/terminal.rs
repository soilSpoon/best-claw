use std::{io, time::Duration};

use crossterm::{
    event, execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};

pub type TuiTerminal = Terminal<CrosstermBackend<io::Stdout>>;

fn init_input_probe_timeout() -> Duration {
    Duration::from_millis(0)
}

fn format_init_input_error(err: String) -> String {
    format!("gateway tui failed to initialize input: {err} (stdin may not be a tty)")
}

fn record_teardown_error(target: &mut Option<String>, result: Result<(), String>) {
    if let Err(err) = result {
        *target = Some(err);
    }
}

fn finalize_teardown_result(teardown_error: Option<String>) -> Result<(), String> {
    match teardown_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

trait TerminalInitOps {
    type Terminal;

    fn enable_raw_mode(&mut self) -> Result<(), String>;
    fn enter_alternate_screen(&mut self) -> Result<(), String>;
    fn poll_input(&mut self, timeout: Duration) -> Result<(), String>;
    fn disable_raw_mode_for_cleanup(&mut self) -> Result<(), String>;
    fn leave_alternate_screen_for_cleanup(&mut self) -> Result<(), String>;
    fn build_terminal(&mut self) -> Result<Self::Terminal, String>;
}

struct RealInitOps {
    stdout: Option<io::Stdout>,
}

impl RealInitOps {
    fn new() -> Self {
        Self {
            stdout: Some(io::stdout()),
        }
    }

    fn stdout_mut(&mut self) -> Result<&mut io::Stdout, String> {
        self.stdout
            .as_mut()
            .ok_or_else(|| "stdout unavailable".to_string())
    }
}

impl TerminalInitOps for RealInitOps {
    type Terminal = TuiTerminal;

    fn enable_raw_mode(&mut self) -> Result<(), String> {
        enable_raw_mode().map_err(|err| format!("failed to enable raw mode: {err}"))
    }

    fn enter_alternate_screen(&mut self) -> Result<(), String> {
        let stdout = self.stdout_mut()?;
        execute!(stdout, EnterAlternateScreen)
            .map_err(|err| format!("failed to enter alternate screen: {err}"))
    }

    fn poll_input(&mut self, timeout: Duration) -> Result<(), String> {
        event::poll(timeout)
            .map(|_| ())
            .map_err(|err| err.to_string())
    }

    fn disable_raw_mode_for_cleanup(&mut self) -> Result<(), String> {
        disable_raw_mode().map_err(|err| err.to_string())
    }

    fn leave_alternate_screen_for_cleanup(&mut self) -> Result<(), String> {
        let stdout = self.stdout_mut()?;
        execute!(stdout, LeaveAlternateScreen).map_err(|err| err.to_string())
    }

    fn build_terminal(&mut self) -> Result<Self::Terminal, String> {
        let stdout = self
            .stdout
            .take()
            .ok_or_else(|| "failed to init tui: stdout unavailable".to_string())?;
        let backend = CrosstermBackend::new(stdout);
        Terminal::new(backend).map_err(|err| format!("failed to init tui: {err}"))
    }
}

fn init_terminal_with_ops<O: TerminalInitOps>(ops: &mut O) -> Result<O::Terminal, String> {
    ops.enable_raw_mode()?;
    ops.enter_alternate_screen()?;

    if let Err(err) = ops.poll_input(init_input_probe_timeout()) {
        let _ = ops.disable_raw_mode_for_cleanup();
        let _ = ops.leave_alternate_screen_for_cleanup();
        return Err(format_init_input_error(err));
    }

    ops.build_terminal()
}

pub fn init_terminal() -> Result<TuiTerminal, String> {
    let mut ops = RealInitOps::new();
    init_terminal_with_ops(&mut ops)
}

trait TerminalRestoreOps {
    fn disable_raw_mode(&mut self) -> Result<(), String>;
    fn leave_alternate_screen(&mut self) -> Result<(), String>;
    fn show_cursor(&mut self) -> Result<(), String>;
}

struct RealRestoreOps<'a> {
    terminal: &'a mut TuiTerminal,
}

impl TerminalRestoreOps for RealRestoreOps<'_> {
    fn disable_raw_mode(&mut self) -> Result<(), String> {
        disable_raw_mode().map_err(|err| format!("failed to disable raw mode: {err}"))
    }

    fn leave_alternate_screen(&mut self) -> Result<(), String> {
        execute!(self.terminal.backend_mut(), LeaveAlternateScreen)
            .map_err(|err| format!("failed to leave alternate screen: {err}"))
    }

    fn show_cursor(&mut self) -> Result<(), String> {
        self.terminal
            .show_cursor()
            .map_err(|err| format!("failed to show cursor: {err}"))
    }
}

fn restore_terminal_with_ops<O: TerminalRestoreOps>(ops: &mut O) -> Result<(), String> {
    let mut teardown_error = None;
    record_teardown_error(&mut teardown_error, ops.disable_raw_mode());
    record_teardown_error(&mut teardown_error, ops.leave_alternate_screen());
    record_teardown_error(&mut teardown_error, ops.show_cursor());
    finalize_teardown_result(teardown_error)
}

pub fn restore_terminal(terminal: &mut TuiTerminal) -> Result<(), String> {
    let mut ops = RealRestoreOps { terminal };
    restore_terminal_with_ops(&mut ops)
}

#[cfg(test)]
mod tests {
    use std::{
        cell::Cell,
        io,
        sync::{Mutex, OnceLock},
        time::Duration,
    };

    use ratatui::{Terminal, backend::CrosstermBackend};

    use super::{
        RealInitOps, RealRestoreOps, TerminalInitOps, TerminalRestoreOps, finalize_teardown_result,
        format_init_input_error, init_input_probe_timeout, init_terminal, init_terminal_with_ops,
        record_teardown_error, restore_terminal, restore_terminal_with_ops,
    };

    static TERMINAL_IO_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

    struct FakeInitOps {
        enable_result: Result<(), String>,
        enter_result: Result<(), String>,
        poll_result: Result<(), String>,
        disable_cleanup_result: Result<(), String>,
        leave_cleanup_result: Result<(), String>,
        build_result: Result<u8, String>,
        poll_timeout: Option<Duration>,
        disable_cleanup_calls: usize,
        leave_cleanup_calls: usize,
    }

    impl FakeInitOps {
        fn success() -> Self {
            Self {
                enable_result: Ok(()),
                enter_result: Ok(()),
                poll_result: Ok(()),
                disable_cleanup_result: Ok(()),
                leave_cleanup_result: Ok(()),
                build_result: Ok(8),
                poll_timeout: None,
                disable_cleanup_calls: 0,
                leave_cleanup_calls: 0,
            }
        }
    }

    impl TerminalInitOps for FakeInitOps {
        type Terminal = u8;

        fn enable_raw_mode(&mut self) -> Result<(), String> {
            self.enable_result.clone()
        }

        fn enter_alternate_screen(&mut self) -> Result<(), String> {
            self.enter_result.clone()
        }

        fn poll_input(&mut self, timeout: Duration) -> Result<(), String> {
            self.poll_timeout = Some(timeout);
            self.poll_result.clone()
        }

        fn disable_raw_mode_for_cleanup(&mut self) -> Result<(), String> {
            self.disable_cleanup_calls += 1;
            self.disable_cleanup_result.clone()
        }

        fn leave_alternate_screen_for_cleanup(&mut self) -> Result<(), String> {
            self.leave_cleanup_calls += 1;
            self.leave_cleanup_result.clone()
        }

        fn build_terminal(&mut self) -> Result<Self::Terminal, String> {
            self.build_result.clone()
        }
    }

    struct FakeRestoreOps {
        disable_result: Result<(), String>,
        leave_result: Result<(), String>,
        show_result: Result<(), String>,
        leave_calls: Cell<usize>,
        show_calls: Cell<usize>,
    }

    impl TerminalRestoreOps for FakeRestoreOps {
        fn disable_raw_mode(&mut self) -> Result<(), String> {
            self.disable_result.clone()
        }

        fn leave_alternate_screen(&mut self) -> Result<(), String> {
            self.leave_calls.set(self.leave_calls.get() + 1);
            self.leave_result.clone()
        }

        fn show_cursor(&mut self) -> Result<(), String> {
            self.show_calls.set(self.show_calls.get() + 1);
            self.show_result.clone()
        }
    }

    #[test]
    fn init_input_probe_timeout_is_zero_millis() {
        assert_eq!(init_input_probe_timeout(), Duration::from_millis(0));
    }

    #[test]
    fn format_init_input_error_includes_tty_hint() {
        assert_eq!(
            format_init_input_error("poll failed".to_string()),
            "gateway tui failed to initialize input: poll failed (stdin may not be a tty)"
                .to_string()
        );
    }

    #[test]
    fn record_teardown_error_keeps_last_error() {
        let mut error = None;
        record_teardown_error(&mut error, Err("first".to_string()));
        record_teardown_error(&mut error, Ok(()));
        record_teardown_error(&mut error, Err("second".to_string()));
        assert_eq!(error, Some("second".to_string()));
    }

    #[test]
    fn finalize_teardown_result_maps_option_to_result() {
        assert_eq!(finalize_teardown_result(None), Ok(()));
        assert_eq!(
            finalize_teardown_result(Some("teardown".to_string())),
            Err("teardown".to_string())
        );
    }

    #[test]
    fn init_terminal_returns_error_when_enable_raw_mode_fails() {
        let mut ops = FakeInitOps {
            enable_result: Err("failed to enable raw mode: raw".to_string()),
            ..FakeInitOps::success()
        };

        let result = init_terminal_with_ops(&mut ops);

        assert_eq!(result, Err("failed to enable raw mode: raw".to_string()));
    }

    #[test]
    fn init_terminal_returns_error_when_enter_alternate_screen_fails() {
        let mut ops = FakeInitOps {
            enter_result: Err("failed to enter alternate screen: alt".to_string()),
            ..FakeInitOps::success()
        };

        let result = init_terminal_with_ops(&mut ops);

        assert_eq!(
            result,
            Err("failed to enter alternate screen: alt".to_string())
        );
    }

    #[test]
    fn init_terminal_poll_failure_attempts_cleanup_and_returns_error() {
        let mut ops = FakeInitOps {
            poll_result: Err("poll failed".to_string()),
            disable_cleanup_result: Err("disable cleanup failed".to_string()),
            leave_cleanup_result: Err("leave cleanup failed".to_string()),
            ..FakeInitOps::success()
        };

        let result = init_terminal_with_ops(&mut ops);

        assert_eq!(ops.disable_cleanup_calls, 1);
        assert_eq!(ops.leave_cleanup_calls, 1);
        assert_eq!(
            result,
            Err(
                "gateway tui failed to initialize input: poll failed (stdin may not be a tty)"
                    .to_string()
            )
        );
    }

    #[test]
    fn init_terminal_returns_error_when_terminal_init_fails() {
        let mut ops = FakeInitOps {
            build_result: Err("failed to init tui: term".to_string()),
            ..FakeInitOps::success()
        };

        let result = init_terminal_with_ops(&mut ops);

        assert_eq!(result, Err("failed to init tui: term".to_string()));
    }

    #[test]
    fn init_terminal_success_path_builds_terminal() {
        let mut ops = FakeInitOps::success();
        let result = init_terminal_with_ops(&mut ops);

        assert_eq!(result, Ok(8));
        assert_eq!(ops.poll_timeout, Some(Duration::from_millis(0)));
    }

    #[test]
    fn restore_terminal_returns_last_failure() {
        let mut ops = FakeRestoreOps {
            disable_result: Err("failed to disable raw mode: raw".to_string()),
            leave_result: Err("failed to leave alternate screen: alt".to_string()),
            show_result: Err("failed to show cursor: cursor".to_string()),
            leave_calls: Cell::new(0),
            show_calls: Cell::new(0),
        };

        let result = restore_terminal_with_ops(&mut ops);

        assert_eq!(result, Err("failed to show cursor: cursor".to_string()));
    }

    #[test]
    fn restore_terminal_returns_success_when_all_steps_succeed() {
        let mut ops = FakeRestoreOps {
            disable_result: Ok(()),
            leave_result: Ok(()),
            show_result: Ok(()),
            leave_calls: Cell::new(0),
            show_calls: Cell::new(0),
        };

        let result = restore_terminal_with_ops(&mut ops);

        assert_eq!(result, Ok(()));
    }

    #[test]
    fn restore_terminal_disable_failure_still_runs_remaining_steps() {
        let mut ops = FakeRestoreOps {
            disable_result: Err("failed to disable raw mode: raw".to_string()),
            leave_result: Ok(()),
            show_result: Ok(()),
            leave_calls: Cell::new(0),
            show_calls: Cell::new(0),
        };

        let result = restore_terminal_with_ops(&mut ops);

        assert_eq!(result, Err("failed to disable raw mode: raw".to_string()));
        assert_eq!(ops.leave_calls.get(), 1);
        assert_eq!(ops.show_calls.get(), 1);
    }

    #[test]
    fn restore_terminal_leave_failure_with_successful_show_returns_leave_error() {
        let mut ops = FakeRestoreOps {
            disable_result: Ok(()),
            leave_result: Err("failed to leave alternate screen: alt".to_string()),
            show_result: Ok(()),
            leave_calls: Cell::new(0),
            show_calls: Cell::new(0),
        };

        let result = restore_terminal_with_ops(&mut ops);

        assert_eq!(
            result,
            Err("failed to leave alternate screen: alt".to_string())
        );
        assert_eq!(ops.show_calls.get(), 1);
    }

    #[test]
    fn real_init_ops_new_has_stdout_available() {
        let ops = RealInitOps::new();
        assert!(ops.stdout.is_some());
    }

    #[test]
    fn real_init_ops_stdout_mut_returns_err_when_stdout_taken() {
        let mut ops = RealInitOps::new();
        let _ = ops.stdout.take();
        let result = ops.stdout_mut();
        assert_eq!(result.err(), Some("stdout unavailable".to_string()));
    }

    #[test]
    fn real_restore_ops_wraps_terminal_without_panicking() {
        let backend = CrosstermBackend::new(io::stdout());
        let mut terminal = Terminal::new(backend).expect("terminal");
        let _ops = RealRestoreOps {
            terminal: &mut terminal,
        };
    }

    #[test]
    fn init_terminal_callable_under_test_cfg() {
        let lock = TERMINAL_IO_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .expect("lock");
        let _ = init_terminal();
        drop(lock);
    }

    #[test]
    fn restore_terminal_callable_under_test_cfg() {
        let lock = TERMINAL_IO_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .expect("lock");
        let backend = CrosstermBackend::new(io::stdout());
        let mut terminal = Terminal::new(backend).expect("terminal");
        let _ = restore_terminal(&mut terminal);
        drop(lock);
    }

    #[test]
    fn real_init_ops_methods_are_callable() {
        let lock = TERMINAL_IO_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .expect("lock");
        let mut ops = RealInitOps::new();
        let _ = TerminalInitOps::enable_raw_mode(&mut ops);
        let _ = TerminalInitOps::enter_alternate_screen(&mut ops);
        let _ = TerminalInitOps::poll_input(&mut ops, Duration::from_millis(0));
        let _ = TerminalInitOps::leave_alternate_screen_for_cleanup(&mut ops);
        let _ = TerminalInitOps::disable_raw_mode_for_cleanup(&mut ops);
        drop(lock);
    }

    #[test]
    fn real_init_ops_build_terminal_error_path_when_stdout_absent() {
        let mut ops = RealInitOps { stdout: None };
        let result = TerminalInitOps::build_terminal(&mut ops);
        assert_eq!(
            result.err(),
            Some("failed to init tui: stdout unavailable".to_string())
        );
    }

    #[test]
    fn real_restore_ops_methods_are_callable() {
        let lock = TERMINAL_IO_LOCK
            .get_or_init(|| Mutex::new(()))
            .lock()
            .expect("lock");
        let backend = CrosstermBackend::new(io::stdout());
        let mut terminal = Terminal::new(backend).expect("terminal");
        let mut ops = RealRestoreOps {
            terminal: &mut terminal,
        };
        let _ = TerminalRestoreOps::disable_raw_mode(&mut ops);
        let _ = TerminalRestoreOps::leave_alternate_screen(&mut ops);
        let _ = TerminalRestoreOps::show_cursor(&mut ops);
        drop(lock);
    }
}
