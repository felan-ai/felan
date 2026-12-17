# Command-line comparison

This tool records the built TypeScript CLI and daemon, then compares a CLI executable against those recordings. It checks stdout, stderr, exit code or signal, client-to-daemon frames, and scripted model requests. It keeps frame order, field order, output bytes, and trailing newlines. When an artifact differs, the report gives its first differing line and column. The command exits nonzero if any case differs or cannot complete.

The client and daemon launch with a private environment that denies managed dependency installs. Scenario tools come first on `PATH`, followed by `claude` and `agy` stand-ins that exit with status 127 and the system path.

## Run

Use Node `22.23.4` and the existing TypeScript `dist` directories. Run one command at a time from the worktree root. The runner requires macOS and `/usr/bin/sandbox-exec`. The terminal cases use the Xcode Python 3 interpreter and a 100 × 36 pseudo-terminal. The optional native daemon path uses Xcode Clang to build a temporary Unix socket tap. Do not install dependencies, rebuild TypeScript, or run these CLI arguments directly.

Before a run, use `/bin/ps -axo pid,ppid,command` to check for another `cli-compare/run.mjs` process. Wait for it to finish. Export the comparison slot assigned to your unit, even though this runner still shares `/tmp/felan-cli-compare` across slots. A slot does not allow simultaneous CLI comparisons.

```sh
node migration/tools/cli-compare/run.mjs record
node migration/tools/cli-compare/run.mjs compare --client ts
node migration/tools/cli-compare/run.mjs compare --client ts --daemon-cmd /absolute/path/to/felan-daemon
node migration/tools/cli-compare/run.mjs compare --client-cmd /absolute/path/to/felan --daemon ts
node migration/tools/cli-compare/run.mjs compare --client-cmd /absolute/path/to/felan --daemon-cmd /absolute/path/to/felan-daemon
node --test migration/tools/cli-compare/compare.test.mjs
```

The default daemon is TypeScript. `--client ts --daemon-cmd /absolute/path/to/felan-daemon` checks the TypeScript client against a native daemon. The native daemon command must be a Mach-O executable that allows `DYLD_INSERT_LIBRARIES`, such as the local Rust release build. Do not pass an installed production launcher. Use `--only NAME` one or more times to select cases, for example `compare --client ts --only text-argv --only json-argv`.

`record` runs each selected case twice in separate fixtures. It writes attached references only if all selected cases match. The existing 56 cases in `migration/app-cases` are read and checked without modification. `suggest-daemon` has a path placeholder from that recorder. This runner maps its displayed `/tmp/[..]/run` to the same runtime token as its own path. The other cases are under `migration/cli-cases`. Each `input.json` records the arguments, optional stdin, environment, provider script, and terminal actions. An omitted stdin means no pipe. `stdout`, `stderr`, `exit.json` and `client.jsonl` are per invocation. Multi-invocation cases prefix file names with the step number. `provider.jsonl` records requests in arrival order for the case. Empty files mean the original emitted nothing in that artifact.

The runner prints the allowed normalization rules on every run. It replaces only fixture paths, allocated ports, generated identifiers, and clock readings. The elapsed fields in native JSON are the difference between two monotonic clock readings in Pi. The normalizer applies their existing session comparison rule only to native assistant and tool result events. It does not change run revisions, command output order, model usage, provider arguments, error text, or terminal drawing. Record with TypeScript. Do not edit the references to make a candidate pass.

## Skipped cases and the declared difference

The runner prints every case it skips and the reason, and counts matches against the cases it ran.

- With a native daemon it skips the four cases that need an injected daemon state (`daemon-build-mismatch-text`, `daemon-build-mismatch-json`, `daemon-blocked-status`, `daemon-blocked-stop`). The fixture injects those states into the TypeScript daemon through its module loader.
- With a native daemon it skips `tui-extension-local`. That case starts a session with a JavaScript extension, which the native daemon does not load. `migration/INCOMPATIBILITIES.md` lists it as I-002.
- With a client executable it skips `update-linked-install`. A native binary is not an npm package linked from a checkout, so it names none. `migration/INCOMPATIBILITIES.md` lists it as I-044.
- With a client executable it skips `config-resumed-session`. The recording shows a defect of the TypeScript client: it exits with code 13 and an unsettled-await warning after `config.set` and never sends the prompt. `migration/INCOMPATIBILITIES.md` lists it as I-027.
- With a native daemon it applies the declared difference `streaming-usage` to JSON mode output on both sides, as the session comparison does (ADR-022, I-001), and prints that it did.

## The TypeScript client on the native daemon in the verification

`migration/tools/verify/run.mjs` runs this pairing as the job `cli-ts-client-rust-daemon` of the stage `cli`, with the lock that keeps command-line comparisons apart. With the current catalog it ends with `155/155 cases matched, 5 skipped.` The five skips are the ones of every pairing with a native daemon. The tier `affected` selects the job when `felan-daemon` or one of its dependencies changes, or the comparison or its cases, and not for a change of a client crate.

If the wrapper cannot resolve the host composition, it still starts the native daemon with the original arguments and without adding digests. The daemon then reports its normal public startup error and writes its private diagnostics. The wrapper must not replace that error with the resolver's stack. The tool test checks missing and malformed host files, and checks that a valid host still receives both digests. The catalog case `daemon-foreground-invalid-host` compares the actual public error against the TypeScript recording.

