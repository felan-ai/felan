# Crate recorders

Run every checked-in recorder against the built original with Node.js 22.23.4 from the repository root.

```sh
export FELAN_COMPARE_SLOT=6
node migration/tools/recorders/run.mjs
node migration/tools/recorders/run.mjs --only felan-session
node migration/tools/recorders/run.mjs --only felan-auth/tests/generate
node migration/tools/recorders/run.mjs --list
node migration/tools/recorders/run.mjs --jobs 2 --slot "$FELAN_COMPARE_SLOT"
```

The runner copies the current bytes of tracked worktree files into a fresh directory under `/tmp`. It also copies this tool's files before they are tracked. It links `original/` into that copy, at the commit in `migration/ORIGINAL`. Recorder scripts remain regular files in the copy. Node can resolve an original module to its real path without redirecting the recorder's output into the worktree. The runner never installs dependencies, builds a crate, updates the original, or replaces a recording in the worktree.

Each recorder runs with a private home, agent directory and temporary directory. The environment omits inherited credentials and denies dependency installs. Stand-ins for `claude` and `agy` precede the host PATH. A terminal-image recorder uses `/home/example` only to test path abbreviation. It does not read that directory. Sandbox wrappers remain in use where the recorder requires them. The current recorders need the built original and Node. Some also need macOS sandbox-exec or a local daemon fixture. Unicode generation needs the external Unicode 17.0 `emoji-test.txt` input named by its manifest command. The runner reports a missing input as a failure rather than fetching it.

The manifest names all `.mjs`, `.js`, `.py` and `.sh` files under `crates/`. Non-writing runtime code, fixture helpers, live oracles and wrappers have separate entries. Adding a script without an entry fails the tool's coverage test. `writes` names files or directories relative to the repository root. `stdout` captures JSON-only stdout. `invocations` runs a recorder's separate modes. `replace` removes an exclusive-create recorder's old outputs only in the scratch copy. `needs` documents prerequisites. `resources`, output-path overlap and `after` prevent conflicting jobs from running together. The default is one job.

`--slot 1..9` overrides manifest slot pins with the caller's assigned comparison slot. Recorders whose manifest environment or resources use comparison roots then share a resource lock within this run. Other recorders can still run alongside them with `--jobs 2`. The verification uses this option for its `recorders` job in `full` and for affected recorder inputs, but not in `fast`. The verification owns the slot and fixed-port locks. A standalone caller must avoid other comparisons on its slot and conflicting ports.

The command reports one result per recorder.

| Result | Meaning | Exit status |
| --- | --- | --- |
| `reproduces` | Every declared file matches byte for byte. | 0 |
| `run-values` | Only declared run-dependent values differ. The report names each file and reason. | 0 |
| `needs-input` | The recorder reads a file from outside the repository that is not in `migration/tools/recorders/inputs/`, which git ignores. The recorder did not run. | 0 |
| `differs` | Other bytes differ. The report names each file and its first changed line and column. | 1 |
| `failed` | The command failed, skipped recording, timed out, or wrote an undeclared file. | 1 |

Run-value rules do not change either recording. Text rules replace only the declared temporary directory prefix or native ECDSA signature. JSON rules replace only numeric wall-clock measurements at the declared path. Null outcomes remain compared. The original still generates all expected values. Seeded fixture randomness supplies inputs, not expected results. The remote exchange uses port 43861 and OAuth callback fixtures use port 43862. Their manifest resource names serialize access within a run.

To replace a recording deliberately, use the recorder command in `--list` from the real worktree after reviewing the difference and its scope. Then run its replay targets with `nice -n 10 cargo nextest run --locked -p <crate>`. Add `--features migration` only when that crate declares it. Never copy a Rust result into an original recording.

Check the tool and refresh its inventory after adding a recorder.

```sh
node --test migration/tools/recorders/*.test.mjs
node migration/tools/recorders/inventory.mjs --write
node migration/tools/recorders/inventory.mjs
```

The tests plant a changed expected value in a scratch recording, check its reported line and column, verify that declared timing fields cannot hide another change, and check original-link reads and scratch-only writes. They also check missing and deleted files, skipped recordings, process exit failures and resource scheduling.

<!-- recorder inventory -->

## Recorded files and replay targets

Each row names the recorder that writes the file and the Rust test targets that replay its recorder's outputs. A library target uses `--lib`. The commands run from the repository root.

