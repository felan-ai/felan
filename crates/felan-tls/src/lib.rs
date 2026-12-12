use reqwest::{Certificate, Client, ClientBuilder};
use rustls_pki_types::{CertificateDer, pem::PemObject};
use std::{env, sync::OnceLock};

#[cfg(feature = "websocket")]
mod websocket;
#[cfg(feature = "websocket")]
pub use websocket::connect_websocket;

pub fn http_client_builder() -> ClientBuilder {
    #[allow(clippy::disallowed_methods)]
    let builder = Client::builder();
    let extra = extra_roots()
        .iter()
        .filter_map(|cert| Certificate::from_der(cert.as_ref()).ok());

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        provider();
        if let Some(roots) = ssl_cert_overrides() {
            return builder.tls_certs_only(
                roots
                    .iter()
                    .filter_map(|cert| Certificate::from_der(cert.as_ref()).ok())
                    .chain(extra),
            );
        }
    }

    builder.tls_certs_merge(extra)
}

/// The rustls provider of the process, which is ring unless something installed another first.
/// Reqwest takes the provider of the process and does not infer one from the features of rustls,
/// so every client goes through here.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    use rustls::crypto::CryptoProvider;
    // rustls deprecates its ring provider because ring has no post-quantum key exchange. The
    // build keeps ring as its one cryptography library, as the original and the macOS build
    // have no such key exchange either.
    #[allow(deprecated)]
    let ring = rustls::crypto::ring::default_provider;
    if CryptoProvider::get_default().is_none() {
        // An error means another thread installed a provider in between.
        let _ = ring().install_default();
    }
    match CryptoProvider::get_default() {
        Some(provider) => provider.clone(),
        None => std::sync::Arc::new(ring()),
    }
}

fn extra_roots() -> &'static [CertificateDer<'static>] {
    static ROOTS: OnceLock<Vec<CertificateDer<'static>>> = OnceLock::new();
    ROOTS.get_or_init(|| {
        env::var_os("NODE_EXTRA_CA_CERTS")
            .and_then(|path| CertificateDer::pem_file_iter(path).ok())
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .collect()
    })
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn ssl_cert_overrides() -> Option<&'static [CertificateDer<'static>]> {
    static ROOTS: OnceLock<Option<Vec<CertificateDer<'static>>>> = OnceLock::new();
    ROOTS
        .get_or_init(|| {
            let has_dir = env::var_os("SSL_CERT_DIR")
                .is_some_and(|paths| env::split_paths(&paths).any(|p| !p.as_os_str().is_empty()));
            (env::var_os("SSL_CERT_FILE").is_some() || has_dir)
                .then(|| rustls_native_certs::load_native_certs().certs)
        })
        .as_deref()
}
