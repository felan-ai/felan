# Loopback TLS check

Build the example from the workspace. It uses the TLS features selected for the binaries and has no separate Cargo manifest.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/tls-check CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo build --offline --locked -p felan-tls --features websocket --example tls-probe
packaging/tls.sh "$CARGO_TARGET_DIR/debug/examples/tls-probe" native
```

Use `rustls` instead of `native` for a Linux build or a scratch macOS build whose manifests select rustls. The script needs Node 22 and the `openssl` command to make a one-use certificate authority. Neither is a TLS dependency of the shipped binaries. Each attempt starts a fresh process. For HTTPS and WSS the probe rejects the untrusted authority, then accepts it through `NODE_EXTRA_CA_CERTS`. The rustls run also checks each of `SSL_CERT_FILE` and `SSL_CERT_DIR`. Its last case gives an empty certificate file, as on a system without a bundle: the client must still be built, and the handshake must fail. No case installs a crypto provider before calling the same client constructors as the binaries.

The probe has a third mode for a check by hand, which the scripts never use because it needs the network: `tls-probe https://api.openai.com/v1/models public` makes one request to a public host with the system's trust and prints the host and the status it answered with, and `wss://` does the same for a WebSocket handshake. Any status means the host's certificate chain was accepted. No credential is sent.
