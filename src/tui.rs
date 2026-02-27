use std::{
    collections::VecDeque,
    io,
    sync::mpsc::{Receiver, TryRecvError},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use crossterm::{
    event::{self, Event, KeyCode, KeyEventKind},
    execute,
    terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode},
};
use ratatui::{
    Terminal,
    backend::CrosstermBackend,
    layout::{Constraint, Direction, Layout},
    style::{Color, Style, Stylize},
    text::Line,
    widgets::{Block, Borders, List, ListItem, Paragraph},
};
use sysinfo::{Pid, ProcessesToUpdate, System, get_current_pid};
use tokio::sync::mpsc::UnboundedSender;

const LOG_CAPACITY: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FocusPane {
    Pairing,
    Traffic,
    Events,
}

impl FocusPane {
    fn next(self) -> Self {
        match self {
            Self::Pairing => Self::Traffic,
            Self::Traffic => Self::Events,
            Self::Events => Self::Pairing,
        }
    }
}

#[derive(Debug, Clone)]
struct LogEntry {
    time_hms: String,
    message: String,
}

#[derive(Debug)]
pub struct TuiModel {
    status: String,
    logs: VecDeque<LogEntry>,
    input_mode: bool,
    input_buffer: String,
    focus: FocusPane,
    cpu_percent: Option<f32>,
    memory_mb: Option<u64>,
    last_resource_update: Option<Instant>,
    sys: System,
    pid: Pid,
}

impl Default for TuiModel {
    fn default() -> Self {
        let mut sys = System::new();
        let pid = get_current_pid().unwrap_or_else(|_| Pid::from_u32(std::process::id()));
        sys.refresh_processes(ProcessesToUpdate::Some(&[pid]), true);

        Self {
            status: "ready".to_string(),
            logs: VecDeque::from([LogEntry {
                time_hms: current_time_hms(),
                message: "app started".to_string(),
            }]),
            input_mode: false,
            input_buffer: String::new(),
            focus: FocusPane::Traffic,
            cpu_percent: None,
            memory_mb: None,
            last_resource_update: None,
            sys,
            pid,
        }
    }
}

fn current_time_hms() -> String {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or(0);
    let day_seconds = seconds % 86_400;
    let hours = day_seconds / 3_600;
    let minutes = (day_seconds % 3_600) / 60;
    let secs = day_seconds % 60;
    format!("{hours:02}:{minutes:02}:{secs:02}")
}

impl TuiModel {
    pub fn set_status(&mut self, value: &str) {
        self.status = value.to_string();
    }

    pub fn append_log(&mut self, value: &str) {
        self.logs.push_back(LogEntry {
            time_hms: current_time_hms(),
            message: value.to_string(),
        });
        while self.logs.len() > LOG_CAPACITY {
            let _ = self.logs.pop_front();
        }
    }

    pub fn start_input_mode(&mut self) {
        self.input_mode = true;
        self.input_buffer.clear();
    }

    pub fn stop_input_mode(&mut self) {
        self.input_mode = false;
        self.input_buffer.clear();
    }

    pub fn push_input_char(&mut self, ch: char) {
        self.input_buffer.push(ch);
    }

    pub fn pop_input_char(&mut self) {
        self.input_buffer.pop();
    }

    pub fn rotate_focus(&mut self) {
        self.focus = self.focus.next();
    }

    pub fn take_input(&mut self) -> String {
        let value = self.input_buffer.trim().to_string();
        self.input_buffer.clear();
        self.input_mode = false;
        value
    }

    pub fn maybe_refresh_resources(&mut self) {
        let should_refresh = self
            .last_resource_update
            .map(|last| last.elapsed() >= Duration::from_secs(2))
            .unwrap_or(true);

        if !should_refresh {
            return;
        }

        self.sys
            .refresh_processes(ProcessesToUpdate::Some(&[self.pid]), true);
        if let Some(process) = self.sys.process(self.pid) {
            self.cpu_percent = Some(process.cpu_usage());
            self.memory_mb = Some(process.memory() / (1024 * 1024));
        }
        self.last_resource_update = Some(Instant::now());
    }

    fn resource_summary(&self) -> String {
        let cpu = self
            .cpu_percent
            .map(|value| format!("{value:.1}%"))
            .unwrap_or_else(|| "n/a".to_string());
        let memory = self
            .memory_mb
            .map(|value| format!("{value} MB"))
            .unwrap_or_else(|| "n/a".to_string());
        format!("cpu={cpu} mem={memory}")
    }

