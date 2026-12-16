#[tokio::main(worker_threads = 2)]
async fn main() -> anyhow::Result<()> {
    match std::env::args().nth(1).as_deref() {
        Some("audio") => {
            felan_voice_media::run_helper(tokio::io::stdin(), tokio::io::stdout()).await
        }
        Some("keys") => felan_voice_media::run_keys(tokio::io::stdin(), tokio::io::stdout()).await,
        _ => Ok(()),
    }
}
