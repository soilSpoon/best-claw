use std::{
    sync::mpsc::Receiver,
    time::{Duration, Instant},
};

use tokio::sync::mpsc::Sender;

use super::{
    action::{Action, Effect},
    event::{self, AppEvent},
    input,
    reducer,
    render,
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

fn run_loop<PollFn, DrainLogEventsFn, ShouldTickFn, NowFn, DrawFn>(
    state: &mut AppState,
    control_tx: &Sender<String>,
    tick_interval: Duration,
    mut poll_terminal_event: PollFn,
    mut drain_log_events: DrainLogEventsFn,
    mut should_tick: ShouldTickFn,
    mut now: NowFn,
    mut draw: DrawFn,
) -> Result<(), String>
where
    PollFn: FnMut(Duration) -> Result<Option<AppEvent>, String>,
    DrainLogEventsFn: FnMut() -> Vec<AppEvent>,
    ShouldTickFn: FnMut(Instant, Duration, Instant) -> bool,
    NowFn: FnMut() -> Instant,
    DrawFn: FnMut(&AppState) -> Result<(), String>,
{
    let mut running = true;
    let mut last_tick = now();

    while running {
        if let Some(AppEvent::Terminal(event)) = poll_terminal_event(tick_interval)?
            && let Some(action) = input::map_event(state, event)
        {
            let (next_running, effects) = reducer::reduce(state, action);
            running = next_running;
            apply_effects(state, effects, control_tx);
        }

        for evt in drain_log_events() {
            if let AppEvent::LogLine(line) = evt {
                let (_, effects) = reducer::reduce(state, Action::LogLine(line));
                apply_effects(state, effects, control_tx);
            }
        }

        let current_time = now();
        if should_tick(last_tick, tick_interval, current_time) {
            let (_, effects) = reducer::reduce(state, Action::Tick);
            apply_effects(state, effects, control_tx);
            last_tick = current_time;
        }

        draw(state)?;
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
                Duration::from_millis(200),
                event::poll_terminal_event,
                || event::drain_log_events(log_rx),
                |last_tick, tick_interval, current_time| {
                    current_time.duration_since(last_tick) >= tick_interval
                },
                Instant::now,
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
    use std::{
        cell::Cell,
        collections::VecDeque,
        sync::mpsc::channel,
        time::{Duration, Instant},
    };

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
        assert_ne!(
            state.logs.back().map(|entry| entry.message.as_str()),
            Some("failed to send command to gateway")
        );
    }

    #[test]
    fn apply_effects_appends_failure_log_when_channel_is_full() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(1);
        let _ = control_tx.try_send("first".to_string());

        apply_effects(
            &mut state,
            vec![Effect::SendControl("second".to_string())],
            &control_tx,
        );

        assert_eq!(
            state.logs.back().map(|entry| entry.message.as_str()),
            Some("failed to send command to gateway")
        );
    }

    #[test]
    fn run_loop_processes_terminal_event_mapped_action() {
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
            Duration::from_millis(200),
            |_| terminal_events.pop_front().unwrap_or(Ok(None)),
            Vec::new,
            |_, _, _| false,
            Instant::now,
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
    fn run_loop_ignores_non_terminal_event_from_poll() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);
        let mut terminal_events = VecDeque::from([
            Ok(Some(AppEvent::Tick)),
            Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
            ))))),
        ]);

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_millis(200),
            |_| terminal_events.pop_front().unwrap_or(Ok(None)),
            Vec::new,
            |_, _, _| false,
            Instant::now,
            |_| Ok(()),
        );

        assert!(result.is_ok());
        assert_eq!(state.focus, FocusPane::Traffic);
    }

    #[test]
    fn run_loop_ignores_terminal_event_that_maps_to_none() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);
        let mut terminal_events = VecDeque::from([
            Ok(Some(AppEvent::Terminal(Event::Resize(120, 40)))),
            Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
            ))))),
        ]);

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_millis(200),
            |_| terminal_events.pop_front().unwrap_or(Ok(None)),
            Vec::new,
            |_, _, _| false,
            Instant::now,
            |_| Ok(()),
        );

        assert!(result.is_ok());
        assert_eq!(state.focus, FocusPane::Traffic);
    }

    #[test]
    fn run_loop_processes_log_events() {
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

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_millis(200),
            |_| terminal_events.pop_front().unwrap_or(Ok(None)),
            || {
                drain_calls += 1;
                if drain_calls == 1 {
                    vec![AppEvent::LogLine("incoming from alice".to_string())]
                } else {
                    Vec::new()
                }
            },
            |_, _, _| false,
            Instant::now,
            |_| Ok(()),
        );

        assert!(result.is_ok());
        assert_eq!(
            state.logs.back().map(|entry| entry.message.as_str()),
            Some("incoming from alice")
        );
    }

    #[test]
    fn run_loop_ignores_non_log_drain_events() {
        let mut state = AppState::default();
        let baseline_logs = state.logs.len();
        let (control_tx, _control_rx) = mpsc::channel(4);

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_millis(200),
            |_| {
                Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                    KeyCode::Char('q'),
                    KeyModifiers::NONE,
                )))))
            },
            || vec![AppEvent::Tick],
            |_, _, _| false,
            Instant::now,
            |_| Ok(()),
        );

        assert!(result.is_ok());
        assert_eq!(state.logs.len(), baseline_logs);
    }

    #[test]
    fn run_loop_processes_tick_when_due() {
        let mut state = AppState::default();
        state.last_resource_update = None;
        let (control_tx, _control_rx) = mpsc::channel(4);

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_millis(200),
            |_| {
                Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                    KeyCode::Char('q'),
                    KeyModifiers::NONE,
                )))))
            },
            Vec::new,
            |_, _, _| true,
            Instant::now,
            |_| Ok(()),
        );

        assert!(result.is_ok());
        assert!(state.last_resource_update.is_some());
    }

    #[test]
    fn run_loop_processes_noop_action_from_terminal_event() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);
        let mut terminal_events = VecDeque::from([
            Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                KeyCode::Enter,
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
            Duration::from_millis(200),
            |_| terminal_events.pop_front().unwrap_or(Ok(None)),
            Vec::new,
            |_, _, _| false,
            Instant::now,
            |_| {
                draw_calls += 1;
                Ok(())
            },
        );

        assert!(result.is_ok());
        assert_eq!(state.focus, FocusPane::Traffic);
        assert_eq!(draw_calls, 2);
    }

    #[test]
    fn run_loop_updates_last_tick_time_after_tick() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);
        let tick_interval = Duration::from_millis(200);
        let start = Instant::now();
        let mut now_values = VecDeque::from([
            start,
            start + tick_interval,
            start + tick_interval + Duration::from_millis(1),
        ]);
        let mut observed_last_ticks = Vec::new();
        let mut terminal_events = VecDeque::from([
            Ok(None),
            Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                KeyCode::Char('q'),
                KeyModifiers::NONE,
            ))))),
        ]);

        let result = run_loop(
            &mut state,
            &control_tx,
            tick_interval,
            |_| terminal_events.pop_front().unwrap_or(Ok(None)),
            Vec::new,
            |last_tick, interval, current_time| {
                observed_last_ticks.push(last_tick);
                current_time.duration_since(last_tick) >= interval
            },
            || now_values.pop_front().expect("missing now value"),
            |_| Ok(()),
        );

        assert!(result.is_ok());
        assert_eq!(observed_last_ticks, vec![start, start + tick_interval]);
    }

    #[test]
    fn run_loop_drains_log_events_even_after_quit_action() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);
        let mut drain_calls = 0;

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_millis(200),
            |_| {
                Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                    KeyCode::Char('q'),
                    KeyModifiers::NONE,
                )))))
            },
            || {
                drain_calls += 1;
                if drain_calls == 1 {
                    vec![AppEvent::LogLine("line after quit".to_string())]
                } else {
                    Vec::new()
                }
            },
            |_, _, _| false,
            Instant::now,
            |_| Ok(()),
        );

        assert!(result.is_ok());
        assert_eq!(state.logs.back().map(|entry| entry.message.as_str()), Some("line after quit"));
    }

    #[test]
    fn run_loop_returns_draw_error() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_millis(200),
            |_| Ok(None),
            Vec::new,
            |_, _, _| false,
            Instant::now,
            |_| Err("draw failed".to_string()),
        );

        assert_eq!(result, Err("draw failed".to_string()));
    }

    #[test]
    fn run_loop_quit_path_returns_ok() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);
        let mut draw_calls = 0;

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_millis(200),
            |_| {
                Ok(Some(AppEvent::Terminal(Event::Key(KeyEvent::new(
                    KeyCode::Char('q'),
                    KeyModifiers::NONE,
                )))))
            },
            Vec::new,
            |_, _, _| false,
            Instant::now,
            |_| {
                draw_calls += 1;
                Ok(())
            },
        );

        assert!(result.is_ok());
        assert_eq!(draw_calls, 1);
    }

    #[test]
    fn run_loop_propagates_poll_error() {
        let mut state = AppState::default();
        let (control_tx, _control_rx) = mpsc::channel(4);
        let (_log_tx, _log_rx) = channel::<String>();

        let result = run_loop(
            &mut state,
            &control_tx,
            Duration::from_millis(200),
            |_| Err("poll failed".to_string()),
            Vec::new,
            |_, _, _| false,
            Instant::now,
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
    fn run_gateway_tui_impl_returns_run_error_even_if_teardown_fails() {
        let (_log_tx, log_rx) = channel::<String>();
        let (control_tx, _control_rx) = mpsc::channel(1);
        let teardown_called = Cell::new(false);

        let result = run_gateway_tui_impl(
            log_rx,
            control_tx,
            || Ok(()),
            |state, _, _, _: &mut ()| {
                assert_eq!(state.status, "running");
                Err("run failed".to_string())
            },
            |_| {
                teardown_called.set(true);
                Err("teardown failed".to_string())
            },
        );

        assert_eq!(result, Err("run failed".to_string()));
        assert!(teardown_called.get());
    }

    #[test]
    fn run_gateway_tui_impl_returns_teardown_error_when_run_succeeds() {
        let (_log_tx, log_rx) = channel::<String>();
        let (control_tx, _control_rx) = mpsc::channel(1);

        let result = run_gateway_tui_impl(
            log_rx,
            control_tx,
            || Ok(()),
            |state, _, _, _: &mut ()| {
                assert_eq!(state.status, "running");
                Ok(())
            },
            |_| Err("teardown failed".to_string()),
        );

        assert_eq!(result, Err("teardown failed".to_string()));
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
