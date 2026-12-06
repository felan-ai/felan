# Felan CLI reference cases

These 56 cases record the built TypeScript CLI before it launches a client, contacts a daemon or checks for updates. The first reference was Felan 0.41.1 on Node 22.23.4, with Agent Core 0.17.0 and Pi 1.7.0. Eight cases exited 0 and 48 exited 1. Both original replays passed 56/56 with no skips. This is not a test of a Rust binary.

Each `.toml` stores the arguments and exit status. The matching `.stdout` and `.stderr` files store the two output streams separately. `@runtime@` represents the fresh absolute runtime directory, not a literal argument to Felan. Keep that substitution and the argument order when testing a future binary.

## What returns locally

Source lines below refer to `01e8f42b`. Unless otherwise noted, the files are under `apps/felan/src/`. `cli.ts:3-5` passes the process arguments to `runCli` and uses its result as the exit code.

| Cases | Count | Return path |
| --- | ---: | --- |
| Help and version, both aliases and precedence over later errors | 6 | `cli-main.ts:21-43,196-201`. Help enumerates local package and presentation definitions in `cli-config.ts:7-10` and `providers/extensions.ts:23-45`. |
| `--diagnostics` | 1 | `cli-main.ts:202-213` imports the installed packages, prints their versions, the Node version and two fixed configuration lines, then returns. It does not inspect a live daemon. |
| Bad built-in options, values and extension paths, unknown and negated options | 19 | `cli-main.ts:139-193,214-218,246-252,356-359,417-430`. A second invalid runtime option fails after the first specified the isolated directory. |
| Extension and display flag parsing errors | 8 | `cli-main.ts:220-245`, `cli-config.ts:11-18` and `packages/agent-core/src/extension-config.ts:217-243`. These include a missing value, boolean and enum errors, invalid JSON, empty and nonfinite numbers, a display range error and a bad shortcut. |
| Invalid session selection and headless option combinations | 13 | `cli-main.ts:258-291` checks session conflicts, display and extension flags in headless mode, provider without model, resume, missing prompts and headless flags without a mode. |
| Top-level typo with a daemon action and isolated runtime | 1 | `cli-command-suggestions.ts:5-27,30-37,47-59` recognizes `deamon status` with the runtime option. `cli-main.ts:48-53` prints the suggestion and returns before dispatch. It never corrects or executes the command. |
| ACP and ACP login usage errors | 2 | `cli-main.ts:78-85` rejects extra arguments before the client import at line 86. |
| Savings help and usage errors | 6 | `cli-main.ts:74-76,378-402` handles help, rejects empty and option-like session IDs, rejects an invalid format and reports unknown options. `--help` succeeds but `-h` is an unknown savings option. |

The [inputs](../tools/cli-cases/inputs.jsonl) include non-ASCII text and emoji in errors, empty string values distinct from missing arguments, a number that converts to infinity and a `--` terminator with no prompt. A bare empty argument would be a prompt, so the empty strings occur in cases that already return locally.

## Exclusions and gaps

