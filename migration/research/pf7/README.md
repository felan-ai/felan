# Control store commit costs

The baseline is `af6a2290`. The change is in the commit that adds this directory: the store, and the places in the daemon that needed one session or one branch and copied a table. The public `ControlState` snapshot stays five ordered lists.

## What changed

- `apps/daemon/src/daemon/control-store.ts` is the reference for commit, persistence, revision ceilings and cross-row validation. Rust now uses ordered indexes and an undo log in `felan-store/src/indexed.rs` and `ordered.rs`. `store.rs` keeps the public store methods and reference predicates. `rows.rs` plans writes for changed rows and removes ceilings only after a successful session deletion. Opening and repairing an existing store still use the full reconciliation path.
- `apps/daemon/src/daemon/control-state.ts` defines the rows. `felan-store/src/schema.rs` still validates them. The database schema, transaction code, result shapes and JSON encoding stay the same.
- `felan-store/src/recovery.rs` still owns full recovery. Normal pruning uses expiry and reverse-reference indexes. It keeps the old table order and the rule that a parent referenced at the start of the session sweep survives that sweep, even if its child expires in the same commit.
- Daemon attach reads immediate children, scoped interactions and root resources. Execution policy and task notifications read the affected root. Deletion reads the subtree in breadth-first order. A restore that misses the store looks for the requested legacy transcript without copying the store's inventory first. The idle eviction timer still takes its full view. The per-detach and owner recheck paths use the relevant roots.

## Run and check

Use the Rust workspace root and the built TypeScript original. The tests that run the original need Node 22.23.4. Use a fresh clone and use only isolated daemon targets. Check the process list for other comparison tools before starting a comparison.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf7
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
cargo test --locked --release -p felan-store control_commit_benchmark -- --ignored --nocapture --test-threads=1
cargo test --locked --release -p felan-store indexed_commits_match_full_persist -- --nocapture --test-threads=1
cargo build --locked --release -p felan-daemon-bin
node migration/tools/perf-compare/stress.mjs --rust "$CARGO_TARGET_DIR/release/felan-daemon" --threads 1 --rounds 20 --run-timeout-ms 900000 --out /tmp/pf7-stress.json
```

To run the benchmark on the baseline, copy `crates/felan-store/tests/control/commit_bench.rs` into a checkout of the baseline and add `mod commit_bench;` to its `tests/control/mod.rs`. Use the same release profile. The benchmark uses a synthetic SQLite database and a passthrough protocol parser so the numbers do not include a Node process or network calls. It reports 120 samples after 20 warmups, in microseconds. The large fixture starts with 3,000 sessions, of which 2,000 are children, 35,000 projection rows, 1,300 resources, 500 requests and 20 interactions. The small fixture starts with 30 sessions. `admit_finish` adds a request per sample. Deletion is last and adds a fresh three-session tree per sample, so the deletion workload grows by 420 rows in both builds. A large projection has 250 records in the large fixture and 12 in the small one.

The differential test compares ordered upserts, deletes, ordinals, row bytes, error codes, messages, live snapshots and ceilings. It uses the old full-table planner and reference checks as its independent oracle. It ran 3,000 seeded sequences and compared 72,000 commit attempts. 47,432 produced matching plans and 24,568 produced matching refusals.

## Measurements

See [the benchmark CSV](commit-benchmark.csv) for the before and after results for each operation. The ceiling-only measurement is an intermediate build. This benchmark reserves ceilings for one session, so it does not exercise the quadratic many-ceiling path from the stress profile.

The stress run of the gate, one thread, milliseconds for each of 20 rounds: 3529 3529 3575 3678 3740 3790 3803 3841 3974 3985 4060 4102 4156 4252 4228 4305 4331 4379 4459 4616. The build before: 3857 4224 4773 5442 6191 7147 8269 9517 10818 12513 14248 16172 17994 20250 22363 24573, then the limit of 25 s. The original takes 12,000 to 16,000 in every round.
