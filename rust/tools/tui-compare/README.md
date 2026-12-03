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

`--host-config <path>` selects the host configuration copied into both fixtures. Paths are relative to the working directory. Without it, the runner uses `rust/session-cases/host.m1.json` and the original catalog. Both `rust/session-cases/tui/host.k4.json` and `apps/felan/src/host.json` enable the full catalog and scripted session titles. The runner refuses a host config in the account's `.felan` directory.

Run one comparison at a time. Run each K4 scenario against two TypeScript daemons twice before comparing TypeScript with Rust. For example, from the worktree root:

```sh
node rust/tools/tui-compare/run.mjs --host-config rust/session-cases/host.k4.json --scenario k4-powerline --pair ts,ts
node rust/tools/tui-compare/run.mjs --host-config rust/session-cases/host.k4.json --scenario k4-powerline --pair ts,ts
node rust/tools/tui-compare/run.mjs --host-config rust/session-cases/host.k4.json --scenario k4-powerline --pair ts,rust
```

Repeat with `k4-context`, `k4-prewalk`, `k4-markitdown`, `k4-prompt-history`, `k4-session-title`, `k4-output-style` and `k4-slash-list`. The title scenario waits for the scripted title in `/sessions`. The output-style scenario changes the daemon default to explanatory and opens a new session before its prompt. No scenario installs MarkItDown.

The runner prints the output directory under `/tmp`. It writes the original `capture-pane -p -e` bytes and stripped text for each side at each checkpoint. The checkpoint JSON gives the first differing line, numbered starting at 1. Text differences take precedence over color differences. For a color difference, each entry gives the text offset and SGR parameters. The per-scenario and run summaries also record failed waits, provider request count errors and cleanup failures. Any such failure or screen difference sets a nonzero exit code. A client launch failure leaves the failed pane available for capture, but the runner does not send scenario input to that pane. Those captures are startup diagnostics, not comparisons of feature behavior.

`--keep` adds the fixture provider requests and bounded daemon logs to the output directory. On startup failure the runner saves any available daemon logs even without `--keep`. Both modes keep checkpoint evidence and remove stopped fixtures. Do not copy real credentials into these directories.

## Isolation and launch

Every scenario starts with fresh `/tmp/felan-tui-compare-a` and `/tmp/felan-tui-compare-b` directories. If either exists, the runner refuses to start. Each has a private tmux socket, a 120 by 40 detached session, its own `HOME`, `TMPDIR`, workspace, `rt/agent`, empty `auth.json` and a copy of the selected host config. The scripted provider writes `models.json` and `settings.json`. Panes run `/usr/bin/env -i` with an explicit environment. The TUI starts the daemon through `--daemon-runtime`, including on a cold Rust launch.

The checkout and Node executable may live under the real home. The runner copies the executable, built packages and dependencies to a temporary build directory so clients do not need access to that home. It rejects external dependency links. The macOS sandbox denies tmux, the TUI and their descendants access to the account home and coordinator. It also applies to the stop client. The private fixture profile names the denied paths, not real credential values.

The built TypeScript target resolver derives the coordinator independently of `HOME` and `TMPDIR`. In the **temporary copy only**, the runner substitutes the fixture home and sibling `coordinator` directory. It adds a guard that refuses any target except the two explicit fixture runtimes. If the expected resolver code changes, staging fails rather than falling back to the real coordinator. The TypeScript ownership, lock, peer and readiness checks still run. The two clients use the same staged files.

Only the Rust side loads `rust-daemon/register.mjs` with `NODE_OPTIONS`. Its resolve hook redirects `@felan-ai/felan/daemon-host` to a Node launcher. The launcher computes the digest using the staged client's `resolveClientHostComposition`, then passes the target, original arguments, digest and descriptor 3 to the Rust child. It forwards SIGINT and SIGTERM.

Readiness requires a rendered header, a created session in the fixture's control database, and a daemon that reports the client as attached. The runner asks with the client's own `daemon status --json`. The daemon stores the session row before the client attaches. Input sent in between reaches a client without a session: its command list holds only the built-in commands, and `/daemon status` reports the session as active work with no attachment. For the first client the runner also waits until the daemon reports no active work. For a `resume: 'fresh'` client it waits for one more attachment than before the launch. If the optional dependency checklist appears, the runner saves the first screen and presses Escape. It never approves an installation. The `startup` scenario compares both the first-launch screen and the ready editor. At shutdown the runner closes the private tmux server before calling `daemon stop --daemon-runtime` so a reconnecting TUI cannot start another daemon. It checks the process list before deleting each fixture and refuses to delete a live one.

