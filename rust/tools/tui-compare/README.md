# Compare the daemon TUI in tmux

Run from the worktree root on macOS with Node 22.23.4, the built TypeScript workspace and `/opt/homebrew/bin/tmux`. Neither side loads real credentials. Each model request goes to its own scripted loopback provider.

```sh
node --test rust/tools/tui-compare/compare.test.mjs
node rust/tools/tui-compare/run.mjs --pair ts,ts
node rust/tools/tui-compare/run.mjs --pair ts,ts
node rust/tools/tui-compare/run.mjs --pair ts,rust
node rust/tools/tui-compare/run.mjs --scenario tool --keep
```

`ts,rust` is the default. Side `a` is always the reference. Side `b` is the second daemon in `--pair`. The Rust executable defaults to `/tmp/felan-rust-target/parent/debug/felan-daemon`. To select another isolated build, set `FELAN_TUI_RUST_DAEMON` to its absolute path outside the account home.

The runner prints the output directory under `/tmp`. It writes the original `capture-pane -p -e` bytes and stripped text for each side at each checkpoint. The checkpoint JSON gives the first differing line, numbered starting at 1. Text differences take precedence over color differences. For a color difference, each entry gives the text offset and SGR parameters. The per-scenario and run summaries also record failed waits, provider request count errors and cleanup failures. Any such failure or screen difference sets a nonzero exit code. A client launch failure leaves the failed pane available for capture, but the runner does not send scenario input to that pane. Those captures are startup diagnostics, not comparisons of feature behavior.

`--keep` adds the fixture provider requests and bounded daemon logs to the output directory. Both modes keep checkpoint evidence and remove stopped fixtures. Do not copy real credentials into these directories.

## Isolation and launch

Every scenario starts with fresh `/tmp/felan-tui-compare-a` and `/tmp/felan-tui-compare-b` directories. If either exists, the runner refuses to start. Each has a private tmux socket, a 120 by 40 detached session, its own `HOME`, `TMPDIR`, workspace, `rt/agent`, empty `auth.json` and a copy of `rust/session-cases/host.m1.json`. The scripted provider writes `models.json` and `settings.json`. Panes run `/usr/bin/env -i` with an explicit environment. The TUI starts the daemon through `--daemon-runtime`, including on a cold Rust launch.

The checkout and Node executable may live under the real home. The runner copies the executable, built packages and dependencies to a temporary build directory so clients do not need access to that home. It rejects external dependency links. The macOS sandbox denies tmux, the TUI and their descendants access to the account home and coordinator. It also applies to the stop client. The private fixture profile names the denied paths, not real credential values.

The built TypeScript target resolver derives the coordinator independently of `HOME` and `TMPDIR`. In the **temporary copy only**, the runner substitutes the fixture home and sibling `coordinator` directory. It adds a guard that refuses any target except the two explicit fixture runtimes. If the expected resolver code changes, staging fails rather than falling back to the real coordinator. The TypeScript ownership, lock, peer and readiness checks still run. The two clients use the same staged files.

Only the Rust side loads `rust-daemon/register.mjs` with `NODE_OPTIONS`. Its resolve hook redirects `@felan-ai/felan/daemon-host` to a Node launcher. The launcher computes the digest using the staged client's `resolveClientHostComposition`, then passes the target, original arguments, digest and descriptor 3 to the Rust child. It forwards SIGINT and SIGTERM.

Readiness requires a rendered header and a created session in the fixture's control database, not just an unchanged editor while the daemon starts. If the optional dependency checklist appears, the runner saves the first screen and presses Escape. It never approves an installation. The `startup` scenario compares both the first-launch screen and the ready editor. At shutdown the runner closes the private tmux server before calling `daemon stop --daemon-runtime` so a reconnecting TUI cannot start another daemon. It checks the process list before deleting each fixture and refuses to delete a live one.

## Rust launch prerequisite

The executable must start without reading the checkout under the account home. The M1 binary still does: `rust/crates/felan-daemon-bin/src/main.rs` passes its compile-time checkout to `local_installation`, and the sandbox ends that launch with exit code 1 before readiness. Until the binary is self-contained (ADR-023), run the mixed pair with `FELAN_TUI_ALLOW_CHECKOUT_READ=1`. It adds a read-only exception for the worktree and nothing else under the account home.

The Rust daemon's standard error goes to `rust-daemon.stderr.log` in the fixture root, because a daemon that fails before it owns its runtime directory has nowhere else to log. `--keep` copies it to the output directory.

## Shutdown

The runner stops each daemon with the client's own `daemon stop`, then `daemon stop --force`. If processes that name the fixture root are still alive after that, it reports them as an issue, which fails the scenario, and then signals them with SIGTERM and SIGKILL so no daemon outlives the run.

## Normalization rules

The raw artifacts retain every value. The comparison changes only these values:

| Value | Why it varies between reference runs | Scope |
| --- | --- | --- |
| Fixture root | The clients use different directories. | Only that side's exact canonical root string. The rest of the path stays visible. |
| Provider port | Each loopback listener asks the OS for a free port. | Only `127.0.0.1:<assigned port>/`. |
| Session UUID | Each daemon allocates its own session. | Only the actual session ID read from that fixture's database. Other UUIDs are literal text. |
| Task ID | `TaskCreate` uses three random bytes. | IDs from priority-labelled task rows, numbered by first appearance. Repeated references must agree. |
| Process ID and timestamp | Background bash names a job `bash-<timestamp>-<random suffix>`. | Only IDs on process rows. The short ID on a completion notice must match a full ID on that screen. This is the job ID, not an OS PID. |
| Tool duration | The activity group measures elapsed wall time. | Only the duration on completed read, task-update and command group headings. A missing duration remains a difference. |

Versions, costs, token counts, arbitrary dates, whitespace, errors and model prose are not noise. After comparing normalized text, the runner compares the SGR sequence and its character position on each line. It does not ignore colors on matching text.

## Add a scenario

Add a record to `scenarios/m1.mjs` with a unique `id`, `steps` and an optional `files` map of relative workspace paths to text. `provider` contains one `session-compare/provider.mjs` reply per expected POST. For example:

```js
scenario('read-note', [
  { prompt: 'Read note.txt.' },
  { wait: { text: 'Finished reading.', timeoutMs: 4000 } },
  { checkpoint: 'answer' },
], [call('read', { path: 'note.txt' }), reply('Finished reading.')], { 'note.txt': 'A violet bicycle.\n' })
```

The parity steps are `text`, `keys`, `prompt`, `wait`, `checkpoint` and `resize`. Use one action per step. A prompt sends text and Enter. `keys` accepts a tmux key or a list of keys. Wait for a fixed `ms`, for `text`, or use `idle: true` or `settle: true` with a bounded `timeoutMs`. A text wait may set `onTimeout: 'observe'`. Prefer waiting for a distinctive model response or dialog label to sleeping. A `resume: true` step launches a second TUI with `--continue` in the same fixture without closing the first. The resume case waits for the previous assistant message in that new pane.

For cancellation, gate the second text part with `after` and never release it. For background bash the completion notice starts another model turn, so script a reply to that notice as well. This case requests a PTY so the process has a real terminal and the macOS sandbox does not need the set-ID `ps` executable to allocate a process group. Run the new case against `ts,ts` twice before treating a mixed-pair difference as a Rust finding.
