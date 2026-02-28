use std::{io, time::Duration};

use crossterm::{
    event, execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{Terminal, backend::CrosstermBackend};

pub type TuiTerminal = Terminal<CrosstermBackend<io::Stdout>>;

fn init_terminal_impl<W, T, EnableRawModeFn, EnterAlternateScreenFn, PollFn, DisableRawModeFn, LeaveAlternateScreenFn, BuildTerminalFn>(
    mut writer: W,
    mut enable_raw_mode_fn: EnableRawModeFn,
    mut enter_alternate_screen_fn: EnterAlternateScreenFn,
    mut poll_fn: PollFn,
    mut disable_raw_mode_fn: DisableRawModeFn,
    mut leave_alternate_screen_fn: LeaveAlternateScreenFn,
    build_terminal_fn: BuildTerminalFn,
) -> Result<T, String>
where
    EnableRawModeFn: FnMut() -> Result<(), String>,
    EnterAlternateScreenFn: FnMut(&mut W) -> Result<(), String>,
    PollFn: FnMut(Duration) -> Result<(), String>,
    DisableRawModeFn: FnMut() -> Result<(), String>,
    LeaveAlternateScreenFn: FnMut(&mut W) -> Result<(), String>,
    BuildTerminalFn: FnOnce(W) -> Result<T, String>,
{
    enable_raw_mode_fn()?;
    enter_alternate_screen_fn(&mut writer)?;

    if let Err(err) = poll_fn(Duration::from_millis(0)) {
        let _ = disable_raw_mode_fn();
        let _ = leave_alternate_screen_fn(&mut writer);
        return Err(format!(
            "gateway tui failed to initialize input: {err} (stdin may not be a tty)"
        ));
    }

    build_terminal_fn(writer)
}

pub fn init_terminal() -> Result<TuiTerminal, String> {
    init_terminal_impl(
        io::stdout(),
        || enable_raw_mode().map_err(|err| format!("failed to enable raw mode: {err}")),
        |stdout| {
            execute!(stdout, EnterAlternateScreen)
                .map_err(|err| format!("failed to enter alternate screen: {err}"))
        },
        |timeout| event::poll(timeout).map(|_| ()).map_err(|err| err.to_string()),
        || disable_raw_mode().map_err(|err| err.to_string()),
        |stdout| execute!(stdout, LeaveAlternateScreen).map_err(|err| err.to_string()),
        |stdout| {
            let backend = CrosstermBackend::new(stdout);
            Terminal::new(backend).map_err(|err| format!("failed to init tui: {err}"))
        },
    )
}

fn restore_terminal_impl<S, DisableRawModeFn, LeaveAlternateScreenFn, ShowCursorFn>(
    state: &mut S,
    mut disable_raw_mode_fn: DisableRawModeFn,
    mut leave_alternate_screen_fn: LeaveAlternateScreenFn,
    mut show_cursor_fn: ShowCursorFn,
) -> Result<(), String>
where
    DisableRawModeFn: FnMut() -> Result<(), String>,
    LeaveAlternateScreenFn: FnMut(&mut S) -> Result<(), String>,
    ShowCursorFn: FnMut(&mut S) -> Result<(), String>,
{
    let mut teardown_error: Option<String> = None;

    if let Err(err) = disable_raw_mode_fn() {
        teardown_error = Some(err);
    }
    if let Err(err) = leave_alternate_screen_fn(state) {
        teardown_error = Some(err);
    }
    if let Err(err) = show_cursor_fn(state) {
        teardown_error = Some(err);
    }

    match teardown_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

pub fn restore_terminal(terminal: &mut TuiTerminal) -> Result<(), String> {
    restore_terminal_impl(
        terminal,
        || disable_raw_mode().map_err(|err| format!("failed to disable raw mode: {err}")),
        |terminal| {
            execute!(terminal.backend_mut(), LeaveAlternateScreen)
                .map_err(|err| format!("failed to leave alternate screen: {err}"))
        },
        |terminal| {
            terminal
                .show_cursor()
                .map_err(|err| format!("failed to show cursor: {err}"))
        },
    )
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, time::Duration};

    use super::{init_terminal_impl, restore_terminal_impl};

    #[test]
    fn init_terminal_returns_error_when_enable_raw_mode_fails() {
        let result = init_terminal_impl(
            (),
            || Err("failed to enable raw mode: raw".to_string()),
            |_| Ok(()),
            |_| Ok(()),
            || Ok(()),
            |_| Ok(()),
            |_| Ok::<(), String>(()),
        );

        assert_eq!(result, Err("failed to enable raw mode: raw".to_string()));
    }

    #[test]
    fn init_terminal_returns_error_when_enter_alternate_screen_fails() {
        let result = init_terminal_impl(
            (),
            || Ok(()),
            |_| Err("failed to enter alternate screen: alt".to_string()),
            |_| Ok(()),
            || Ok(()),
            |_| Ok(()),
            |_| Ok::<(), String>(()),
        );

        assert_eq!(
            result,
            Err("failed to enter alternate screen: alt".to_string())
        );
    }

    #[test]
    fn init_terminal_poll_failure_attempts_cleanup_and_returns_error() {
        let disable_raw_mode_calls = Cell::new(0usize);
        let leave_alternate_screen_calls = Cell::new(0usize);

        let result = init_terminal_impl(
            (),
            || Ok(()),
            |_| Ok(()),
            |_| Err("poll failed".to_string()),
            || {
                disable_raw_mode_calls.set(disable_raw_mode_calls.get() + 1);
                Err("disable cleanup failed".to_string())
            },
            |_| {
                leave_alternate_screen_calls.set(leave_alternate_screen_calls.get() + 1);
                Err("leave cleanup failed".to_string())
            },
            |_| Ok::<(), String>(()),
        );

        assert_eq!(disable_raw_mode_calls.get(), 1);
        assert_eq!(leave_alternate_screen_calls.get(), 1);
        assert_eq!(
            result,
            Err("gateway tui failed to initialize input: poll failed (stdin may not be a tty)"
                .to_string())
        );
    }

    #[test]
    fn init_terminal_returns_error_when_terminal_init_fails() {
        let result: Result<(), String> = init_terminal_impl(
            (),
            || Ok(()),
            |_| Ok(()),
            |_| Ok(()),
            || Ok(()),
            |_| Ok(()),
            |_| Err("failed to init tui: term".to_string()),
        );

        assert_eq!(result, Err("failed to init tui: term".to_string()));
    }

    #[test]
    fn init_terminal_success_path_builds_terminal() {
        let poll_called = Cell::new(false);
        let result = init_terminal_impl(
            7u8,
            || Ok(()),
            |_| Ok(()),
            |timeout| {
                poll_called.set(timeout == Duration::from_millis(0));
                Ok(())
            },
            || Ok(()),
            |_| Ok(()),
            |writer| Ok::<u8, String>(writer + 1),
        );

        assert_eq!(result, Ok(8));
        assert!(poll_called.get());
    }

    #[test]
    fn restore_terminal_returns_last_failure() {
        let mut state = ();
        let result = restore_terminal_impl(
            &mut state,
            || Err("failed to disable raw mode: raw".to_string()),
            |_| Err("failed to leave alternate screen: alt".to_string()),
            |_| Err("failed to show cursor: cursor".to_string()),
        );

        assert_eq!(result, Err("failed to show cursor: cursor".to_string()));
    }

    #[test]
    fn restore_terminal_returns_success_when_all_steps_succeed() {
        let mut state = ();
        let result = restore_terminal_impl(&mut state, || Ok(()), |_| Ok(()), |_| Ok(()));

        assert_eq!(result, Ok(()));
    }

    #[test]
    fn restore_terminal_disable_failure_still_runs_remaining_steps() {
        let mut state = ();
        let leave_calls = Cell::new(0usize);
        let show_calls = Cell::new(0usize);

        let result = restore_terminal_impl(
            &mut state,
            || Err("failed to disable raw mode: raw".to_string()),
            |_| {
                leave_calls.set(leave_calls.get() + 1);
                Ok(())
            },
            |_| {
                show_calls.set(show_calls.get() + 1);
                Ok(())
            },
        );

        assert_eq!(result, Err("failed to disable raw mode: raw".to_string()));
        assert_eq!(leave_calls.get(), 1);
        assert_eq!(show_calls.get(), 1);
    }

    #[test]
    fn restore_terminal_leave_failure_with_successful_show_returns_leave_error() {
        let mut state = ();
        let show_calls = Cell::new(0usize);

        let result = restore_terminal_impl(
            &mut state,
            || Ok(()),
            |_| Err("failed to leave alternate screen: alt".to_string()),
            |_| {
                show_calls.set(show_calls.get() + 1);
                Ok(())
            },
        );

        assert_eq!(
            result,
            Err("failed to leave alternate screen: alt".to_string())
        );
        assert_eq!(show_calls.get(), 1);
    }
}
