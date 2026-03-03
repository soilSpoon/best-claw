use ratatui::{
    Frame,
    layout::{Constraint, Direction, Layout},
    style::{Color, Style, Stylize},
    text::Line,
    widgets::{Block, Borders, List, ListItem, Paragraph},
};

use super::state::{AppState, FocusPane, InputMode};

fn pane_style(is_focused: bool) -> Style {
    if is_focused {
        Style::default().fg(Color::Cyan)
    } else {
        Style::default().fg(Color::DarkGray)
    }
}

pub fn draw(frame: &mut Frame<'_>, state: &AppState) {
    let area = frame.area();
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
            state.status,
            state.current_model(),
            state.focus,
            state.resource_summary()
        ))
        .fg(Color::Gray),
    ])
    .block(Block::default().borders(Borders::ALL).title("Overview"));
    frame.render_widget(header, rows[0]);

    let cols = Layout::default()
        .direction(Direction::Horizontal)
        .constraints([Constraint::Percentage(35), Constraint::Percentage(65)])
        .split(rows[1]);
    let right = Layout::default()
        .direction(Direction::Vertical)
        .constraints([Constraint::Percentage(58), Constraint::Percentage(42)])
        .split(cols[1]);

    let pairing_items = state
        .pairing_lines(12)
        .into_iter()
        .map(ListItem::new)
        .collect::<Vec<ListItem>>();
    let pairing = List::new(pairing_items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(pane_style(state.focus == FocusPane::Pairing))
            .title("Pending approvals"),
    );
    frame.render_widget(pairing, cols[0]);

    let traffic_items = state
        .traffic_lines(14)
        .into_iter()
        .map(ListItem::new)
        .collect::<Vec<ListItem>>();
    let traffic = List::new(traffic_items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(pane_style(state.focus == FocusPane::Traffic))
            .title("Requests / Responses"),
    );
    frame.render_widget(traffic, right[0]);

    let event_items = state
        .latest_event_lines(10)
        .into_iter()
        .map(ListItem::new)
        .collect::<Vec<ListItem>>();
    let events = List::new(event_items).block(
        Block::default()
            .borders(Borders::ALL)
            .border_style(pane_style(state.focus == FocusPane::Events))
            .title("Gateway Events"),
    );
    frame.render_widget(events, right[1]);

    let help = Line::from(
        "q quit  |  : command  |  Tab focus  |  r refresh resources  |  pending list  |  pairing list  |  pairing approve <code>  |  skills pending  |  skills approve <code>  |  model set <name>  |  auth",
    )
    .fg(Color::DarkGray);
    frame.render_widget(Paragraph::new(help), rows[2]);

    let prompt_prefix = if state.input_mode == InputMode::Command {
        "cmd> "
    } else {
        "press : to enter command"
    };
    let prompt = if state.input_mode == InputMode::Command {
        format!("{prompt_prefix}{}", state.input_buffer)
    } else {
        prompt_prefix.to_string()
    };
    let input_block =
        Block::default()
            .borders(Borders::ALL)
            .title(if state.input_mode == InputMode::Command {
                "Command"
            } else {
                "Input"
            });
    frame.render_widget(Paragraph::new(prompt).block(input_block), rows[3]);
}

#[cfg(test)]
mod tests {
    use ratatui::{Terminal, backend::TestBackend, style::Color};

    use super::{draw, pane_style};
    use crate::tui::state::{AppState, FocusPane, InputMode};

    fn render_lines(state: &AppState) -> Vec<String> {
        let width = 120;
        let height = 30;
        let backend = TestBackend::new(width, height);
        let mut terminal = Terminal::new(backend).expect("terminal should initialize");
        terminal
            .draw(|frame| draw(frame, state))
            .expect("draw should succeed");

        let buffer = terminal.backend().buffer();
        (0..height)
            .map(|y| {
                (0..width)
                    .map(|x| buffer[(x, y)].symbol())
                    .collect::<String>()
            })
            .collect()
    }

    fn contains_fragment(lines: &[String], fragment: &str) -> bool {
        lines.iter().any(|line| line.contains(fragment))
    }

    #[test]
    fn pane_style_uses_expected_colors() {
        assert_eq!(pane_style(true).fg, Some(Color::Cyan));
        assert_eq!(pane_style(false).fg, Some(Color::DarkGray));
    }

    #[test]
    fn draw_normal_mode_renders_input_hint() {
        let state = AppState::default();
        let lines = render_lines(&state);

        assert!(contains_fragment(&lines, "press : to enter command"));
        assert!(contains_fragment(&lines, "Input"));
    }

    #[test]
    fn draw_command_mode_renders_command_prompt() {
        let state = AppState {
            input_mode: InputMode::Command,
            input_buffer: "pairing list".to_string(),
            ..AppState::default()
        };
        let lines = render_lines(&state);

        assert!(contains_fragment(&lines, "cmd> pairing list"));
        assert!(contains_fragment(&lines, "Command"));
    }

    #[test]
    fn draw_with_pairing_focus_renders_focus_in_header() {
        let state = AppState {
            focus: FocusPane::Pairing,
            ..AppState::default()
        };
        let lines = render_lines(&state);

        assert!(contains_fragment(&lines, "focus=Pairing"));
    }

    #[test]
    fn draw_with_traffic_focus_renders_focus_in_header() {
        let state = AppState {
            focus: FocusPane::Traffic,
            ..AppState::default()
        };
        let lines = render_lines(&state);

        assert!(contains_fragment(&lines, "focus=Traffic"));
    }

    #[test]
    fn draw_with_events_focus_renders_focus_in_header() {
        let state = AppState {
            focus: FocusPane::Events,
            ..AppState::default()
        };
        let lines = render_lines(&state);

        assert!(contains_fragment(&lines, "focus=Events"));
    }
}
