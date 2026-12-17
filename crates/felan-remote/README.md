# Felan remote connector

## WebSocket client choice

The TypeScript client speaks Phoenix JSON over a single WebSocket. A Supabase SDK would duplicate the connector's token, join and reconnect rules. `tokio-tungstenite` exposes frames and close notifications directly, and `felan-models-responses` already uses version 0.30 with `native-tls`. This crate uses the same version and TLS backend. [crates.io](https://crates.io/crates/tokio-tungstenite) reported 391,672,409 downloads and a July 2026 release. The maintained repository is [snapview/tokio-tungstenite](https://github.com/snapview/tokio-tungstenite).

## Using the library

Pass the current `felan_store::ControlDatabase` and a `daemon::Daemon` implementation to `Connector::new`. The daemon supplies session metadata, snapshots, paged history, resources and command admission. Return `None` for a snapshot when the session is not resident. `metadata` may return a deleted session until its unshare row reaches the platform. For skills under the user directory, supply `home` with the session metadata. The connector does not inspect the user's home directory.

`Connector::pairing` creates a device-code flow. Show the user code and verification URIs from `start`, never the device code. `wait` polls until approval or expiry. Drop the future to cancel. The caller saves only the approved credential with its secret-storage provider, under namespace `remote`, key `pat`. A failed or cancelled pairing must leave the existing credential intact.

`Connector::run` takes a credential and an event source. It reads projection, residency, sharing and drain events from a bounded Tokio channel. Closing the channel stops the connector. Run it on a local task that can borrow the database. A remote command goes through `Daemon::submit`. A `dispatching` journal entry requires a retained request on replay unless the daemon marked it deferred before admission. A `completed` journal entry supplies the outcome without calling `submit` again. The connector forgets it after platform acknowledgement or a terminal conflict.

Pass the host's `remote` configuration in `Options::remote`. With this override, local share and project changes return `forbidden`. Without it, send `Event::ConfigureSharing` with the operation parameters and a reply sender. A caller that drives the connector without `run` can call `Connector::configure_sharing` directly. The connector persists the applied sharing default and reconciles implicit session sharing at login. Explicit sharing and web-created sessions keep their own rules. Projects must resolve to existing directories. Registration repeats if the project list changes in flight.

Pairing and token HTTP requests do not follow redirects. The connector exchanges a credential for a bearer token. It does not own an ES256 signing key. The platform signs the JWT and verifies it on use. The connector caches the token until `refreshAt`, and cannot reuse an expired token on a failed refresh. It checks the host ID and the Supabase endpoint before sending refreshed credentials to an existing platform client.

The socket coalesces display deltas into UTF-8 chunks of up to 32 KiB and sends no more than one chunk per stream every 250 ms. It keeps queued, unsent chunks across a socket reconnect. It does not resend chunks it already attempted to send. Session channels retire after 60 seconds of inactivity. A caller that drives the connector without `run` can await `next_command` to service the socket and its timers.

## Reference tests

Run `node crates/felan-remote/tests/generate.mjs`, `node crates/felan-remote/tests/generate-content.mjs` and `node crates/felan-remote/tests/generate-gaps.mjs` from the repository root with Node 22.23.4 and the built `original/` checkout, then run the crate's migration tests to check the recordings.

The recorders seed generated IDs and synthetic credential fragments. The exchange recorder derives its test signing key from that seed and binds loopback port 43861. ECDSA signatures still use native randomness. Temporary project paths remain values of the run. The content recorder derives its synthetic secret from a fixed fixture label. The recorder runner reports the remaining declared fields separately from other differences.

`cargo test -p felan-remote` needs neither Node nor credentials. The connector replay starts one loopback listener for HTTP and WebSocket requests. It compares all 17 HTTP methods, paths, connector headers and raw bodies. It checks three upgrade paths and all six outgoing Phoenix frames against the recording. The server sends the seven recorded incoming frames. Only the ephemeral listener origin in the service response changes. The test publishes four events for a running session and checks the raw SQLite outbox, session and journal data. It closes the first socket after token renewal. It refuses the first command completion with HTTP 503. On restart a fresh connector opens the same database, sends the same outcome, and leaves the admission count at one.

The outbox replay compares five checkpoints with TypeScript, including sequence reassignment after the platform cursor moves ahead. The content replay checks three changes, task details, a session row and seven streams with Unicode or split credentials.

The gap replay compares two oversized changes, three quarantined records, 16 RPC error bodies, eight create-with-prompt journal cases and eight WebSocket frames. It compares all three outgoing binary broadcast frames byte for byte and confirms reception of a binary command hint. It also checks two HTTP 403 responses around a token exchange, the separate task rejection and retry state, an applied sharing-default change, and a project change during registration. The projects replay substitutes the generated project UUID and temporary path only after checking both values on each side.

Regenerate with Node 22.23.4 from this crate:

```sh
node tests/generate.mjs
node tests/generate-content.mjs
```

The generator imports the built TypeScript connector. It starts no daemon. It creates a new EC key and fixture-only credentials on every run. Its loopback server checks the ES256 signatures and 900-second lifetimes. The fixture includes the public key but never the private key. The generator then runs `generate-gaps.mjs`, which can also run on its own with the existing exchange fixture. The generator lets the Supabase client reconnect before the connector's fallback rejoin timer runs. Without a fixed ordering, both TypeScript timers can replace the same channel. The Rust client has one reconnect owner.

## Not ported

- The daemon operations `remote.status` and `remote.configure`, OS credential storage and browser UI are outside the library. The daemon routes those operations to the connector, persists credentials and reports connection failures. It passes the configured HTTP proxy to the connector for pairing and platform HTTP requests.
- Dates must use RFC 3339 when the wire field is a string. The library does not use V8's locale-dependent date parser. Replay tests cover representative RPC failures, not every pairing and token error body. No tests contact the live platform.

## Timing differences

Outbox appends commit synchronously in one SQLite transaction per call. The original buffers appends until the next JavaScript event-loop pass. The stored row and cursor formats are unchanged. Rust can report an append failure to the caller before it returns. Token, RPC and channel operations share a serial owner. HTTP requests have a 15-second deadline. Protocol errors never include a remote body or a URL containing a credential.

After the first unclassified publication HTTP 403, Rust exchanges the token and retries the same session on the existing connection. TypeScript reconnects and registers the host again before retrying. A second 403 for that session blocks its publication and live text, and other sessions continue. Task details have their own deadline and never delay a session row. Rust wakes at the retry deadline. TypeScript waits for the next publication wake after the deadline.
