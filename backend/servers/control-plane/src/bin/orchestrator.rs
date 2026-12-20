//! Local operator interface over canonical workflow v1.
mod developer;

#[tokio::main]
async fn main() -> std::process::ExitCode {
    developer::entry().await
}
