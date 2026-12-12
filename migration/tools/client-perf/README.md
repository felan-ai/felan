# Compare terminal client performance

This measures the built TypeScript TUI and the release Rust TUI in a 120 by 40 raw PTY. It needs macOS, the built TypeScript workspace, Node 22.23.4, and the system Python 3, `sandbox-exec` and `ps`. Do not rebuild TypeScript to run this tool. No terminal emulator or tmux session paints the screen.

The warm daemon launch and the terminal driver use the same private environment. It denies managed dependency installs and puts `claude` and `agy` stand-ins before the system path. A scenario can supply its own executable ahead of the stand-ins.

## Record and check

Build the two Rust executables from the same commit. If the worktree has concurrent changes, build from `git archive` in a fresh directory under `/tmp`. Use that copy and the worktree's `Cargo.lock`.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/b3 CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
export CARGO_NET_OFFLINE=true
/opt/homebrew/bin/cargo build --release -p felan-cli -p felan-daemon-bin
```

Run from the worktree root. Use the actual build commits in the command. Do not start a full run while a tmux or daemon performance comparison is active.

```sh
node --test migration/tools/client-perf/client-perf.test.mjs
node migration/tools/client-perf/run.mjs \
  --rust-client /tmp/felan-rust-target/b3/release/felan \
  --rust-daemon /tmp/felan-rust-target/b3/release/felan-daemon \
  --client-commit "$(git rev-parse HEAD)" --daemon-commit "$(git rev-parse HEAD)"
```

Add `--smoke` for one measured trial with less typing, fewer provider deltas, a shorter history, fewer tools, and a short idle observation. Smoke results cannot be compared with full results. The runner writes both reports in `results/<timestamp>-<pid>/`. `--out label` chooses a new directory under `results/`. The command exits nonzero for a failed workload, cleanup failure or differing screen. The reports still contain all available observations. A lock under `/tmp` prevents two runs of this tool on the same account. If the runner was killed before cleanup, check for its processes and fixtures before removing a stale lock.

The first full recording is in [first-run/report.md](first-run/report.md) and [first-run/report.json](first-run/report.json). It is from before the idle client slept and renders were merged. [m7/report.md](m7/report.md) and [m7/report.json](m7/report.json) are the recording of the final verification, commit `a2be8234`, at a load average of about 3: 440 of 440 workloads completed and all 200 measured Rust outcomes match. The recording script is `run.mjs`. Each run records TypeScript again. The first successful measured TypeScript screen on a given daemon is the reference for that workload and daemon. The tool uses the tmux comparison's text normalization. It checks visible text, not color, cursor visibility, scrollback or the rate at which a real terminal paints. The PTY driver rejects unsupported terminal controls rather than treating an incomplete reconstruction as a match. The JSON names the first differing line and character column and retains all screens, typing samples, failures and warm-ups. A failed or differing observation does not enter the tables.

## What the workloads measure

Each pair uses one discarded warm-up and ten fresh measured trials. The tool alternates client and daemon order and runs active workloads one at a time. The four isolated clients in an idle round share a 30-second observation window. Their daemons are not shared. The fixture uses the three-extension host from the comparison tools, a synthetic OpenAI-compatible provider on loopback, and the same terminal dimensions as the tmux comparison. It disables the optional powerline footer and automatic compaction.

- Cold launch starts just before the PTY fork. The client starts its daemon when no daemon is running. Warm launch starts the client after a foreground daemon has confirmed readiness on the same isolated socket. OS caches are not cleared. First byte includes device probes. Ready requires the Felan header, a registered session, at least one attachment and no active work. A resumed transcript can put the header offscreen, so history uses the last seeded answer marker. The driver dismisses the optional dependency checklist with Escape and never installs anything. Ready time is the later of the readiness check and the last visible redraw, after a 450 ms observation that checks the screen was stable. That observation does not enter wall time unless the visible text changes.
- Typing checks each key's new marker in the displayed editor before sending the next one. It measures the interval between PTY input write and receipt of the matching redraw. Each trial reports the median and p95 of 200 measurements on an empty editor and on an editor prefilled with a 2,000-character draft in four bracketed pastes below the editor's collapse threshold. The table summarizes those per-trial statistics.
- A 20,000-delta reply ends when its final marker is visible, the daemon is idle, and the screen no longer changes. The tool also checks the entire persisted assistant text. Wall time runs from PTY input to the final visible redraw. The provider yields for 1 ms every 64 deltas, as in the daemon benchmark. Those waits set a floor on end-to-end wall time. Peak RSS is the client's lifetime maximum from `wait4`, including launch and shutdown, and does not include daemon memory.
- History opens a seeded transcript with 300 user and assistant turns and no provider requests. It reuses the mixed-text data in `perf/fixtures.mjs`. The tool records readiness time, client RSS and terminal bytes. It sends 50 PageUp and 50 PageDown keys one at a time, verifies the viewport moved away from the latest turn, then checks the screen returned to the starting text. CPU and output bytes measure that round trip.
- The 32-tool workload approves no action. The scripted turn asks the already exempt `read` tool to read one synthetic file 32 times. The tool checks all results in the transcript plus the final visible reply.
- Idle waits three seconds after all clients are ready, then measures attached-client CPU for 30 seconds. Percent is relative to one core. Nothing drives the terminal during this window. The tool checks the screen did not change and the provider received no requests.
- Ready RSS reports the client alone and the sum of client RSS and its daemon RSS. Summed RSS can count shared pages twice. CPU is cumulative `/bin/ps` time sampled on the exact client PID. CPU and RSS exclude the PTY driver. Short workloads can round to zero at `ps` resolution. Terminal bytes count the bytes read at the PTY, including control sequences, not frame count, protocol traffic or rendered glyphs.
- Install size uses the TypeScript totals and method in [the daemon report](../perf-compare/after-pf2/report.md#install-size). The Rust number is the logical byte size of the `felan` executable. It contains the client and daemon. The separate daemon passed to the tool lets the two client builds use the same Rust daemon in this comparison. It is not part of the installed Rust count.

The table gives the median, nearest-rank p95 and max-minus-min spread. With ten samples p95 is the maximum. Concurrent machine activity, PTY scheduling, sampling granularity and cache state can affect the measurements. The load average does not identify which process caused load.

## Isolation

The runner imports the tmux comparison's build staging, launcher, fixture, and screen normalization. It changes the target guard in the staged copy to permit only one fresh private fixture per client launch. It runs every client and daemon with an explicit isolated target, private HOME, agent directory, and clean environment. The macOS sandbox denies account-home and production coordinator access, dotenv reads, and outbound network traffic except to the private daemon socket and the one synthetic provider port. It never uses the account daemon, installs tools, or reads real credentials. On exit it reaps the client, terminates only daemon processes that have the exact serialized fixture target, and removes the private runtime and staged build.
