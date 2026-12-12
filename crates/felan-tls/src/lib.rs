use reqwest::{Certificate, Client, ClientBuilder};
use rustls_pki_types::{CertificateDer, pem::PemObject};
use std::{
    env,
    sync::{Mutex, OnceLock},
};

#[cfg(feature = "websocket")]
mod websocket;
#[cfg(feature = "websocket")]
pub use websocket::connect_websocket;

/// One value for each Tokio runtime, built when that runtime first asks for it.
///
/// A pooled connection is driven by the runtime that opened it. A client that the daemon's
/// worker threads shared would read a reply on another thread than the session that asked for
/// it, with a wake across threads for every chunk. Keep a client that outlives one request here.
pub struct PerRuntime<T> {
    values: Mutex<Vec<(Option<tokio::runtime::Id>, T)>>,
}

impl<T> PerRuntime<T> {
    pub const fn new() -> Self {
        Self {
            values: Mutex::new(Vec::new()),
        }
    }
}

impl<T> Default for PerRuntime<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Clone> PerRuntime<T> {
    /// The value of the calling task's runtime. Callers outside a runtime share one value.
    pub fn get_or_init(&self, build: impl FnOnce() -> T) -> T {
        let runtime = tokio::runtime::Handle::try_current()
            .ok()
            .map(|handle| handle.id());
        let mut values = self.values.lock().unwrap();
        if let Some((_, value)) = values.iter().find(|(key, _)| *key == runtime) {
            return value.clone();
        }
        let value = build();
        values.push((runtime, value.clone()));
        value
    }
}

pub fn http_client_builder() -> ClientBuilder {
    #[allow(clippy::disallowed_methods)]
    let builder = Client::builder();
    let extra = extra_roots()
        .iter()
        .filter_map(|cert| Certificate::from_der(cert.as_ref()).ok());

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        provider();
        // Reqwest's own way to the system's certificates refuses to build a client when the
        // system has none, which stopped the daemon at its start in an image without a
        // certificate bundle, and it reads the bundle again for every client. With the list
        // given here such a client is built, and its HTTPS requests fail on the certificate.
        builder.tls_certs_only(
            system_roots()
                .iter()
                .filter_map(|cert| Certificate::from_der(cert.as_ref()).ok())
                .chain(extra),
        )
    }
    #[cfg(any(target_os = "macos", target_os = "windows"))]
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

/// The certificates the system trusts, read once and empty when it has none. `SSL_CERT_FILE` and
/// `SSL_CERT_DIR` replace the system's locations, as they do for OpenSSL.
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn system_roots() -> &'static [CertificateDer<'static>] {
    static ROOTS: OnceLock<Vec<CertificateDer<'static>>> = OnceLock::new();
    ROOTS.get_or_init(|| rustls_native_certs::load_native_certs().certs)
}

#[cfg(test)]
mod tests {
    use super::PerRuntime;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn each_runtime_has_its_own_value() {
        let values = PerRuntime::new();
        let built = AtomicUsize::new(0);
        let next = || built.fetch_add(1, Ordering::Relaxed);
        let runtime = || {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
        };
        let outside = values.get_or_init(next);
        assert_eq!(values.get_or_init(next), outside);
        let (first, second) = (runtime(), runtime());
        let in_first = first.block_on(async { values.get_or_init(next) });
        let in_second = second.block_on(async { values.get_or_init(next) });
        assert_ne!(in_first, outside);
        assert_ne!(in_second, in_first);
        assert_eq!(first.block_on(async { values.get_or_init(next) }), in_first);
        assert_eq!(built.load(Ordering::Relaxed), 3);
    }
}
