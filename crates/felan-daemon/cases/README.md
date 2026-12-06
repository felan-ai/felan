# Execution paging and session directories

Run the recorders from the worktree root with Node 22.23.4 and the merged TypeScript build. Each recorder writes a new reference only after two captures agree. To record again, move the existing reference out of the way first and keep it until the new reference is written.

```sh
node crates/felan-daemon/cases/record-execution-pages.mjs record --daemon ts
node crates/felan-daemon/cases/record-session-directory.mjs record --daemon ts
```

Before recording or comparing session directories, check whether another comparison has reserved the shared fixture.

```sh
ps -Ao pid,command | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/k|[c]li-compare/run\.mjs|[a]cp-compare/run\.mjs|[t]ui-compare/run\.mjs|[n]ode crates/felan-daemon/cases/record-session-directory.mjs'
```

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k23
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
node crates/felan-daemon/cases/record-execution-pages.mjs compare --daemon ts
cargo test -p felan-daemon --lib pagination_keeps_its_anchor_during_updates_and_rejects_bad_cursors
cargo build --release -p felan-daemon-bin
node crates/felan-daemon/cases/record-session-directory.mjs compare --daemon ts
node crates/felan-daemon/cases/record-session-directory.mjs compare --daemon-cmd "$CARGO_TARGET_DIR/release/felan-daemon"
```

The TypeScript adapter signs each cursor with a random key. The paging reference records the returned IDs, whether another page exists, and the error codes, rather than the cursor bytes. The Rust test replays those inputs and signs and verifies its own cursors.

The directory scenario runs an isolated daemon. It captures the create outcome, the transcript entry types, the directory and file modes, and the contents of the rejected path's parent. The wire response is `indeterminate` because durable admission has already dispatched the request when directory validation fails. The Rust registry test checks the underlying `unsafe_path` error.
