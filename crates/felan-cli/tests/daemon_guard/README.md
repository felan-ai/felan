# Detached daemon cleanup in tests

The CLI and client tests create a new private fixture before arming `DetachedDaemon`. Declare the guard after the fixture so it stops the daemon before the fixture removes its directory. The guard checks the executable, preceding daemon arguments and exact fixture directory before it sends a signal. It waits for the daemon after `SIGTERM` and uses `SIGKILL` only if it is still running.

Run `cargo test -p felan-cli` and `cargo test -p felan-client` separately. To exercise detached client launches, set `FELAN_TEST_RUST_DAEMON` to the built `felan-daemon` executable and `FELAN_TEST_TS_NODE` to Node 22.23.4. To check cleanup on panic, put a temporary panic after a successful start in `trial.rs` and check `ps` for the printed fixture directory after the test fails.
