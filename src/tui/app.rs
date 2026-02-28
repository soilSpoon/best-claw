use std::{sync::mpsc::Receiver, time::Duration};

use tokio::sync::mpsc::Sender;

use super::{
    action::{Action, Effect},
    event::{self, AppEvent},
    input, reducer, render,
    state::AppState,
    terminal,
};

fn apply_effects(state: &mut AppState, effects: Vec<Effect>, control_tx: &Sender<String>) {
    for effect in effects {
        match effect {
            Effect::SendControl(command) => {
                if control_tx.try_send(command).is_err() {
                    state.append_log("failed to send command to gateway");
                }
            }
        }
    }
}

fn run_loop<PollFn, DrainLogEventsFn, DrawFn>(
    state: &mut AppState,
    control_tx: &Sender<String>,
    idle_wait: Duration,
    mut poll_terminal_event: PollFn,
    mut drain_log_events: DrainLogEventsFn,
    mut draw: DrawFn,
) -> Result<(), String>
where
    PollFn: FnMut(Duration) -> Result<Option<AppEvent>, String>,
    DrainLogEventsFn: FnMut() -> Vec<AppEvent>,
    DrawFn: FnMut(&AppState) -> Result<(), String>,
{
    let mut running = true;
    let mut should_draw = true;

    while running {
        let mut handled_event = false;

        if let Some(AppEvent::Terminal(event)) = poll_terminal_event(idle_wait)?
            && let Some(action) = input::map_event(state, event)
        {
            let (next_running, effects) = reducer::reduce(state, action);
            running = next_running;
            apply_effects(state, effects, control_tx);
            should_draw = true;
            handled_event = true;
        }

        let mut handled_logs = false;
        for evt in drain_log_events() {
            if let AppEvent::LogLine(line) = evt {
                let (_, effects) = reducer::reduce(state, Action::LogLine(line));
                apply_effects(state, effects, control_tx);
                should_draw = true;
                handled_logs = true;
            }
        }

        if should_draw {
            draw(state)?;
            should_draw = false;
        }

        if !handled_event && !handled_logs {
            std::thread::yield_now();
        }
    }

    Ok(())
}

fn run_gateway_tui_impl<T, InitTerminalFn, RunFn, RestoreFn>(
    log_rx: Receiver<String>,
    control_tx: Sender<String>,
    init_terminal: InitTerminalFn,
    run: RunFn,
    restore_terminal: RestoreFn,
) -> Result<(), String>
where
    InitTerminalFn: FnOnce() -> Result<T, String>,
    RunFn: FnOnce(&mut AppState, &Receiver<String>, &Sender<String>, &mut T) -> Result<(), String>,
    RestoreFn: FnOnce(&mut T) -> Result<(), String>,
{
    let mut terminal = init_terminal()?;
    let mut state = AppState::default();
    state.set_status("running");

    let run_result = run(&mut state, &log_rx, &control_tx, &mut terminal);
    let teardown_result = restore_terminal(&mut terminal);

    match (run_result, teardown_result) {
        (Err(err), _) => Err(err),
        (Ok(()), Err(err)) => Err(err),
        (Ok(()), Ok(())) => Ok(()),
    }
}

