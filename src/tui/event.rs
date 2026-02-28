use std::{
    fmt::Display,
    sync::mpsc::{Receiver, TryRecvError},
    time::Duration,
};

use crossterm::event::{self, Event};

#[derive(Debug)]
pub enum AppEvent {
    Terminal(Event),
    LogLine(String),
    Tick,
}

pub fn poll_terminal_event(timeout: Duration) -> Result<Option<AppEvent>, String> {
    poll_terminal_event_impl(timeout, event::poll, event::read)
}

fn poll_terminal_event_impl<PollFn, ReadFn, PollErr, ReadErr>(
    timeout: Duration,
    mut poll_fn: PollFn,
    mut read_fn: ReadFn,
) -> Result<Option<AppEvent>, String>
where
    PollFn: FnMut(Duration) -> Result<bool, PollErr>,
    ReadFn: FnMut() -> Result<Event, ReadErr>,
    PollErr: Display,
    ReadErr: Display,
{
    match poll_fn(timeout) {
        Ok(true) => read_fn()
            .map(|event| Some(AppEvent::Terminal(event)))
            .map_err(|err| format!("failed to read terminal event: {err}")),
        Ok(false) => Ok(None),
        Err(err) => Err(format!("failed to poll terminal event: {err}")),
    }
}

pub fn drain_log_events(log_rx: &Receiver<String>) -> Vec<AppEvent> {
    let mut events = Vec::new();
    loop {
        match log_rx.try_recv() {
            Ok(line) => events.push(AppEvent::LogLine(line)),
            Err(TryRecvError::Empty) => break,
            Err(TryRecvError::Disconnected) => {
                events.push(AppEvent::Tick);
                break;
            }
        }
    }
    events
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc::channel;
    use std::time::Duration;

    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    use super::{AppEvent, drain_log_events, poll_terminal_event_impl};

    #[test]
    fn poll_terminal_event_returns_none_when_not_ready() {
        let result = poll_terminal_event_impl(
            Duration::from_millis(10),
            |_| Ok::<bool, String>(false),
            || Ok::<Event, String>(Event::Resize(1, 1)),
        )
        .unwrap();

        assert!(result.is_none());
    }

    #[test]
    fn poll_terminal_event_returns_terminal_event_on_read() {
        let result = poll_terminal_event_impl(
            Duration::from_millis(10),
            |_| Ok::<bool, String>(true),
            || {
                Ok::<Event, String>(Event::Key(KeyEvent::new(
                    KeyCode::Char('x'),
                    KeyModifiers::NONE,
                )))
            },
        )
        .unwrap();

        match result {
            Some(AppEvent::Terminal(Event::Key(key))) => assert_eq!(key.code, KeyCode::Char('x')),
            _ => panic!("unexpected event variant"),
        }
    }

    #[test]
    fn poll_terminal_event_propagates_poll_error() {
        let result = poll_terminal_event_impl(
            Duration::from_millis(10),
            |_| Err::<bool, _>("poll failed"),
            || Ok::<Event, String>(Event::Resize(1, 1)),
        );

        match result {
            Err(message) => assert_eq!(message, "failed to poll terminal event: poll failed"),
            _ => panic!("unexpected result variant"),
        }
    }

    #[test]
    fn poll_terminal_event_propagates_read_error() {
        let result = poll_terminal_event_impl(
            Duration::from_millis(10),
            |_| Ok::<bool, String>(true),
            || Err::<Event, _>("read failed"),
        );

        match result {
            Err(message) => assert_eq!(message, "failed to read terminal event: read failed"),
            _ => panic!("unexpected result variant"),
        }
    }

    #[test]
    fn drain_log_events_empty_channel_returns_empty() {
        let (_tx, rx) = channel::<String>();

        let events = drain_log_events(&rx);

        assert!(events.is_empty());
    }

    #[test]
    fn drain_log_events_non_empty_channel_returns_log_lines() {
        let (tx, rx) = channel::<String>();
        tx.send("one".to_string()).unwrap();
        tx.send("two".to_string()).unwrap();

        let events = drain_log_events(&rx);

        assert_eq!(events.len(), 2);
        match &events[0] {
            AppEvent::LogLine(line) => assert_eq!(line, "one"),
            _ => panic!("unexpected event variant"),
        }
        match &events[1] {
            AppEvent::LogLine(line) => assert_eq!(line, "two"),
            _ => panic!("unexpected event variant"),
        }
    }

    #[test]
    fn drain_log_events_disconnected_channel_returns_tick() {
        let (tx, rx) = channel::<String>();
        drop(tx);

        let events = drain_log_events(&rx);

        assert_eq!(events.len(), 1);
        match events[0] {
            AppEvent::Tick => {}
            _ => panic!("unexpected event variant"),
        }
    }

    #[test]
    fn drain_log_events_returns_buffered_lines_then_tick_on_disconnect() {
        let (tx, rx) = channel::<String>();
        tx.send("one".to_string()).unwrap();
        tx.send("two".to_string()).unwrap();
        drop(tx);

        let events = drain_log_events(&rx);

        assert_eq!(events.len(), 3);
        match &events[0] {
            AppEvent::LogLine(line) => assert_eq!(line, "one"),
            _ => panic!("unexpected event variant"),
        }
        match &events[1] {
            AppEvent::LogLine(line) => assert_eq!(line, "two"),
            _ => panic!("unexpected event variant"),
        }
        match events[2] {
            AppEvent::Tick => {}
            _ => panic!("unexpected event variant"),
        }
    }
}
