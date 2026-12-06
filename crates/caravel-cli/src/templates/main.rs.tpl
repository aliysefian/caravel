#[tokio::main]
async fn main() -> std::process::ExitCode {
    caravel_cli::run::<{{crate_name}}::App>().await
}
