# Local CLI

`@felan-ai/felan` is the local daemon client for Felan Agent Core. Local use does
not require a Felan account. The client owns CLI, TUI, ACP, headless presentation,
and local themes. The daemon owns local session execution and storage, model
credentials, and device pairing. The client holds the optional Felan sign-in.

## Native Windows

Windows x64 and arm64 support the same daemon-backed TUI, ACP and headless
clients. The production runtime lives at
`<OS account profile>\AppData\Local\felan-daemon-v1\production`, normally under
`%LOCALAPPDATA%`. The daemon constructs this path from the OS account profile,
not environment overrides. Its `ipc-endpoint.json` contains a per-launch pipe
name and secret. Do not share that file or remove lock files to force startup.
Changing `FELAN_AGENT_DIR` does not create another production daemon.

Install Git for Windows for POSIX-dependent tools such as background Bash.
Ordinary shell calls default to `cmd.exe`; Felan selects same-host Git Bash
for POSIX calls. WSL is an alternative Linux environment, not an automatic
fallback. See [runtime dependencies](../reference/runtime-dependencies.md).

Use `felan daemon stop` for graceful shutdown. Interrupting `felan daemon
foreground` can terminate the child immediately on Windows rather than drain
its work. Detached startup hides the daemon window and defaults child-process
`windowsHide` to `true` unless explicitly overridden. CI does not verify
interactive console-window behavior or a standard non-admin account. See
[native ownership](../maintainers/session-daemon-native-ownership.md#verification).

## Programmatic migration

The prepared, unpublished `@felan-ai/felan` 0.29.0 release removes legacy
in-process host exports. Consumers use
`runCli`, `runDaemonFelan`, `runLocalFelanHeadless`, `SessionClient`,
`newRequestId`, daemon target/client-configuration helpers, version, and
entrypoint resolution. Runtime/store/model/settings/classifier/subagent-host
constructors, `CliDependencies.openSession`, and headless host-runtime options
are removed. Use the daemon service; there is no in-process fallback.

Sessions saved by Felan Code 0.28.3 and earlier stay available after upgrading on
the same agent directory. They appear in the `/resume` and `--resume` picker,
`--continue` picks them up in their recorded working folder, and
`--session <id>`, headless runs and ACP `session/load` open them by ID. Opening
one adopts it in place: the daemon registers the existing file under its
existing session ID, and new turns are appended to that same file, so 0.28.3 can
still read it. Felan finds these files in the per-folder directories
under `~/.felan/sessions/` and directly in a custom `--session-dir`. Use
`felan --session <id> --session-dir <dir>` to resume an unregistered transcript
from the top level of that directory. Already registered sessions keep their
existing file location even when `--session-dir` is supplied.

Exit 0.28.3 before resuming one of its sessions. After adoption the daemon is
the only writer; running 0.28.3 on the same session at the same time is
unsupported and can interleave or lose history. Malformed files are not listed. Until a session is opened, the picker shows its saved name or
first prompt, or its ID. `/import <path>` explicitly copies JSONL history into a new
daemon session without changing the original; `/export` exports a daemon
session.

## Invocation

```text
felan [options] [message]

--mode <text|json>  Run one headless session; JSON emits machine-readable JSONL
--provider <name>   Select a headless model provider
--model <name>      Select a headless model or provider/model reference
--thinking <level>  Select headless thinking: off|minimal|low|medium|high|xhigh|max
-e, --extension <path>  Load an external extension (repeatable; interactive TUI only)
-c, --continue     Continue the most recent session for this directory
-r, --resume       Pick a session to resume
--session <id>     Resume a specific session
--session-dir <dir> Session directory for --session
--diagnostics      Print runtime versions and configuration mode
update             Update a global npm installation of Felan Code
savings            Show persisted estimated API-equivalent savings without starting a model session
acp                 Serve Agent Client Protocol v1 over stdio
acp login           Configure model-provider credentials in a finite terminal flow
voice [command]     Open, inspect, start or stop Felan Voice
daemon <action>     Manage the persistent local daemon
-h, --help         Show help
-v, --version      Print the Felan Code version
--verbose          Show verbose startup details
```

Use `--` before an initial message that begins with a dash. `--extension`/`-e`
accepts local external extension files or directories and can be repeated.
Paths are resolved against the launch directory; network and package sources
are rejected. Explicit paths are additive and may be supplied only by local
clients, never remote web creates. Unknown options are rejected before the
TUI starts.

The host's `piExtensions.user` and `piExtensions.project` settings, both off by
default, apply to every new root: TUI, ACP, headless/print mode, web-created
sessions and `session.import`. They load `~/.pi/agent/extensions` and trusted
`<cwd>/.pi/extensions`, respectively. Only the creating TUI prompts for folder
trust. Other creators skip a folder without a decision, saving none; folders
already trusted directly or through a parent load for every creator.

External extension paths are fixed at creation. Resume keeps saved paths;
`-e` on resume is ignored with a notice. Clone/fork keep the source session's
paths, and adopting an unindexed transcript on attach loads no external
extensions. Children, including subagents and workers, load their root's
external extension paths; worker tool allowlists still limit active tools.
This code runs with your filesystem and process permissions, including in
ACP, headless, web-created and child sessions. See
[Configuration](configuration.md#runtime-resources-and-session-behavior).

### Native ACP v1

Start Felan Code's stable Agent Client Protocol v1 server with:

```sh
felan acp
```

Or run the published package without a global install:

```sh
npx --yes @felan-ai/felan acp
```

In an ACP client such as Zed or Tern, use the actions your client offers to
browse and reopen Felan sessions, copy them, rename them or delete them. Pick a
model and, where available, a thinking level. Attach images or text files to a
prompt, or type a slash command such as `/compact` to summarize older context.
Your client may also show Felan's task list as a plan.

Use Ask to review commands and edits before they run. Choose Auto to let Felan
approve tool requests for you. To open sessions in Auto, start the server with
`felan acp --auto-approve`. The option applies only to that server process.
Questions from `ask_user` and Prewalk plan reviews appear as forms if your client
supports them.

Closing the editor does not cancel an active run. Use your client's cancel action
to stop it instead.

If you wrap the server command, send logs and banners to stderr. The client
reads protocol messages from stdout.

#### Authentication

If your ACP client offers terminal login, select it. You can also start the
same login in a terminal:

```sh
felan acp login
```

When the client launches Felan Code through `npx`, the equivalent command is:

```sh
npx --yes @felan-ai/felan acp login
```

Choose a provider and follow its login prompts. Exit status `0` means the
credential is saved in `$FELAN_AGENT_DIR/auth.json`, which defaults to
`~/.felan/auth.json`. Do not commit or share that file. Reconnect your ACP client
after a successful login.

#### Zed custom-agent configuration

Install `felan` on the environment `PATH` visible to Zed, then add a custom
external agent to Zed's `settings.json`:

```json
{
  "agent_servers": {
    "Felan Code": {
      "type": "custom",
      "command": "felan",
      "args": ["acp"],
      "env": {}
    }
  }
}
```

For an on-demand package launch, configure `"command": "npx"` with
`"args": ["--yes", "@felan-ai/felan", "acp"]`.

Use an absolute `command` path if Zed does not inherit the same `PATH`.
Zed's own model credentials are separate from Felan Code's.

#### MCP behavior

To configure MCP servers for Felan Code, see
[Remote MCP](web-mcp-and-browser.md#remote-mcp).

#### Security boundary and non-goals

The daemon runs with your local user permissions, outside a sandbox. See the
[ACP README section](../../apps/felan/README.md#native-acp-v1) for protocol limits.

### Daemon lifecycle

The daemon persists after a TUI, ACP, or headless client disconnects:

```sh
felan daemon status
felan daemon start
felan daemon foreground
felan daemon logs
felan daemon stop
felan daemon restart
```

`status` and `logs` never start it. `start` attaches to a compatible instance or
launches the exact installed daemon; `foreground` remains attached to the service.
`restart` pauses each running agent run, subagents included, at the end of its
current step and the new daemon continues it. A long step can make the command
wait up to three minutes. If a question is waiting for an answer, a live
foreground or interactive process is running, or a step does not finish in
time, the restart is refused and nothing is interrupted. `/restart` and
`/daemon restart` in Felan Code do the same. `stop` waits for active work to
finish. If it does not finish before the drain deadline, the command fails and
the daemon keeps running. Add `--force` (`force` in Felan Code) to interrupt the
work instead. Restart launches the replacement with the requesting shell
environment; no per-session environment is transported or persisted.

`felan daemon status --json` prints one JSON object line for status bars and
scripts and never starts the daemon. A running daemon reports `running: true`,
the IPC `endpoint`, `clientVersion`, `daemonVersion`, `state`, `compatible`,
the `sessions`, `runs`, `activeTasks` and `attachments` counts, `restartRequired`
when a different build is running, and `setupNeeds` messages. A daemon from an
incompatible installation reports only `compatible: false`, its version and
state. Without a daemon it prints `{"running":false,"endpoint":...,"clientVersion":...}`
and exits 0; other failures print `{"error":...}` and exit 1. `--json` applies
only to `status`.

If cleanup fails after shutdown begins, the daemon enters `blocked` and refuses
new work. `status` reports the failed cleanup step, session when known, error,
and recovery command; `logs` includes the detailed shutdown error. A normal stop
or restart does not retry blocked cleanup. For a recoverable failure, use
`felan daemon restart --force` (or `felan daemon stop --force` to leave it stopped).
Force retries cleanup and interrupts remaining work across all sessions. If it
fails again, inspect the new status and logs before retrying. If status says
cleanup cannot be retried safely, force-terminate the reported daemon PID
(`kill -9 <pid>`, or `taskkill /F /PID <pid>` on Windows), then start Felan
again. A blocked daemon answers a plain `kill` (SIGTERM) with a drain request,
which it refuses, so it keeps running. When no PID is reported, identify the
affected daemon process before terminating it; do not terminate unrelated
instances.

Use `--daemon-runtime <dir>` only for a private test/CI namespace. Headless
completion detaches from that daemon; it does not stop it. CI must explicitly
stop the isolated daemon it started.

In the TUI, `/daemon status`, `/daemon logs`, `/daemon stop`, and `/daemon
restart` provide the same lifecycle controls. When active work (runs, subagents, interactive PTY or foreground processes, and pending questions) would be
interrupted, they ask once with the count and then stop or restart immediately.
On a new launch, Felan Code replaces a daemon with no active work when its
daemon package version differs, or when it runs an older Felan Code version of
the same package. Sessions attached to the replaced daemon reconnect to the new
one. A daemon running the same or a newer Felan Code version with a different
provider build or host configuration is not replaced. The TUI warns that a
different build is running. If the daemon has active work, the TUI warns without
prompting for a restart or blocking startup. Run `/restart` after that work
finishes to apply the new build.
Ctrl+D on an empty editor
and `/exit` detach the client. Escape interrupts the current run. `/close`
disposes of the session. These are distinct actions.

For a blocked daemon, `/daemon status` shows the failure and
`/daemon restart force` recovery hint. `/daemon stop`, `/daemon restart`, and
`/restart` ask before retrying recoverable cleanup with force. Explicit
`/daemon stop force` or `/daemon restart force` skips that recovery prompt.
If cleanup is not safely retryable, the TUI shows the manual termination
instruction instead of attempting recovery.

If the daemon connection drops, for example because the daemon restarts, the
TUI keeps the input usable and shows `Daemon disconnected · reconnecting in Ns
· /reconnect to retry now`. It retries automatically with backoff (250 ms,
doubling to 10 s, with no attempt limit) and, once the daemon is back,
reattaches the current session and briefly shows `Reconnected`. Automatic
retries only connect to a running daemon; they never start one, so an explicit
`felan daemon stop` stays stopped. `/reconnect` retries immediately and starts
the daemon when none is running. Input submitted while disconnected stays in
the editor; requests in flight when the connection dropped report that their
outcome is unknown, because the daemon may still be running them. ACP clients
reconnect the same way while the editor connection is open. Headless text runs
fail if the daemon does not return within 30 seconds; JSON runs fail on any
interruption because their event stream cannot be replayed.

`/reload` keeps all background processes. A daemon restart keeps detached
background processes, which the restored session rediscovers, and ends
interactive (PTY) ones, as quitting Felan Code did before the daemon.

### Sign in and share sessions

Run `/remote login` in the TUI to sign in to Felan in your browser. The browser
page asks for the code that the TUI shows before you can approve. Sign-in lets
you list shared sessions from your other devices and your teams' cloud agents.
Sharing this device lets its sessions appear on your other devices.

If the device is not paired, `/remote login` asks: "Also share this device's
sessions with your other devices?" Yes is selected by default. Choose No to sign
in without sharing. With Yes, choose a team and approve once in your browser.
You can uncheck sharing there and still sign in. If the device is already
paired, `/remote login` does not pair it again unless Felan has stopped
accepting the device's credential. In that case, choose to share it again.

To share a device where nobody works, sign in, choose to share it, then run
`/remote logout` and choose **Keep sharing this device**. For a headless team
host, [configure sharing in `host.json` and supply a team API key through the
credential-storage provider](../shared-session-daemon/remote-connector.md#headless-team-hosts).

A newly paired device shares every session by default unless `host.json`
sets a different policy. Only sessions already loaded in the daemon start
uploading when pairing completes. Other sessions upload the next time you open
them on this device, if sharing is still enabled for them. The uploads can
include paths and other sensitive text in messages and tool output. Unless
`host.json` manages sharing, `/remote share on-request` switches the device to
sharing selected sessions. Use `/remote off` to stop sharing a local session.
Existing per-session choices still apply when the default changes. See
[sharing rules](../shared-session-daemon/remote-connector.md#sharing)
and [what Felan uploads](../shared-session-daemon/remote-connector.md#content-and-privacy).

`/remote status` shows the saved sign-in separately from the device's pairing,
connection, and sharing mode. Sessions already shared with another team or
server do not share with this one. They resume sharing when you reconnect to
their original host. Felan sends their current state, but it does not replay
history from the time they were not shared.

If the device is paired, `/remote logout` asks whether to stop sharing before
it signs you out. Choose **Keep sharing this device** to leave the pairing and
settings in place. Choose **Stop sharing and unpair this device** to remove the
device from Felan and remove the local pairing. If Felan cannot remove the
device, the command still unpairs it locally and asks you to remove it under
**Settings > Account > Devices**. Neither choice deletes shared history.

Run `/remote devices` while signed in to see your devices. The list identifies
this device, the client associated with each sign-in, and devices that share
sessions. Select a device, choose **Remove device**, and confirm. Removing this
device also signs you out locally and stops sharing its sessions.

#### Workspace access from other devices

Run `felan remote workspace` on the device that owns the session to see its
current workspace access. Set it with `felan remote workspace off`,
`felan remote workspace view`, or `felan remote workspace control`.

| Setting | What a remote client can do in a shared session |
| --- | --- |
| `off` | Cannot open workspace views. This is the default on a personal device. |
| `view` | Browse Files and Changes and watch the session's managed browser. Cannot see terminals or their output, send browser input, or change the Git repository. |
| `control` | Also use terminals and read their output, send browser input, and make Git changes. Remote session moves and worktree changes also require this setting and a shared project where applicable. |

On a personal device, only the owner can use this access from a signed-in
client. A registered team host defaults to `control` for people who can open
the session, unless you set another level. Changing this setting does not share
an unshared session, stop transcript sharing, or change local access. Use `off`
if another device should not see workspace content. The
[workspace protocol reference](../reference/workspace-protocol.md) lists the
operations and connection rules.

### Resume a session

`felan --resume` opens a selection-only picker. It opens on the newest sessions
of the current directory while older sessions and other folders load in the
background. In the TUI, `/resume` and `/sessions` open the same list. Use Tab to
switch between **Current Folder** and **All**, Ctrl+S to change sorting, Ctrl+N
to show only named sessions, and Ctrl+P to show or hide session IDs. Escape
cancels startup selection without creating or launching a session.
`felan --continue` resumes the most recent session in the current directory.

If you're signed in, **All** lists sessions from other hosts alongside local
sessions. Only rows from other hosts show a host name. Select one to open its
shared history and follow new activity. Use `--session <id>` or `/resume <id>`
to open a shared session by ID. For an ID prefix, Felan checks local sessions
first, then your account's sessions. If Felan cannot load the remote list, you
can still pick a local session.

When the host is online and allows the operation, you can send prompts, steer,
queue a follow-up, cancel a run, answer questions that aren't restricted to
the host, and run `/compact`. Use `/model provider/model-id`, `/thinking <level>`
and `/skill:<name>` when you know what the host supports. The remote model and
skill lists are unavailable. The terminal does not attach files from this
device. Paste the relevant text into the prompt instead.

The status line names the host and explains when the session is read-only.
This can happen if the host is offline, was removed or needs an update, or if
the session is no longer shared or was closed. Felan reports partial data and
content that needs a newer client. The transcript opens at the latest page.
Use `/history` to load one older page at a time.

Rename, delete, fork, clone, tree navigation, shell commands, queue editing,
processes, tasks, session settings, context view, voice, sharing and opening
subagents require the session's own device. `/new` starts in the terminal's
local folder. Signing out of Felan or changing accounts closes the remote view.

A new session appears in the picker once it has a message. A session that is
never used is discarded after it has been idle for about a minute.

For a new interactive root session, Felan Code asynchronously creates a concise
session name from the first prompt. The name is persisted in the local session
file and appears in the resume picker. Existing names, resumed sessions,
subagents, and headless runs are not renamed. If generation fails, the picker
continues to use the first prompt as its fallback.

### Update Felan Code

Update a globally installed Felan Code CLI with:

```sh
felan update
```

The command checks npm's stable `latest` release without starting the TUI. If
the global installation is current, it reports that no update is needed. If a
newer release is available, it verifies the installation and installs that exact
`@felan-ai/felan` version. Registry, installation, and verification failures return
a non-zero exit status and do not claim success.

`felan update --check` checks npm's stable release without installing it and
prints `Felan Code X is up to date.` or
`Felan Code Y is available (installed X). Update with: <command>`. With `--json`
it prints `{"current":...,"latest":...,"updateAvailable":...,"command":...}`;
`command` is `null` for linked and unrecognized installations. A registry
failure exits 1 (as `{"error":...}` with `--json`). `FELAN_SKIP_VERSION_CHECK`
or `PI_OFFLINE` skips the request and reports `latest: null`.

Self-update is limited to the verified global npm installation that provides
the running `felan` command. A global npm installation is verified when npm's
global `felan` command (`<prefix>/bin/felan` on macOS and Linux, or
`<prefix>\felan.cmd` on Windows) points at the running package. A dependency
inside a project's `node_modules` is not treated as a global installation. If
npm's current global prefix differs, for example because Felan Code was
installed under another Node.js version, the updater verifies the running
package's own prefix and passes `--prefix` to npm, so it updates that copy rather
than installing a second one.
For pnpm, yarn, bun, Volta, or `npx`, it reports the matching update command
without changing the installation. For linked checkouts, rebuild the checkout
or unlink it before reinstalling. Unknown layouts require the package manager
that installed Felan Code. To send `update` as an initial prompt, use
`felan -- update`.

Before installing a newer release, the updater checks the background daemon.
It stops a daemon that has no active tasks, runs, or attached sessions, and
prints `Stopping the idle background daemon...` while the daemon shuts down.
The next launch starts the daemon with the updated Felan Code build. If no daemon is running, the update proceeds without starting one.
If installation fails after stopping the daemon, the next launch starts the
version still installed.

On macOS and Linux, an update can proceed while the daemon has active tasks,
runs, or attached sessions. Those sessions keep using the old Felan Code build,
which now runs against the replaced files and can fail when it loads code it had
not loaded before. Restart the daemon soon after that work finishes with
`felan daemon restart` or `/restart` in Felan Code. A new launch also replaces
the old daemon once it has no active work, because the installed Felan Code
version is newer. If the
updater cannot inspect or stop the daemon, it installs anyway and tells you to
run `felan daemon restart` after updating.

On Windows, a busy daemon can hold the installed files open, so the updater
refuses to install. Finish the active tasks or exit the attached sessions,
run `felan daemon stop`, and retry `felan update`. Use
`felan daemon stop --force` only if you intend to interrupt active work.

Interactive Felan Code checks npm once per launch, asynchronously, with a ten-second
timeout and no retries. For global npm, a newer stable release produces
``Felan X is available. Exit Felan Code and run `felan update` to upgrade.``
Other recognized installation methods show their update command instead.
For linked or unknown installations, the notice says to use the package manager
that installed Felan Code. Offline, failed, and malformed responses stay silent.
Startup checks never install updates. Set
`FELAN_SKIP_VERSION_CHECK=1` to disable the request.

If Windows still reports an `EBUSY` or `EPERM` rename or unlink error, exit other
Felan Code processes and run `felan daemon stop` before retrying. An antivirus
scanner or file indexer can also hold the installed directory open. The updater
runs `npm install` from npm's global directory, not from inside the package.
Retry `felan update` from another directory, such as `%TEMP%`, if the lock
persists.

### Savings

Read the same persisted estimates used by `/savings` without starting a model
session:

```sh
felan savings
felan savings --project
felan savings --session <id>
felan savings --daily
felan savings --monthly
felan savings --format json
```

These values are estimated API-equivalent cost avoided by supported
optimizations, not provider billing or guaranteed subscription savings. See
[Efficient execution and savings](../concepts/efficient-execution.md) for the
measurement basis and claim boundaries.

Without `--mode`, invocations that start or continue an agent session launch the
interactive TUI. `felan update` and informational flags exit without starting a
session. `--mode text` and `--mode json` are one-shot headless modes and require
an initial prompt:

```sh
felan --mode text "inspect this project and summarize the risks"
felan --mode json --provider openai --model gpt-6.2-sol --thinking high "run the tests"
felan --mode text --continue "continue the previous task"
```

Text mode prints the final assistant response. JSON mode emits the Pi-compatible
session header and JSONL events, including assistant, tool, and usage events.
Stdout contains only the requested response/event stream; diagnostics and
failures go to stderr. Missing prompts, unavailable models, model errors, and
extension failures return a non-zero status. `--resume` and UI-only commands are
interactive-only. Headless startup does not open the TUI or run the update
check. The daemon can still install add-ons under its host policy.

### Voice

Run `felan voice` to open the terminal front end. It starts the separate voice
app in the background if needed. Run `/login` in the TUI and sign in to OpenAI
Codex before your first call.

| Command | Behavior |
| --- | --- |
| `felan voice [--call] [--focus <session-id>]` | Open the terminal front end; `--call` starts a call and `--focus` selects a session |
| `felan voice start` | Start the voice app in the background without opening the terminal front end |
| `felan voice status [--json]` | Report the app's state, version, build and protocol without starting it |
| `felan voice stop [--force]` | End any call and stop the app |
| `felan voice restart [--force]` | Restart the app; wait for a call to end unless `--force` applies |
| `felan voice logs` | Print the last 200 lines of the background app's log without starting it |
| `felan voice foreground` | Run the voice app in this terminal for diagnostics; stop an existing app first |

`--background` keeps `felan voice` from opening the terminal front end. It can
still apply `--call` and `--focus` when the app is already running. All commands
accept `--daemon-runtime <dir>` with an absolute path for an isolated daemon.
On POSIX, `--force` also permits signaling the owned voice lock PID when the
control connection fails. Windows has no PID fallback.

The background app keeps running until `felan voice stop`. Closing the terminal
front end or TUI does not stop it or end a call. `/voice stop` ends only the
call. Calls and push-to-talk share a conversation that survives idle breaks.
The app keeps it in memory only, so stopping or restarting it loses the
conversation. Opening Voice after an update replaces a different build only
when no call is running.

After `/remote login`, Voice also works with your shared sessions on other
devices and your teams' cloud agents. It lists them with the device's name, reads
them, sends them messages, answers their questions and tells you when their work
ends. It starts new sessions on this device only. Change the model of a session
on the device that runs it. If that device is offline, Voice can still read the
session and says why it cannot send to it.

The background log is `<agentDir>/logs/voice.log`, normally
`~/.felan/logs/voice.log`. Settings live in `<agentDir>/voice/settings.json`,
normally `~/.felan/voice/settings.json`. `FELAN_AGENT_DIR` changes the agent
directory. With `--daemon-runtime <dir>`, both paths use `<dir>/client` instead.
When the voice settings file is missing, Felan copies valid values from the
legacy `voice` key in its global settings file once, without changing that
file. `/voice setup` still changes voice settings and starts the app if needed.

Hold right Option, `right ⌥`, on macOS or `F8` on Linux and Windows to talk.
Double-tap to start a call. The key works in `felan voice` only. Use `/voice setup`
in the TUI to change it. Use `/voice` and `/voice stop` to start and end calls in
the TUI.

Right Option only acts while the voice terminal is focused. Other apps receive
the key too, so do not use it for another dictation app. Grant your terminal app one-time
access in System Settings → Privacy & Security → Accessibility. In tmux, add
`set -g focus-events on` to `~/.tmux.conf`.

A new connection gets a session overview, the focused session's latest request
and answer, and the earlier conversation. Voice speaks the result of work you
started by voice when the run finishes, and questions that block a session.
Runs started in Felan reach the call as silent context. Felan labels session
updates separately from your
speech. Spoken updates play when the call is idle by default. Use **Session
updates** in `/voice setup` to wait until you next finish speaking instead.
Messages that Voice sends to a session end with a `<voice_call>` note that asks
the agent for an answer that can be read aloud.

See [Felan Voice](commands-and-shortcuts.md#felan-voice-experimental) for setup,
terminal keyboard requirements, and options. To send a prompt that starts with
`voice`, use `felan -- voice …`.

### Restart the daemon

`/restart` restarts the daemon and then Felan Code, resuming the current
session, so rebuilt daemon and client code both take effect. `/daemon restart`
restarts only the daemon in place: the TUI shows `Daemon restarting…`, starts
the replacement, reattaches the current session, and keeps your editor input.

### Herdr integration

When Felan Code runs inside Herdr, the local TUI automatically reports its Felan Code
session and lifecycle state to Herdr. The integration is active only when Herdr
provides `HERDR_ENV=1`, `HERDR_PANE_ID`, and `HERDR_SOCKET_PATH`; it reports
`working`, `idle`, and `blocked` over Herdr's local socket. Each terminal reports
only for its own pane and the session it is attached to; the shared daemon does
not report. A session prompt waiting for your answer, such as `ask_user` or
Prewalk approval and plan review, is reported as `blocked` with the prompt's
title. Delegated subagent work keeps the session `working` until the session
has consumed every subagent result, so the overall workflow produces one
completion notification rather than one per child.
Headless text and JSON sessions do not report terminal-agent state.

This is a local terminal integration and is separate from ACP support. Felan Code
reports the `felan` agent identity and its session ID. Herdr versions without a
native Felan Code agent kind still accept its lifecycle reports as a custom agent;
native managed launch and session restoration require Felan Code support in Herdr.
Restoration resolves the ID from Felan Code's configured or default session
directory, so a one-off `--session-dir` outside that directory cannot be
restored automatically.

## Diagnostics

```sh
felan --diagnostics
```

Diagnostics report the Felan Code, Agent Core, Pi, and Node.js versions plus the
runtime and credential modes. The local application reports `host` runtime and
`local` credentials.

## Local state

The default root is `~/.felan`; override it with `FELAN_AGENT_DIR`.

```text
$FELAN_AGENT_DIR/
  settings.json
  APPEND_SYSTEM.md
  mcp.json
  agents/
  themes/
  sessions/
  storage/
    agent/
    sessions/<encoded-root-session-id>/
  memory/v1/projects/<project-hash>/
```

Provider credential and model state also live under the local agent directory
and are managed by the login/model flows. Do not commit this directory.

Root sessions and their nested subagents share the same root-session storage
directory. Longer-retention extension state uses `storage/agent`.

## Sessions

Felan Code recreates its runtime, filtered settings, resources, and presentation for
new, resumed, forked, cloned, and imported root sessions. Each runtime uses the
active session working directory and maps relative paths from there.

Nested subagents work in the same project and share the root session's
extension storage. They have separate Pi session histories and bounded
execution lifecycles.

### Change the active directory

Inside the interactive TUI, use `/cwd <directory>` to dispose the current root
session and start a fresh session in another directory:

```text
/cwd ../felan-platform
```

Paths are resolved relative to the active agent cwd; absolute and `~/...`
paths are also supported. Press Tab after `/cwd ` for directory completion.
The parent shell is not changed. Felan Code rebuilds all cwd-bound resources for the
new session, including settings, instructions, skills, tools, memory, and
subagents.

## Resource policy

The local host loads:

- Felan Code's source-controlled built-in extensions;
- `$FELAN_AGENT_DIR/APPEND_SYSTEM.md`;
- one cwd-level `AGENTS.md`, falling back to `CLAUDE.md`;
- nested `AGENTS.md` or `CLAUDE.md` discovered by progressive context;
- explicit user/workspace Felan Code agent definitions;
- Agent Skills from `~/.agents/skills` and `<workspace>/.agents/skills`; and
- user Pi theme JSON from `$FELAN_AGENT_DIR/themes`.

Local clients can additionally supply external extension files or directories
with repeatable `--extension`/`-e` flags. Host-wide `piExtensions` settings in
`$FELAN_AGENT_DIR/settings.json` opt in to `~/.pi/agent/extensions` and trusted
`<cwd>/.pi/extensions` for every new root, including ACP, headless, web-created
and imported sessions. Children inherit their root's paths. Only the creating
TUI prompts for folder trust; other creators skip undecided folders. See
[Configuration](configuration.md#runtime-resources-and-session-behavior).

Ambient Pi packages, prompts, project settings, themes, skills, and package
resources stay filtered. Felan Code also does not import Claude, Cursor, Codex, or
other tools' ambient extension configuration.

Felan Code supplies two host-owned Pi themes, `felan-light` and `felan-dark`, and
uses `felan-light/felan-dark` by default when no saved theme setting exists.
JSON files in `$FELAN_AGENT_DIR/themes` (default `~/.felan/themes`) load as user
themes. A file whose JSON `name` is `felan-light` or `felan-dark` shadows the
packaged theme of that ID and survives `felan update`. Auto light/dark follows
the terminal background (OSC 11), not the OS color-scheme (CSI 997), so a dark
terminal on a light desktop stays on the dark theme ID. The active Pi theme is
shared by built-in UI, Felan Code overlays, and the Powerline footer. Felan Code
keeps these namespaced rather than replacing Pi's `dark` and `light` IDs:
Pi resolves those built-in names first when exporting HTML, which would
make runtime and exported sessions disagree.

Startup is intentionally compact: it shows a Felan Code welcome and key hints
instead of listing every Context, Skill, Extension, and Theme. Press `Ctrl+O`
for the full help and loaded-resource view; startup diagnostics remain visible.

## Tool presentation

The local transcript groups adjacent tool activity by default. Press `Ctrl+O`
to reveal bounded previews, and use `/tools` or `Alt+T` to inspect complete
arguments and results for one root-session call.

Set `felanTui.toolDisplay` to `full` to use the ungrouped presentation. The
[configuration guide](configuration.md) contains the complete example.

The Powerline footer is enabled by default in TUI sessions. It shows selected
Git, model, session, subscription, recent all-local savings, context, and
extension state. The session token and cost totals include the root session and
all local subagent sessions for that root, including retained subagent work.
Savings defaults to seven inclusive UTC calendar days and can be configured with
the Powerline `savings.periodDays` segment field. Disable the `powerline` built-in
explicitly if you prefer the agent rail beneath the editor.

## Permission model

The local runtime uses host path access and the current user's filesystem and
process permissions. Storage handles contain extension-owned state, but they
do not turn the overall host runtime into a sandbox.

See [Runtime and security](../concepts/runtime-and-security.md) for the full
boundary and [Configuration](configuration.md) for local policy files.
