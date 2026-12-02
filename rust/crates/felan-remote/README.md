# Felan remote connector

## WebSocket client choice

The TypeScript client speaks Phoenix JSON over a single WebSocket. A Supabase SDK would duplicate the connector's token, join and reconnect rules. `tokio-tungstenite` exposes frames and close notifications directly, and `felan-models-responses` already uses version 0.30 with `native-tls`. This crate uses the same version and TLS backend. [crates.io](https://crates.io/crates/tokio-tungstenite) reported 391,672,409 downloads and a July 2026 release. The maintained repository is [snapview/tokio-tungstenite](https://github.com/snapview/tokio-tungstenite).

## Using the library

Pass the current `felan_store::ControlDatabase` and a `daemon::Daemon` implementation to `Connector::new`. The daemon supplies session metadata, snapshots, paged history, resources and command admission. Return `None` for a snapshot when the session is not resident. `metadata` may return a deleted session until its unshare row reaches the platform. For skills under the user directory, supply `home` with the session metadata. The connector does not inspect the user's home directory.

`Connector::pairing` creates a device-code flow. Show the user code and verification URIs from `start`, never the device code. `wait` polls until approval or expiry. Drop the future to cancel. The caller saves only the approved credential with its secret-storage provider, under namespace `remote`, key `pat`. A failed or cancelled pairing must leave the existing credential intact.

`Connector::run` takes a credential and an event source. It reads projection, residency, sharing and drain events from a bounded Tokio channel. Closing the channel stops the connector. Run it on a local task that can borrow the database. A remote command goes through `Daemon::submit`. A `dispatching` journal entry requires a retained request on replay unless the daemon marked it deferred before admission. A `completed` journal entry supplies the outcome without calling `submit` again. The connector forgets it after platform acknowledgement or a terminal conflict.

Pairing and token HTTP requests do not follow redirects. The connector exchanges a credential for a bearer token. It does not own an ES256 signing key. The platform signs the JWT and verifies it on use. The connector caches the token until `refreshAt`, and cannot reuse an expired token on a failed refresh. It checks the host ID and the Supabase endpoint before sending refreshed credentials to an existing platform client.

## Reference tests

`cargo test -p felan-remote` needs neither Node nor credentials. The connector replay starts one loopback listener for HTTP and WebSocket requests. It compares all 17 HTTP methods, paths, connector headers and raw bodies. It checks three upgrade paths and all six outgoing Phoenix frames against the recording. The server sends the seven recorded incoming frames. Only the ephemeral listener origin in the service response changes. The test publishes four events for a running session and checks the raw SQLite outbox, session and journal data. It closes the first socket after token renewal. It refuses the first command completion with HTTP 503. On restart a fresh connector opens the same database, sends the same outcome, and leaves the admission count at one.

The outbox replay compares five checkpoints with TypeScript, including sequence reassignment after the platform cursor moves ahead. The content replay checks three changes, task details, a session row and seven streams with Unicode or split credentials.

Regenerate with Node 22.23.4 from this crate:

```sh
node tests/generate.mjs
node tests/generate-content.mjs
```

The generator imports the built TypeScript connector. It starts no daemon. It creates a new EC key and fixture-only credentials on every run. Its loopback server checks the ES256 signatures and 900-second lifetimes. The fixture includes the public key but never the private key. The generator lets the Supabase client reconnect before the connector's fallback rejoin timer runs. Without a fixed ordering, both TypeScript timers can replace the same channel. The Rust client has one reconnect owner.

## Not ported

- The daemon operations `remote.status` and `remote.configure`, OS credential storage and the browser UI are outside this library. The caller must enforce `host.json` management of sharing settings, persist credentials and present stop diagnostics. The library has per-session sharing and remote settings storage, but not the complete TypeScript host-default transition and project management workflow.
- Socket text broadcasts use sanitized chunks of up to 32 KiB. They do not yet coalesce deltas over a 250 ms window or retire idle channels after 60 seconds. A reconnect drops display text instead of replaying it. Live binary broadcasts are not part of the recorded command-channel exchange.
- Oversized changes that could fit after shortening individual text leaves are currently counted as skipped. Task-detail retries do not yet have a separate backoff or a rejected-payload cache. Unreadable settings or session records fail closed rather than moving to quarantine. Repeated publication HTTP 403 responses do not yet block only the affected session.
- Replay covers the accepted cancel command and loss of its completion acknowledgement. It does not establish parity for every error body, calendar date syntax, create-with-prompt crash point or concurrent host configuration change. There is no live-platform test.

## Timing differences

Outbox appends commit synchronously in one SQLite transaction per call. The original buffers appends until the next JavaScript event-loop pass. The stored row and cursor formats are unchanged. Rust can report an append failure to the caller before it returns. Token, RPC and channel operations share a serial owner. HTTP requests have a 15-second deadline. Protocol errors never include a remote body or a URL containing a credential.
