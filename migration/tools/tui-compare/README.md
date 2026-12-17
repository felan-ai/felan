# Compare the daemon TUI in tmux

Run from the worktree root on macOS with Node 22.23.4, the built TypeScript workspace and `/opt/homebrew/bin/tmux`. Neither side loads real credentials. Each model request goes to its own scripted loopback provider.

The panes and their daemons deny managed dependency installs even with the packaged host. Scenario tools precede the `claude` and `agy` stand-ins on `PATH`. The separate `live.mjs` diagnostic also denies installs and shadows those programs, but it deliberately uses the selected real provider. Do not run it as part of the offline comparison.

```sh
node --test migration/tools/tui-compare/compare.test.mjs
node migration/tools/tui-compare/run.mjs --pair ts,ts
node migration/tools/tui-compare/run.mjs --pair ts,ts
node migration/tools/tui-compare/run.mjs --pair ts,rust
node migration/tools/tui-compare/run.mjs --scenario tool --keep
```

`ts,rust` is the default. Side `a` is always the reference. Side `b` is the second daemon in `--pair`. The Rust executable defaults to `/tmp/felan-rust-target/parent/debug/felan-daemon`. To select another isolated build, set `FELAN_TUI_RUST_DAEMON` to its absolute path outside the account home. With `--clients ts,rust`, the value `self` sets no daemon command at all: the Rust client then starts the daemon from its own executable with `--internal-daemon`, as an installed build does.

`--clients` defaults to `ts,ts`. Use `--clients ts,rust` and set `FELAN_TUI_RUST_CLIENT` to an absolute path to the client executable. With `--pair ts,ts`, the Rust client uses the TypeScript daemon. With `--pair ts,rust`, it uses the Rust daemon. Side `a` always runs the TypeScript client and daemon and records the reference screens each time.

To check client selection before the Rust TUI is ready, use the stand-in below. It replaces itself with the staged TypeScript client. It uses `FELAN_DAEMON_COMMAND` to select the daemon, but does not test the Rust client's renderer or launcher.

```sh
export FELAN_TUI_RUST_CLIENT="$PWD/migration/tools/tui-compare/client/stand-in.sh"
export FELAN_TUI_RUST_DAEMON=/tmp/felan-rust-target/k9/release/felan-daemon
for pair in ts,ts ts,rust; do
  node migration/tools/tui-compare/run.mjs --clients ts,rust --pair "$pair" \
    --scenario tool --scenario ask-user --scenario session-fork || break
done
```

`--host-config <path>` selects the host configuration copied into both fixtures. Paths are relative to the working directory. Without it, the runner uses `migration/session-cases/host.m1.json` and the original catalog. Both `migration/session-cases/tui/host.k4.json` and `original/apps/felan/src/host.json` enable the K4 and K6 scenarios and scripted session titles. Only `original/apps/felan/src/host.json` adds the M3 scenarios, except `m3-login-nav`, which runs on every host. The runner refuses a host config in the account's `.felan` directory.

`--list` prints the selected scenario IDs, one per line in catalog order. It reads the selected host config and validates any `--scenario` filters, but creates no directory or process and needs no client or daemon executable. Use the same `--host-config` and repeated `--scenario` options for a listing and its run.

Run one comparison at a time unless each run owns a different `FELAN_COMPARE_SLOT` from 1 to 9. Never share a slot between active runs. The web and MCP fixtures still bind the shared loopback ports 41081 and 41082, so scenarios that use the same port must run one at a time even on different slots. Run each new or changed scenario against two TypeScript daemons twice before comparing TypeScript with Rust. For example, from the worktree root:

```sh
node migration/tools/tui-compare/run.mjs --host-config migration/session-cases/host.k4.json --scenario k4-powerline --pair ts,ts
node migration/tools/tui-compare/run.mjs --host-config migration/session-cases/host.k4.json --scenario k4-powerline --pair ts,ts
node migration/tools/tui-compare/run.mjs --host-config migration/session-cases/host.k4.json --scenario k4-powerline --pair ts,rust
```

