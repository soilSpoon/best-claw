#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().collect();
    let exit_code = best_claw::app::run(args).await;
    std::process::exit(exit_code);
}
