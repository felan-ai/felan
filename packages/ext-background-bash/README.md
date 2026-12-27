# @felan-ai/ext-background-bash

Provider-neutral project-local Bash execution for Felan sessions. The extension augments
`bash` with explicit backgrounding, bounded foreground waiting, optional PTY input,
and adds tools to list, read, wait for, write to, and stop processes.
Background job output and metadata live under
`<session-storage>/background-bash/<workspace-key>/jobs`. Local Felan maps
`<session-storage>` to
`$FELAN_AGENT_DIR/storage/sessions/<encoded-root-session-id>`, while cloud
adapters map it to their root-session state path.

The implementation routes filesystem and process operations through the active
`AgentRuntime`. Foreground execution requires `runtime.processes.startShell`.
Detached background launch uses a POSIX shell runner. Host,
Docker, and Daytona runtimes need `nohup`, `ps`, `sleep`, and either `setsid`
or shell job control so each process receives an isolated process group. The extension
captures `runtime.storage('session')` once; that handle must be
durable and visible in the same filesystem namespace as `runtime.shell`.
It requests the explicit POSIX shell flavor for probing and execution, then
leaves its tools inactive when the runtime is incompatible. On native Windows,
`HostAgentRuntime` discovers a same-host Git Bash installation through
`FELAN_POSIX_SHELL`, `PATH`, or standard Git-for-Windows locations. WSL is not
selected automatically because its path and process namespace does not match
the host runtime. Git Bash's process tools use its `ps -l` format when GNU
`ps -o` is unavailable. That format shows no arguments, so a stop identifies a
Git Bash runner by the heartbeat marker it rewrites every second. The heartbeat
ignores the signals sent to the job's process group and ends with the runner,
so a `SIGKILL` that follows a `SIGTERM` the command ignored still reaches the
job. Host dependency configuration can disable the extension
when the runtime is incompatible; Felan does not install operating-system
utilities.

The same process surface is available to every selected model. Model-specific
policy belongs to the model-facing prompt/tool composition, not to process
ownership or runtime capability checks.

This release requires a compatible `@felan-ai/agent-core` release because it uses the
runtime's explicit POSIX shell flavor and `runtime.processes.startShell`.

## Tools and controls

- `bash({ command })` waits on a detached job and removes it when the command finishes within its timeout.
- `bash({ command, timeout: 120 })` runs the command as a detached job, waits up to 120 seconds, then promotes the same job to a listed background job without restarting it.
- `timeout` is in seconds. `foregroundTimeoutSeconds` (default 120) is both the default and the cap for a foreground wait: a larger `timeout` waits `foregroundTimeoutSeconds`, then the job is promoted, keeps running, and its finish notice still arrives. Interactive (`tty: true`) waits and `wait_background_bash` are not capped.
- `bash({ command, background: true })` or `bash({ command, timeout: 0 })` starts a detached process with a durable job record.
- `bash({ command, timeout: 0, tty: true })` starts an interactive PTY immediately. All `tty: true` jobs create their record before launch so the daemon can register the PTY under its job ID.
- `write_background_bash({ id, chars })` sends exact stdin/control bytes to a PTY job.
- `list_background_bash` returns 10 recent workspace processes. Optional
  `limit` (1–100), `cursor`, `status`, and
  `search` select broader pages. Follow the returned `nextCursor` while
  `hasMore` is true, including after an empty filtered page.
- `read_background_bash` reads trailing process output, capped at 128 KiB of log content. Larger files use POSIX `tail` without loading the whole log.
- `wait_background_bash` waits for terminal status without returning log output. It returns early, like at its timeout, when the host waits for the step to end before a restart; the process keeps running.
- `stop_background_bash` sends `SIGTERM` or `SIGKILL`.
- `/processes` opens the generic process list and output documents through `pi.ui`.
- Felan's TUI provides `Ctrl+Shift+J` and an inline process/log view.

The native TUI process/log view uses an inline frame. Its completion messages use
a compact one-line summary; `Alt+A` reveals bounded details.

A non-PTY foreground command runs as a detached job that the tool call waits
on. Its result returns the last 2000 lines / 50 KB of the job's `output.log`. A
command that finishes within its timeout leaves no job record unless its output
exceeds either limit; the result then names that `output.log`, and the job stays
unlisted until retention removes it.

