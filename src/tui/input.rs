use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

use super::{
    action::Action,
    state::{AppState, InputMode},
};

pub fn map_event(state: &AppState, event: Event) -> Option<Action> {
    let Event::Key(key) = event else {
        return None;
    };
    Some(map_key_event(state, key))
}

fn map_key_event(state: &AppState, key: KeyEvent) -> Action {
    match state.input_mode {
        InputMode::Normal => match (key.code, key.modifiers) {
            (KeyCode::Char('q'), KeyModifiers::NONE) => Action::Quit,
            (KeyCode::Char(':'), KeyModifiers::NONE) => Action::EnterCommandMode,
            (KeyCode::Tab, KeyModifiers::NONE) => Action::RotateFocus,
            (KeyCode::Char('r'), KeyModifiers::NONE) => Action::RefreshResources,
            _ => Action::Noop,
        },
        InputMode::Command => match key.code {
            KeyCode::Esc => Action::CancelCommandMode,
            KeyCode::Enter => Action::SubmitCommand,
            KeyCode::Backspace => Action::DeleteChar,
            KeyCode::Char(ch) => Action::InputChar(ch),
            _ => Action::Noop,
        },
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{Event, KeyCode, KeyEvent, KeyModifiers};

    use super::map_event;
    use crate::tui::{
        action::Action,
        state::{AppState, InputMode},
    };

    #[test]
    fn non_key_event_maps_to_none() {
        let state = AppState::default();
        let action = map_event(&state, Event::Resize(80, 24));
        assert_eq!(action, None);
    }

    #[test]
    fn normal_mode_q_maps_to_quit() {
        let state = AppState::default();
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
        );
        assert_eq!(action, Some(Action::Quit));
    }

    #[test]
    fn normal_mode_colon_enters_command_mode() {
        let state = AppState::default();
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Char(':'), KeyModifiers::NONE)),
        );
        assert_eq!(action, Some(Action::EnterCommandMode));
    }

    #[test]
    fn normal_mode_tab_rotates_focus() {
        let state = AppState::default();
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
        );
        assert_eq!(action, Some(Action::RotateFocus));
    }

    #[test]
    fn normal_mode_other_key_is_noop() {
        let state = AppState::default();
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert_eq!(action, Some(Action::Noop));
    }

    #[test]
    fn normal_mode_r_maps_to_refresh_resources() {
        let state = AppState::default();
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE)),
        );
        assert_eq!(action, Some(Action::RefreshResources));
    }

    #[test]
    fn normal_mode_q_with_modifier_is_noop() {
        let state = AppState::default();
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::SHIFT)),
        );
        assert_eq!(action, Some(Action::Noop));
    }

    #[test]
    fn command_mode_q_becomes_input_char() {
        let state = AppState {
            input_mode: InputMode::Command,
            ..AppState::default()
        };
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE)),
        );
        assert_eq!(action, Some(Action::InputChar('q')));
    }

    #[test]
    fn command_mode_enter_submits_command() {
        let state = AppState {
            input_mode: InputMode::Command,
            ..AppState::default()
        };
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)),
        );
        assert_eq!(action, Some(Action::SubmitCommand));
    }

    #[test]
    fn command_mode_esc_cancels() {
        let state = AppState {
            input_mode: InputMode::Command,
            ..AppState::default()
        };
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE)),
        );
        assert_eq!(action, Some(Action::CancelCommandMode));
    }

    #[test]
    fn command_mode_backspace_deletes_char() {
        let state = AppState {
            input_mode: InputMode::Command,
            ..AppState::default()
        };
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)),
        );
        assert_eq!(action, Some(Action::DeleteChar));
    }

    #[test]
    fn command_mode_other_key_is_noop() {
        let state = AppState {
            input_mode: InputMode::Command,
            ..AppState::default()
        };
        let action = map_event(
            &state,
            Event::Key(KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE)),
        );
        assert_eq!(action, Some(Action::Noop));
    }
}