| Invocation class | Why it is not recorded |
| --- | --- |
| Every `daemon` invocation, including help, typo suggestions and usage errors | The safety rule forbids this entire command. `cli-main.ts:54-58` dispatches it. `daemon-command.ts:22-42` would reject unknown actions, bad flags, missing values and invalid force or JSON combinations, or print help. Past that point, lines 46-67 construct a target, run foreground or connect. Lines 68-86 may start, stop or restart a daemon. Lines 96-108 request logs or status. None were run. |
| Every `update` invocation, including invalid ones | The command is prohibited. `cli-main.ts:59-65` would reject unknown or duplicate flags and `--json` without `--check`. Lines 66-72 dispatch a valid check or update. `update.ts:166-170,233-265` can fetch a release, query npm, prepare the daemon and install a package. |
| ACP help and login help | `cli-main.ts:79-85` requires exactly one argument after `acp` or `acp login` for the help branch. Adding the mandatory runtime pair changes help to a usage error. |
| Valid ACP server and login | `cli-main.ts:86-100` loads the client and launches the ACP service or login flow. `acp/login.ts:79-82` configures daemon launch and connects. |
| Valid savings queries, including project, session, date ranges and formats | `cli-main.ts:405-414` leaves argument parsing. `savings-command.ts:146-168` queries persisted data through the host runtime. This operation is local but outside the help and usage scope. Savings also has no runtime option. |
| Savings project and session conflict | `cli-main.ts:404` checks the conflict after consuming all arguments. Savings rejects the mandatory runtime flag as unknown before it can reach that check, at lines 399-401. |
| Bare transposition suggestions and savings typo suggestions | `cli-command-suggestions.ts:12-27` checks a bare typo only when it is the sole argument. With options, it accepts the runtime pair only for daemon typos. Adding it to a savings typo changes dispatch. Misspellings of `acp` cannot match a three-letter candidate at lines 5-9. |
| Valid interactive or headless sessions and ordinary prompts | `cli-main.ts:129-137,250-255` treats positional arguments and arguments after `--` as message text. This includes unrecognized words that do not qualify for suggestions. No arguments, valid launch flags, valid extension and configuration values, session selection and interactive prompts reach the launch at lines 315-330. Valid headless prompts reach lines 296-312. See `client-application.ts:34-41,85-93` and `headless.ts:65,105` for target selection and client operations. |

## Isolation and noise

The [wrapper](../tools/cli-cases/original.py) admits only argument arrays in the inputs file with an explicit runtime pair. It rejects `daemon` and `update` even if an input lists them. It runs `node apps/felan/dist/cli.js` under `scripts/test-isolated.sh`. That script creates `/tmp/fth.XXXXXX`, sets `HOME` to it and `FELAN_AGENT_DIR` to its `.felan` child, and removes the tree on exit. The wrapper expands `@runtime@` to its `run` directory. The script sets the offline and version-check flags. The wrapper supplies a system-only `PATH` to the script so its pnpm store lookup cannot invoke the installed package manager. It resolves the Node executable before changing `PATH`.

The [macOS sandbox profile](../tools/cli-cases/offline.sb) denies network access, including loopback and Unix sockets, to the command and its descendants. It denies access to the real account's `.felan` and restricts writes to the test directories and `/dev/null`. The isolation check used disposable Unix and loopback TCP listeners. Both connection attempts under this profile returned `EPERM`. No production endpoint was probed.

Two runs without normalization had one `values` difference: `suggest-daemon.stderr` echoes the random directory name in the suggested command. The only configured normalizer matches `fth\.[A-Za-z0-9]{6}`. Its position in the recorded line is `/tmp/[..]/run`. There were no `order` or `lines` differences. The normalized recording reported zero noisy, unstable or timed-out cases. Help, versions and diagnostics are not normalized. Changing the Node version, Felan packages or installed option definitions can change those outputs.

## Re-record and check

Use macOS with `/usr/bin/sandbox-exec`, Node.js 22.23.4 on `PATH` and the existing TypeScript build. Run one command at a time from the worktree root. Wait for any session, CLI, ACP or TUI comparison to finish before starting. Review changes in the TypeScript return paths first. Do not run these inputs directly.

```sh
node migration/tools/cli-compare/run.mjs record --refresh
node migration/tools/cli-compare/run.mjs compare --client ts
```

These commands also run the attached cases in `migration/cli-cases`. To limit either command to the application cases, build the selection from their manifests:

```sh
set --
for manifest in migration/app-cases/*.toml; do
  case_name=${manifest##*/}
  set -- "$@" --only "${case_name%.toml}"
done
node migration/tools/cli-compare/run.mjs record --refresh "$@"
node migration/tools/cli-compare/run.mjs compare --client ts "$@"
```

The runner keeps the arguments and replaces the recorded outputs only after two captures agree. A refresh also checks that no daemon frames or provider requests were sent and that the CLI exited with a numeric code. Inspect changes to both streams and the exit code before accepting them. The older `rust-anything` recorder and its inputs explain the original layout of these cases. Its `app record` command writes to `rust/app-cases`, which is no longer the checked-in directory.

[Changes in the merged TypeScript build](../cli-cases/merged-reference-changes.md) lists the changed cases and their first differences.