At the end of a case, the runner sends `SIGKILL` once per fixture process group. The wrapper and daemon can share a group. On macOS a second signal can return `EPERM` while the first signal is still causing that group to exit. If a signal fails and the group still has a member that has not exited, the runner reports the group's members and fails the case.

## Coverage

The catalog is in `catalog.mjs`. These cases include deliberate failures. An exit code other than zero is a match when the reference has that code.

### Headless output, stdin, tools, signals, and provider errors

- `text-argv`
- `text-stdin-piped`
- `text-stdin-empty`
- `text-unicode`
- `text-positional-delimiter`
- `text-empty-prompt`
- `json-argv`
- `json-stdin-piped`
- `json-stdin-empty`
- `json-unicode`
- `json-empty-prompt`
- `text-stdin-without-argv`
- `json-stdin-without-argv`
- `text-read-tool`
- `json-read-tool`
- `text-ask-user`
- `json-ask-user`
- `text-cancel-sigint`
- `json-cancel-sigterm`
- `json-cancel-sighup`
- `text-provider-error`
- `json-provider-error`

### Model and thinking flags

- `model-exact`
- `model-qualified`
- `model-provider`
- `model-partial-alias`
- `model-unknown`
- `model-unknown-provider`
- `model-ambiguous`
- `model-no-models`
- `thinking-suffix`
- `thinking-explicit`
- `thinking-override`

### Session, extension, and config flags

- `session-id`
- `session-id-json`
- `session-custom-dir`
- `session-missing-id`
- `session-continue-default`
- `session-continue-short`
- `session-continue-empty`
- `session-resume-headless`
- `extension-relative-headless`
- `extension-home-headless`
- `config-presentation-headless`
- `config-extension-boolean`
- `config-extension-negated`
- `config-extension-enum`
- `config-extension-string`
- `config-resumed-session`

### Daemon lifecycle, status, and startup errors

- `daemon-status-absent-default`
- `daemon-status-absent-json`
- `daemon-status-ready`
- `daemon-status-ready-json`
- `daemon-status-needs-provider`
- `daemon-start-explicit-host`
- `daemon-start-already-running`
- `daemon-stop-absent`
- `daemon-stop-running`
- `daemon-stop-force`
- `daemon-restart-absent`
- `daemon-restart-running`
- `daemon-restart-force`
- `daemon-logs-absent`
- `daemon-logs-running`
- `daemon-foreground-ready`
- `daemon-foreground-invalid-host`
- `daemon-help`
- `daemon-invalid-action`
- `daemon-invalid-force`
- `daemon-invalid-json`
- `daemon-invalid-option`
- `daemon-invalid-host-option`
- `daemon-build-mismatch-text`
- `daemon-build-mismatch-json`
- `daemon-blocked-status`
- `daemon-blocked-stop`

### Terminal startup and onboarding

These cases start the TUI in a pseudo-terminal. The runner compares their exit status, the frames the client sent and the model requests. It does not compare the bytes the TUI wrote, because how many escape sequences a TUI writes depends on render timing. `migration/tools/tui-compare` compares the screens.

- `tui-dependency-defer` presses Escape on the checklist and waits for the verbose daemon notice before sending SIGTERM. Both clients print that notice after attaching to the new session. The greeting can appear before attachment.
- `tui-dependency-confirm-decline`
- `tui-resume-picker-cancel`
- `tui-extension-local`

### Savings with seeded data

- `savings-text-all`
- `savings-json-all`
- `savings-text-project`
- `savings-json-project`
- `savings-text-session`
- `savings-json-session`
- `savings-text-daily`
- `savings-json-daily`
- `savings-text-monthly`
- `savings-json-monthly`
- `savings-json-empty-session`
- `savings-conflicting-scope`

### Update and ACP argument handling

- `update-linked-install`
- `update-json-without-check`
- `update-unknown-option`
- `update-duplicate-check`
- `update-duplicate-json`
- `update-help-is-not-an-option`
- `update-positional-value`
- `acp-help`
- `acp-login-help`

The `tui-dependency-*` cases record Escape on the checklist and declining its confirmation. They never install a dependency. The model cases use test credentials for one loopback model. The two stdin modes show that piped text does not replace the required initial argument. The custom session path is inside the isolated runtime, outside its `runtime` socket directory. The savings cases seed fixed historical data and current-day data for two projects. The buildup of actual provider usage does not affect that seed.

The build-mismatch cases advertise an older TypeScript daemon version. The blocked cases ask the TypeScript lifecycle to report a fixture settlement failure without damaging a store. These are downstream client checks against the TypeScript daemon. The native daemon run does not inject those conditions into Rust, so expect a difference in these cases if no equivalent condition is present.

Do not run `update --check`, `update --check --json`, or npm global update in this suite. They reach the npm registry, and a real update can stop a production daemon. The linked-install refusal and invalid options run offline. ACP serving and login belong to the separate ACP comparison. Real dependency installation, installed-package upgrades, and platform-specific Windows and Linux execution are outside this macOS runner. The terminal checks cover the resume picker, one local extension, and initial onboarding. They do not compare all interactive commands or every extension-specific configuration value.
