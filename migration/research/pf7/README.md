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

## Live memory after opening sessions

The projection write cache used `Ordered<Cached>` even though it never iterated projections in global order. It kept a tree entry per projection, a second copy of the encoded key in the session's key list, a field for a weak source reference that projections never used, and the spare capacity of newly serialized JSON. See `rows.rs:15` and `rows.rs:138` and `ordered.rs:6` at `c10e0f9a`. The cache now uses one hash entry per projection. The session's key list shares the key allocation, and the cache stores the exact-length projection bytes. The ordinals and per-session key order stay the same. A session metadata replacement also installs its prepared row directly. It no longer deep-clones the old row only to overwrite the clone. The undo log still releases the old rows after the write.

### Allocated bytes

These are live bytes requested from the system allocator by the test binary, not resident memory or the allocator's reserved pages. The test samples before and after dropping a recovered store with its SQLite connection already closed. It adds each remaining table to a sessions-only store to measure that table. The full-store sample is independent. The small difference between the sum of the table samples and the full-store sample comes from shared allocations.

| Table | Rows | JSON bytes | Before PF7 | PF7 | This change |
| --- | ---: | ---: | ---: | ---: | ---: |
| Empty store | 0 | 0 | 916 | 1,700 | 1,700 |
| Sessions | 3,000 | 869,230 | 9,916,506 | 13,434,964 | 13,434,964 |
| Projections | 35,000 | 4,212,000 | 58,263,968 | 59,727,848 | 54,815,976 |
| Resources | 1,300 | 149,660 | 1,624,834 | 3,820,590 | 3,820,590 |
| Requests | 500 | 204,500 | 2,188,236 | 2,403,154 | 2,403,154 |
| Interactions | 20 | 3,550 | 42,052 | 50,714 | 50,714 |
| Continuations | 0 | 0 | 0 | 0 | 0 |
| Full store | 39,820 | 5,438,940 | 72,036,512 | 79,436,814 | 74,524,942 |

A projection averages 120 bytes of JSON text. Including the parsed row and its share of store indexes, it costs 1,665 bytes before PF7, 1,707 with PF7 and 1,566 with this change. An independent sample of the same 35,000 rows as a vector of parsed values costs 45,617,000 bytes. A vector of boxed JSON strings costs 4,772,000 bytes. Replacing those parsed values would save 40,845,000 bytes in that sample. This change does not implement that representation or measure the cost of parsing it on read.

The diagnostic sweep captured writes on three fixture roots and left three same-size roots unopened. Each unopened root had one 470-byte session row and no projections. Attach and detach wrote the session row four times, twice at 467 bytes and twice at 470 bytes. The durable revision reached 4098. No other tables changed. The test replays those writes, checks the resulting stored rows against the capture with paths and the clock normalized, and measures the added live bytes in the large store.

| Transcript | New projection rows | New projection JSON bytes | Before PF7 | PF7 | This change |
| --- | ---: | ---: | ---: | ---: | ---: |
| 300 KiB | 19 | 2,565 | 31,448 | 32,745 | 29,142 |
| 2 MiB | 126 | 17,010 | 205,701 | 214,787 | 192,317 |
| 10 MiB | 256 | 34,560 | 417,683 | 435,551 | 390,567 |

The same test starts another store with 400 unopened roots and replays the captured changes in the sweep's shuffled size order. It does not start a daemon, page transcripts or include daemon caches in these measurements. The table shows live bytes added since startup.

| Opened roots | New projection rows | Before PF7 | PF7 | This change |
| --- | ---: | ---: | ---: | ---: |
| 1 | 256 | 454,555 | 469,863 | 412,215 |
| 100 | 5,141 | 9,004,575 | 9,330,158 | 8,193,753 |
| 201 | 10,507 | 18,374,556 | 19,041,041 | 16,730,398 |
| 301 | 17,039 | 30,238,452 | 31,276,533 | 27,389,118 |
| 400 | 23,040 | 40,049,408 | 41,527,300 | 36,549,396 |

PF7 added 1.10 MiB of live store growth between sessions 100 and 400. This change removes 4.75 MiB of live growth across all 400 roots relative to PF7. Those numbers do not account for the original sweep's roughly 54 MiB increase in resident growth after PF7. The paced control below did not reproduce that increase either. These measurements do not identify how much of the original increase came from peak allocations, allocator page retention or machine load.

### Daemon sweeps

Both unpaced release runs completed 400 initial sessions and 50 replayed sessions. All 400 were evicted by the 90-second sample. The paced control used the PF7 release and waited until at least 72 ms had elapsed for each session before sampling. The timer for attach through detach still excludes the wait. Its first pass took 34.44 s rather than 26.62 s and 30.26 s for the two unpaced runs. The runner default uses one daemon thread. RSS is in MiB.