pub fn run_gateway_tui(log_rx: Receiver<String>, control_tx: Sender<String>) -> Result<(), String> {
    run_gateway_tui_impl(
        log_rx,
        control_tx,
        terminal::init_terminal,
        |state, log_rx, control_tx, terminal| {
            run_loop(
                state,
                control_tx,
                Duration::from_secs(1),
                event::poll_terminal_event,
                || event::drain_log_events(log_rx),
                |state| {
                    terminal
                        .draw(|frame| render::draw(frame, state))
                        .map(|_| ())
                        .map_err(|err| format!("failed to draw tui: {err}"))
                },
            )
        },
        terminal::restore_terminal,
    )
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, collections::VecDeque, sync::mpsc::channel, time::Duration};

    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};
    use tokio::sync::mpsc;

    use super::{AppEvent, apply_effects, run_gateway_tui_impl, run_loop};
    use crate::tui::{
        action::Effect,
        state::{AppState, FocusPane},
    };

    #[test]
    fn apply_effects_sends_control_on_success() {
        let mut state = AppState::default();
        let (control_tx, mut control_rx) = mpsc::channel(1);

        apply_effects(
            &mut state,
            vec![Effect::SendControl("pairing list".to_string())],
            &control_tx,
        );

        assert_eq!(control_rx.try_recv().ok(), Some("pairing list".to_string()));
    }

    #[test]
    fn run_loop_draws_once_at_start_and_exits_on_quit() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);
        let mut terminal_events = VecDeque::from([Ok(Some(AppEvent::Terminal(Event::Key(
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        ))))]);
        let mut draw_calls = 0;

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_secs(1),
            |_| terminal_events.pop_front().unwrap_or(Ok(None)),
            Vec::new,
            |_| {
                draw_calls += 1;
                Ok(())
            },
        );

        assert!(result.is_ok());
        assert_eq!(draw_calls, 1);
    }

    #[test]
    fn run_loop_redraws_on_terminal_action() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);
        let mut terminal_events = VecDeque::from([
            Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                KeyCode::Tab,
                KeyModifiers::NONE,
            ))))),
            Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
            ))))),
        ]);
        let mut draw_calls = 0;

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_secs(1),
            |_| terminal_events.pop_front().unwrap_or(Ok(None)),
            Vec::new,
            |_| {
                draw_calls += 1;
                Ok(())
            },
        );

        assert!(result.is_ok());
        assert_eq!(state.focus, FocusPane::Events);
        assert_eq!(draw_calls, 2);
    }

    #[test]
    fn run_loop_redraws_on_log_event() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);
        let mut terminal_events = VecDeque::from([
            Ok(None),
            Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
            ))))),
        ]);
        let mut drain_calls = 0;
        let mut draw_calls = 0;

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_secs(1),
            |_| terminal_events.pop_front().unwrap_or(Ok(None)),
            || {
                drain_calls += 1;
                if drain_calls == 1 {
                    vec![AppEvent::LogLine("incoming from alice".to_string())]
                } else {
                    Vec::new()
                }
            },
            |_| {
                draw_calls += 1;
                Ok(())
            },
        );

        assert!(result.is_ok());
        assert_eq!(
            state.logs.back().map(|entry| entry.message.as_str()),
            Some("incoming from alice")
        );
        assert_eq!(draw_calls, 2);
    }

    #[test]
    fn run_loop_ignores_non_log_drain_events() {
        let mut state = AppState::default();
        let baseline_logs = state.logs.len();
        let (control_tx, _control_rx) = mpsc::channel(4);

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_secs(1),
            |_| {
                Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                    KeyCode::Char('q'),
                    KeyModifiers::NONE,
                )))))
            },
            || vec![AppEvent::Tick],
            |_| Ok(()),
        );

        assert!(result.is_ok());
        assert_eq!(state.logs.len(), baseline_logs);
    }

    #[test]
    fn run_loop_propagates_draw_error() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_secs(1),
            |_| Ok(None),
            Vec::new,
            |_| Err("draw failed".to_string()),
        );

        assert_eq!(result, Err("draw failed".to_string()));
    }

    #[test]
    fn run_loop_propagates_poll_error() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_secs(1),
            |_| Err("poll failed".to_string()),
            Vec::new,
            |_| Ok(()),
        );

        assert_eq!(result, Err("poll failed".to_string()));
    }

    #[test]
    fn run_gateway_tui_impl_returns_init_error_without_running_or_teardown() {
        let (_log_tx, log_rx) = channel::<String>();
        let (control_tx, _control_rx) = mpsc::channel(1);
        let run_called = Cell::new(false);

        let result = run_gateway_tui_impl(
            log_rx,
            control_tx,
            || Err("init failed".to_string()),
            |_, _, _, _: &mut ()| {
                run_called.set(true);
                Ok(())
            },
            |_| Ok(()),
        );

        assert_eq!(result, Err("init failed".to_string()));
        assert!(!run_called.get());
    }

    #[test]
    fn run_gateway_tui_impl_returns_ok_when_run_and_teardown_succeed() {
        let (_log_tx, log_rx) = channel::<String>();
        let (control_tx, _control_rx) = mpsc::channel(1);
        let run_called = Cell::new(false);

        let result = run_gateway_tui_impl(
            log_rx,
            control_tx,
            || Ok(()),
            |state, _, _, _: &mut ()| {
                run_called.set(true);
                assert_eq!(state.status, "running");
                Ok(())
            },
            |_| Ok(()),
        );

        assert_eq!(result, Ok(()));
        assert!(run_called.get());
    }
}
