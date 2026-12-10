# Loaded-session memory

This runner starts one isolated daemon at a time. It generates Pi JSONL files, attaches over the fixture socket, and walks all pages of history and tree before sampling. The provider has no scripted replies, so any provider request fails the case. The runner does not send prompts. The default host is the packaged host with the Powerline footer off. Each size starts a fresh daemon. The last case loads eight sessions, detaches them, waits for `sessions.list` to report `evicted` for all eight, and repeats with those same sessions.

## Run and check on macOS

Use Node 22.23.4 and an already built TypeScript workspace. Run from the repository root. Check `ps` for the session, CLI, ACP, TUI, verification and Linux comparison runners first. Wait for them to finish. Use a fresh scratch directory and a Cargo target directory that only you use.

```sh
scratch=$(mktemp -d /tmp/pf4.XXXXXX)
mkdir "$scratch/source"
git archive HEAD | tar -x -C "$scratch/source"
export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf4
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true
(cd "$scratch/source" && cargo build --release -p felan-daemon-bin)
cp "$CARGO_TARGET_DIR/release/felan-daemon" "$scratch/baseline"
bench=migration/tools/perf-compare/memory
node "$bench/run.mjs" --rust "$scratch/baseline" --output "$scratch/mac.json"
node "$bench/compare.mjs" "$scratch/mac.json"
node --test "$bench/fixture.test.mjs"
```

The report stores resident set size in bytes. Compare the `listed` and `loaded1` samples to estimate the cost of the warm session and its read workload. Compare each `loaded` and `evicted` pair to see the drop after detaching. Use `--engine ts` or `--engine rust` to run one daemon, `--sizes ''` to skip single-session cases, `--cohort 0` to skip the cohort, or `--one-round` to stop the cohort after detaching without waiting for eviction. `--fresh-second` uses a disjoint second cohort. `--store-stats` queries row counts and serialized payload lengths in the generated control database. These are storage sizes, not heap sizes.

Use `--sizes '' --cohort 0 --sweep 200` to register 200 completed children of one synthetic root. The runner first creates the control database using the selected daemon. It stops that daemon before it writes the synthetic rows. The timed daemon starts with every transcript evicted. The runner starts one attachment every 500 ms, walks history and tree, then detaches before the next attachment. It samples RSS after each walk and records the peak and elapsed time per round. It waits for eviction before the second round. On Linux the report also records the lifetime RSS high-water mark. Use `--reclaim` only in a diagnostic run because it changes the next round's starting memory.

`compare.mjs` compares page counts, entry counts, the ordered seeded results and the catalog. It hashes whole seeded entries as well as a reduced digest of IDs and content. For entries added by startup hooks, it records the kind and role without the generated IDs or paths. It does not compare unsolicited frames or opaque cursors. For scratch comparisons, pass the one-engine control report first and the candidate reports after it.

## Sample live allocations

```sh
cc -Wall -Wextra -Werror -dynamiclib -pthread "$bench/allocator-probe.c" -o "$scratch/probe.dylib"
node "$bench/run.mjs" --rust "$scratch/baseline" --sizes 10240 --probe "$scratch/probe.dylib" \
  --gc --reclaim --fresh-second --store-stats --output "$scratch/diagnostic.json"
node "$bench/run.mjs" --engine rust --rust "$scratch/baseline" --sizes 10240 --cohort 0 \
  --probe "$scratch/probe.dylib" --profile "$scratch/heap" --output "$scratch/profile.json"
```

The probe reads the allocator's live and reserved bytes, including at the listed checkpoint when stack logging is off. The TypeScript probe reads V8 heap statistics. `--gc` also asks V8 to collect and records the post-collection heap. `--reclaim` calls `malloc_zone_pressure_relief` on macOS or `malloc_trim` on glibc at the eviction samples. The probe records RSS before and after the requested work. `reclaimResult` is bytes on macOS and the `malloc_trim` status on glibc. `reclaimMs` measures the call on the probe's thread, not the delay of a concurrent turn. SQLite heap usage appears as `sqliteLive` if the executable exports that function. The profiler enables `MallocStackLogging` and saves `vmmap`, `heap` and Rust `malloc_history` output. Do not compare RSS with stack logging enabled to an uninstrumented run.

Add `--high-water` to the Rust profile command to log malloc allocation and free events on macOS. Use `--sizes 100 --cohort 0` to keep that log small. The `*-high-water.txt` files show the allocation stacks that were live at the heap peak through each checkpoint. The Apple tool labels the total as heap plus VM, even though this mode does not record VM events. Compare the `ready` and `loaded1` captures to separate launch from opening and paging a session.

## Run in Linux

Use an arm64 glibc container with Node 22.23.4, platform-matching TypeScript build dependencies, and a Linux release daemon built from the archive. Mount only the prepared checkout and the benchmark output directory. Set Docker `--network none`. The runner checks that the Docker namespace has only loopback addresses and routes. Do not mount any session store. Build the probe inside the container with `cc -Wall -Wextra -Werror -shared -fPIC -pthread` and use the `.so` with `--probe`. Linux RSS and peak RSS come from `/proc/<pid>/status`. The glibc native estimate comes from `mallinfo2`, which does not account for direct mappings by V8 or other code.

## Try the scratch variants

```sh
python3 "$bench/experiments.py" "$scratch/source"
(cd "$scratch/source" && cargo build --release -p felan-daemon-bin)
variant_binary="$CARGO_TARGET_DIR/release/felan-daemon"
for variant in control clear-page-cache share-catalog omit-agent-history; do
  set --
  if [ "$variant" != control ]; then set -- --variant "$variant"; fi
  node "$bench/run.mjs" --engine rust --rust "$variant_binary" --sizes '' --cohort 8 \
    --cohort-size 10240 --one-round --probe "$scratch/probe.dylib" "$@" --output "$scratch/$variant.json"
done
node "$bench/compare.mjs" "$scratch/control.json" "$scratch/clear-page-cache.json" \
  "$scratch/share-catalog.json" "$scratch/omit-agent-history.json"
```

Use 32 sessions of 100 KiB for the catalog measurement. Use `--sizes 10240,51200` for the agent message measurement at each size. `omit-agent-history` is an attribution probe. It drops messages the agent would use for a prompt. Do not use it as an implementation. Delete scratch reports, archives and binaries after the run. The runner deletes its private daemon fixtures.
