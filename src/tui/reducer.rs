use super::{
    action::{Action, Effect},
    state::{AppState, InputMode},
};

pub fn reduce(state: &mut AppState, action: Action) -> (bool, Vec<Effect>) {
    match action {
        Action::Quit => (false, Vec::new()),
        Action::RotateFocus => {
            state.focus = state.focus.next();
            (true, Vec::new())
        }
        Action::EnterCommandMode => {
            state.input_mode = InputMode::Command;
            state.input_buffer.clear();
            (true, Vec::new())
        }
        Action::CancelCommandMode => {
            state.input_mode = InputMode::Normal;
            state.input_buffer.clear();
            (true, Vec::new())
        }
        Action::SubmitCommand => {
            let command = state.input_buffer.trim().to_string();
            state.input_mode = InputMode::Normal;
            state.input_buffer.clear();
            if command.is_empty() {
                return (true, Vec::new());
            }
            state.append_log(format!("> {command}"));
            (true, vec![Effect::SendControl(command)])
        }
        Action::InputChar(ch) => {
            state.input_buffer.push(ch);
            (true, Vec::new())
        }
        Action::DeleteChar => {
            state.input_buffer.pop();
            (true, Vec::new())
        }
        Action::LogLine(line) => {
            state.append_log(line);
            (true, Vec::new())
        }
        Action::RefreshResources => {
            state.refresh_resources();
            (true, Vec::new())
        }
        Action::Tick => (true, Vec::new()),
        Action::Noop => (true, Vec::new()),
    }
}

#[cfg(test)]
mod tests {
    use crate::tui::{
        action::{Action, Effect},
        reducer::reduce,
        state::{AppState, FocusPane, InputMode},
    };

    #[test]
    fn submit_command_emits_effect_and_resets_mode() {
        let mut state = AppState {
            input_mode: InputMode::Command,
            input_buffer: "pairing list".to_string(),
            ..AppState::default()
        };

        let (running, effects) = reduce(&mut state, Action::SubmitCommand);

        assert!(running);
        assert_eq!(state.input_mode, InputMode::Normal);
        assert!(state.input_buffer.is_empty());
        assert_eq!(
            effects,
            vec![Effect::SendControl("pairing list".to_string())]
        );
    }

    #[test]
    fn submit_empty_command_emits_no_effect() {
        let mut state = AppState {
            input_mode: InputMode::Command,
            input_buffer: "   ".to_string(),
            ..AppState::default()
        };

        let (running, effects) = reduce(&mut state, Action::SubmitCommand);

        assert!(running);
        assert!(effects.is_empty());
        assert_eq!(state.input_mode, InputMode::Normal);
    }

    #[test]
    fn quit_stops_loop() {
        let mut state = AppState::default();
        let (running, effects) = reduce(&mut state, Action::Quit);
        assert!(!running);
        assert!(effects.is_empty());
    }

    #[test]
    fn rotate_focus_moves_to_next_pane() {
        let mut state = AppState {
            focus: FocusPane::Traffic,
            ..AppState::default()
        };

        let (running, effects) = reduce(&mut state, Action::RotateFocus);

        assert!(running);
        assert!(effects.is_empty());
        assert_eq!(state.focus, FocusPane::Events);
    }

    #[test]
    fn enter_command_mode_sets_mode_and_clears_buffer() {
        let mut state = AppState {
            input_buffer: "abc".to_string(),
            ..AppState::default()
        };

        let (running, effects) = reduce(&mut state, Action::EnterCommandMode);

        assert!(running);
        assert!(effects.is_empty());
        assert_eq!(state.input_mode, InputMode::Command);
        assert!(state.input_buffer.is_empty());
    }

    #[test]
    fn cancel_command_mode_sets_normal_and_clears_buffer() {
        let mut state = AppState {
            input_mode: InputMode::Command,
            input_buffer: "abc".to_string(),
            ..AppState::default()
        };

        let (running, effects) = reduce(&mut state, Action::CancelCommandMode);

        assert!(running);
        assert!(effects.is_empty());
        assert_eq!(state.input_mode, InputMode::Normal);
        assert!(state.input_buffer.is_empty());
    }

    #[test]
    fn input_char_appends_to_buffer() {
        let mut state = AppState {
            input_buffer: "ab".to_string(),
            ..AppState::default()
        };

        let (running, effects) = reduce(&mut state, Action::InputChar('c'));

        assert!(running);
        assert!(effects.is_empty());
        assert_eq!(state.input_buffer, "abc");
    }

    #[test]
    fn delete_char_removes_last_char() {
        let mut state = AppState {
            input_buffer: "abc".to_string(),
            ..AppState::default()
        };

        let (running, effects) = reduce(&mut state, Action::DeleteChar);

        assert!(running);
        assert!(effects.is_empty());
        assert_eq!(state.input_buffer, "ab");
    }

    #[test]
    fn delete_char_on_empty_buffer_is_noop() {
        let mut state = AppState::default();

        let (running, effects) = reduce(&mut state, Action::DeleteChar);

        assert!(running);
        assert!(effects.is_empty());
        assert!(state.input_buffer.is_empty());
    }

    #[test]
    fn log_line_appends_to_log() {
        let mut state = AppState::default();
        let before = state.logs.len();

        let (running, effects) = reduce(&mut state, Action::LogLine("hello".to_string()));

        assert!(running);
        assert!(effects.is_empty());
        assert_eq!(state.logs.len(), before + 1);
        assert_eq!(
            state.logs.back().map(|line| line.message.as_str()),
            Some("hello")
        );
    }

    #[test]
    fn refresh_resources_updates_timestamp() {
        let mut state = AppState {
            last_resource_update: None,
            ..AppState::default()
        };

        let (running, effects) = reduce(&mut state, Action::RefreshResources);

        assert!(running);
        assert!(effects.is_empty());
        assert!(state.last_resource_update.is_some());
    }

    #[test]
    fn tick_is_noop_for_resources() {
        let mut state = AppState::default();
        let marker = std::time::Instant::now();
        state.last_resource_update = Some(marker);

        let (running, effects) = reduce(&mut state, Action::Tick);

        assert!(running);
        assert!(effects.is_empty());
        assert_eq!(state.last_resource_update, Some(marker));
    }

    #[test]
    fn noop_keeps_running_with_no_effect() {
        let mut state = AppState::default();

        let (running, effects) = reduce(&mut state, Action::Noop);

        assert!(running);
        assert!(effects.is_empty());
    }
}