Repeat with `k4-context`, `k4-prewalk`, `k4-markitdown`, `k4-prompt-history`, `k4-session-title`, `k4-output-style` and `k4-slash-list`. The title scenario waits for the scripted title in `/sessions`. The output-style scenario changes the daemon default to explanatory and opens a new session before its prompt. No scenario installs MarkItDown.

`k4-prompt-history` resumes `session-tree-leaves`, whose two prompt timestamps are fixed. It sends no live prompts and needs no clock normalization. `v13-at-files` warms its `fd` stub and waits for the editor's rule beneath `@` before capturing its first menu. `m3-rtk-show` warms its version stub with a 30-second budget, then verifies it before showing its status. A first-start scan can exceed the runtime probe's five-second limit and cache a missing result. The scenario suppresses the warning for that initial probe. Run these three with repeated `--scenario` options and `--host-config original/apps/felan/src/host.json`. Each run records the original's screens before comparing, with no stored screen reference to refresh.

The runner prints the output directory under `/tmp`. It writes the original `capture-pane -p -e` bytes and stripped text for each side at each checkpoint. The checkpoint JSON gives the first differing line, numbered starting at 1. Text differences take precedence over color differences. For a color difference, each entry gives the text offset and SGR parameters. The per-scenario and run summaries also record failed waits, provider request count errors and cleanup failures. Any such failure or screen difference sets a nonzero exit code. A client launch failure leaves the failed pane available for capture, but the runner does not send scenario input to that pane. Those captures are startup diagnostics, not comparisons of feature behavior.

`--keep` adds the fixture provider requests and bounded daemon logs to the output directory. On startup failure the runner saves any available daemon logs even without `--keep`. Both modes keep checkpoint evidence and remove stopped fixtures. Do not copy real credentials into these directories.

## Isolation and launch

Every scenario starts with fresh `/tmp/felan-tui-compare-a` and `/tmp/felan-tui-compare-b` directories. If either exists, the runner refuses to start. Each has a private tmux socket, a 120 by 40 detached session, its own `HOME`, `TMPDIR`, workspace, `rt/agent`, `auth.json` with no credentials except for the synthetic loopback key in `m3-logout-nav`, and a copy of the selected host config. The scripted provider writes `models.json` and `settings.json`. Panes run `/usr/bin/env -i` with an explicit environment. The TUI starts the daemon through `--daemon-runtime`, including on a cold Rust launch.

When `FELAN_COMPARE_SLOT` is set, the shared contract in `migration/tools/compare-slot.mjs` selects two other roots of the same length. Slot 1 uses `felan-tui-compare-c` and `felan-tui-compare-d`. Slot 4 uses `felan-tui-compare-i` and `felan-tui-compare-j`. An unset or empty variable keeps the default roots. Invalid values stop the run before it creates anything. Artifact labels stay `a` for the reference and `b` for the compared client on every slot.

The checkout and Node executable may live under the real home. The runner copies the executable, built packages and dependencies to a temporary build directory so clients do not need access to that home. It rejects external dependency links. The macOS sandbox denies tmux, the TUI and their descendants access to the account home and coordinator. It also applies to the stop client. The private fixture profile names the denied paths, not real credential values. The Node executable and the selected Rust client are hard links when the temporary directory is on the same volume, and copies otherwise. macOS scans an executable the first time it runs, about 1.6 s for Node, and runs those scans one after another, so six runs that each copied both executables waited more than 12 s for a client to start.

The built TypeScript target resolver derives the coordinator independently of `HOME` and `TMPDIR`. In the **temporary copy only**, the runner substitutes the fixture home and sibling `coordinator` directory. It adds a guard that refuses any target except the two explicit fixture runtimes. If the expected resolver code changes, staging fails rather than falling back to the real coordinator. The TypeScript ownership, lock, peer and readiness checks still run. When both sides use the TypeScript client, they use the same staged files.

The TypeScript client loads `rust-daemon/register.mjs` with `NODE_OPTIONS` only when it needs to start the Rust daemon. Its resolve hook redirects `@felan-ai/felan/daemon-host` to a Node launcher. The launcher computes the digest using the staged client's `resolveClientHostComposition`, then passes the target, original arguments, digest and descriptor 3 to the Rust child. It forwards SIGINT and SIGTERM.

