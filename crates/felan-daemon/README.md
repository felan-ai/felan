# Local daemon transport and admission

`DaemonOwnership::acquire` takes a `DaemonTarget` and an explicit coordinator path. For the launch contract in `migration/session-cases/README.md`, create a fresh private directory `R` under `/tmp`, pass `R/rt` as the target directory and `R/coordinator` as the coordinator. Set `HOME` and `FELAN_AGENT_DIR` inside `R`. The minimal root set for `storeRoots: [R/rt]` is `[R/rt]`. Do not put the coordinator inside that store. Neither the Rust client nor the Rust owner derives a default coordinator from the account or the environment. The target parser rejects `production`.

The lifetime and store files use kernel locks. `claims.json` records the lifetime lock inode, roots and ancestor inodes. A ledger entry alone cannot block startup. `assert_current` permanently fences an owner if a checked path changes. `subscribe` reports ownership loss and release. Stop accepting requests, settle owned writers and close the listener before calling `release`. Dropping an owner without releasing it can leave an advisory ledger entry, as can abrupt process exit.

`ipc::listen_local_ipc` authenticates each accepted Unix stream before delivering a `LocalConnection`. The connection limit counts open streams, not running handler tasks. Listener shutdown also shuts down streams that handlers passed to other tasks. `client::connect_local_ipc` validates the socket type, owner, mode and server credentials, then checks the pins again. The only Unix authentication exchange is the kernel peer check. Windows named pipes and their HMAC handshake are outside this crate's current implementation.

`LaunchArgs::parse` reads the serialized target and optional flags. Resolve the parsed target against the fixture coordinator before starting services. `publish_readiness` accepts the launcher's bidirectional channel and a deadline. Use ten seconds for launch. `serve_readiness` and `probe_daemon` use the separate authenticated socket. The supervisor still owns inherited fd 3, process launch, exit status and signals. None of the empty service modules starts a daemon.

`DaemonOwnership` and `admission::StoreProtocol` implement the two interfaces required by `felan-store`. `OrderedAdmission::submit` validates and commits intent synchronously and returns a future for the terminal response. Dropping that future does not cancel the admitted work. The borrow of `Command` ends when the handler returns. `Outcome::pending` releases the preparation lane while a dispatched operation finishes. A `HandlerError::Withdrawn` forgets an undispatched intent. `AdmissionResponse::Deferred` marks a transport-level refusal without adding a field to the encoded response.

The pre-admission revision hook runs inside the store's `admit` call. Use its committed revision map to invalidate connections. Do not lock the same `ControlStore` or call `submit` from that hook. The dispatch hook runs after the dispatch commit and outside the store lock. A future consumer that needs to read in-memory store rows inside the pre-admission hook will need `felan_store::BeforeAdmission` to take a borrowed `&ControlStore` as well as the revisions.

## Reference and tests

`cargo test -p felan-daemon` runs the Unix fixtures in child test processes with fresh private directories and isolated environments. `tests/client.mjs` imports `connectLocalIpc` from the built TypeScript daemon, sends a protocol request and parses the Rust stub's response. It uses the fixture's resolved endpoint directly. It does not call the TypeScript account resolver. The test reports a skip if Node or the TypeScript build is absent.

`tests/reference.json` contains results from the built TypeScript implementation. `tests/oracle.mjs` replaces only its account-location function in memory before importing ownership. The script checks the replacement before acquiring any locks. All ledger writes, sockets, SQLite stores and local locks stay in the fixture. The script normalizes the readiness request ID, instance ID and fixture path, and records the actual outcomes at both persistence fault boundaries. To inspect a new recording from the crate directory without changing the saved one:

```sh
R=$(mktemp -d /tmp/c3-oracle-XXXXXX) || exit 1
R=$(cd "$R" && pwd -P)
trap 'rm -rf "$R"' EXIT
mkdir -m 700 "$R/home" "$R/tmp"
env -i PATH="$PATH" HOME="$R/home" TMPDIR="$R/tmp" FELAN_AGENT_DIR="$R/rt/agent" \
  node tests/oracle.mjs "$R"
```

[TypeScript test map](tests/REFERENCE.md)

## Request and session performance

Build a release daemon in a separate target directory. Run `migration/tools/perf-compare/run.mjs --rust <binary>` with Node 22 from the worktree that has the TypeScript build. Save the before and after reports and pass their JSON paths to `migration/tools/perf-compare/compare.mjs`. The reports include the sample spread. Use daemon CPU and frame count for a single stream because its fixture timers affect wall time.

The comparison procedure in `migration/session-cases/README.md` explains how to record cases from TypeScript. To check a candidate without changing the saved recordings, run `node migration/tools/session-compare/run.mjs compare --daemon-cmd <binary>` for the default host and repeat with `FELAN_COMPARE_HOST` set to `k4`, `k4-title`, `k7`, `k7b`, `k8`, `packaged` and `k9`. The session comparison uses fixed temporary directories. Wait for any other run of that tool first.

## Session files

`session.export` writes the active branch for JSONL and the full tree for HTML. HTML exports use Pi 1.7.0's standalone viewer with its system, dark and light styles. `node crates/felan-daemon/tests/export-template.mjs` regenerates the embedded viewer from the pinned Pi installation. Its licenses are in `src/session_files/html/NOTICE`. An unknown theme uses the system colors. The native exporter does not run JavaScript extension renderers for custom tool blocks.
