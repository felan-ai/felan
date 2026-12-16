# Felan session client

`felan-client` connects to a version 1 daemon over a private Unix socket. It does not depend on the daemon crate. The daemon owns sessions. Closing the client or dropping its last handle does not stop the daemon or cancel a run.

## Connect and attach

`daemon_matches_installed_build` compares a reported mismatch with `InstalledClientBuild`. It requires running composition metadata and compares daemon version, manager package/version and provider digest. It ignores configuration digest and active work. A terminal may relaunch only after its installed-build probe succeeds and its local editor, dialogs, setup and interactions permit it.

The separate decision recorder writes `cases/build-mismatch.json`, not the shared recordings directory. To regenerate it, remove that one generated case file and run `FELAN_COMPARE_SLOT=7 node crates/felan-client/record-build-mismatch.mjs` with Node 22 and the built original. Check it with `/opt/homebrew/bin/cargo nextest run --locked -p felan-client -E 'test(installed_build_decisions_match_original)'`. Never hand-edit its expected values.

Build a `DaemonTarget::isolated` or use `application::client_daemon_target` to derive the namespace and store roots from `--daemon-runtime`. The target must be inside an owner-only fixture under `/tmp`. The client does not resolve production targets or open the production daemon's socket.

Construct `SessionClientOptions` with the target, client version and protocol `ClientKind`. Create the client inside a Tokio runtime, then call `connect`. Pass `options.expected` to pin a daemon identity or `options.launch` to start an absent daemon. Automatic reconnect never starts a daemon. `attach` takes a session ID and `AttachOptions`, then binds the client to the daemon snapshot and subsequent updates. Use `detach` to release one binding or `close` to release the connection.

`LaunchCommand` takes an executable path and any arguments that come before the serialized target. For a Node daemon, use the absolute Node executable path and pass the built daemon entry point as the first argument. For a Rust daemon, pass the daemon executable. For a unified binary, put the internal daemon entry command in `args`. The launcher inherits the current directory and sends readiness over descriptor 3. It probes the private endpoint before acknowledging readiness. Tests set `inherit_env` to false and pass isolated `HOME`, `FELAN_AGENT_DIR` and `TMPDIR`. The current Rust daemon needs the isolated directory and its `agent` directory to exist before launch.

`request` returns shared protocol JSON. `request_typed` takes an operation marker such as `felan_protocol::literal::SessionsCreate` and decodes that operation's result. `control` uses a separate identity-pinned connection for daemon status, stop and restart. `launch_daemon` also works without a `SessionClient` and returns a receipt that can wait for the child to exit after a stop.

`with_attachment` borrows the current attachment without cloning the snapshot. Its closure runs under a read lock. Do not reenter the client inside the closure. Use `get_attachment` when an owned copy is necessary. `subscribe` signals that the current state may have changed and can coalesce changes. Presentation events and diagnostics have separate bounded subscriptions. A broadcast subscriber receives a lag error if it falls behind.

`present_ui_form` offers a short form without fields or Markdown to `GenericUiDriver::decide`. A driver leaves that method at its default or returns `None` to use `choose`. A decision future that returns `Ok(None)` dismisses the form.

## Record and check

Run this from the checkout root with Node 22 and the built TypeScript packages:

```sh
node crates/felan-client/record.mjs
```

Pass `--helpers` to record only the helper cases, including dialog selection, reader fallback and form answers.

The recordings retain temporary directories in `directory`, `agentDir`, `rootSet` and target paths, plus generated run and message IDs, entry IDs, timestamps and working directories from the session references.

The recorder runs the original reducer and helpers. Each reducer step records a SHA-256 digest of the state, including the snapshot's JSON property order. Repeated strings in the size tests use a fill description to keep fixtures small. The socket recorder runs the original `SessionClient` against a private socket that replays server frames. It replaces only generated request IDs in the comparison. The Rust socket test records again in the same fresh fixture so the original and the port use the same path without normalizing paths. No test talks to a live provider.

Run these from the repository root:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/c1 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
cargo-fmt fmt -p felan-client -- --check
cargo-clippy clippy -p felan-client --all-targets -- -D warnings
/opt/homebrew/bin/cargo build --release -p felan-daemon-bin
FELAN_TEST_RUST_DAEMON="$CARGO_TARGET_DIR/release/felan-daemon" FELAN_TEST_TS_NODE="$(command -v node)" /opt/homebrew/bin/cargo test -p felan-client -- --nocapture
```

The Rust launch test skips if `FELAN_TEST_RUST_DAEMON` is unset. The TypeScript launch test uses `FELAN_TEST_TS_NODE` and the built daemon. Its bootstrap disables `.env` loading, secret storage outside the fixture and desktop discovery. The live TypeScript request comparison skips if Node 22 or the built TypeScript packages are missing. The checked-in reducer and helper recordings do not need Node.
