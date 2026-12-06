# Session startup measurements

Run from the worktree root on macOS with Node 22.23.4 and the existing TypeScript build. This runner uses the perf comparison's isolated homes, targets, sandbox and loopback provider. It does not record over the session catalog.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/k22 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
CARGO_NET_OFFLINE=true /opt/homebrew/bin/cargo build --release -p felan-daemon-bin
node migration/tools/perf-compare/startup.mjs --rust "$CARGO_TARGET_DIR/release/felan-daemon" --create-only
node migration/tools/perf-compare/startup.mjs --rust "$CARGO_TARGET_DIR/release/felan-daemon"
```

The first command that runs Node measures create wall time, immediate resident memory and daemon lifetime peak memory. The second runs create, attach and prompt in succession without a `ps` call between requests. It checks that the attachment has no visible history and reads the whole scripted response, including the first text frame and the matching run's return to idle. The provider verifies that the scripted reply was consumed. Scripted title requests are separate. The runner writes JSON Lines to stdout. Trial zero is discarded. `--host packaged` selects just that host. `--baseline /absolute/path` tests a second Rust release in the same trial sequence.

`--warm-git` runs the fixture's existing Git stub once in the same sandbox before daemon launch. It does not cache a project lookup or change daemon behavior. Only use it to distinguish cold fixture script execution from work the daemon repeats on a warm installation. Keep results from the two modes separate.

## Timing spans

Apply `spans.patch` only to a scratch copy of `29d6749a`. The patch records elapsed time for registration, activation and the memory startup calls in the fixture. The instrumentation is not a product change. Build it after saving the uninstrumented binary if you reuse the target directory.

```sh
root="$PWD"
scratch="$(mktemp -d /tmp/felan-startup.XXXXXX)"
git archive 29d6749a Cargo.toml Cargo.lock crates contract | tar xf - -C "$scratch"
(
  cd "$scratch"
  git apply "$root/migration/tools/perf-compare/startup/spans.patch"
  CARGO_NET_OFFLINE=true /opt/homebrew/bin/cargo build --release -p felan-daemon-bin
)
node migration/tools/perf-compare/startup.mjs --rust "$CARGO_TARGET_DIR/release/felan-daemon" \
  --host packaged --create-only --startup-spans --trials 3
node migration/tools/perf-compare/startup.mjs --rust "$CARGO_TARGET_DIR/release/felan-daemon" \
  --host packaged --create-only --startup-spans --trials 3 --warm-git
```

Remove the scratch copy after the run. `node --check migration/tools/perf-compare/startup.mjs` checks the driver syntax. The two uninstrumented runs above check both workloads on both daemons.

## Results at `29d6749a`

Each cell is median / max minus min across ten fresh trials. Time is in ms, memory is in MiB. Create and immediate RSS use the create-only run. Attach, acknowledgement and first token use the other run. These are fixture controls on the same binaries, not before and after a product change.

| Git fixture | Host | Daemon | Create | Create RSS | Attach | First ack | First token |
| --- | --- | --- | ---: | ---: | ---: | ---: | ---: |
| Cold | m1 | TypeScript | 46.59 / 6.44 | 182.07 / 1.89 | 4.32 / 0.40 | 5.87 / 1.01 | 61.27 / 3.05 |
| Cold | m1 | Rust | 21.91 / 4.55 | 63.19 / 5.05 | 0.77 / 0.27 | 1.25 / 0.36 | 10.76 / 1.94 |
| Cold | packaged | TypeScript | 247.87 / 23.33 | 197.00 / 1.27 | 6.64 / 0.92 | 5.36 / 0.61 | 64.35 / 4.27 |
| Cold | packaged | Rust | 185.17 / 39.48 | 71.25 / 5.38 | 1.25 / 0.36 | 1.69 / 0.42 | 13.02 / 2.39 |
| Warm | m1 | TypeScript | 46.64 / 7.97 | 182.28 / 3.05 | 4.33 / 0.73 | 5.87 / 1.14 | 60.42 / 4.77 |
| Warm | m1 | Rust | 22.03 / 4.78 | 63.27 / 5.64 | 0.76 / 0.09 | 1.30 / 0.28 | 10.84 / 1.48 |
| Warm | packaged | TypeScript | 95.50 / 11.05 | 197.00 / 3.06 | 6.11 / 0.83 | 5.12 / 0.67 | 64.01 / 3.20 |
| Warm | packaged | Rust | 42.03 / 11.00 | 70.92 / 5.42 | 1.03 / 0.26 | 1.40 / 0.26 | 12.10 / 2.23 |

The nested Rust spans put the cold Git probe at 149.926 ms median, with a range of 138.244 to 151.894 ms. With the Git stub warmed it took 3.375 ms median. In five fresh sandboxes, invoking the new fixture script directly under `sandbox-exec` took 122.566 to 143.582 ms. Invoking the same file a second time took 8.103 to 9.626 ms. Asking `/bin/sh` to interpret the file took 7.622 to 8.869 ms. The latter timings include starting `sandbox-exec`; the Rust spans do not.

The warm packaged run still spends 18.648 ms median on engine activation. Memory has 9.803 ms of that, background-bash 4.775 ms and RTK 2.745 ms. Memory resolves the Git root before it can read and project the current snapshot. Its recall appends hidden context that the first model request consumes. Deferring the entire recall would move work to an early prompt rather than remove it. Do not treat the cold fixture script's cost as a product gain.
