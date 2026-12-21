# Commands and shortcuts

Type `/` in the TUI to discover commands registered for the current session.
Some commands are provided by Pi; the table below focuses on Felan Code's local host
and first-party extensions.

## Local host commands

| Command | Purpose |
| --- | --- |
| `/cwd [directory]` | Start a fresh session in another directory |
| `/restart` | Restart the daemon and Felan Code, then resume the current session |
| `/reload` | Reload the session configuration; detached jobs keep running, promoted foreground jobs stop |
| `/reconnect` | Reconnect to the daemon now, starting it if none is running |
| `/dependencies` | Open Add-ons status; request an install or retry, or turn an add-on off or on |
| `/memory` | Show project-memory status and inspect retained runs |
| `/memory run` | Process pending memory evidence now, recovering backoff when needed |
| `/memory open` | Open canonical project memory in the local TUI |
| `/agents` | Open the subagent navigator |
| `/tools` | Open the inline inspector for complete root-session tool arguments and results |
| `/savings` | Open the full-screen savings dashboard (Overview, Extensions, Sessions, Projects). Optional arguments choose the starting range (`today`, `7d`, `30d`, `90d`, `all`) and tab (`project`, `details`) |
| `/daemon status` | Show daemon state and active counts |
| `/daemon logs` | Show the first daemon log page |
| `/daemon stop` / `/daemon restart` | Stop/restart the daemon; when runs, subagents, interactive PTY or foreground processes, or pending questions would be interrupted, asks once and then interrupts them. Detached background processes survive a restart |
| `/close` | Close the current session; `/exit` detaches instead |

`/dependencies`, `/memory`, and `/memory open` require the interactive TUI.

`/cwd` accepts a path relative to the current agent directory, an absolute
path, or a `~/...` path. Press Tab after `/cwd ` to complete directories. The
command disposes the current root runtime and starts a fresh session in the
target directory, rebuilding cwd-bound settings, instructions, skills, tools,
memory, and subagents. The parent shell's directory is unchanged; use `/cwd .`
to start a new session for the current directory.

`/restart` restarts the daemon and then Felan Code itself, resuming the current
session, so rebuilt daemon and client code both take effect. The TUI shows
`Daemon restarting…`, waits for the daemon to come back, and restarts the
client process with the same launch options. `/daemon restart [force]`
restarts only the daemon and reattaches the current session in place without
restarting the client. In both cases detached background processes keep
running and are rediscovered. Interactive PTY processes and foreground
processes end, including promoted foreground jobs.

When the daemon connection drops, the TUI shows `Daemon disconnected ·
reconnecting in Ns · /reconnect to retry now` and retries automatically with
backoff until the daemon is back. Automatic retries never start a daemon;
`/reconnect` retries immediately and starts one if none is running.

## Felan Voice, experimental

Felan Voice lets you talk with GPT-Live while working in a Felan session.
Run `/login` and sign in to OpenAI Codex first. Voice then uses **GPT-Live**
on your Codex login. Run `/voice setup` to change the model, voice, or session
update timing, or to set the key for `felan voice`. Setup does not ask for API keys.

| Command | Purpose |
| --- | --- |
| `/voice` | Start a call for the current TUI session |
| `/voice stop` | End the call without stopping the voice app |
| `/voice setup` | Start the app if needed and change its settings |
| `felan voice [--call] [--focus <session-id>]` | Open the terminal front end; optionally start a call or select a session |
| `felan voice start` | Start the voice app in the background |
| `felan voice status [--json]` | Report state, version, build and protocol without starting the app |
| `felan voice stop [--force]` | End any call and stop the app |
| `felan voice restart [--force]` | Restart the app, waiting for a call to end unless `--force` applies |
| `felan voice logs` | Print the last 200 background log lines without starting the app |
| `felan voice foreground` | Run the app in this terminal for diagnostics; stop an existing app first |

