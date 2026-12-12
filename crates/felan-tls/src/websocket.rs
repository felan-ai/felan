use tokio::net::TcpStream;
use tokio_tungstenite::{
    Connector, MaybeTlsStream, WebSocketStream, connect_async_tls_with_config,
    tungstenite::{
        Error, client::IntoClientRequest, handshake::client::Response, protocol::WebSocketConfig,
    },
};

pub async fn connect_websocket(
    request: impl IntoClientRequest,
    config: Option<WebSocketConfig>,
) -> Result<(WebSocketStream<MaybeTlsStream<TcpStream>>, Response), Error> {
    let request = request.into_client_request()?;
    let connector = if request.uri().scheme_str() == Some("wss") {
        connector()?
    } else {
        None
    };
    #[allow(clippy::disallowed_methods)]
    connect_async_tls_with_config(request, config, false, connector).await
}

/// The system's TLS with its own trust, unless `NODE_EXTRA_CA_CERTS` adds certificates.
#[cfg(any(target_os = "macos", target_os = "windows"))]
fn connector() -> Result<Option<Connector>, Error> {
    if super::extra_roots().is_empty() {
        return Ok(None);
    }
    let mut builder = native_tls::TlsConnector::builder();
    for cert in super::extra_roots() {
        if let Ok(cert) = native_tls::Certificate::from_der(cert.as_ref()) {
            builder.add_root_certificate(cert);
        }
    }
    Ok(Some(Connector::NativeTls(builder.build().map_err(
        tokio_tungstenite::tungstenite::error::TlsError::from,
    )?)))
}

/// One configuration for the process, with the certificates of `http_client_builder`. The
/// WebSocket library's own way reads the system's bundle again for every connection.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn connector() -> Result<Option<Connector>, Error> {
    use std::sync::{Arc, OnceLock};

    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(Some(Connector::Rustls(config.clone())));
    }
    let mut store = rustls::RootCertStore::empty();
    store.add_parsable_certificates(
        super::system_roots()
            .iter()
            .chain(super::extra_roots())
            .cloned(),
    );
    let config = rustls::ClientConfig::builder_with_provider(super::provider())
        .with_safe_default_protocol_versions()
        .map_err(tokio_tungstenite::tungstenite::error::TlsError::from)?
        .with_root_certificates(store)
        .with_no_client_auth();
    Ok(Some(Connector::Rustls(
        CONFIG.get_or_init(|| Arc::new(config)).clone(),
    )))
}