Each runtime call is a network round trip on a remote runtime, so a foreground
command that finishes in time with at most 16 KB and fewer than 2000 lines of
output makes two `runtime.shell` calls and no session-storage calls. The first
call writes the job directory and launches the runner. The second waits inside
the runtime: it checks for the completion file every 10 ms for 0.2 s and every
30 ms after that, and probes the runner with `kill -0` every 64 checks. When the
job finishes, the same call returns its exit status and output and deletes the
job. A wait ends after at most 25 seconds and the extension starts the next one,
because remote shell calls have time limits. Larger output is read from storage
afterwards. Commands whose launch script would exceed 64 KB keep the
storage-based start, and so does every command on a Windows host, where a
launch script of this size reaches Git Bash cut short. A Windows host also
waits through storage: it reads the job record every 10 ms for 0.2 s and every
30 ms after that, and probes the runner with `kill -0` every 64 reads.
Promotion there never kills a Git Bash shell call at the deadline.

The default foreground promotion window is 120 seconds and can be changed with
`extensionConfig.backgroundBash.foregroundTimeoutSeconds`. Promotion lists the
same job and records `promotedAt`; its `executionMode` stays `detached`. The
process runs in its own session and process group with file-based output, so it
keeps running when the session that started it closes or reloads, when its
subagent ends, and when the daemon restarts. Cancelling a turn does not stop
it. Promoted jobs have no stdin; use `tty: true` for interactive input. Records
written by earlier releases with `executionMode: 'attached'` are reported as
`unknown`.

A foreground command finishes when its shell exits. A background descendant
started with `cmd &` keeps running, is not tracked, and does not delay the
result.

The daemon does not track a job while a foreground tool call waits on it. After
promotion it tracks the job as a detached process, which is not interruptible
work for a daemon stop. The native TUI footer counts running detached and PTY
jobs, including promoted commands.

Cancelling a foreground wait terminates its process tree; cancelling a wait for
an already-backgrounded job does not terminate that job. Detached jobs remain
discoverable after restart when their runtime storage persists. PTY handles are
root-session-scoped and are not reattachable after shutdown.
Live PTY status comes from its root-session handle, not detached-runner PID probes.
Status reads and input remain available while another caller waits in the foreground.
Terminal outcomes and completion timestamps are recorded once. An orphaned PTY is
reported as `unknown`; its stored PID is not used to reattach or signal a process.
Jobs returned as background processes by `bash` in the active session deliver a
completion message automatically. The message steers an active run at its next
model-call boundary or triggers a turn when the agent is idle. A terminal result
returned directly by `list_background_bash`, `read_background_bash`,
`wait_background_bash`, or `stop_background_bash` in the session owed the
notice suppresses the duplicate completion message.

Non-PTY jobs record their notice in `info.json`: `notice` is `pending` or
`delivered`, and `noticeSession` names the session that receives it. A marker
file under `<workspace-key>/notices` indexes pending notices so a session start
does not read every job. When a session starts, the extension watches every job
that still owes it a notice, delivers the notice once for each job that already
finished, and promotes a foreground job whose tool call a restart cut off. The
daemon restores each open root session that has a running job or a pending
notice after it restarts, so the notice arrives without a new prompt. Windows
does not know the process IDs of Git Bash, so on a Windows host the daemon
treats a restored job as running and controllable when the local process
adapter reports that the job passes the identity check a stop makes. PTY job
notices stay in memory and are lost with the session.

## Listing API and retention

`BackgroundBashManager.query(options)` and the optional
`BackgroundProcessViewSource.query(options)` return a `BackgroundBashPage`:

```ts
const page = await source.query?.({ limit: 10 });
// { jobs, hasMore, nextCursor?, scanned }
const next = page?.nextCursor
  ? await source.query?.({ limit: 10, cursor: page.nextCursor })
  : undefined;
```

`BackgroundBashQuery` accepts `limit` (default 10, maximum 100), an exclusive
job-ID `cursor`, `status`, and `search` (case-insensitive ID/command substring, at
most 256 characters). The query/page types
are exported from the package root and `./data`. `source.list(status)` and
`manager.list(status)` retain their full-history, running-first semantics for
existing callers. New views should open with `query({ limit: 10 })` and expose
broader history/search explicitly.

Queries enumerate immediate job-directory names, without walking logs or
reading all metadata. IDs sort by UTC start second, with the random suffix as
a stable tie-breaker within that second. Each page reads at most 100 candidate
records and stops when its requested result count is reached. A cursor tracks
the last scanned ID, not the last match, so sparse searches can return empty
pages with more history remaining. Newer insertions do not shift later pages;
deletions are skipped. Queries are live rather than snapshot-isolated.

The default is recent history, not an exhaustive running-process view. Use
`query({ status: 'running' })` and follow its cursors to find older running jobs.
No durable index or background full-history scan is required.