    fn current_model(&self) -> String {
        for line in self.logs.iter().rev() {
            if let Some(model) = line.message.strip_prefix("model switched to ") {
                return model.trim().to_string();
            }
            if let Some(rest) = line.message.strip_prefix("gateway started (provider: ")
                && let Some(model_start) = rest.find("model: ")
            {
                let model = &rest[(model_start + 7)..];
                return model.trim_end_matches(')').trim().to_string();
            }
        }
        "unknown".to_string()
    }

    fn pairing_lines(&self, max: usize) -> Vec<String> {
        let mut tail = VecDeque::new();
        for line in &self.logs {
            if line.message.contains("pairing")
                || line.message.contains("code=")
                || line.message.contains("Approved telegram sender")
            {
                tail.push_back(format!("[{}] {}", line.time_hms, line.message));
                while tail.len() > max {
                    let _ = tail.pop_front();
                }
            }
        }
        tail.into_iter().collect()
    }

    fn traffic_lines(&self, max: usize) -> Vec<String> {
        let mut tail = VecDeque::new();
        for line in &self.logs {
            if line.message.starts_with("incoming from") || line.message.starts_with("reply to") {
                tail.push_back(format!("[{}] {}", line.time_hms, line.message));
                while tail.len() > max {
                    let _ = tail.pop_front();
                }
            }
        }
        tail.into_iter().collect()
    }

    fn latest_event_lines(&self, max: usize) -> Vec<String> {
        let start = self.logs.len().saturating_sub(max);
        self.logs
            .iter()
            .skip(start)
            .map(|line| format!("[{}] {}", line.time_hms, line.message))
            .collect()
    }

    pub fn render_text(&self) -> String {
        let mut out = String::new();
        out.push_str("best-claw\n");
        out.push_str(&format!("status: {}\n", self.status));
        out.push_str("keys: q quit | : command\n");
        out.push_str(
            "commands: pairing list | pairing approve <code> | model set <name> | auth\n\n",
        );
        out.push_str("logs:\n");
        for line in self.latest_event_lines(20) {
            out.push_str(&format!("- {line}\n"));
        }
        if self.input_mode {
            out.push_str("\ncmd> ");
            out.push_str(&self.input_buffer);
        }
        out
    }
}

fn pane_style(is_focused: bool) -> Style {
    if is_focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    }
}

