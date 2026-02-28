use crate::tui::AppState;

pub async fn run_tui_command() -> (i32, String) {
    let state = AppState::default();
    (0, state.render_text())
}
