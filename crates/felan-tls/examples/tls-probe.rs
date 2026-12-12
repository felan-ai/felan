use felan_tls::{connect_websocket, http_client_builder};
use std::{error::Error, io::ErrorKind, time::Duration};
use tokio_tungstenite::tungstenite::Error as WebSocketError;

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let url = args.next().ok_or("Missing loopback URL")?;
    let reject = match args.next().as_deref() {
        Some("reject") => true,
        Some("accept") => false,
        _ => return Err("Expected accept or reject".into()),
    };
    let url = reqwest::Url::parse(&url)?;
    if url.host_str() != Some("127.0.0.1") {
        return Err("The probe only accepts 127.0.0.1".into());
    }
    let limit = Duration::from_secs(5);
    match url.scheme() {
        "https" => {
            let response = http_client_builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .timeout(limit)
                .build()?
                .get(url)
                .send()
                .await;
            if reject {
                match response {
                    Err(error) if error.is_connect() => {}
                    Err(error) => return Err(error.into()),
                    Ok(_) => return Err("HTTPS accepted an unknown CA".into()),
                }
            } else if response?.error_for_status()?.text().await? != "felan\n" {
                return Err("Unexpected HTTPS body".into());
            }
        }
        "wss" => {
            let response =
                tokio::time::timeout(limit, connect_websocket(url.as_str(), None)).await?;
            if reject {
                match response {
                    Err(WebSocketError::Tls(_)) => {}
                    Err(WebSocketError::Io(error)) if error.kind() == ErrorKind::InvalidData => {}
                    Err(error) => return Err(error.into()),
                    Ok(_) => return Err("WSS accepted an unknown CA".into()),
                }
            } else if response?.1.status().as_u16() != 101 {
                return Err("Unexpected WebSocket upgrade status".into());
            }
        }
        _ => return Err("The probe only accepts HTTPS or WSS".into()),
    }
    Ok(())
}