Each scenario directory holds `timeline.a.txt` and `timeline.b.txt`. They list every screen change the runner saw while it waited, with the milliseconds since the fixture was created and the last four screen lines. Read them first when a checkpoint differs: they show which side was still changing and for how long.

The Rust daemon's standard error goes to `rust-daemon.stderr.log` in the fixture root, because a daemon that fails before it owns its runtime directory has nowhere else to log. `--keep` copies it to the output directory.

## Shutdown

The runner stops each daemon with the client's own `daemon stop`, then `daemon stop --force`. If processes that name the fixture root are still alive after that, it reports them as an issue, which fails the scenario, and then signals them with SIGTERM and SIGKILL so no daemon outlives the run.

## Live check with a real provider

`live.mjs` sends one short prompt through a real provider on each daemon and prints one JSON line per daemon with the reply, the stop reason and the token usage. The user allowed this on 2026-12-02 (ADR-024). It costs a few thousand input tokens per run.

```sh
node rust/tools/tui-compare/live.mjs --provider openai-codex --model gpt-6-luna
node rust/tools/tui-compare/live.mjs --provider openai-codex --model gpt-6-luna --prompt "Read the file note.txt with the read tool and reply with only its content."
node rust/tools/tui-compare/live.mjs --provider openai-codex --op host.subscriptions
```

With `--op host.subscriptions` it starts each daemon, calls the operation over the local socket from inside the sandbox, prints both replies and compares them with every number replaced, because the two readings are taken seconds apart. This costs no tokens.

- It reads one credential from the real `auth.json`, writes it into each fixture and never prints it. This is the only read of the account home in this directory. Everything after that runs in the same sandbox as the tmux comparison.
- It refuses an OAuth login that expires within 90 minutes. A refresh inside the sandbox rotates the refresh token and can invalidate the real login.
- After each run it compares the fixture's `auth.json` with what it wrote. A change means the daemon refreshed the login, the run fails, and the real login may need `/login`.
- The sandbox cannot run `/bin/ps`, which the foreground `bash` tool needs on macOS, so a tool check uses `read` on `note.txt`.
- Equal `total` tokens on both daemons, and a cache read on the second run, show that both sent the same prompt.

## Normalization rules

The raw artifacts retain every value. The comparison changes only these values:

| Value | Why it varies between reference runs | Scope |
| --- | --- | --- |
| Fixture root | The clients use different directories. | Only that side's exact canonical root string. The rest of the path stays visible. |
| Provider port | Each loopback listener asks the OS for a free port. | Only `127.0.0.1:<assigned port>/`. |
| Session UUID | Each daemon allocates its own session. | Only the actual session ID read from that fixture's database. Other UUIDs are literal text. |
| Task ID | `TaskCreate` uses three random bytes. | IDs from priority-labelled task rows, numbered by first appearance. Repeated references must agree. |
| Process ID and timestamp | Background bash names a job `bash-<timestamp>-<random suffix>`. | Only IDs on process rows. A short ID on a completed or killed process notice must match a full ID on a process row in this or an earlier checkpoint. The two TypeScript panes showed different six-digit suffixes after stopping the PTY in `process-control`. This is the job ID, not an OS PID. |
| Tool duration | The activity group measures elapsed wall time. Two TypeScript runs reported 85 ms and 84 ms for the same subagent spawn, and 259 ms and 258 ms for the same read in the navigator. Three TypeScript runs reported 43 ms, 39 ms and 42 ms for the same loopback fetch. | Only completed read, task-update, command, subagent coordination and web action group headings, including read headings inside the navigator. A missing duration remains a difference. |
| Subagent notice ID | The daemon allocates a new execution ID on spawn. Two TypeScript runs displayed `68ecd8cc` and `807b53ca` for the same completed subagent. | Only the eight hex digits on a terminal subagent notice. Repeated notices must refer to the same subagent. |
| Subagent duration | The navigator and rail show elapsed wall time. TypeScript captures of the same navigator checkpoint showed `0.1s` and `0.2s` across runs. | Only the duration in the navigator header and on a subagent row beside its reported cost. The cost and activity stay visible. |
| Fusion duration | Each answer and the comparison measure model request time. Two TypeScript runs reported 50 ms and 10 ms for the first answer. | Only the duration in the review's model metrics lines. The model, tokens, cost and answer stay visible. |

Versions, costs, token counts, arbitrary dates, whitespace, errors and model prose are not noise. After comparing normalized text, the runner compares the SGR sequence and its character position on each line. It does not ignore colors on matching text.

## Session tree and session files