For `--clients ts,rust`, the runner copies the selected client executable into the temporary build. It sets `FELAN_DAEMON_COMMAND` to one absolute executable path, not a shell command. The path names either the Rust daemon or a wrapper with the staged Node executable as its interpreter. The wrapper checks the isolated target and runs the same TypeScript daemon entry as the reference client. The Rust client starts the selected executable with its standard daemon arguments and descriptor 3.

Readiness requires a rendered header, a created session in the fixture's control database, and a daemon that reports the client as attached. The runner asks with the client's own `daemon status --json`. The daemon stores the session row before the client attaches. Input sent in between reaches a client without a session: its command list holds only the built-in commands, and `/daemon status` reports the session as active work with no attachment. For the first client the runner also waits until the daemon reports no active work. For a `resume: 'fresh'` client it waits for one more attachment than before the launch. If the optional dependency checklist appears, the runner saves the first screen and presses Escape. It never approves an installation. The `startup` scenario compares both the first-launch screen and the ready editor. At shutdown the runner closes the private tmux server before calling `daemon stop --daemon-runtime` so a reconnecting TUI cannot start another daemon. It checks the process list before deleting each fixture and refuses to delete a live one.

Each scenario directory holds `timeline.a.txt` and `timeline.b.txt`. They list every screen change the runner saw while it waited, with the milliseconds since the fixture was created and the last four screen lines. Read them first when a checkpoint differs: they show which side was still changing and for how long.

The Rust daemon's standard error goes to `rust-daemon.stderr.log` in the fixture root, because a daemon that fails before it owns its runtime directory has nowhere else to log. `--keep` copies it to the output directory.

## Shutdown

The runner stops each daemon with the client's own `daemon stop`, then `daemon stop --force`. If processes that name the fixture root are still alive after that, it reports them as an issue, which fails the scenario, and then signals them with SIGTERM and SIGKILL so no daemon outlives the run.

## Live check with a real provider

`live.mjs` sends one short prompt through a real provider on each daemon and prints one JSON line per daemon with the reply, the stop reason and the token usage. The user allowed this on 2026-12-02 (ADR-024). It costs a few thousand input tokens per run.

