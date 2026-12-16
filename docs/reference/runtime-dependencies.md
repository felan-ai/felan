# Runtime dependencies

Some built-in extensions need an external executable. Extensions detect what is
available and handle missing dependencies. The daemon owns managed installation
on the Felan host. A tool call can ask the daemon to install a dependency; it
does not run an installer itself.

## When dependencies are checked or installed

| Timing | Dependency | What happens when it is missing |
| --- | --- | --- |
| Daemon start | RTK (managed version: 0.45.0) | With `allow`, the daemon starts installation in the background when the built-in is enabled. Command rewriting is bypassed until RTK is ready; output compaction still works. The optimizer stays quiet during the install and points to `/dependencies` if RTK is still unavailable afterward. |
| First use | MarkItDown (0.1.7) | A PDF or Office document read, or a PDF conversion event, requests installation if the converter is missing. The call waits without an install progress line. Without a converter, Office reads can bypass interception and PDF conversion fails with guidance. |
| First use | `agent-browser` (0.45.1) | The first browser operation that needs the CLI requests installation if it is missing. The tool can show `Installing browser control (first use)…` and continues when the CLI is ready. Without it, browser control is unavailable. Chrome installation remains a separate explicit action. |
| Detection only | Claude Code | Felan uses the installed CLI. If the CLI is missing, too old, or cannot list models, the provider stays unregistered. |
| Detection only | Background processes | Felan checks for a compatible POSIX shell and process utilities. It does not install operating-system tools. Without them, the background process feature is unavailable. |

## Browser control