| Scenario | What the TypeScript TUI does |
| --- | --- |
| `session-tree` | Opens `/tree`, selects an earlier assistant message, and chooses `No summary`. Sends a prompt on the new branch, then returns to the original branch and checks its active marker. |
| `session-fork` | Uses `/fork` to select the second of three user messages. The fork keeps the first turn and puts the selected prompt back in the editor as a draft. It then accepts a revised prompt. |
| `session-rename` | Enters a name in `/rename` and checks that `/sessions` shows it. |
| `session-resume-list` | Starts a second client with `--resume` while the first is still attached. The picker lists the current conversation and an unregistered Pi transcript from the fixture's agent directory. The second client resumes the current conversation. |
| `session-delete` | Closes one session, opens another, then deletes the closed session with Ctrl+D in `/sessions` and confirms with Enter. The picker still shows the kept session and no longer finds the deleted one. |

The TypeScript daemon exposes `session.clone`, `session.export` and `session.import` over the protocol. The daemon TUI has no built-in command or picker action for them. `/fork` calls `fork`, not `session.clone`, and `--resume` lists existing sessions without calling `session.import`. The protocol scenarios [`session-tree`](../../session-cases/scenarios/session-tree.json) and [`session-files`](../../session-cases/scenarios/session-files.json) cover clone and the JSONL export/import round trip. There are no tmux checkpoints for those operations.

## Add a scenario

Add a record to the appropriate scenario file under `scenarios/`, with a unique `id`, `steps` and an optional `files` map of relative workspace paths to text. `provider` contains one `session-compare/provider.mjs` reply per expected POST. For example:

```js
scenario('read-note', [
  { prompt: 'Read note.txt.' },
  { wait: { text: 'Finished reading.', timeoutMs: 4000 } },
  { checkpoint: 'answer' },
], [call('read', { path: 'note.txt' }), reply('Finished reading.')], { 'note.txt': 'A violet bicycle.\n' })
```

The parity steps are `text`, `keys`, `prompt`, `wait`, `checkpoint` and `resize`. Use one action per step. A prompt sends text and Enter. `keys` accepts a tmux key or a list of keys. Wait for a fixed `ms`, for `text`, or use `idle: true` or `settle: true` with a bounded `timeoutMs`. `settle` returns when the screen has not changed for 450 ms, and `idle` after 700 ms with no activity text near the bottom. Neither returns while the footer shows `savings …`, which the footer shows until its first savings query has an answer. A text wait may set `onTimeout: 'observe'`. Prefer waiting for a distinctive model response or dialog label to sleeping. A `resume: true` step opens a second TUI with `--continue`. Use `resume: 'picker'` for `--resume`. Both modes leave the first TUI running in the same fixture. An optional `legacy` record with `id`, `title` and `prompt` seeds a pre-daemon Pi transcript for the fixture's working directory before launch. The runner does not create a control database row for the transcript.

For cancellation, gate the second text part with `after` and never release it. For background bash the completion notice starts another model turn, so script a reply to that notice as well. This case requests a PTY so the process has a real terminal and the macOS sandbox does not need the set-ID `ps` executable to allocate a process group. Run the new case against `ts,ts` twice before treating a mixed-pair difference as a Rust finding.

## Compaction

The `compact-manual` and `compact-threshold` cases hold the scripted summary until the TUI displays `Compacting context`. A `release` step opens the named provider gate. They then compare the compaction notice and expand the summary with Ctrl+O. The default configuration uses the native summary. The K4 configuration loads the session-compaction extension and uses its verified summary.

The `compact-branch` case selects `Summarize` in `/tree`, then reopens the tree and checks the written branch summary.

## Process control, restart and eviction

`process-control` starts a PTY, opens its output in `/processes`, sends stdin with the document action, reads it back and stops the job. `restart-slow` confirms a restart during a gated reply. `restart-question` uses a second TUI to confirm restart while the first shows the question. Both restart cases launch a new client with `--continue` after the restart notice. `idle-eviction` leaves the original session with `/new` and waits for its control row to become evicted before reopening it through `/sessions`.

## Subagents and Fusion

`k6-subagent-complete` spawns a worker through `Agent`, checks the rail and Alt+A navigator, then checks the parent's completion notice and the child's transcript. `k6-subagent-steer` enters a message in the navigator and checks that it reaches the child's transcript. `k6-subagent-cancel` stops the child with `x` and checks the notice in the parent. `k6-parent-cancel` presses Escape during the parent's reply. The worker stays active and delivers its result when released.

`k6-fusion-review` starts `/fusion` with two configured participants, approves the three model calls and opens the review with both answers and the comparison. The scripted provider selects replies by requested model, so concurrent requests can arrive in either order. The scenario closes the review without asking for synthesis.
