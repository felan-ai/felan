# Felan TLS

Use `http_client_builder()` in place of `reqwest::Client::builder()`. It returns the usual reqwest builder, so the caller still owns proxy, timeout and redirect policy. For WebSockets, enable the `websocket` feature and use `connect_websocket(request, config)`. No daemon entry point or test needs to install a provider.

The manifest chooses native-tls on macOS and Windows. Other targets use rustls with ring. Do not select a TLS feature on a consumer's `reqwest` or `tokio-tungstenite` dependency. Cargo combines those features, so doing so can silently add a second backend.

Run `cargo test -p felan-tls --features websocket` and the [loopback probe](../../packaging/tls/README.md) from the workspace root.