`--background` opens no voice screen and still accepts `--call` and `--focus`,
even when the app is already running. Every CLI voice command accepts
`--daemon-runtime <dir>` with an absolute path for an isolated daemon. See the
[local CLI guide](local-cli.md#voice) for settings, log paths and force-stop limits.

Closing the terminal front end or TUI leaves the app and any call running.

- The voice key works in `felan voice` only. Hold it to talk or double-tap it for a call.
  The default is right Option (`right ⌥`) on macOS and `F8` on Linux and Windows.
  Right Option only acts while the voice terminal is focused. Felan takes priority
  over other dictation apps for that key on a best-effort basis. Grant your terminal
  app one-time access in System Settings → Privacy & Security → Accessibility.
- In `felan voice`, hold-to-talk with terminal shortcuts like `F8` requires the kitty
  keyboard protocol. Without it, press once to start talking and again to stop.
  In tmux, add `set -g focus-events on` to `~/.tmux.conf` to report focus changes.

Calls and push-to-talk share one conversation in memory. The app stays running
until `felan voice stop`, so idle breaks keep the conversation. Stopping or
restarting the app loses it.
At the start of a new connection, GPT-Live gets a session overview, the latest
request and answer in the focused session, and the earlier conversation as
history.

Work you start by voice stays tied to the request that started it. While the
session works, GPT-Live gets its progress as silent context, and it speaks the
result when the run finishes. If the connection closed in the meantime, the
result plays when you next start voice.

Messages that Voice sends to a session end with a `<voice_call>` note, which
shows in the session transcript. It tells the session's agent that the request
was spoken, so it should expect transcription errors and open its answer with
one or two sentences that can be read aloud. The note also carries the last few
lines of the call.

You can answer a waiting question by voice, including `ask_user` questions with
several parts: pick an option or give your own answer when the question allows
it. Tool approvals, dependency installs and logins still need Felan.

Felan labels session updates so GPT-Live can tell them apart from your speech.
Voice speaks the results of work you started on the call and any question that
blocks a session. Runs you started in Felan reach GPT-Live as silent context, and
it mentions them the next time it speaks if they matter. Spoken updates play as
soon as the call is idle by default. In `/voice setup`, choose **Session
updates** and **Wait until I next speak** to hold each update until you finish
your next turn and the call is idle again.

Audio goes directly to OpenAI. Your Codex token stays in the daemon and is not
passed to the voice client. See the [Felan Voice design](../research/felan-voice-v2.html).

## Extension commands

| Command | Purpose |
| --- | --- |
| `/tasks` | Open task list, detail, and dependency-graph views |
| `/prewalk [task]` | Arm Prewalk, optionally starting the task immediately |
| `/prewalk status` | Show phase, target model, and restoration setting |
| `/prewalk exit` | Exit Prewalk; `off` and `cancel` are aliases |
| `/fusion <prompt>` | Ask 2–8 selected models the same prompt, compare their answers, and review them before explicitly fusing |
| `/fusion` | Reopen the latest Fusion review on the active session branch |
| `/fusion-models` | Search and save the participant/comparison model lineup without making requests |
| `/processes` | Inspect processes and logs |
| `/mcp [status\|tools\|reconnect\|auth\|logout] [server]` | Inspect and manage configured remote MCP servers |
| `/markitdown` | Show document-converter status |
| `/markitdown install` | Explicitly install the managed converter |
| `/claude-code [status]` | Show Claude Code CLI availability, provider registration, and plan settings |
| `/progressive-context` | Show progressively loaded nested instructions |
| `/context` | Show estimated current context-window usage inline (or in the configured overlay) |
| `/insights` | Open a local Felan Code session analytics dashboard (Overview, Models, Projects, Sessions, Rage). `o` opens the static HTML snapshot after local confirmation |
| `/rtk` | Open interactive RTK settings |
| `/rtk show` | Show RTK configuration and runtime status |
| `/rtk verify` | Recheck the active runtime for RTK |
| `/rtk install` | Explicitly install the pinned reviewed RTK release |

The Browser extension is model-facing and does not add a user slash command.
Use `/dependencies` to manage its external CLI.

Every `/insights` run rescans visible root and retained subagent transcripts,
reparses new or changed files, and replaces the self-contained static HTML
report. Opening that file later does not read live data; run `/insights` again
to regenerate it. `--refresh` only forces unchanged files to be reparsed. Date
ranges use event timestamps, including the start and excluding the end, and
group retained subagent activity under its root session. The dashboard's initial range is 30 days unless `--since` is given; its range keys recompute from the loaded transcripts. `--no-open` skips the dashboard, and the HTML report is still written.
Unchanged sessions load from the parser cache without reading their transcripts, a status line shows scanning
progress, and history copied into forked or cloned sessions is counted once. Esc during a scan stops it
without writing a report.

`/savings` opens on the last 30 days and shows estimated API-equivalent savings by category,
extension, session and project, with a daily or monthly sparkline on the Overview tab. `r` cycles
the range on the client, so switching ranges needs no new query. Tab or `1`-`4` switch tabs. On the Sessions tab, the arrow keys select a
session and Enter shows its savings per extension. `R` reloads the measurements and Esc closes the
dashboard. Ranges use UTC days because measurements are stored per UTC day. Decisions without a
model price are listed separately and excluded from USD totals. Clients without the dashboard
renderer receive the same summary as Markdown.

## Common Pi commands

The local application retains selected Pi interaction commands such as
`/login`, `/logout`, `/model`, and `/reload`, while filtering ambient Pi
resources and project settings. Use the live `/` menu for the authoritative
list provided by the pinned Pi version.

## Keyboard shortcuts

| Shortcut | Action |
| --- | --- |
| `Alt+A` | Open the subagent navigator |
| `Alt+T` | Open the complete tool-call inspector |
| `Ctrl+Shift+T` | Open task views |
| `Ctrl+Shift+J` | Open process/log views |
| `Ctrl+O` | Toggle bounded tool and completion previews |
| `Ctrl+R` / `Cmd+R` | Open prompt history; cycle scope while the picker is open |
| `Enter` in `/model` | Set the highlighted model as the default for future sessions |
| `Ctrl+S` in `/model` | Use the highlighted model for this session only |

Process views open with the newest 10 processes, without loading all history.
Press `h` to browse all history in bounded pages, or return to the recent 10.
`Ctrl+R` opens search across process IDs and commands; submit an empty query to
browse all history. Search runs only on submission, not ordinary typing.
Use `]` / `Ctrl+D` for the next page or scan batch and `[` / `Ctrl+U` to go back.
A batch with no matches can still have more history to scan; the view reports
scan progress and keeps the next action available. `Enter` reads output,
`r` refreshes the current page, `a` opens all actions, and `q` / `Esc` closes.
In output, `s` stops, `k` kills, and `[` / `]` moves through bounded log chunks.
The same history, search, and paging actions are available to generic UI clients.

Ordinary non-PTY `bash` commands leave no job record when they finish within the
foreground timeout, which defaults to 120 seconds. A command that runs longer is
promoted to a background job without restarting. It appears in
`list_background_bash` and `/processes`, has an `output.log`, and delivers a
completion message. It keeps running when its session closes or reloads and
when the daemon restarts; a completion missed during a restart is delivered
once the daemon is back. Pressing `Esc` to cancel a turn does not stop it. It
has no stdin; use `tty: true` for interactive input.
PTY jobs keep their record from the start. Non-PTY commands with
`background: true` or `timeout: 0` use durable detached records instead.

The TUI footer counts running detached and PTY jobs. It excludes foreground
processes, including promoted commands, because the daemon keeps their original
`foreground` registration for shutdown tracking.

Prompt history starts with the current session. Press `Ctrl+R`, `Cmd+R`, or
`Ctrl+S` inside the picker to cycle through the current project and all
projects. Search is fuzzy, incremental, and bounded to the newest 50 unique
prompts. `Enter` replaces the editor text; `Esc` cancels. This is interactive
TUI functionality and is unavailable in headless modes. While the built-in is
enabled, Felan Code unbinds Pi's `app.session.rename` default from `Ctrl+R`; an
explicit alternative rename binding in `$FELAN_AGENT_DIR/keybindings.json` is
preserved.

At the newest prompt, press Down to move from the editor into the live
subagent rail. Use Up/Down to select an agent and Enter to open it; Up from the
first row returns to the editor.

The startup header also advertises `/` command discovery and `!` shell mode.
Shell commands still run with the local user's permissions.

## CLI flags

These are the flags accepted directly by the `felan` binary:

```text
-c, --continue
--diagnostics
-h, --help
-v, --version
--verbose
```

Enabled configurable extensions add generated options to this list. For
example, `--prewalk-entry-approval allow` and `--powerline-style capsule` are
also accepted. The same values can be persisted in `settings.json` or edited
through `/settings`.
