# Daemon settings cases

Use Node.js 22.23.4 and the existing TypeScript build. From the repository root, check for another runner and wait for it to exit before each command that uses the fixed fixture directory.

```sh
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/(k10|k12)/record\.mjs'
export FELAN_COMPARE_HOST=k18 PI_OFFLINE=1
node migration/tools/session-compare/run.mjs record --daemon ts
node migration/tools/session-compare/run.mjs compare --daemon ts
node migration/tools/session-compare/run.mjs compare --daemon-cmd /tmp/felan-rust-target/k18/release/felan-daemon
```

The recorder checks two TypeScript captures and never overwrites an existing reference unless asked to refresh. `legacy-powerline` checks all four legacy keys with direct-field precedence. `session-codex-priority` checks an override with no global value. The image cases use a one-pixel PNG and a model limit smaller than the image. `remote-proxy` requires pairing, token and platform HTTP requests to reach the loopback proxy. It uses port 39179 for the local platform. `subagent-max-depth` checks that the daemon rejects a grandchild. `cache-warming-idle` waits for the recorded usage entry, then closes the session. Its second captured model request uses `max_tokens: 1`.

The live tests use the same isolated daemon and scripted peer with assertions on events and responses. Run them sequentially against each daemon. The hold case cannot use byte comparison because the question ID enters provider request text. The concurrency test asserts the running and queued states, cancels the running child, then waits for the queued child's first model request. The TypeScript concurrency probe in this directory stays outside the catalog. Its exact row-write order differs from Rust, even though both report the same execution states.

```sh
FELAN_TEST_DAEMON=ts node --test migration/tools/session-compare/configured-daemon.test.mjs
FELAN_TEST_DAEMON=/tmp/felan-rust-target/k18/release/felan-daemon node --test migration/tools/session-compare/configured-daemon.test.mjs
```