| File | Recorder | Replay targets |
| --- | --- | --- |
| `crates/felan-acp/wire-cases.json` | `felan-acp/record` | `felan-acp --test wire` |
| `crates/felan-agent/tests/cases.json` | `felan-agent/tests/generate` | `felan-agent --test parity` |
| `crates/felan-agent/tests/lifecycle.json` | `felan-agent/tests/generate-lifecycle` | `felan-agent --test lifecycle` |
| `crates/felan-agent/tests/tool-cases.json` | `felan-agent/tests/generate-tools` | `felan-agent --test nested` |
| `crates/felan-auth/tests/matrix.json` | `felan-auth/tests/generate` | `felan-auth --lib`, `felan-auth --test resolve` |
| `crates/felan-catalog/data/catalog.json` | `felan-catalog/scripts/generate` | `felan-catalog --test builtin`, `felan-catalog --lib`, `felan-daemon --lib`, `felan-models-bedrock --lib`, `felan-models-pi-messages --test matrix` |
| `crates/felan-catalog/tests/discovery.json` | `felan-catalog/tests/discovery` | `felan-catalog --test discovery` |
| `crates/felan-catalog/tests/federation-auth.json` | `felan-catalog/tests/record-federation-auth` | `felan-catalog --test registry` |
| `crates/felan-catalog/tests/legacy-radius.json` | `felan-catalog/tests/legacy-radius` | `felan-auth --test legacy_radius`, `felan-catalog --test legacy_radius` |
| `crates/felan-catalog/tests/scope.json` | `felan-catalog/tests/scope` | `felan-catalog --lib`, `felan-catalog --test resolver` |
| `crates/felan-cli/recordings/arguments.json` | `felan-cli/record` | `felan-cli --lib` |
| `crates/felan-cli/recordings/config.json` | `felan-cli/record` | `felan-cli --lib` |
| `crates/felan-cli/recordings/diagnostics.json` | `felan-cli/record` | `felan-cli --lib` |
| `crates/felan-cli/recordings/errors.json` | `felan-cli/record` | `felan-cli --lib` |
| `crates/felan-cli/recordings/launches.json` | `felan-cli/record` | `felan-cli --lib` |
| `crates/felan-cli/recordings/model-resolution.json` | `felan-cli/record` | `felan-cli --lib` |
| `crates/felan-cli/recordings/savings.json` | `felan-cli/record` | `felan-cli --lib` |
| `crates/felan-client/cases/build-mismatch.json` | `felan-client/record-build-mismatch` | `felan-client --test build_mismatch` |
| `crates/felan-client/recordings/frames.json` | `felan-client/record` | `felan-client --test socket`, `felan-tui --lib`, `felan-tui --test terminal_voice`, `felan-voice-runtime --test broker` |
| `crates/felan-client/recordings/helpers.json` | `felan-client/record` | `felan-client --test helpers` |
| `crates/felan-client/recordings/reducer.jsonl` | `felan-client/record` | `felan-client --test reducer` |
| `crates/felan-client/src/history_join/cases.json` | `felan-client/src/history_join/record` | `felan-client --lib` |
| `crates/felan-compaction/tests/decisions.jsonl` | `felan-compaction/tests/generate` | `felan-compaction --test decisions` |
| `crates/felan-compaction/tests/matrix.jsonl` | `felan-compaction/tests/generate` | `felan-compaction --test matrix` |
| `crates/felan-compaction/tests/settings.jsonl` | `felan-compaction/tests/generate` | `felan-compaction --test decisions` |
| `crates/felan-daemon-bin/src/browser_authorization/environment.json` | `felan-daemon-bin/src/browser_authorization/record-environment` | `felan-daemon-bin --lib` |
| `crates/felan-daemon-bin/src/browser_authorization/reference.json` | `felan-daemon-bin/src/browser_authorization/record` | `felan-daemon-bin --lib` |
| `crates/felan-daemon-bin/tests/setup-dependency-sources.json` | `felan-daemon-bin/tests/setup-dependency-sources` | `felan-daemon-bin --lib` |
| `crates/felan-daemon-bin/tests/shutdown/original.json` | `felan-daemon-bin/tests/shutdown/record` | `felan-daemon-bin --test shutdown` |
| `crates/felan-daemon-bin/tests/start-failure.json` | `felan-daemon-bin/tests/start-failure-record` | `felan-daemon-bin --test start_failure` |
| `crates/felan-daemon-bin/tests/trial/services.json` | `felan-daemon-bin/tests/trial/record` | `felan-daemon-bin --lib` |
| `crates/felan-daemon/cases/savings/reference.json` | `felan-daemon/cases/savings/record` | `felan-daemon --lib` |
| `crates/felan-daemon/src/provider/local/extension_services/image-provider.json` | `felan-daemon/src/provider/local/extension_services/image-provider` | `felan-daemon --lib` |
| `crates/felan-daemon/src/provider/local/models/radius-alias.json` | `felan-daemon/src/provider/local/models/radius-alias` | `felan-daemon --lib` |
| `crates/felan-daemon/src/provider/local/setup/oauth_page.html` | `felan-daemon/tests/record-oauth-pages` | `felan-daemon --lib` |
| `crates/felan-daemon/src/session_files/html/dark.css` | `felan-daemon/tests/export-template` | No Rust replay found |
| `crates/felan-daemon/src/session_files/html/light.css` | `felan-daemon/tests/export-template` | No Rust replay found |
| `crates/felan-daemon/src/session_files/html/system.css` | `felan-daemon/tests/export-template` | No Rust replay found |
| `crates/felan-daemon/src/session_files/html/template.html` | `felan-daemon/tests/export-template` | `felan-daemon --lib` |
| `crates/felan-daemon/tests/agent-environment/cases.json` | `felan-daemon/tests/agent-environment/record` | `felan-daemon --lib` |
| `crates/felan-daemon/tests/broker/reference.json` | `felan-daemon/tests/broker/record` | `felan-daemon --lib` |
| `crates/felan-daemon/tests/executions/page-reference.json` | `felan-daemon/cases/record-execution-pages` | `felan-daemon --lib` |
| `crates/felan-daemon/tests/export-usage.json` | `felan-daemon/tests/export-template` | No Rust replay found |
| `crates/felan-daemon/tests/fixtures/oauth-callback-pages.json` | `felan-daemon/tests/record-oauth-pages` | `felan-daemon --lib` |
| `crates/felan-daemon/tests/host_voice/availability.json` | `felan-daemon/tests/host_voice/availability-record` | `felan-daemon --test host_voice` |
| `crates/felan-daemon/tests/host_voice/reference.json` | `felan-daemon/tests/host_voice/record` | `felan-daemon --test host_voice` |
| `crates/felan-daemon/tests/host_voice/route-deadline.json` | `felan-daemon/tests/host_voice/record-route-deadline` | `felan-daemon --lib` |
| `crates/felan-daemon/tests/prompt-order.json` | `felan-daemon/tests/record-prompt-order` | `felan-daemon --lib` |
| `crates/felan-daemon/tests/reference.json` | `felan-daemon/tests/oracle` | `felan-daemon --test admission`, `felan-daemon --lib`, `felan-daemon --test projection`, `felan-daemon --test unix` |
| `crates/felan-daemon/tests/ui_vocabulary/reference.json` | `felan-daemon/tests/ui_vocabulary/record` | `felan-daemon --test ui_vocabulary` |
| `crates/felan-daemon/tests/voice/config.json` | `felan-daemon/tests/voice/record-config` | No Rust replay found |
| `crates/felan-engine/src/bash.json` | `felan-engine/tests/generate` | `felan-engine --lib` |
| `crates/felan-engine/tests/oracle.json` | `felan-engine/tests/generate` | `felan-engine --test oracle` |
| `crates/felan-engine/tests/retry.json` | `felan-engine/tests/retry` | `felan-engine --lib` |
| `crates/felan-engine/tests/tiers.json` | `felan-engine/tests/generate` | `felan-engine --test tiers` |
| `crates/felan-engine/tests/tree.json` | `felan-engine/tests/tree` | `felan-engine --test oracle` |
| `crates/felan-ext-antigravity/cases/activation.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity --lib` |
| `crates/felan-ext-antigravity/cases/models.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity --lib` |
| `crates/felan-ext-antigravity/cases/process-group.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity --lib` |
| `crates/felan-ext-antigravity/cases/process.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity --lib` |
| `crates/felan-ext-antigravity/cases/prompt.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity --lib` |
| `crates/felan-ext-antigravity/cases/provider.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity --lib` |
| `crates/felan-ext-antigravity/cases/round-trip.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity --lib` |
| `crates/felan-ext-antigravity/cases/session-files.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity --lib` |
| `crates/felan-ext-antigravity/cases/tool-bridge.json` | `felan-ext-antigravity/cases/record` | `felan-ext-antigravity --lib` |
| `crates/felan-ext-ask-user/src/definition.json` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user --lib`, `felan-ext-ask-user --test parity` |
| `crates/felan-ext-ask-user/tests/fixtures/forms.jsonl` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user --test parity` |
| `crates/felan-ext-ask-user/tests/fixtures/hostCases.jsonl` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user --test parity` |
| `crates/felan-ext-ask-user/tests/fixtures/normalization.jsonl` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user --test parity` |
| `crates/felan-ext-ask-user/tests/fixtures/options.jsonl` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user --test parity` |
| `crates/felan-ext-ask-user/tests/fixtures/uiCases.jsonl` | `felan-ext-ask-user/tests/generate` | `felan-ext-ask-user --test parity` |
| `crates/felan-ext-background-bash/src/tools.json` | `felan-ext-background-bash/tests/reference` | `felan-ext-background-bash --lib` |
| `crates/felan-ext-background-bash/tests/pty-snapshots.json` | `felan-ext-background-bash/tests/pty-reference` | `felan-ext-background-bash --lib` |
| `crates/felan-ext-background-bash/tests/store-outcomes.json` | `felan-ext-background-bash/tests/store-reference` | `felan-ext-background-bash --lib` |
| `crates/felan-ext-browser/src/definition.json` | `felan-ext-browser/tests/generate` | `felan-ext-browser --lib`, `felan-ext-browser --test parity` |
| `crates/felan-ext-browser/tests/cases.jsonl` | `felan-ext-browser/tests/generate` | `felan-ext-browser --test parity` |
| `crates/felan-ext-browser/tests/helpers.json` | `felan-ext-browser/tests/generate` | `felan-ext-browser --lib` |
| `crates/felan-ext-browser/tests/installer/cases.json` | `felan-ext-browser/tests/installer/record` | `felan-ext-browser --lib` |
| `crates/felan-ext-browser/tests/policies.jsonl` | `felan-ext-browser/tests/generate` | `felan-ext-browser --lib` |
| `crates/felan-ext-claude-code/tests/cli-activation.json` | `felan-ext-claude-code/tests/activation` | `felan-ext-claude-code --test parity` |
| `crates/felan-ext-claude-code/tests/cli-auth.json` | `felan-ext-claude-code/tests/auth` | No Rust replay found |
| `crates/felan-ext-claude-code/tests/cli-helper-cases.json` | `felan-ext-claude-code/tests/helper-cases` | No Rust replay found |
| `crates/felan-ext-claude-code/tests/cli-k7b-capture.json` | `felan-ext-claude-code/tests/k7b-record` | No Rust replay found |
| `crates/felan-ext-claude-code/tests/cli-live.json` | `felan-ext-claude-code/tests/live` | No Rust replay found |
| `crates/felan-ext-claude-code/tests/cli-logging.json` | `felan-ext-claude-code/tests/logging` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/cli-mcp.json` | `felan-ext-claude-code/tests/mcp` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/cli-provider.json` | `felan-ext-claude-code/tests/provider-cli` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/cli-query.json` | `felan-ext-claude-code/tests/query` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/cli-queue.json` | `felan-ext-claude-code/tests/queue` | No Rust replay found |
| `crates/felan-ext-claude-code/tests/cli-races.json` | `felan-ext-claude-code/tests/races` | No Rust replay found |
| `crates/felan-ext-claude-code/tests/cli-recovery.json` | `felan-ext-claude-code/tests/recovery` | No Rust replay found |
| `crates/felan-ext-claude-code/tests/cli-streams.json` | `felan-ext-claude-code/tests/streams` | No Rust replay found |
| `crates/felan-ext-claude-code/tests/cli-transcript.json` | `felan-ext-claude-code/tests/transcript` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/config-cases.json` | `felan-ext-claude-code/tests/config-record` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/detection.json` | `felan-ext-claude-code/tests/detect` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/history-import.json` | `felan-ext-claude-code/tests/history` | No Rust replay found |
| `crates/felan-ext-claude-code/tests/history.json` | `felan-ext-claude-code/tests/history` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/model-policy.json` | `felan-ext-claude-code/tests/provider-record` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/prompts.json` | `felan-ext-claude-code/tests/prompts` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/provider-cases.json` | `felan-ext-claude-code/tests/provider-record` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/transcript-rebuild/normalization.txt` | `felan-ext-claude-code/tests/transcript-rebuild/record` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/transcript-rebuild/recorded.jsonl` | `felan-ext-claude-code/tests/transcript-rebuild/record` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-codemode/src/catalog.js` | `felan-ext-codemode/record` | `felan-ext-codemode --lib` |
| `crates/felan-ext-codemode/src/definition.json` | `felan-ext-codemode/record` | `felan-ext-codemode --lib` |
| `crates/felan-ext-codemode/src/prelude.js` | `felan-ext-codemode/record` | `felan-ext-codemode --lib` |
| `crates/felan-ext-codemode/tests/cancellation.json` | `felan-ext-codemode/tests/record-cancellation` | `felan-ext-codemode --lib` |
| `crates/felan-ext-codemode/tests/discovery-tools.json` | `felan-ext-codemode/record` | `felan-ext-codemode --lib` |
| `crates/felan-ext-codemode/tests/loadout.json` | `felan-ext-codemode/record` | `felan-ext-codemode --lib` |
| `crates/felan-ext-codemode/tests/original.jsonl` | `felan-ext-codemode/record` | `felan-ext-codemode --lib` |
| `crates/felan-ext-codemode/tests/pending-tools.json` | `felan-ext-codemode/record` | `felan-ext-codemode --lib` |
| `crates/felan-ext-codemode/tests/prompt-tools.json` | `felan-ext-codemode/record` | `felan-ext-codemode --lib` |
| `crates/felan-ext-codemode/tests/tools.json` | `felan-ext-codemode/record` | `felan-ext-codemode --lib` |
| `crates/felan-ext-codex/src/config.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex --lib` |
| `crates/felan-ext-codex/src/patch-definition.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex --lib` |
| `crates/felan-ext-codex/tests/auth.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex --lib` |
| `crates/felan-ext-codex/tests/compaction.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex --lib` |
| `crates/felan-ext-codex/tests/concurrent-add.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex --lib` |
| `crates/felan-ext-codex/tests/config.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex --lib` |
| `crates/felan-ext-codex/tests/images.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex --lib` |
| `crates/felan-ext-codex/tests/patch.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex --lib` |
| `crates/felan-ext-codex/tests/policy.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex --lib` |
| `crates/felan-ext-codex/tests/request.json` | `felan-ext-codex/tests/generate` | `felan-ext-codex --lib` |
| `crates/felan-ext-context-view/tests/registration.json` | `felan-ext-context-view/tests/generate` | `felan-ext-context-view --test parity` |
| `crates/felan-ext-context-view/tests/reports.json` | `felan-ext-context-view/tests/generate` | `felan-ext-context-view --lib` |
| `crates/felan-ext-context-view/tests/ui.json` | `felan-ext-context-view/tests/generate` | `felan-ext-context-view --lib` |
| `crates/felan-ext-context/tests/reference.jsonl` | `felan-ext-context/tests/generate` | `felan-ext-context --test parity` |
| `crates/felan-ext-discretestack/tests/overlays.json` | `felan-ext-discretestack/tests/record-overlays` | `felan-ext-discretestack --lib` |
| `crates/felan-ext-discretestack/tests/reference.json` | `felan-ext-discretestack/tests/generate` | `felan-ext-discretestack --lib` |
| `crates/felan-ext-felan-api/src/definition.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api --lib` |
| `crates/felan-ext-felan-api/tests/explicit.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api --test parity` |
| `crates/felan-ext-felan-api/tests/forwarded.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api --test parity` |
| `crates/felan-ext-felan-api/tests/registrations.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api --test parity` |
| `crates/felan-ext-felan-api/tests/requests.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api --test parity` |
| `crates/felan-ext-felan-api/tests/requirements.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api --test parity` |
| `crates/felan-ext-felan-api/tests/rotation.json` | `felan-ext-felan-api/tests/generate` | `felan-ext-felan-api --test parity` |
| `crates/felan-ext-fusion/src/config.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion --lib` |
| `crates/felan-ext-fusion/src/declarations.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion --lib` |
| `crates/felan-ext-fusion/src/ui.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion --lib` |
| `crates/felan-ext-fusion/tests/boundaries.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion --lib` |
| `crates/felan-ext-fusion/tests/config.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion --lib` |
| `crates/felan-ext-fusion/tests/defaults.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion --lib` |
| `crates/felan-ext-fusion/tests/reviews.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion --lib` |
| `crates/felan-ext-fusion/tests/scenarios.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion --lib` |
| `crates/felan-ext-fusion/tests/session.json` | `felan-ext-fusion/tests/generate` | `felan-ext-fusion --lib` |
| `crates/felan-ext-insights/assets/favicon.txt` | `felan-ext-insights/tests/generate` | `felan-ext-insights --lib` |
| `crates/felan-ext-insights/assets/report.css` | `felan-ext-insights/tests/generate` | `felan-ext-insights --lib` |
| `crates/felan-ext-insights/assets/report.js` | `felan-ext-insights/tests/generate` | `felan-ext-insights --lib` |
| `crates/felan-ext-insights/tests/fixtures/extension.json` | `felan-ext-insights/tests/generate` | `felan-ext-insights --lib` |
| `crates/felan-ext-insights/tests/fixtures/pure.json` | `felan-ext-insights/tests/pure` | `felan-ext-insights --lib` |
| `crates/felan-ext-markitdown/src/probe.pdf` | `felan-ext-markitdown/tests/installer/generate` | `felan-ext-markitdown --lib`, `felan-ext-markitdown --test parity` |
| `crates/felan-ext-markitdown/tests/bytes/recorded.json` | `felan-ext-markitdown/tests/bytes/generate` | `felan-ext-markitdown --lib` |
| `crates/felan-ext-markitdown/tests/installer/recorded.json` | `felan-ext-markitdown/tests/installer/generate` | `felan-ext-markitdown --lib` |
| `crates/felan-ext-markitdown/tests/recorded.jsonl` | `felan-ext-markitdown/tests/generate` | `felan-ext-markitdown --test parity` |
| `crates/felan-ext-mcp/src/parameters.json` | `felan-ext-mcp/tests/generate` | `felan-ext-mcp --lib` |
| `crates/felan-ext-mcp/tests/fixtures/authorization.json` | `felan-ext-mcp/tests/generate` | `felan-ext-mcp --lib` |
| `crates/felan-ext-mcp/tests/fixtures/credentials.json` | `felan-ext-mcp/tests/generate` | `felan-ext-mcp --lib` |
| `crates/felan-ext-mcp/tests/fixtures/extension.json` | `felan-ext-mcp/tests/generate` | `felan-ext-mcp --lib` |
| `crates/felan-ext-mcp/tests/fixtures/redirects.json` | `felan-ext-mcp/tests/record-redirects` | `felan-ext-mcp --lib` |
| `crates/felan-ext-mcp/tests/fixtures/streamable.json` | `felan-ext-mcp/tests/record-streamable` | `felan-ext-mcp --lib` |
| `crates/felan-ext-memory/tests/artifacts.json` | `felan-ext-memory/tests/artifacts-oracle` | `felan-ext-memory --test artifacts` |
| `crates/felan-ext-memory/tests/control.json` | `felan-ext-memory/tests/control-oracle` | `felan-ext-memory --lib`, `felan-ext-memory --test processing` |
| `crates/felan-ext-memory/tests/coordinator.json` | `felan-ext-memory/tests/coordinator-oracle` | `felan-ext-memory --test coordinator` |
| `crates/felan-ext-memory/tests/history.json` | `felan-ext-memory/tests/history-oracle` | `felan-ext-memory --test history` |
| `crates/felan-ext-memory/tests/lease.json` | `felan-ext-memory/tests/lease-oracle` | `felan-ext-memory --test lease` |
| `crates/felan-ext-memory/tests/lifecycle.json` | `felan-ext-memory/tests/lifecycle-oracle` | `felan-ext-memory --lib`, `felan-ext-memory --test lifecycle` |
| `crates/felan-ext-memory/tests/processing.json` | `felan-ext-memory/tests/processing-oracle` | `felan-ext-memory --test processing` |
| `crates/felan-ext-memory/tests/project.json` | `felan-ext-memory/tests/project-oracle` | `felan-ext-memory --test project` |
| `crates/felan-ext-memory/tests/scheduler.json` | `felan-ext-memory/tests/scheduler-oracle` | `felan-ext-memory --lib`, `felan-ext-memory --test processing` |
| `crates/felan-ext-memory/tests/store.json` | `felan-ext-memory/tests/store-oracle` | `felan-ext-memory --test store` |
| `crates/felan-ext-model-tools/src/definitions.json` | `felan-ext-model-tools/tests/generate` | `felan-ext-model-tools --lib`, `felan-ext-model-tools --test parity` |
| `crates/felan-ext-model-tools/tests/cases.jsonl` | `felan-ext-model-tools/tests/generate` | `felan-ext-model-tools --test parity` |
| `crates/felan-ext-model-tools/tests/formats.json` | `felan-ext-model-tools/tests/generate` | `felan-ext-model-tools --lib` |
| `crates/felan-ext-output-style/src/concise.md` | `felan-ext-output-style/tests/generate` | `felan-ext-output-style --lib` |
| `crates/felan-ext-output-style/src/explanatory.md` | `felan-ext-output-style/tests/generate` | `felan-ext-output-style --lib` |
| `crates/felan-ext-output-style/tests/reference.json` | `felan-ext-output-style/tests/generate` | `felan-ext-output-style --test parity` |
| `crates/felan-ext-powerline/tests/recorded.json` | `felan-ext-powerline/tests/generate` | `felan-ext-powerline --lib`, `felan-ext-powerline --test parity` |
| `crates/felan-ext-prewalk/src/definitions.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk --lib` |
| `crates/felan-ext-prewalk/src/prompts.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk --lib` |
| `crates/felan-ext-prewalk/src/questions.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk --lib` |
| `crates/felan-ext-prewalk/tests/arming.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk --lib` |
| `crates/felan-ext-prewalk/tests/cancellations.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk --lib` |
| `crates/felan-ext-prewalk/tests/evidence.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk --lib` |
| `crates/felan-ext-prewalk/tests/lifecycle.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk --lib` |
| `crates/felan-ext-prewalk/tests/profiles.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk --lib` |
| `crates/felan-ext-prewalk/tests/reductions.json` | `felan-ext-prewalk/tests/generate` | `felan-ext-prewalk --lib` |
| `crates/felan-ext-prompt-history/tests/oracle.json` | `felan-ext-prompt-history/tests/generate` | `felan-ext-prompt-history --test parity` |
| `crates/felan-ext-rtk-optimizer/tests/compact-oracle.json` | `felan-ext-rtk-optimizer/tests/compact-oracle` | `felan-ext-rtk-optimizer --lib` |
| `crates/felan-ext-rtk-optimizer/tests/oracle.jsonl` | `felan-ext-rtk-optimizer/tests/generate` | `felan-ext-rtk-optimizer --lib` |
| `crates/felan-ext-rtk-optimizer/tests/runtime-cases.json` | `felan-ext-rtk-optimizer/tests/runtime-record` | `felan-ext-rtk-optimizer --lib` |
| `crates/felan-ext-session-compaction/src/config.json` | `felan-ext-session-compaction/tests/generate` | `felan-ext-session-compaction --lib` |
| `crates/felan-ext-session-compaction/src/definition.json` | `felan-ext-session-compaction/tests/generate` | `felan-ext-session-compaction --lib`, `felan-ext-session-compaction --test registration` |
| `crates/felan-ext-session-compaction/tests/cache_cases.json` | `felan-ext-session-compaction/tests/cache_oracle` | `felan-ext-session-compaction --lib` |
| `crates/felan-ext-session-compaction/tests/expiry_cases.json` | `felan-ext-session-compaction/tests/cache_oracle` | `felan-ext-session-compaction --lib` |
| `crates/felan-ext-session-compaction/tests/hook-fixture.json.gz` | `felan-ext-session-compaction/tests/hook-generate` | `felan-ext-session-compaction --test hook_replay` |
| `crates/felan-ext-session-compaction/tests/prune_cases.json` | `felan-ext-session-compaction/tests/cache_oracle` | `felan-ext-session-compaction --lib` |
| `crates/felan-ext-session-compaction/tests/recall.json` | `felan-ext-session-compaction/tests/generate` | `felan-ext-session-compaction --lib`, `felan-ext-session-compaction --test registration` |
| `crates/felan-ext-session-compaction/tests/registrations.json` | `felan-ext-session-compaction/tests/generate` | `felan-ext-session-compaction --test registration` |
| `crates/felan-ext-session-compaction/tests/summary.json` | `felan-ext-session-compaction/tests/generate` | `felan-ext-session-compaction --lib` |
| `crates/felan-ext-session-title/tests/behavior.jsonl` | `felan-ext-session-title/tests/generate` | `felan-ext-session-title --test parity` |
| `crates/felan-ext-session-title/tests/registration.json` | `felan-ext-session-title/tests/generate` | `felan-ext-session-title --test parity` |
| `crates/felan-ext-session-title/tests/terminal.jsonl` | `felan-ext-session-title/tests/generate` | `felan-ext-session-title --test parity` |
| `crates/felan-ext-subagents/src/bundled.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents --lib` |
| `crates/felan-ext-subagents/src/discovery.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents --lib` |
| `crates/felan-ext-subagents/src/registration.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents --lib` |
| `crates/felan-ext-subagents/tests/catalog.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents --lib` |
| `crates/felan-ext-subagents/tests/routing.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents --lib` |
| `crates/felan-ext-subagents/tests/savings.json` | `felan-ext-subagents/tests/savings` | `felan-ext-subagents --lib` |
| `crates/felan-ext-subagents/tests/tools.json` | `felan-ext-subagents/tests/generate` | `felan-ext-subagents --lib` |
| `crates/felan-ext-tasks/src/controls.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks --lib` |
| `crates/felan-ext-tasks/src/definitions.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks --lib` |
| `crates/felan-ext-tasks/tests/graph.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks --test oracle` |
| `crates/felan-ext-tasks/tests/invalid-actions.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks --test portable` |
| `crates/felan-ext-tasks/tests/page-digests.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks --test oracle` |
| `crates/felan-ext-tasks/tests/publication.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks --test oracle`, `felan-ext-tasks --test portable` |
| `crates/felan-ext-tasks/tests/storage.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks --lib` |
| `crates/felan-ext-tasks/tests/ui.json` | `felan-ext-tasks/tests/generate` | `felan-ext-tasks --test oracle` |
| `crates/felan-ext-web-access/src/definitions.json` | `felan-ext-web-access/tests/generate` | `felan-ext-web-access --lib` |
| `crates/felan-ext-web-access/tests/config.json` | `felan-ext-web-access/tests/generate` | `felan-ext-web-access --lib` |
| `crates/felan-ext-web-access/tests/credentials.json` | `felan-ext-web-access/tests/generate` | `felan-ext-web-access --lib` |
| `crates/felan-ext-web-access/tests/extract/recorded.jsonl` | `felan-ext-web-access/tests/extract/record` | `felan-ext-web-access --lib` |
| `crates/felan-ext-web-access/tests/network/recorded.json` | `felan-ext-web-access/tests/network/record` | `felan-ext-web-access --lib` |
| `crates/felan-ext-web-access/tests/providers/matrix.json` | `felan-ext-web-access/tests/providers/generate` | `felan-ext-web-access --lib` |
| `crates/felan-ext-web-access/tests/tool_cases/recorded.json` | `felan-ext-web-access/tests/tools` | `felan-ext-web-access --test tool_cases` |
| `crates/felan-extension/tests/bindings.json` | `felan-extension/tests/generate` | `felan-extension --test bindings` |
| `crates/felan-extension/tests/hooks.json` | `felan-extension/tests/generate` | `felan-extension --test oracle` |
| `crates/felan-extension/tests/namespaces.json` | `felan-extension/tests/generate` | `felan-extension --test namespaces` |
| `crates/felan-extension/tests/pi.json` | `felan-extension/tests/generate` | `felan-extension --test oracle` |
| `crates/felan-json/tests/fixtures/stringify.jsonl` | `felan-json/tests/fixtures/generate` | `felan-json --test stringify` |
| `crates/felan-models-anthropic/tests/federation.json` | `felan-models-anthropic/tests/record-federation` | `felan-models-anthropic --test federation` |
| `crates/felan-models-anthropic/tests/matrix.json` | `felan-models-anthropic/tests/generate` | `felan-models-anthropic --test matrix` |
| `crates/felan-models-anthropic/tests/platform.json` | `felan-models-anthropic/tests/generate` | `felan-models-anthropic --test matrix` |
| `crates/felan-models-bedrock/tests/matrix.jsonl` | `felan-models-bedrock/tests/generate` | `felan-models-bedrock --lib` |
| `crates/felan-models-classifiers/tests/llama.jsonl` | `felan-models-classifiers/tests/record` | `felan-daemon --lib`, `felan-models-classifiers --test matrix` |
| `crates/felan-models-classifiers/tests/matrix.jsonl` | `felan-models-classifiers/tests/record` | `felan-daemon --lib`, `felan-models-classifiers --test matrix` |
| `crates/felan-models-google/tests/matrix.jsonl` | `felan-models-google/tests/generate` | `felan-models-google --lib` |
| `crates/felan-models-llama/cases/recorded.jsonl` | `felan-models-llama/cases/record` | `felan-daemon --lib`, `felan-models-llama --test recorded` |
| `crates/felan-models-mistral/tests/matrix.jsonl` | `felan-models-mistral/tests/record` | `felan-models-mistral --test matrix` |
| `crates/felan-models-mistral/tests/platform.json` | `felan-models-mistral/tests/record` | `felan-models-mistral --test matrix` |
| `crates/felan-models-pi-messages/tests/matrix.jsonl` | `felan-models-pi-messages/tests/record` | `felan-daemon --lib`, `felan-models-pi-messages --lib`, `felan-models-pi-messages --test matrix` |
| `crates/felan-models-pi-messages/tests/platform.json` | `felan-models-pi-messages/tests/record` | `felan-models-pi-messages --test matrix` |
| `crates/felan-models-responses/tests/connection-errors.json` | `felan-models-responses/tests/generate-connection-errors` | `felan-models-responses --test connection_errors` |
| `crates/felan-models-responses/tests/matrix.json` | `felan-models-responses/tests/generate` | `felan-models-responses --test connection_errors`, `felan-models-responses --test dns_errors`, `felan-models-responses --test matrix` |
| `crates/felan-models-responses/tests/platform.json` | `felan-models-responses/tests/generate` | `felan-models-responses --test matrix` |
| `crates/felan-models-responses/tests/websocket-worker.json` | `felan-models-responses/tests/generate-websocket` | `felan-models-responses --test websocket` |
| `crates/felan-models-responses/tests/websocket.json` | `felan-models-responses/tests/generate-websocket` | `felan-models-responses --test websocket` |
| `crates/felan-models/src/models.schema.json` | `felan-models/tests/generate-registry` | `felan-models --lib` |
| `crates/felan-models/tests/matrix.json` | `felan-models/tests/generate` | `felan-models --test matrix` |
| `crates/felan-models/tests/pi-usage.json` | `felan-models/tests/generate` | `felan-models --test matrix` |
| `crates/felan-models/tests/platform.json` | `felan-models/tests/generate` | `felan-models --test matrix` |
| `crates/felan-models/tests/registry.json` | `felan-models/tests/generate-registry` | `felan-models --test registry` |
| `crates/felan-remote/tests/fixtures/content.json` | `felan-remote/tests/generate-content` | `felan-remote --test exchange` |
| `crates/felan-remote/tests/fixtures/exchange.json` | `felan-remote/tests/generate` | `felan-remote --test exchange`, `felan-remote --lib` |
| `crates/felan-remote/tests/fixtures/gaps.json` | `felan-remote/tests/generate-gaps`, `felan-remote/tests/generate` | `felan-remote --test exchange`, `felan-remote --lib` |
| `crates/felan-session/tests/fixtures/all-projects.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/before-branch.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/before-branch.jsonl` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/collision.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/cross-project.json` | `felan-session/tests/generate` | `felan-session --lib`, `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/cross.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/cross.jsonl` | `felan-session/tests/generate` | `felan-session --lib`, `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/errors.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/fork.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/fork.jsonl` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/main.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/main.jsonl` | `felan-session/tests/generate` | `felan-session --lib`, `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/projection-edges.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/repairs.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/script.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/session-directories.json` | `felan-session/tests/session-directories` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/session-ids.json` | `felan-session/tests/generate` | `felan-session --lib`, `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/v1-script.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/v1.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/v1.jsonl` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/v2-script.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/v2.json` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-session/tests/fixtures/v2.jsonl` | `felan-session/tests/generate` | `felan-session --test parity` |
| `crates/felan-store/src/schema/rows.json` | `felan-store/tests/export-schemas` | `felan-store --lib` |
| `crates/felan-store/tests/reference/remote.json` | `felan-store/tests/record-remote` | `felan-store --lib` |
| `crates/felan-tools/src/definitions.json` | `felan-tools/tests/generate` | `felan-tools --lib` |
| `crates/felan-tools/tests/oracle.json` | `felan-tools/tests/generate` | `felan-tools --test parity` |
| `crates/felan-tools/tests/queue-missing.json` | `felan-tools/tests/generate` | `felan-tools --lib` |
| `crates/felan-tools/tests/queue.json` | `felan-tools/tests/generate` | `felan-tools --lib` |
| `crates/felan-tui-agents/cases/navigator.jsonl` | `felan-tui-agents/cases/record` | `felan-tui-agents --test replay` |
| `crates/felan-tui-core/cases/colors.jsonl` | `felan-tui-core/cases/record-colors` | `felan-tui-core --test colors` |
| `crates/felan-tui-core/cases/component.jsonl` | `felan-tui-core/cases/record-component` | `felan-tui-core --test component` |
| `crates/felan-tui-core/cases/emoji.jsonl` | `felan-tui-core/cases/unicode` | `felan-tui-core --test text` |
| `crates/felan-tui-core/cases/grapheme-ranges.jsonl` | `felan-tui-core/cases/record-text` | `felan-tui-core --test text` |
| `crates/felan-tui-core/cases/images.jsonl` | `felan-tui-core/cases/record-images` | `felan-tui-core --test images` |
| `crates/felan-tui-core/cases/layout.jsonl` | `felan-tui-core/cases/record-text` | `felan-tui-core --test text` |
| `crates/felan-tui-core/cases/text.jsonl` | `felan-tui-core/cases/record-text` | `felan-tui-core --test text` |
| `crates/felan-tui-core/cases/width-ranges.jsonl` | `felan-tui-core/cases/unicode` | `felan-tui-core --test text` |
| `crates/felan-tui-core/src/unicode_data.rs` | `felan-tui-core/cases/unicode` | `felan-tui-core --lib` |
| `crates/felan-tui-dialogs/cases/bindings.jsonl` | `felan-tui-dialogs/cases/record` | `felan-tui-dialogs --test replay` |
| `crates/felan-tui-dialogs/cases/inputs.json` | `felan-tui-dialogs/cases/record` | `felan-tui-dialogs --test replay` |
| `crates/felan-tui-dialogs/cases/recordings.jsonl` | `felan-tui-dialogs/cases/record` | `felan-tui-dialogs --test replay` |
| `crates/felan-tui-editor/cases/completion.jsonl` | `felan-tui-editor/cases/record` | `felan-tui-editor --test replay` |
| `crates/felan-tui-editor/cases/editor.jsonl` | `felan-tui-editor/cases/record` | `felan-tui-editor --test replay` |
| `crates/felan-tui-editor/cases/wrap.jsonl` | `felan-tui-editor/cases/record` | `felan-tui-editor --test replay` |
| `crates/felan-tui-forms/cases/decisions.jsonl` | `felan-tui-forms/cases/record` | `felan-tui-forms --test parity` |
| `crates/felan-tui-forms/cases/forms.jsonl` | `felan-tui-forms/cases/record` | `felan-tui-forms --test parity` |
| `crates/felan-tui-forms/cases/hyperlinks.jsonl` | `felan-tui-forms/cases/record-hyperlinks` | `felan-tui-forms --test parity` |
| `crates/felan-tui-forms/cases/layout.json` | `felan-tui-forms/cases/record` | `felan-tui-forms --test parity` |
| `crates/felan-tui-input/cases/bindings.jsonl` | `felan-tui-input/cases/record` | `felan-tui-input --test replay` |
| `crates/felan-tui-input/cases/buffer.jsonl` | `felan-tui-input/cases/record` | `felan-tui-input --test replay` |
| `crates/felan-tui-input/cases/editing.jsonl` | `felan-tui-input/cases/record` | `felan-tui-input --test replay` |
| `crates/felan-tui-input/cases/helpers.jsonl` | `felan-tui-input/cases/record` | `felan-tui-input --test replay` |
| `crates/felan-tui-input/cases/keys.jsonl` | `felan-tui-input/cases/record` | `felan-tui-input --test replay` |
| `crates/felan-tui-markdown/cases/latex.jsonl` | `felan-tui-markdown/cases/record` | `felan-tui-markdown --test reference` |
| `crates/felan-tui-markdown/cases/lifecycle.jsonl` | `felan-tui-markdown/cases/record` | `felan-tui-markdown --test reference` |
| `crates/felan-tui-markdown/cases/markdown.jsonl` | `felan-tui-markdown/cases/record` | `felan-tui-markdown --test reference` |
| `crates/felan-tui-markdown/src/latex/data.rs` | `felan-tui-markdown/cases/latex-data` | `felan-tui-markdown --lib` |
| `crates/felan-tui-markdown/src/lexer/rules_data.rs` | `felan-tui-markdown/cases/generate-rules` | `felan-tui-markdown --lib` |
| `crates/felan-tui-mermaid/cases/recorded.jsonl` | `felan-tui-mermaid/cases/record` | `felan-tui-mermaid --test recorded` |
| `crates/felan-tui-panels/cases/hyperlinks.jsonl` | `felan-tui-panels/cases/record-hyperlinks` | `felan-tui-panels --test parity` |
| `crates/felan-tui-panels/cases/panels.jsonl` | `felan-tui-panels/cases/record` | `felan-tui-panels --test parity` |
| `crates/felan-tui-panels/tests/navigation/frames.jsonl` | `felan-tui-panels/tests/navigation/record` | `felan-tui-panels --test parity` |
| `crates/felan-tui-screen/cases/alternate.jsonl` | `felan-tui-screen/cases/record` | `felan-tui-screen --test alternate` |
| `crates/felan-tui-screen/cases/protocol.jsonl` | `felan-tui-screen/cases/record` | `felan-tui-screen --test replay` |
| `crates/felan-tui-screen/cases/screen.jsonl` | `felan-tui-screen/cases/record` | `felan-tui-screen --test replay` |
| `crates/felan-tui-screen/cases/search.jsonl` | `felan-tui-screen/cases/record` | `felan-tui-screen --lib` |
| `crates/felan-tui-screen/cases/wheel.jsonl` | `felan-tui-screen/cases/record` | `felan-tui-screen --test alternate` |
| `crates/felan-tui-view/cases/activity-mode.jsonl` | `felan-tui-view/cases/record-activity` | `felan-tui-view --test activity` |
| `crates/felan-tui-view/cases/activity-render.jsonl` | `felan-tui-view/cases/record-activity` | `felan-tui-view --test activity` |
| `crates/felan-tui-view/cases/activity-state.jsonl` | `felan-tui-view/cases/record-activity` | `felan-tui-view --test activity` |
| `crates/felan-tui-view/cases/hints.jsonl` | `felan-tui-view/cases/record-transcript` | No Rust replay found |
| `crates/felan-tui-view/cases/hyperlinks.jsonl` | `felan-tui-view/cases/record-hyperlinks` | `felan-tui-view --test transcript` |
| `crates/felan-tui-view/cases/keybindings.json` | `felan-tui-view/cases/record-transcript` | `felan-tui-forms --test parity`, `felan-tui-view --lib`, `felan-tui-view --test transcript` |
| `crates/felan-tui-view/cases/presentation-cli-options.json` | `felan-tui-view/cases/record-transcript` | `felan-tui-view --lib` |
| `crates/felan-tui-view/cases/presenters.jsonl` | `felan-tui-view/cases/record-presenters` | `felan-tui-view --test presenters` |
| `crates/felan-tui-view/cases/startup-header.json` | `felan-tui-view/cases/record-startup-header` | `felan-tui-view --lib` |
| `crates/felan-tui-view/cases/theme.jsonl` | `felan-tui-view/cases/record-theme` | `felan-tui-view --test theme` |
| `crates/felan-tui-view/cases/transcript.jsonl` | `felan-tui-view/cases/record-transcript` | `felan-tui-forms --test parity`, `felan-tui-view --test transcript` |
| `crates/felan-tui-view/themes/dark.json` | `felan-tui-view/cases/record-theme` | `felan-tui-view --lib` |
| `crates/felan-tui-view/themes/felan-dark.json` | `felan-tui-view/cases/record-theme` | `felan-tui-view --lib` |
| `crates/felan-tui-view/themes/felan-light.json` | `felan-tui-view/cases/record-theme` | `felan-tui-view --lib` |
| `crates/felan-tui-view/themes/light.json` | `felan-tui-view/cases/record-theme` | `felan-tui-view --lib` |
| `crates/felan-tui-view/themes/system.json` | `felan-tui-view/cases/record-theme` | `felan-tui-view --lib` |
| `crates/felan-tui-widgets/cases/widgets.jsonl` | `felan-tui-widgets/cases/record` | `felan-tui-widgets --test replay` |
| `crates/felan-tui/cases/application.json` | `felan-tui/cases/record` | `felan-tui --test application` |
| `crates/felan-tui/cases/capabilities.jsonl` | `felan-tui/cases/record-capabilities` | `felan-tui --lib` |
| `crates/felan-tui/cases/mounts.json` | `felan-tui/cases/record-mounts` | `felan-tui --lib` |
| `crates/felan-tui/cases/thinking-models.json` | `felan-tui/cases/record-thinking-models` | No Rust replay found |
| `crates/felan-tui/tests/terminal-voice-cases.json` | `felan-tui/tests/terminal-voice-record` | `felan-tui --test terminal_voice` |
| `crates/felan-tui/tests/voice-input-cases.json` | `felan-tui/tests/voice-input-record` | `felan-tui --lib`, `felan-tui --test voice_input` |
| `crates/felan-tui/tests/voice-view-cases.json` | `felan-tui/tests/voice-view-record` | `felan-tui --test voice_view` |
| `crates/felan-voice-engine/fixtures/delegation.json` | `felan-voice-engine/tests/record-delegation` | `felan-voice-engine --test delegation` |
| `crates/felan-voice-engine/fixtures/engine.json` | `felan-voice-engine/tests/record-engine` | `felan-voice-engine --test engine` |
| `crates/felan-voice-engine/fixtures/pure.json` | `felan-voice-engine/tests/pure-record` | `felan-voice-engine --test pure` |
| `crates/felan-voice-media/tests/recording.json` | `felan-voice-media/tests/record` | `felan-voice-media --test driver_replay`, `felan-voice-media --lib` |
| `crates/felan-voice-protocol/tests/cases.json` | `felan-voice-protocol/tests/record` | `felan-voice-protocol --test codec` |
| `crates/felan-voice-protocol/tests/json-gaps.json` | `felan-voice-protocol/tests/record` | `felan-voice-protocol --test codec` |
| `crates/felan-voice-runtime/tests/cases.json` | `felan-voice-runtime/tests/record` | `felan-voice-runtime --test broker`, `felan-voice-runtime --test control`, `felan-voice-runtime --test replay`, `felan-voice-runtime --test run`, `felan-voice-runtime --test settings` |
| `crates/felan-voice-sessions/tests/session-cases.json` | `felan-voice-sessions/tests/record` | `felan-voice-sessions --lib`, `felan-voice-sessions --test lifecycle`, `felan-voice-sessions --test replay` |
| `crates/felan-voice-sessions/tests/text-cases.json` | `felan-voice-sessions/tests/record` | `felan-voice-sessions --lib`, `felan-voice-sessions --test replay` |
| `crates/felan-voice-sessions/tests/tool-definitions.json` | `felan-voice-sessions/tests/record` | `felan-voice-sessions --lib`, `felan-voice-sessions --test replay` |

## Data without a recorder

These checked-in data files have no writer in the manifest. This list includes hand-authored inputs and difference descriptions, not only expected results. A live oracle that writes only to a test's temporary directory is not a checked-in recorder.

| File | Replay or purpose |
| --- | --- |
| `crates/felan-daemon/src/host_config/schema.json` | `felan-daemon --lib` |
| `crates/felan-daemon/src/provider/builtin_names.json` | `felan-daemon --lib` |
| `crates/felan-daemon/src/provider/extension_config.json` | `felan-daemon --lib` |
| `crates/felan-daemon/src/provider/host.json` | `felan-daemon --lib` |
| `crates/felan-daemon/src/provider/local_manifest.json` | `felan-daemon --lib` |
| `crates/felan-daemon/src/session_lifecycle/powershell.json` | `felan-daemon --lib` |
| `crates/felan-daemon/tests/fixtures/tool-titles.json` | `felan-daemon --lib` |
| `crates/felan-daemon-bin/src/host.json` | `felan-daemon-bin --lib`, `felan-daemon-bin --test pf3i_memory_tasks` |
| `crates/felan-engine/src/preamble.txt` | `felan-engine --lib` |
| `crates/felan-engine/src/retry/non_overflow_patterns.txt` | `felan-engine --lib` |
| `crates/felan-engine/src/retry/non_retryable_provider_limit_error_pattern.txt` | `felan-engine --lib` |
| `crates/felan-engine/src/retry/overflow_patterns.txt` | `felan-engine --lib` |
| `crates/felan-engine/src/retry/retryable_provider_error_pattern.txt` | `felan-engine --lib` |
| `crates/felan-ext-claude-code/src/agent-sdk-package-lock.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/src/catalog.json` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/src/config.json` | `felan-ext-claude-code --lib` |
| `crates/felan-ext-claude-code/tests/activation.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/auth.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/helper-cases.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/inspect.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/live.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/logging.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/managed.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/packaged-cli-activated.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/packaged-cli-unactivated.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/probe.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/queue.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/races.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/recovery.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/sdk-entry.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/streams.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-claude-code/tests/transcript.json` | No recorder identified. This may be a hand-authored input or a difference description. |
| `crates/felan-ext-memory/src/local/dreamer/classified-prompt.txt` | `felan-ext-memory --lib` |
| `crates/felan-ext-memory/src/local/dreamer/prompt.txt` | `felan-ext-memory --lib` |
| `crates/felan-ext-powerline/tests/publication.json` | `felan-ext-powerline --test parity` |
| `crates/felan-ext-web-access/tests/extract/cases.json` | `felan-ext-web-access --lib` |
| `crates/felan-ext-web-access/tests/network/cases.json` | `felan-ext-web-access --lib` |
| `crates/felan-models/tests/dns-errors.json` | `felan-models --test dns_errors` |
| `crates/felan-models-pi-messages/tests/system-patch.jsonl` | `felan-models-pi-messages --test matrix` |
| `crates/felan-models-responses/tests/dns-errors.json` | `felan-models-responses --test dns_errors` |
| `crates/felan-protocol/tests/exceptional-frames.json` | `felan-protocol --test framing` |
| `crates/felan-protocol/tests/schema-cases.json` | `felan-protocol --test schema` |
| `crates/felan-runtime/tests/signal-fallback.json` | `felan-runtime --lib` |
| `crates/felan-tui-core/cases/colors.differences.jsonl` | `felan-tui-core --test colors` |
| `crates/felan-tui-core/cases/images.differences.jsonl` | `felan-tui-core --test images` |
| `crates/felan-tui-core/cases/text.differences.jsonl` | `felan-tui-core --test text` |
| `crates/felan-tui-editor/cases/fixture.json` | `felan-tui-editor --test replay` |
| `crates/felan-voice-sessions/src/tools.json` | `felan-voice-sessions --lib` |

