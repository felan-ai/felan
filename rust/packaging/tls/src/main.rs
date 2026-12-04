use std::{error::Error, time::Instant};

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    #[cfg(feature = "ring")]
    rustls::crypto::ring::default_provider()
        .install_default()
        .map_err(|_| "A TLS crypto provider was already installed")?;

    let mut args = std::env::args().skip(1);
    let url = args.next().ok_or("Missing loopback URL")?;
    if !url.starts_with("https://127.0.0.1:") {
        return Err("The probe only accepts loopback HTTPS".into());
    }
    let mode = args.next().ok_or("Missing probe mode")?;
    if !matches!(mode.as_str(), "reuse" | "fresh" | "reject") {
        return Err("Unknown probe mode".into());
    }
    let trials: u32 = args.next().ok_or("Missing trial count")?.parse()?;
    let build_client = || {
        reqwest::Client::builder()
            .no_proxy()
            .http1_only()
            .timeout(std::time::Duration::from_secs(5))
            .pool_max_idle_per_host(if mode == "fresh" { 0 } else { 1 })
            .build()
    };
    let client = build_client()?;
    for _ in 0..trials {
        let fresh;
        let client = if mode == "fresh" {
            fresh = build_client()?;
            &fresh
        } else {
            &client
        };
        let start = Instant::now();
        let response = client.get(&url).send().await;
        if mode == "reject" {
            return match response {
                Ok(_) => Err("The client trusted an unknown CA".into()),
                Err(error) if error.is_connect() => {
                    println!("Rejected unknown CA");
                    Ok(())
                }
                Err(error) => Err(error.into()),
            };
        }
        if response?.error_for_status()?.text().await? != "felan\n" {
            return Err("Unexpected loopback response".into());
        }
        println!("{:.6}", start.elapsed().as_secs_f64() * 1000.0);
    }
    Ok(())
}