The list tool's complete serialized response (text and details together) is
capped at 64 KiB. Commands
and optional signals are clipped by JSON-encoded byte size, with explicit
truncation notices. Compact `details.jobs[].meta.id/command` and status records
preserve client command-linking compatibility; full paths, shell arguments,
tokens, and duplicate metadata are omitted. Full commands remain in job records.

Retention runs only after every 32 successful creations/status changes, never
on a recent query. One serialized workspace batch considers at most 32 records;
large stores converge over subsequent writes rather than blocking a listing.
Verified terminal jobs beyond the newest 1,000, or older than seven days, are
eligible. A five-minute completion grace period protects recent notifications.
Running, unknown, malformed, legacy-only, mismatched, or otherwise unverified
records are retained. Matching `info.json` and `completion.json` terminal
status/timestamps are required. Runner completion times truncated to whole
seconds are valid even when the millisecond start time is later within that same
second. Any recorded PID and process group must be positively absent. Records
with a PID but no verifiable group are preserved.
Uncertain process probes retain the record. Removal optionally uses `python3`
through `AgentRuntime.exec`, opening the complete directory chain with
`O_NOFOLLOW` and unlinking only known flat job files relative to pinned directory
descriptors. It never follows symlinks or recursively walks unexpected entries.
Missing Python/POSIX descriptor support, symlinked ancestors (including above
the session root), and unexpected files all disable deletion conservatively.
No utility is installed. All inspection and removal use `AgentRuntime`; no
migration or startup cleanup runs.

## Development

Source: `packages/ext-background-bash` in <https://github.com/felan-ai/felan>.

```sh
corepack enable
pnpm install --frozen-lockfile
pnpm --filter @felan-ai/ext-background-bash build
pnpm --filter @felan-ai/ext-background-bash type-check
scripts/test-isolated.sh pnpm --filter @felan-ai/ext-background-bash test
```

## Attribution

This package adapts the MIT-licensed `pi-background-bash` implementation. See
[NOTICE](NOTICE) and [LICENSE](LICENSE) for source details.

## Composition and requirements

```ts
import backgroundBashExtension from '@felan-ai/ext-background-bash';

const extension = backgroundBashExtension;
```

The default export keeps execution in the active runtime and uses the package-owned
generic `pi.ui` adapter for presentation. It uses the host-owned
`runtime.terminals.attach(id)` handles when available, preserving process lifetime
across client detachment. Otherwise it owns the terminals it starts. No
extension-specific service is required.

`createBackgroundBashExtension()` exposes the same portable composition. Native
rendering belongs to `apps/felan`; this package exports no TUI entrypoint.

The generic adapter uses the normalized `./data` records, with at most 18 job summaries
per page. It publishes a `view` with declared navigation and read actions, and a
`document` for each selected process's output. Logs retain the existing bounded
tail (up to 2,000 lines and 128 KiB), split into encoded-byte-bounded chunks. Every
chunk and saved job is reachable through explicit paging actions. Command previews
are marked when clipped, and output is escaped as literal Markdown. No custom
presenter or hidden payload is needed; PIDs, process tokens, paths, and runtime
handles are not control inputs or presentation metadata.

Output documents declare stop and kill controls only for running processes, and
an exact-byte stdin field only for running PTY processes with a write callback.
The normalized presentation source's optional `write(id, chars)` callback delegates
to the same manager used by `write_background_bash`. Controls recheck current job
state before execution. Actions are serialized across the list and output document,
and their element identity, revision, target, and input are validated again at execution.
Stale, closed, foreign, or malformed actions cannot invoke a process control.

Opening a generic view returns after publication; the command does not wait for
user input. Closing or cancelling a view blocks new actions, joins pending reads
and controls, and closes its handles without stopping any process. Shutdown awaits
that cleanup while preserving the coordinator ownership policy. Cleanup failures
remain observable. Refresh is explicit; the generic adapter installs no overlay,
shortcut, or UI polling in any client. Execution's existing completion delivery is
unchanged.

Hosts provide the `AgentRuntime` and common UI binding; the optional local TUI owns
native shortcuts and status polling. Trusted providers own dependency policy,
not the client renderer. Compatible runtimes need
the POSIX shell/process facilities listed in
[runtime dependencies](../../docs/reference/runtime-dependencies.md). Felan
does not install operating-system utilities, and the feature remains inactive
when they are unavailable.

The extension owns background job records, logs, lifecycle, PTY controls, and the
six model-facing process controls. It does not provide a sandbox.

## Related documentation

- [Commands and shortcuts](../../docs/user-guide/commands-and-shortcuts.md)
- [Runtime dependencies](../../docs/reference/runtime-dependencies.md)
- [Runtime and security](../../docs/concepts/runtime-and-security.md)