Felan requires the exact reviewed `agent-browser` 0.45.1, whether managed or on
`PATH`. The reviewed upstream tag is `v0.45.1` at
[`d0f06133e8e30f699c6ac7d435e4dd04c899beea`](https://github.com/vercel-labs/agent-browser/tree/d0f06133e8e30f699c6ac7d435e4dd04c899beea).
The managed installer downloads the main npm archive for its version-matched
skills and a separate `@agent-browser/cli-<platform>` archive for the native
binary. It verifies both SHA-512 digests before extraction and the binary's
SHA-256 digest before execution. It does not run npm lifecycle scripts or the
upstream JavaScript launcher. A verified install lives under
`browser/agent-browser-0.45.1/installs/<uuid>` in Felan agent storage, with the
binary in `bin` beside `skill-data`. Earlier version directories remain intact.

The `browser` tool sets a 10-minute daemon idle timeout. During local daemon
initialization, Felan also defaults `AGENT_BROWSER_IDLE_TIMEOUT_MS` to `600000`
for inherited child environments, including shells, only when the variable is
unset. An explicit value remains unchanged, including `0`, which disables that
fallback timeout. This environment default does not replace the browser tool's
explicit timeout, because the CLI prefers the explicit `--idle-timeout` flag.
The `browser` tool refuses to run when the daemon inherits any other
`AGENT_BROWSER_*` variable, because those could override Felan's session and
connection policy. Use the `browser` tool's `run` and sequential `batch`
operations rather than running `agent-browser` through shell tools. See the
[browser package guide](../../packages/ext-browser/README.md#tool) for batch
limits and isolated-only init-script and saved-state commands.

## Host policy

Set `policy.dependencyInstalls` in the daemon's `host.json`. The configuration
shipped with Felan sets it to `allow`. A `host.json` that omits the field uses
`ask`.

| Value | Behavior |
| --- | --- |
| `allow` | The daemon can install supported dependencies at start or on request without a prompt. Managed installers use reviewed, pinned versions and verify the downloads or installed dependencies. |
| `ask` | Starting the daemon does not install anything. An on-demand request needs a yes from an eligible local console. Choosing `i` or `r` in the local `/dependencies` view is already an explicit request; there is no second prompt. |
| `deny` | The daemon never installs a dependency, even on an explicit request. Compatible preinstalled dependencies still work. |

To tighten the policy without editing `host.json`, set
`FELAN_DEPENDENCY_INSTALLS` in the environment that starts the daemon. `ask`
lowers `allow` to `ask`; any other value except `allow` denies installs. The
variable can never loosen the configured policy. The daemon keeps the value it
was started with, so restart the daemon to apply a change. For example, set
`FELAN_DEPENDENCY_INSTALLS=deny` on CI runners that run Felan headless and
should not download anything.

On an install request, the daemon's setup manager:

1. Checks whether the built-in is enabled and probes for a working dependency.
   If one is already available, it does not install it.
2. Stops if there is no managed installer or policy is `deny`, or returns a
   remembered failure or refusal.
3. Under `ask`, checks for local-console approval if the user did not already
   request the install in `/dependencies`. If there is no eligible console or
   no answer, it returns unavailable without recording a refusal.
4. Installs the dependency and probes it again before reporting that it is
   ready.

Concurrent requests share one install per dependency. A failure or explicit
refusal is remembered until the daemon restarts or the user retries in
`/dependencies`. A later request still checks for a working dependency before
returning a remembered failure.

## Clients and runtimes

- **TUI:** `/dependencies` opens the **Add-ons** status view. The local TUI can
  also present an installation request under `ask`.
- **Headless:** One-shot text and JSON modes do not present setup prompts. The
  daemon can still install under `allow`. Under `ask`, if no eligible console
  is attached, a missing dependency stays unavailable.
- **ACP:** A local ACP client with form support can present the daemon's
  installation question through a ready session. ACP's ordinary session forms
  do not authorize an install. The daemon follows the same policy with or
  without a presenter.
- **Remote or cloud:** A remote client cannot answer local-console requests.
  The daemon may still install on its own host under `allow`. A session using
  a non-host runtime cannot request a managed install. For those sessions,
  preinstall compatible executables and their runtime libraries in the runtime
  image, or leave the feature unavailable. The Claude Code model provider is
  an exception to where detection runs: it uses the CLI on the Felan host,
  not one in the workspace image.

## Add-ons status view

Run `/dependencies` in the TUI to see each add-on's purpose and current state,
including its version and source when available. Move with the arrow keys.
Available actions depend on the selected row:

| Key | Action |
| --- | --- |
| `i` | Install the missing dependency now, if host policy permits it. |
| `r` | Retry a failed or refused install. |
| `d` | Turn off the built-in extension. |
| `e` | Turn on the built-in extension. |
| `Escape` | Close the view. |

Enablement changes apply to new sessions or after an explicit `/reload`.
Turning off an add-on does not delete its executable.

<a id="claude-code-managed-runtime"></a>

## Claude Code

Install Claude Code **2.1.322 or later** and sign in on the macOS or Linux
machine running Felan. Felan looks for `claude` on the host's `PATH` unless
`extensionConfig["claude-code"].pathToClaudeCodeExecutable` selects an absolute
path. Felan does not download the CLI. This also applies when the session
workspace is remote.

Run `/claude-code status` to see the CLI path and version, model availability,
and provider registration. For an older executable, status reports
`Claude Code <version> is older than 2.1.322, the oldest version Felan supports. Update Claude Code.`
If the CLI rejects Felan's options, the error starts with
`Claude Code <version> did not accept Felan's options:` and ends with
`Please report it: https://github.com/felan-ai/felan/issues/new`.
Other providers still work. If the CLI is installed but did not list models
and status does not show an options error, sign in with `claude`, then run
`/reload` in Felan. Status infers a possible sign-in problem from the missing
model list; it does not check credentials separately. See the
[Claude Code guide](../user-guide/claude-code.md).

## Platform and operation-level requirements

The local daemon supports native Windows x64 and arm64. Ordinary shell calls
use `cmd.exe`; POSIX calls can use a same-host Git Bash. The host checks
`FELAN_POSIX_SHELL`, executable `PATH` entries, and standard Git for Windows
install locations. It does not select WSL for a native Windows daemon. See
[native ownership](../maintainers/session-daemon-native-ownership.md) for the
security model and CI limits.

Managed RTK installation is for Linux and macOS. On Windows, put a compatible
`rtk.exe` on `PATH`; output compaction remains available without it. To use
Linux installers in WSL, run Linux Node.js and Felan inside WSL.

Operation-level dependencies are separate from add-on setup. For example,
`git` can be used by web repository extraction and the powerline, and Chrome
is installed separately from `agent-browser`.
