# Felan TLS

Use `http_client_builder()` in place of `reqwest::Client::builder()`. It returns the usual reqwest builder, so the caller still owns proxy, timeout and redirect policy. For WebSockets, enable the `websocket` feature and use `connect_websocket(request, config)`. No daemon entry point or test needs to install a provider.

The manifest chooses native-tls on macOS and Windows. Other targets use rustls with ring. Do not select a TLS feature on a consumer's `reqwest` or `tokio-tungstenite` dependency. Cargo combines those features, so doing so can silently add a second backend.

Run `cargo test -p felan-tls --features websocket` and the [loopback probe](../../packaging/tls/README.md) from the workspace root.

Keep a client that outlives one request in a `PerRuntime`: `static CLIENT: felan_tls::PerRuntime<Result<Client, String>> = felan_tls::PerRuntime::new();` and `CLIENT.get_or_init(build)`. Each Tokio runtime then has its own client and its own pooled connections. A connection is read by the runtime that opened it, so a client shared between the daemon's worker threads costs a wake across threads for every chunk of a reply.