| Run | Listed | End of pass 1 | Idle 90 s | Replay | Session 1 | 100 | 101 | 201 | 301 | 400 | MiB per root after 100 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| This change, run 1 | 71.27 | 234.03 | 228.27 | 245.73 | 137.14 | 207.11 | 197.00 | 197.47 | 227.48 | 234.03 | 0.090 |
| This change, run 2 | 70.50 | 237.53 | 154.33 | 199.22 | 137.17 | 203.62 | 203.69 | 200.30 | 226.28 | 237.53 | 0.113 |
| PF7, paced | 63.06 | 245.91 | 233.77 | 256.70 | 149.63 | 205.56 | 205.75 | 203.53 | 236.58 | 245.91 | 0.134 |

### Commit benchmark

Each value is the middle of three release-run medians on the 3,000-session store. Each run samples each operation 120 times after 20 warmups. All eleven medians with this change are within 10 percent of the indexed CSV values.

| Operation | Indexed CSV, µs | PF7 rerun, µs | This change, µs |
| --- | ---: | ---: | ---: |
| `update_session` | 31.605 | 32.208 | 31.604 |
| `advance_under` | 1.958 | 1.958 | 1.959 |
| `advance_over` | 24.604 | 24.729 | 26.917 |
| `admit_finish` | 52.855 | 53.126 | 57.021 |
| `project_small` | 25.250 | 25.209 | 25.583 |
| `project_large` | 290.479 | 280.396 | 284.666 |
| `transition_session_for_safety` | 23.667 | 23.479 | 24.875 |
| `session_metadata` | 2.583 | 2.500 | 2.667 |
| `session_metadatas` | 1,959.479 | 1,962.604 | 2,154.062 |
| `snapshot` | 50.667 | 50.062 | 51.520 |
| `delete_tree` | 53.896 | 56.584 | 58.125 |

### Run the memory measurements

Run from the workspace root with Node 22.23.4. Use a fresh scratch directory and check `ps` for the other comparison runners before each Node command. The timeout examples use `gtimeout`; the measurements used a Python process-group timeout with the same limits. The daemon runner isolates every target. `pf7_daemon` points to the prior PF7 release binary.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf7b
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
scratch=$(mktemp -d /tmp/pf7b.XXXXXX)
mkdir "$scratch/source"
git archive HEAD | tar -x -C "$scratch/source"
cp -R crates/felan-store/. "$scratch/source/crates/felan-store/"
(cd "$scratch/source" && gtimeout -k 12s 20m cargo build --locked --release -p felan-daemon-bin)
cp "$CARGO_TARGET_DIR/release/felan-daemon" "$scratch/felan-daemon"
bench=migration/tools/perf-compare/memory/run.mjs
hook=./migration/research/pf7/audit-sweep.mjs
gtimeout -k 12s 85s node --import "$hook" "$bench" --engine rust --fast-sweep --rust "$pf7_daemon" --output "$scratch/audit.json"
for pass in 1 2; do
  gtimeout -k 12s 15m node "$bench" --engine rust --fast-sweep --rust "$scratch/felan-daemon" --output "$scratch/sweep-$pass.json" > "$scratch/sweep-$pass.log"
done
FELAN_PF7_SWEEP_PACE=72 gtimeout -k 12s 15m node --import "$hook" "$bench" --engine rust --fast-sweep --rust "$pf7_daemon" --output "$scratch/paced.json"
```

The macOS probe counts the bytes requested through the system allocator used by Rust. It interposes in the test binary only, so the daemon and shipped code do not need an allocator dependency or a Rust `unsafe` exception. The test first checks that the count rises by the capacity of a new buffer and returns to its starting value after that buffer drops.

```sh
cc -O2 -Wall -Wextra -Werror -dynamiclib migration/research/pf7/count-allocations.c -o "$scratch/count.dylib"
gtimeout -k 12s 6m cargo test --locked --release -p felan-store --no-run --message-format json > "$scratch/test.json"
binary=$(python3 -c 'import json,sys; print(next(x["executable"] for line in sys.stdin if (x:=json.loads(line))["reason"]=="compiler-artifact" and x["target"]["name"]=="felan_store" and x["profile"]["test"]))' < "$scratch/test.json")
gtimeout -k 12s 2m /usr/bin/env DYLD_INSERT_LIBRARIES="$scratch/count.dylib" FELAN_STORE_OPEN_TRACE="$scratch/audit.json.rows" "$binary" control_store_live_bytes --ignored --nocapture
for run in 1 2 3; do
  gtimeout -k 12s 5m cargo test --locked --release -p felan-store control_commit_benchmark -- --ignored --nocapture
done
```

For the allocator baselines, export `97d1dbef` and `c10e0f9a` to separate scratch directories. Copy `commit_bench.rs` and `memory_bench.rs` into each export's `crates/felan-store/tests/control/`. Declare both modules in `mod.rs` if absent. Remove only the `session_metadatas` benchmark call in `97d1dbef` because that export lacks the method. Run the same allocator command from each export. If the builds share a target directory, touch `crates/felan-store/src/lib.rs` in each export before compiling to prevent Cargo from reusing a test binary built against another revision.
