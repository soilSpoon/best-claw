use crate::core::{app::AppBuilder, command::Command};

pub async fn execute_command(command: Command) -> (i32, String) {
    let core = AppBuilder::new().build();
    core.dispatch(command).await
}
