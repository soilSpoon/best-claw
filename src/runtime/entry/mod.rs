mod auth;
mod config;
mod dispatcher;
mod gateway;
mod onboard;
mod pairing;
mod skills;
mod tui;

pub use auth::run_auth_login_command;
pub use config::run_config_check;
#[cfg(test)]
pub(crate) use config::validate_config;
pub use dispatcher::execute_command;
pub use gateway::{run_gateway_command, run_gateway_core_command};
pub use onboard::run_onboard_command;
#[cfg(test)]
pub(crate) use pairing::render_pairing_approve_result;
pub use pairing::{run_pairing_approve, run_pairing_list};
pub use skills::{
    run_skills_add, run_skills_approve, run_skills_find, run_skills_list, run_skills_pending,
    run_skills_remove, run_skills_show, run_skills_update,
};
pub use tui::run_tui_command;
