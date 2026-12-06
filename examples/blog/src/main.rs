#[tokio::main]
async fn main() -> std::process::ExitCode {
    caravel_cli::run::<blog::Blog>().await
}
