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
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    super::provider();
    let connector = if request.uri().scheme_str() == Some("wss") && !super::extra_roots().is_empty()
    {
        Some(connector_with_extra_roots()?)
    } else {
        None
    };
    #[allow(clippy::disallowed_methods)]
    connect_async_tls_with_config(request, config, false, connector).await
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn connector_with_extra_roots() -> Result<Connector, Error> {
    let mut builder = native_tls::TlsConnector::builder();
    for cert in super::extra_roots() {
        if let Ok(cert) = native_tls::Certificate::from_der(cert.as_ref()) {
            builder.add_root_certificate(cert);
        }
    }
    Ok(Connector::NativeTls(builder.build().map_err(
        tokio_tungstenite::tungstenite::error::TlsError::from,
    )?))
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn connector_with_extra_roots() -> Result<Connector, Error> {
    use std::sync::{Arc, OnceLock};

    static CONFIG: OnceLock<Arc<rustls::ClientConfig>> = OnceLock::new();
    if let Some(config) = CONFIG.get() {
        return Ok(Connector::Rustls(config.clone()));
    }
    let system_roots;
    let roots = match super::ssl_cert_overrides() {
        Some(roots) => roots,
        None => {
            system_roots = rustls_native_certs::load_native_certs().certs;
            &system_roots
        }
    };
    let mut store = rustls::RootCertStore::empty();
    store.add_parsable_certificates(roots.iter().chain(super::extra_roots()).cloned());
    let config = rustls::ClientConfig::builder_with_provider(super::provider())
        .with_safe_default_protocol_versions()
        .map_err(tokio_tungstenite::tungstenite::error::TlsError::from)?
        .with_root_certificates(store)
        .with_no_client_auth();
    Ok(Connector::Rustls(
        CONFIG.get_or_init(|| Arc::new(config)).clone(),
    ))
}
