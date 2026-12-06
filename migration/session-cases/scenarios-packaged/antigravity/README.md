# Antigravity on the packaged host

Run these scenarios from the repository root with Node.js 22.23.4 and the built TypeScript application. Wait for any other session, CLI, ACP or TUI comparison to finish first. This runner uses the session comparison's fixed fixture directory.

```sh
node migration/session-cases/scenarios-packaged/antigravity/record.mjs
node migration/session-cases/scenarios-packaged/antigravity/record.mjs --daemon-cmd=/tmp/felan-rust-target/k26/release/felan-daemon
```

The first command checks the original against the references. The second runs the same steps on a Rust release daemon. The runner compares the Antigravity settings, setup needs, catalog entries, approvals and replies observed on the wire. It also checks the stub calls and counts the session files and socket directories left after close and shutdown. It does not compare unrelated protocol frames. Use the regular `packaged` comparison for those.

To record a missing case, pass `--only=<name> --write` to the first command. The recorder runs TypeScript twice and writes only if the runs agree. Move the old reference aside before recording again. Keep it until the check passes.

The fixture gives each daemon only the stub `agy` and the current Node executable on its restricted `PATH`, plus the system directories. The `agy` stub uses only its local stdin, stdout and the private bridge socket. No real `agy` is run. Readiness runs without a configured model. The streaming cases seed a fallback catalog entry at an unused loopback address so they can test activation independently of host readiness.