pub fn run_gateway_tui(
    log_rx: Receiver<String>,
    control_tx: UnboundedSender<String>,
) -> Result<(), String> {
    enable_raw_mode().map_err(|err| format!("failed to enable raw mode: {err}"))?;

    let mut stdout = io::stdout();
    execute!(stdout, EnterAlternateScreen)
        .map_err(|err| format!("failed to enter alternate screen: {err}"))?;

    let backend = CrosstermBackend::new(stdout);
    let mut terminal =
        Terminal::new(backend).map_err(|err| format!("failed to init tui: {err}"))?;

    let mut model = TuiModel::default();
    model.set_status("running");

    let run_result = (|| -> Result<(), String> {
        loop {
            model.maybe_refresh_resources();

            loop {
                match log_rx.try_recv() {
                    Ok(line) => model.append_log(&line),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        model.set_status("stopped");
                        break;
                    }
                }
            }

            terminal
                .draw(|f| {
                    let area = f.area();
                    let rows = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints([
                            Constraint::Length(4),
                            Constraint::Min(8),
                            Constraint::Length(1),
                            Constraint::Length(3),
                        ])
                        .split(area);

                    let header = Paragraph::new(vec![
                        Line::from("best-claw gateway").bold(),
                        Line::from(format!(
                            "status={}  model={}  focus={:?}  {}",
                            model.status,
                            model.current_model(),
                            model.focus,
                            model.resource_summary()
                        ))
                        .fg(Color::Gray),
                    ])
                    .block(Block::default().borders(Borders::ALL).title("Overview"));
                    f.render_widget(header, rows[0]);

                    let cols = Layout::default()
                        .direction(Direction::Horizontal)
                        .constraints([Constraint::Percentage(35), Constraint::Percentage(65)])
                        .split(rows[1]);
                    let right = Layout::default()
                        .direction(Direction::Vertical)
                        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
                        .split(cols[1]);

                    let pairing_items = model
                        .pairing_lines(12)
                        .into_iter()
                        .map(ListItem::new)
                        .collect::<Vec<ListItem>>();
                    let pairing = List::new(pairing_items).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_style(pane_style(model.focus == FocusPane::Pairing))
                            .title("Pairing"),
                    );
                    f.render_widget(pairing, cols[0]);

                    let traffic_items = model
                        .traffic_lines(14)
                        .into_iter()
                        .map(ListItem::new)
                        .collect::<Vec<ListItem>>();
                    let traffic = List::new(traffic_items).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_style(pane_style(model.focus == FocusPane::Traffic))
                            .title("Requests / Responses"),
                    );
                    f.render_widget(traffic, right[0]);

                    let event_items = model
                        .latest_event_lines(10)
                        .into_iter()
                        .map(ListItem::new)
                        .collect::<Vec<ListItem>>();
                    let events = List::new(event_items).block(
                        Block::default()
                            .borders(Borders::ALL)
                            .border_style(pane_style(model.focus == FocusPane::Events))
                            .title("Gateway Events"),
                    );
                    f.render_widget(events, right[1]);

                    let help = Line::from(
                        "q quit  |  : command  |  Tab focus  |  pairing list  |  pairing approve <code>  |  model set <name>  |  auth",
                    )
                    .fg(Color::DarkGray);
                    f.render_widget(Paragraph::new(help), rows[2]);

                    let prompt_prefix = if model.input_mode { "cmd> " } else { "press : to enter command" };
                    let prompt = if model.input_mode {
                        format!("{prompt_prefix}{}", model.input_buffer)
                    } else {
                        prompt_prefix.to_string()
                    };
                    let input_block = Block::default()
                        .borders(Borders::ALL)
                        .title(if model.input_mode { "Command" } else { "Input" });
                    f.render_widget(Paragraph::new(prompt).block(input_block), rows[3]);
                })
                .map_err(|err| format!("failed to draw tui: {err}"))?;

            if event::poll(Duration::from_millis(100))
                .map_err(|err| format!("failed to poll events: {err}"))?
            {
                let evt = event::read().map_err(|err| format!("failed to read event: {err}"))?;
                if let Event::Key(key) = evt {
                    if key.kind != KeyEventKind::Press {
                        continue;
                    }

                    if model.input_mode {
                        match key.code {
                            KeyCode::Esc => model.stop_input_mode(),
                            KeyCode::Enter => {
                                let command = model.take_input();
                                if !command.is_empty() {
                                    model.append_log(&format!("> {command}"));
                                    if control_tx.send(command).is_err() {
                                        model.append_log("failed to send command to gateway");
                                    }
                                }
                            }
                            KeyCode::Backspace => model.pop_input_char(),
                            KeyCode::Char(ch) => model.push_input_char(ch),
                            _ => {}
                        }
                        continue;
                    }

                    match key.code {
                        KeyCode::Char('q') => return Ok(()),
                        KeyCode::Char(':') => model.start_input_mode(),
                        KeyCode::Tab => model.rotate_focus(),
                        _ => {}
                    }
                }
            }
        }
    })();

    let mut teardown_error: Option<String> = None;
    if let Err(err) = disable_raw_mode() {
        teardown_error = Some(format!("failed to disable raw mode: {err}"));
    }
    if let Err(err) = execute!(terminal.backend_mut(), LeaveAlternateScreen) {
        teardown_error = Some(format!("failed to leave alternate screen: {err}"));
    }
    if let Err(err) = terminal.show_cursor() {
        teardown_error = Some(format!("failed to show cursor: {err}"));
    }

    match (run_result, teardown_error) {
        (Err(err), _) => Err(err),
        (Ok(()), Some(err)) => Err(err),
        (Ok(()), None) => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use std::{
        collections::VecDeque,
        sync::mpsc,
        thread,
        time::{Duration, Instant},
    };

    use ratatui::style::{Color, Style};
    use tokio::sync::mpsc::unbounded_channel;

    use super::{
        FocusPane, LOG_CAPACITY, LogEntry, TuiModel, current_time_hms, pane_style, run_gateway_tui,
    };

    fn model_with_logs(messages: &[&str]) -> TuiModel {
        TuiModel {
            logs: messages
                .iter()
                .enumerate()
                .map(|(i, message)| LogEntry {
                    time_hms: format!("00:00:{i:02}"),
                    message: (*message).to_string(),
                })
                .collect::<VecDeque<_>>(),
            ..Default::default()
        }
    }

    #[test]
    fn focus_pane_next_cycles() {
        assert_eq!(FocusPane::Pairing.next(), FocusPane::Traffic);
        assert_eq!(FocusPane::Traffic.next(), FocusPane::Events);
        assert_eq!(FocusPane::Events.next(), FocusPane::Pairing);
    }

    #[test]
    fn current_time_hms_has_hh_mm_ss_shape() {
        let value = current_time_hms();
        assert_eq!(value.len(), 8);
        assert_eq!(&value[2..3], ":");
        assert_eq!(&value[5..6], ":");
        assert!(value.chars().enumerate().all(|(idx, ch)| {
            if idx == 2 || idx == 5 {
                ch == ':'
            } else {
                ch.is_ascii_digit()
            }
        }));
    }

    #[test]
    fn input_mode_transitions_and_buffer_ops() {
        let mut model = TuiModel::default();

        model.push_input_char('x');
        assert_eq!(model.input_buffer, "x");

        model.start_input_mode();
        assert!(model.input_mode);
        assert!(model.input_buffer.is_empty());

        model.push_input_char('a');
        model.push_input_char('b');
        model.pop_input_char();
        assert_eq!(model.input_buffer, "a");

        model.stop_input_mode();
        assert!(!model.input_mode);
        assert!(model.input_buffer.is_empty());

        model.start_input_mode();
        model.push_input_char(' ');
        model.push_input_char('o');
        model.push_input_char('k');
        model.push_input_char(' ');
        let value = model.take_input();
        assert_eq!(value, "ok");
        assert!(!model.input_mode);
        assert!(model.input_buffer.is_empty());
    }

    #[test]
    fn take_input_trims_edge_cases() {
        let mut model = TuiModel::default();

        model.start_input_mode();
        for ch in [' ', '\t', '\n', ' '] {
            model.push_input_char(ch);
        }
        assert_eq!(model.take_input(), "");
        assert!(!model.input_mode);
        assert!(model.input_buffer.is_empty());

        model.start_input_mode();
        for ch in ['\t', 'a', ' ', 'b', '\n'] {
            model.push_input_char(ch);
        }
        assert_eq!(model.take_input(), "a b");
        assert!(!model.input_mode);
        assert!(model.input_buffer.is_empty());
    }

    #[test]
    fn rotate_focus_cycles_all_panes() {
        let mut model = TuiModel::default();
        assert_eq!(model.focus, FocusPane::Traffic);

        model.rotate_focus();
        assert_eq!(model.focus, FocusPane::Events);

        model.rotate_focus();
        assert_eq!(model.focus, FocusPane::Pairing);

        model.rotate_focus();
        assert_eq!(model.focus, FocusPane::Traffic);
    }

    #[test]
    fn append_log_keeps_log_capacity_tail() {
        let mut model = TuiModel::default();
        model.logs.clear();

        for i in 0..(LOG_CAPACITY + 10) {
            model.append_log(&format!("entry-{i}"));
        }

        assert_eq!(model.logs.len(), LOG_CAPACITY);
        let first = model.logs.front().map(|l| l.message.as_str());
        let last = model.logs.back().map(|l| l.message.as_str());
        assert_eq!(first, Some("entry-10"));
        assert_eq!(last, Some("entry-209"));
    }

    #[test]
    fn maybe_refresh_resources_skips_when_recently_updated() {
        let mut model = TuiModel {
            cpu_percent: Some(12.5),
            memory_mb: Some(64),
            last_resource_update: Some(Instant::now()),
            ..Default::default()
        };

        let before_update = model.last_resource_update;
        model.maybe_refresh_resources();

        assert_eq!(model.last_resource_update, before_update);
        assert_eq!(model.cpu_percent, Some(12.5));
        assert_eq!(model.memory_mb, Some(64));
    }

    #[test]
    fn maybe_refresh_resources_refreshes_when_stale_or_missing() {
        let mut model = TuiModel {
            last_resource_update: None,
            ..Default::default()
        };

        model.maybe_refresh_resources();

        assert!(model.last_resource_update.is_some());
        assert!(
            model.cpu_percent.is_some() || model.resource_summary().starts_with("cpu=n/a mem=")
        );
        assert!(model.memory_mb.is_some() || model.resource_summary().contains(" mem=n/a"));
        assert!(model.resource_summary().starts_with("cpu="));
        assert!(model.resource_summary().contains(" mem="));
    }

    #[test]
    fn resource_summary_formats_with_and_without_values() {
        let model = TuiModel {
            cpu_percent: None,
            memory_mb: None,
            ..Default::default()
        };
        assert_eq!(model.resource_summary(), "cpu=n/a mem=n/a");

        let model = TuiModel {
            cpu_percent: Some(7.25),
            memory_mb: Some(123),
            ..Default::default()
        };
        assert_eq!(model.resource_summary(), "cpu=7.2% mem=123 MB");
    }

    #[test]
    fn current_model_prefers_latest_switch_then_gateway_fallback_then_unknown() {
        let model = model_with_logs(&[
            "gateway started (provider: x, model: gpt-4o)",
            "model switched to claude-3-5-sonnet",
        ]);
        assert_eq!(model.current_model(), "claude-3-5-sonnet");

        let model = model_with_logs(&["gateway started (provider: x, model: gpt-4o)"]);
        assert_eq!(model.current_model(), "gpt-4o");

        let model = model_with_logs(&["something else"]);
        assert_eq!(model.current_model(), "unknown");
    }

    #[test]
    fn current_model_parsing_edge_branches() {
        let model = model_with_logs(&[
            "gateway started (provider: x, model: gpt-4o-mini))",
            "gateway started (provider: x)",
        ]);
        assert_eq!(model.current_model(), "gpt-4o-mini");

        let model = model_with_logs(&["gateway started (provider: x)", "model switched to   "]);
        assert_eq!(model.current_model(), "");
    }

    #[test]
    fn pairing_lines_filters_and_tails() {
        let model = model_with_logs(&[
            "noise",
            "pairing requested",
            "code=111111",
            "Approved telegram sender 42",
            "pairing done",
        ]);

        let lines = model.pairing_lines(2);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("Approved telegram sender 42"));
        assert!(lines[1].contains("pairing done"));
    }

    #[test]
    fn traffic_lines_filters_and_tails() {
        let model = model_with_logs(&[
            "incoming from 1: a",
            "noise",
            "reply to 1: b",
            "incoming from 2: c",
        ]);

        let lines = model.traffic_lines(2);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("reply to 1: b"));
        assert!(lines[1].contains("incoming from 2: c"));
    }

    #[test]
    fn latest_event_lines_returns_tail() {
        let model = model_with_logs(&["a", "b", "c", "d"]);
        let lines = model.latest_event_lines(2);
        assert_eq!(lines.len(), 2);
        assert!(lines[0].contains("b") || lines[0].contains("c"));
        assert!(lines[0].contains("c"));
        assert!(lines[1].contains("d"));

        let lines_all = model.latest_event_lines(99);
        assert_eq!(lines_all.len(), 4);
    }

    #[test]
    fn render_text_with_and_without_input_mode() {
        let mut model = model_with_logs(&["incoming from 1: hello"]);
        model.set_status("running");

        let normal = model.render_text();
        assert!(normal.contains("status: running"));
        assert!(!normal.contains("cmd> "));

        model.start_input_mode();
        model.push_input_char('p');
        model.push_input_char('i');
        model.push_input_char('n');
        model.push_input_char('g');
        let input = model.render_text();
        assert!(input.contains("cmd> ping"));
    }

    #[test]
    fn render_text_keeps_logs_visible_while_input_mode_with_buffer() {
        let mut model = model_with_logs(&["incoming from 1: hello", "reply to 1: world"]);
        model.start_input_mode();
        model.push_input_char('m');
        model.push_input_char('o');
        model.push_input_char('d');
        model.push_input_char('e');
        model.push_input_char('l');

        let text = model.render_text();
        assert!(text.contains("incoming from 1: hello"));
        assert!(text.contains("reply to 1: world"));
        assert!(text.contains("cmd> model"));
    }

    #[test]
    fn render_text_handles_empty_logs_and_input_prompt_states() {
        let mut model = TuiModel::default();
        model.logs.clear();
        model.set_status("idle");

        let no_input = model.render_text();
        assert!(no_input.contains("best-claw"));
        assert!(no_input.contains("status: idle"));
        assert!(no_input.contains("logs:\n"));
        assert!(!no_input.contains("- ["));
        assert!(!no_input.contains("\ncmd> "));

        model.start_input_mode();
        let with_input = model.render_text();
        assert!(with_input.contains("\ncmd> "));
    }

    #[test]
    fn run_gateway_tui_returns_early_error_in_non_interactive_context() {
        let (log_tx, log_rx) = mpsc::channel::<String>();
        drop(log_tx);
        let (control_tx, _control_rx) = unbounded_channel::<String>();
        let (result_tx, result_rx) = mpsc::channel();

        let handle = thread::spawn(move || {
            let result = run_gateway_tui(log_rx, control_tx);
            let _ = result_tx.send(result);
        });

        let result = result_rx
            .recv_timeout(Duration::from_secs(3))
            .expect("run_gateway_tui did not return within timeout");

        let err = result.expect_err("expected non-interactive TUI startup to fail");
        assert!(
            err.starts_with("failed to enable raw mode:")
                || err.starts_with("failed to enter alternate screen:"),
            "unexpected error prefix: {err}"
        );

        handle.join().expect("tui thread panicked");
    }

    #[test]
    fn pane_style_uses_focused_and_unfocused_colors() {
        assert_eq!(pane_style(true), Style::default().fg(Color::Cyan));
        assert_eq!(pane_style(false), Style::default().fg(Color::DarkGray));
    }
}
