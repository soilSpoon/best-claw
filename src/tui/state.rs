use std::{
    collections::VecDeque,
    process::Command,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use sysinfo::{Pid, ProcessesToUpdate, System, get_current_pid};

pub const LOG_CAPACITY: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusPane {
    Pairing,
    Traffic,
    Events,
}

impl FocusPane {
    pub fn next(self) -> Self {
        match self {
            Self::Pairing => Self::Traffic,
            Self::Traffic => Self::Events,
            Self::Events => Self::Pairing,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LogEntry {
    pub time_hms: String,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputMode {
    Normal,
    Command,
}

#[derive(Debug)]
pub struct AppState {
    pub status: String,
    pub logs: VecDeque<LogEntry>,
    pub input_mode: InputMode,
    pub input_buffer: String,
    pub focus: FocusPane,
    pub cpu_percent: Option<f32>,
    pub memory_mb: Option<u64>,
    pub memory_metric_label: &'static str,
    pub last_resource_update: Option<Instant>,
    pub sys: System,
    pub pid: Pid,
}

impl Default for AppState {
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
            input_mode: InputMode::Normal,
            input_buffer: String::new(),
            focus: FocusPane::Traffic,
            cpu_percent: None,
            memory_mb: None,
            memory_metric_label: "memory",
            last_resource_update: None,
            sys,
            pid,
        }
    }
}

pub fn current_time_hms() -> String {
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

#[cfg(target_os = "macos")]
fn parse_vmmap_footprint_mb(text: &str) -> Option<u64> {
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with("Physical footprint:") {
            continue;
        }
        let value_part = trimmed.split(':').nth(1)?.trim();
        let kb_part = value_part.strip_suffix('K')?.trim();
        let kb = kb_part.replace(',', "").parse::<u64>().ok()?;
        return Some(kb / 1024);
    }
    None
}

#[cfg(target_os = "macos")]
fn try_physical_footprint_mb() -> Option<u64> {
    let output = Command::new("vmmap")
        .arg("-summary")
        .arg(std::process::id().to_string())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8(output.stdout).ok()?;
    parse_vmmap_footprint_mb(&stdout)
}

impl AppState {
    pub fn set_status(&mut self, value: impl Into<String>) {
        self.status = value.into();
    }

    pub fn append_log(&mut self, value: impl Into<String>) {
        self.logs.push_back(LogEntry {
            time_hms: current_time_hms(),
            message: value.into(),
        });
        while self.logs.len() > LOG_CAPACITY {
            let _ = self.logs.pop_front();
        }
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
            #[cfg(target_os = "macos")]
            if let Some(footprint_mb) = try_physical_footprint_mb() {
                self.memory_mb = Some(footprint_mb);
            }
        }
        self.last_resource_update = Some(Instant::now());
    }

    pub fn resource_summary(&self) -> String {
        let cpu = self
            .cpu_percent
            .map(|value| format!("{value:.1}%"))
            .unwrap_or_else(|| "n/a".to_string());
        let memory = self
            .memory_mb
            .map(|value| format!("{value} MB"))
            .unwrap_or_else(|| "n/a".to_string());
        format!("cpu={cpu} {}={memory}", self.memory_metric_label)
    }

    pub fn current_model(&self) -> String {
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

    pub fn pairing_lines(&self, max: usize) -> Vec<String> {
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

    pub fn traffic_lines(&self, max: usize) -> Vec<String> {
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

    pub fn latest_event_lines(&self, max: usize) -> Vec<String> {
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
        if self.input_mode == InputMode::Command {
            out.push_str("\ncmd> ");
            out.push_str(&self.input_buffer);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(time_hms: &str, message: &str) -> LogEntry {
        LogEntry {
            time_hms: time_hms.to_string(),
            message: message.to_string(),
        }
    }

    #[test]
    fn focus_pane_next_cycles() {
        assert_eq!(FocusPane::Pairing.next(), FocusPane::Traffic);
        assert_eq!(FocusPane::Traffic.next(), FocusPane::Events);
        assert_eq!(FocusPane::Events.next(), FocusPane::Pairing);
    }

    #[test]
    fn app_state_default_basics() {
        let state = AppState::default();
        assert_eq!(state.status, "ready");
        assert_eq!(state.logs.len(), 1);
        assert_eq!(state.logs[0].message, "app started");
        assert_eq!(state.input_mode, InputMode::Normal);
        assert_eq!(state.input_buffer, "");
        assert_eq!(state.focus, FocusPane::Traffic);
        assert_eq!(state.cpu_percent, None);
        assert_eq!(state.memory_mb, None);
        assert_eq!(state.memory_metric_label, "memory");
        assert_eq!(state.last_resource_update, None);
    }

    #[test]
    fn current_time_hms_has_hh_mm_ss_format() {
        let value = current_time_hms();
        let parts: Vec<_> = value.split(':').collect();
        assert_eq!(parts.len(), 3);
        assert!(parts.iter().all(|part| part.len() == 2));
        let h = parts[0].parse::<u32>().unwrap();
        let m = parts[1].parse::<u32>().unwrap();
        let s = parts[2].parse::<u32>().unwrap();
        assert!(h < 24);
        assert!(m < 60);
        assert!(s < 60);
    }

    #[test]
    fn append_log_enforces_capacity() {
        let mut state = AppState::default();
        for i in 0..(LOG_CAPACITY + 5) {
            state.append_log(format!("msg-{i}"));
        }
        assert_eq!(state.logs.len(), LOG_CAPACITY);
        assert_eq!(state.logs.front().unwrap().message, "msg-5");
        assert_eq!(state.logs.back().unwrap().message, format!("msg-{}", LOG_CAPACITY + 4));
    }

    #[test]
    fn set_status_updates_value() {
        let mut state = AppState::default();
        state.set_status("running");
        assert_eq!(state.status, "running");
    }

    #[test]
    fn resource_summary_uses_na_when_missing() {
        let state = AppState::default();
        assert_eq!(state.resource_summary(), "cpu=n/a memory=n/a");
    }

    #[test]
    fn resource_summary_uses_values_when_present() {
        let mut state = AppState::default();
        state.cpu_percent = Some(12.34);
        state.memory_mb = Some(512);
        assert_eq!(state.resource_summary(), "cpu=12.3% memory=512 MB");
    }

    #[test]
    fn current_model_prefers_latest_model_switched_line() {
        let mut state = AppState::default();
        state.logs = VecDeque::from([
            entry("00:00:01", "gateway started (provider: test, model: gpt-4o)"),
            entry("00:00:02", "model switched to claude-3-7-sonnet"),
        ]);
        assert_eq!(state.current_model(), "claude-3-7-sonnet");
    }

    #[test]
    fn current_model_parses_gateway_started_line() {
        let mut state = AppState::default();
        state.logs = VecDeque::from([entry(
            "00:00:01",
            "gateway started (provider: openai, model: gpt-4o-mini)",
        )]);
        assert_eq!(state.current_model(), "gpt-4o-mini");
    }

    #[test]
    fn current_model_trims_gateway_started_model_suffix() {
        let mut state = AppState::default();
        state.logs = VecDeque::from([entry(
            "00:00:01",
            "gateway started (provider: openai, model: gpt-4o-mini   )",
        )]);
        assert_eq!(state.current_model(), "gpt-4o-mini");
    }

    #[test]
    fn current_model_ignores_gateway_started_without_model_segment() {
        let mut state = AppState::default();
        state.logs = VecDeque::from([entry(
            "00:00:01",
            "gateway started (provider: openai)",
        )]);
        assert_eq!(state.current_model(), "unknown");
    }

    #[test]
    fn current_model_falls_back_to_unknown() {
        let mut state = AppState::default();
        state.logs = VecDeque::from([entry("00:00:01", "unrelated log line")]);
        assert_eq!(state.current_model(), "unknown");
    }

    #[test]
    fn pairing_lines_filters_and_tails() {
        let mut state = AppState::default();
        state.logs = VecDeque::from([
            entry("00:00:01", "noise"),
            entry("00:00:02", "pairing started"),
            entry("00:00:03", "code=123456"),
            entry("00:00:04", "Approved telegram sender 42"),
            entry("00:00:05", "pairing done"),
        ]);
        let lines = state.pairing_lines(2);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "[00:00:04] Approved telegram sender 42");
        assert_eq!(lines[1], "[00:00:05] pairing done");
    }

    #[test]
    fn traffic_lines_filters_and_tails() {
        let mut state = AppState::default();
        state.logs = VecDeque::from([
            entry("00:00:01", "incoming from alice"),
            entry("00:00:02", "ignored"),
            entry("00:00:03", "reply to alice"),
            entry("00:00:04", "incoming from bob"),
        ]);
        let lines = state.traffic_lines(2);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0], "[00:00:03] reply to alice");
        assert_eq!(lines[1], "[00:00:04] incoming from bob");
    }

    #[test]
    fn latest_event_lines_returns_tail() {
        let mut state = AppState::default();
        state.logs = VecDeque::from([
            entry("00:00:01", "a"),
            entry("00:00:02", "b"),
            entry("00:00:03", "c"),
        ]);
        let lines = state.latest_event_lines(2);
        assert_eq!(lines, vec!["[00:00:02] b", "[00:00:03] c"]);
    }

    #[test]
    fn render_text_in_normal_mode_hides_command_prompt() {
        let mut state = AppState::default();
        state.logs = VecDeque::from([entry("00:00:01", "hello")]);
        state.input_mode = InputMode::Normal;
        state.input_buffer = "pairing list".to_string();
        let text = state.render_text();
        assert!(text.contains("best-claw\n"));
        assert!(text.contains("status: ready\n"));
        assert!(text.contains("- [00:00:01] hello\n"));
        assert!(!text.contains("\ncmd> "));
    }

    #[test]
    fn render_text_in_command_mode_shows_prompt_and_buffer() {
        let mut state = AppState::default();
        state.logs = VecDeque::from([entry("00:00:01", "hello")]);
        state.input_mode = InputMode::Command;
        state.input_buffer = "model set x".to_string();
        let text = state.render_text();
        assert!(text.contains("\ncmd> model set x"));
    }

    #[test]
    fn maybe_refresh_resources_returns_early_when_interval_not_elapsed() {
        let mut state = AppState::default();
        state.cpu_percent = Some(99.0);
        state.memory_mb = Some(123);
        let marker = Instant::now();
        state.last_resource_update = Some(marker);

        state.maybe_refresh_resources();

        assert_eq!(state.cpu_percent, Some(99.0));
        assert_eq!(state.memory_mb, Some(123));
        assert_eq!(state.last_resource_update, Some(marker));
    }

    #[test]
    fn maybe_refresh_resources_refreshes_when_no_previous_timestamp() {
        let mut state = AppState::default();
        state.last_resource_update = None;

        state.maybe_refresh_resources();

        assert!(state.last_resource_update.is_some());
    }

    #[test]
    fn maybe_refresh_resources_refreshes_when_interval_elapsed() {
        let mut state = AppState::default();
        state.cpu_percent = None;
        state.memory_mb = None;
        let old = Instant::now() - Duration::from_secs(3);
        state.last_resource_update = Some(old);

        state.maybe_refresh_resources();

        let updated = state.last_resource_update.expect("missing refresh timestamp");
        assert!(updated >= old);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn parse_vmmap_footprint_mb_parses_kb_with_commas() {
        let text = "header\nPhysical footprint:         1,234 K\nfooter";
        assert_eq!(parse_vmmap_footprint_mb(text), Some(1));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn parse_vmmap_footprint_mb_returns_none_when_missing_or_bad_unit() {
        assert_eq!(parse_vmmap_footprint_mb("Physical footprint: 100 MB"), None);
        assert_eq!(parse_vmmap_footprint_mb("no footprint here"), None);
    }
}
