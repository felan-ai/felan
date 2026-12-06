# Changes in the merged TypeScript recordings

Node 22.23.4 ran both captures. The reference build reports Felan 0.42.2, daemon 0.8.15, Agent Core 0.18.0 and Pi 1.8.0. The comparison used the existing CLI rules. It did not normalize versions when checking the two captures against each other. The classification below substitutes only Felan 0.41.1 and daemon 0.8.11 in the old captures. The arguments and saved inputs did not change.

## Attached CLI cases

Of the 101 cases, 37 are unchanged, 26 differ only by the two version strings, and 38 have another change.

The version-only cases are `config-resumed-session`, `daemon-blocked-status`, `daemon-blocked-stop`, `daemon-build-mismatch-json`, `daemon-build-mismatch-text`, `daemon-foreground-ready`, `daemon-logs-running`, `daemon-restart-absent`, `daemon-restart-force`, `daemon-start-already-running`, `daemon-start-explicit-host`, `daemon-status-absent-json`, `daemon-status-needs-provider`, `daemon-status-ready`, `daemon-status-ready-json`, `daemon-stop-force`, `daemon-stop-running`, `model-ambiguous`, `model-no-models`, `model-unknown`, `model-unknown-provider`, `session-missing-id`, `tui-dependency-confirm-decline`, `tui-dependency-defer`, `tui-extension-local`, `tui-resume-picker-cancel`.

The first differing artifact and location in each case follow. The bash cases change `Seconds to wait` to `Seconds, not milliseconds, to wait` in the tool description. Commit `5037eae2` changed `packages/ext-background-bash/src/index.ts` to state the unit and use the configured timeout as the default and cap.

| Cases | First difference | Main commit |
| --- | --- | --- |
| `config-extension-boolean`, `config-extension-enum`, `config-extension-negated`, `config-extension-string` | `provider.jsonl:1:16094` | `5037eae2` |
| `daemon-restart-running` | `2-client.jsonl:3:218` | `b4f8b0a3` |
| `json-argv`, `json-provider-error`, `json-read-tool`, `json-stdin-empty`, `json-stdin-piped`, `model-exact`, `model-provider`, `model-qualified`, `session-continue-empty`, `text-argv`, `text-provider-error`, `text-read-tool`, `text-stdin-empty`, `text-stdin-piped`, `thinking-explicit`, `thinking-override`, `thinking-suffix` | `provider.jsonl:1:13567` | `5037eae2` |
| `json-ask-user`, `text-ask-user` | `provider.jsonl:1:13571` | `5037eae2` |
| `json-cancel-sighup`, `json-cancel-sigterm`, `text-cancel-sigint` | `provider.jsonl:1:13579` | `5037eae2` |
| `json-empty-prompt`, `text-empty-prompt` | `provider.jsonl:1:13489` | `5037eae2` |
| `json-unicode` | `provider.jsonl:1:13566` | `5037eae2` |
| `model-partial-alias` | `provider.jsonl:1:13570` | `5037eae2` |
| `session-continue-default`, `session-continue-short`, `session-custom-dir`, `session-id`, `session-id-json` | `provider.jsonl:1:13739` | `5037eae2` |
| `text-positional-delimiter` | `provider.jsonl:1:13573` | `5037eae2` |
| `text-unicode` | `provider.jsonl:1:13585` | `5037eae2` |

`daemon-restart-running` sends `host.restart` in `hold` mode before draining, and prints `Waiting for running steps to finish before restarting…` first. The original captured at the branch point sent `drain` first. `apps/felan/src/daemon-command.ts` calls the hold path added in `b4f8b0a3`.

## Application cases

Of the 56 cases, 49 are unchanged, 3 differ only by the Felan version, and 4 have another change.

The version-only cases are `version`, `version-before-invalid`, `version-short`.

| Cases | First difference | Main commit |
| --- | --- | --- |
| `diagnostics` | `stdout:2:24`. Agent Core version is 0.18.0. Pi version on the following line is 1.8.0. | `db3ff284` |
| `help`, `help-before-conflict`, `help-short` | `stdout:56:5`. Help inserts the three `--antigravity-*` options before `--session-compaction-method`. | `109abfbe` |