## Recordings without a Rust replay

| File | Recorder |
| --- | --- |
| `crates/felan-daemon/src/session_files/html/dark.css` | `felan-daemon/tests/export-template` |
| `crates/felan-daemon/src/session_files/html/light.css` | `felan-daemon/tests/export-template` |
| `crates/felan-daemon/src/session_files/html/system.css` | `felan-daemon/tests/export-template` |
| `crates/felan-daemon/tests/export-usage.json` | `felan-daemon/tests/export-template` |
| `crates/felan-daemon/tests/voice/config.json` | `felan-daemon/tests/voice/record-config` |
| `crates/felan-ext-claude-code/tests/cli-auth.json` | `felan-ext-claude-code/tests/auth` |
| `crates/felan-ext-claude-code/tests/cli-helper-cases.json` | `felan-ext-claude-code/tests/helper-cases` |
| `crates/felan-ext-claude-code/tests/cli-k7b-capture.json` | `felan-ext-claude-code/tests/k7b-record` |
| `crates/felan-ext-claude-code/tests/cli-live.json` | `felan-ext-claude-code/tests/live` |
| `crates/felan-ext-claude-code/tests/cli-queue.json` | `felan-ext-claude-code/tests/queue` |
| `crates/felan-ext-claude-code/tests/cli-races.json` | `felan-ext-claude-code/tests/races` |
| `crates/felan-ext-claude-code/tests/cli-recovery.json` | `felan-ext-claude-code/tests/recovery` |
| `crates/felan-ext-claude-code/tests/cli-streams.json` | `felan-ext-claude-code/tests/streams` |
| `crates/felan-ext-claude-code/tests/history-import.json` | `felan-ext-claude-code/tests/history` |
| `crates/felan-tui-view/cases/hints.jsonl` | `felan-tui-view/cases/record-transcript` |
| `crates/felan-tui/cases/thinking-models.json` | `felan-tui/cases/record-thinking-models` |