```sh
node migration/tools/tui-compare/live.mjs --provider openai-codex --model gpt-6-luna
node migration/tools/tui-compare/live.mjs --provider openai-codex --model gpt-6-luna --prompt "Read the file note.txt with the read tool and reply with only its content."
node migration/tools/tui-compare/live.mjs --provider openai-codex --op host.subscriptions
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

A scenario may declare `declaredDifferences` with a `name`, `reason` and `checkpoints`. The runner applies them only with `--clients ts,rust --pair ts,rust`. Each application prints its name and reason and appears in that checkpoint's JSON. A declaration that does not apply fails the checkpoint, including when both screens have the row or both omit it. The original-daemon pairing compares without declarations.

`m3-login-nav` declares `ultra-setup-provider` at `providers` and `provider-selection`, under I-041 and ADR-049. Only the original's unselected `Google AI Ultra plan • not configured` row may be absent. The ten-provider count becomes nine. The eight-row viewport exposes exactly `Radius • not configured` in its place at the bottom, with the original's unselected provider color. The additional `radius-provider` checkpoint checks that provider on both clients without a rule. The comparison preserves the dialog's bottom anchor and compares all remaining text and SGR sequences. A changed provider, counter, color or surrounding screen still fails.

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

The parity steps are `text`, `keys`, `prompt`, `wait`, `checkpoint` and `resize`. Use one action per step. A prompt sends text and Enter. `keys` accepts a tmux key or a list of keys. Wait for a fixed `ms`, for `text`, or use `idle: true` or `settle: true` with a bounded `timeoutMs`. `settle` returns when the screen has not changed for 450 ms, and `idle` after 700 ms with no activity text near the bottom. Neither returns while the footer shows `savings …`, which the footer shows until its first savings query has an answer. A text wait may set `onTimeout: 'observe'`. Prefer waiting for a distinctive model response or dialog label to sleeping. A `resume: true` step opens a second TUI with `--continue`. Use `resume: 'picker'` for `--resume`. Both modes leave the first TUI running in the same fixture. An optional `legacy` record with `id` and `prompt` seeds a pre-daemon Pi transcript for the fixture's working directory before launch. Supply a `title` for a named session and an ISO UTC `timestamp` for a fixed age that differs from the default. An array seeds several transcripts. The runner does not create control database rows for these transcripts.

For cancellation, gate the second text part with `after` and never release it. For background bash the completion notice starts another model turn, so script a reply to that notice as well. This case requests a PTY so the process has a real terminal and the macOS sandbox does not need the set-ID `ps` executable to allocate a process group. Run the new case against `ts,ts` twice before treating a mixed-pair difference as a Rust finding.

## Compaction

The `compact-manual` and `compact-threshold` cases hold the scripted summary until the TUI displays `Compacting context`. A `release` step opens the named provider gate. They then compare the compaction notice and expand the summary with Ctrl+O. The default configuration uses the native summary. The K4 configuration loads the session-compaction extension and uses its verified summary.

The `compact-branch` case selects `Summarize` in `/tree`, then reopens the tree and checks the written branch summary.

## Process control, restart and eviction

`process-control` starts a PTY, opens its output in `/processes`, sends stdin with the document action, reads it back and stops the job. `restart-slow` confirms a restart during a gated reply. `restart-question` uses a second TUI to confirm restart while the first shows the question. Both restart cases launch a new client with `--continue` after the restart notice. `idle-eviction` leaves the original session with `/new` and waits for its control row to become evicted before reopening it through `/sessions`.

### Restart a stale client

`scenarios/v19.mjs` compares `empty-editor`, `draft`, `ordinary-dialog` and `exit-while-waiting`. Each scenario records the original twice in memory, then compares the Rust client on its own daemon. It checks the notice, the kept draft, the open settings dialog and the transcript after resuming the same session and cwd. The exit case presses Ctrl+C twice while a draft delays restart, then checks that no client or child remains and no retry connects across another timer interval. The daemon must stay up. The resumed Rust process must map the installed executable's inode, and a client-only restart must not pass `FELAN_RESTART_DAEMON` or send daemon lifecycle controls. These are selected screen lines and lifecycle assertions, not a whole-screen comparison.

Run from the repository root with Node 22.23.4, macOS, tmux, clang, codesign and lsof. The runner needs a comparison slot from 1 to 9 and takes slot 7 when none is set. It uses isolated offline fixtures and removes their processes and directories. No persistent recordings are written. Use `--original-only` to record and check the original twice without Rust, or repeat `--scenario` to select cases.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/v19b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0
export CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo FELAN_COMPARE_SLOT=7
nice -n 10 /opt/homebrew/bin/cargo build --locked --release -p felan-cli
node --test migration/tools/tui-compare/v19.test.mjs
node migration/tools/tui-compare/scenarios/v19.mjs --client-new "$CARGO_TARGET_DIR/release/felan"
```

The runner copies the installed executable and changes the packaged identity `felan-daemon-bin/platform/v1` to `felan-daemon-bin/platform/v0` at the same byte length in the old scratch copy. It replaces the inode before editing because staging may hard-link the input, then signs the copy ad hoc. Both executables must answer `--internal-client-build`, and the patched copy must report a different provider digest without changing the daemon version. It must also start the old daemon and terminal client. No shipped option or environment variable changes build metadata. Use `--client-old /absolute/path/to/felan` if a future binary no longer contains that data. No second source build or cache is needed for the current executable.

The verification runs it as the job `extra-stale-client` of the stage `extra`, in whichever slot the scheduler gives it, after the release build. It needs no cargo lock and no fixed TCP port, prints `PASS 4 scenarios, 8 original runs, 4 Rust runs. No recordings written.` as its last line, and takes 130 to 210 seconds.

## Subagents and Fusion

`k6-subagent-complete` spawns a worker through `Agent`, checks the rail and Alt+A navigator, then checks the parent's completion notice and the child's transcript. `k6-subagent-steer` enters a message in the navigator and checks that it reaches the child's transcript. `k6-subagent-cancel` stops the child with `x` and checks the notice in the parent. `k6-parent-cancel` presses Escape during the parent's reply. The worker stays active and delivers its result when released.

`k6-fusion-review` starts `/fusion` with two configured participants, approves the three model calls and opens the review with both answers and the comparison. The scripted provider selects replies by requested model, so concurrent requests can arrive in either order. The scenario closes the review without asking for synthesis.

## M3 coverage of the old TUI catalog

The checked-in `scripts/tui-parity/scenarios/{A,B,C,D}.mjs` files contain 41 scenarios. This table maps all 41 to checkpoints on the packaged host. It omits side-specific steps for the released client, legacy preference migration and filesystem preference probes, command inventory probes, and blocked steps. Model turns use scripted replies. A checkpoint listed here is a comparison, not a claim that the two daemons already match.

| Old scenario | Comparison scenario and checkpoints | Deliberate exclusions |
| --- | --- | --- |
| `A-startup` | `startup`: `first-launch`, `startup` | No legacy preference migration. |
| `A-slash-list` | `slash-list`, `k4-slash-list`: `commands` | No separate command inventory. |
| `A-autocomplete-filter` | `m3-autocomplete-filter`: `filtered`, `escaped` | None. |
| `A-editor-clear` | `m3-editor-clear`: `submitted`, `help-page-2`, `help-page-3`, `help-page-4`, `help-page-up`, `help-arrow-scroll`, `help-bottom`, `history-inserted` | Both sides use `/help`. Up recalls the command from editor history. Ctrl+R opens prompt history, which has its own scenarios. |
| `A-streaming` | `m3-exit-keys`: `streaming`; `greeting`: `greeting`; `k4-prompt-history`: `history`; `m3-history-scopes`: `project`, `all`, `inserted` | No live model prose. |
| `A-tool-display` | `tool`: `collapsed`, `expanded` | The script chooses `read` instead of letting a live model choose. |
| `A-bash` | `shell`: `context`, `no-context`; `m3-shell-output`: `delayed-output`, `stderr-nonzero` | None. |
| `A-keys` | `cancel`: `cancelled`; `m3-exit-keys`: `cancelled`, `ctrl-c`, `ctrl-d` | No comparison to the released client's exit behavior. |
| `A-resize` | `resize`: `narrow`, `wide` | None. |
| `A-long-input` | `editor`: `multiline` | None. |
| `A-notices` | `m3-unknown-command`: `unknown-command` | The packaged client rejects the command instead of sending it to the model. |
| `B-model` | `model`: `selector`; `m3-model-choice`: `selector`, `enter-default`, `ctrl-s-session`, `fresh-default` | On the current writable host, Enter saves the default and Ctrl+S is session-only. The steps follow the actual labels. |
| `B-thinking` | `m3-thinking`: `options`, `session-selected`, `reopened`, `default-selected` | The reasoning-capable fixture is used only for the selector. No live model request. |
| `B-settings` | `m3-settings`: `sections`, `general`, `general-page-2`, `general-page-3`, `general-page-4`, `cursor-search`, `cursor-changed`, `cursor-persisted`, `ask-user-display`, `tasks-display`, `prompt-history-display`, `powerline-display`, `prewalk-before`, `prewalk-changed`, `prewalk-persisted` | No legacy or client file digests, timestamps or raw JSON. The screens compare effective values after reopening. |
| `B-login-nav` | `m3-login-nav`: `methods`, `providers`, `provider-selection`, `filtered`, `back`, `cancelled` | No provider confirmation, credential entry or OAuth. |
| `B-logout-nav` | `m3-logout-nav`: `accounts`, `cancelled` | Uses a synthetic loopback key. No account is removed. |
| `B-sessions` | `m3-sessions`: `current-folder`, `all-scope`, `sort`, `named`, `paths`, `new`; `session-rename`: `name-input`, `renamed`, `renamed-list-row`; `session-fork`: `fork-picker`, `forked-with-draft`, `forked-answer` | No released-only `/name` command. |
| `B-resume` | `m3-resume-scroll`: `list`, `down-6`, `bottom`, `up-5`, `all-scope`, `paths`, `short-terminal`, `short-scrolled`, `restored`, `closed`; `session-resume-list`: `current-and-legacy`, `resumed-in-second-client` | The daemon picker shows session IDs, not legacy transcript paths. It does not show the old client's message counts. |
| `B-tree` | `session-tree`: `linear`, `branch-choice`, `rewound`, `two-branches`, `restored`, `original-branch-active` | No live model prose. |
| `B-history` | `k4-prompt-history`: `history`; `m3-history-scopes`: `session`, `project`, `all`, `back-to-session`, `inserted` | No legacy preference migration. |
| `B-themes` | `m3-themes`: `theme-search`, `picker`, `preview`, `applied` | Uses the built-in themes, not the account's custom files. |
| `B-trust` | `m3-workspace-skill`: `workspace-skill` | The trust prompt is about project Pi extensions written in JavaScript. The Rust daemon never loads those (I-002 in `migration/INCOMPATIBILITIES.md`), so it has nothing to ask about and the prompt is not compared. The scenario checks that a workspace skill is listed. |
| `C-subagent` | `k6-subagent-complete`: `rail`, `navigator`, `parent-result`, `completed-navigator`; `k6-subagent-steer`: `steer-accepted`, `steered-result`; `k6-subagent-cancel`: `stopped-navigator`, `parent-result`; `k6-parent-cancel`: `interrupted-parent`, `running-child`, `parent-result` | The script chooses the worker and its reply. |
| `C-background` | `background`: `processes`; `process-control`: `running`, `written`, `stopped` | Uses `/processes` and its actions, not the old extension shortcut or the old 22-second refresh timing. |
| `C-tasks` | `tasks`: `tasks`; `m3-task-detail`: `list`, `detail`, `back-to-list`, `graph`, `back-from-graph` | Uses `/tasks`, not the old extension shortcut. The detail scenario seeds task IDs because the detail and graph do not show the priority-labelled rows used to identify generated IDs. |
| `C-ask-user` | `ask-user`: `question`, `answered` | No legacy preference migration. |
| `C-prewalk` | `k4-prewalk`: `armed`, `status`, `exit` | None. |
| `C-tools` | `m3-tool-inspector`: `alt-t`, `tools-command` | The script fixes the call and result. |
| `D-memory` | `k8-memory`: `memory-history`, `new-session`; `m3-memory-lifecycle`: `view`, `closed-idle`, `reopened`, `reclosed-idle` | No account memory or requests to live models. |
| `D-context` | `k4-context`: `context`; `m3-context-lifecycle`: `view`, `closed-idle`, `reopened`, `reclosed-idle` | No one-sided force-stop step. Daemon teardown still runs on both sides. |
| `D-insights` | `m3-insights-filters`: `last-30-days`, `last-90-days`; `k8-insights`: `all-time` | Fixed-date transcripts replace account history. |
| `D-savings` | `k4-slash-list`: `commands`; `m3-savings`: `dashboard`, `closed` | No saved account measurements. The dashboard compares the fixture's zero totals. |
| `D-fusion-models` | `m3-fusion-models`: `unavailable-lineup`, `closed-idle`, `reopened`, `reclosed-idle` | No save or request to the unavailable model. |
| `D-fusion` | `k6-fusion-review`: `approval`, `review` | Fixture lineup and replies replace live models. |
| `D-web` | `m3-web-search`: `completed`, `result`; `k8-web-fetch`: `completed` | No public website or real search engine. The loopback SearXNG fixture returns one result. |
| `D-mcp` | `k8-mcp`: `servers` | The panel uses one loopback server rather than an empty account inventory. The released client's extra Enter is omitted. |
| `D-markitdown` | `k4-markitdown`: `status` | No installation. |
| `D-rtk` | `m3-rtk-show`: `status`; `k8-rtk-ansi`: `completed` | Uses a version stub. No installation or released-client extra Enter. |
| `D-dependencies` | `k7b-dependencies`: `first-launch`, `navigated`, `dismissed`, `checked`, `installed`; `m3-dependencies-cancel`: `confirmation`, `cancelled` | The installation is the fixture's stub for MarkItDown. No real package is installed. |
| `D-progressive-context` | `m3-progressive-context`: `empty-list` | Checks the empty list from the old command, without loading real project files. |
