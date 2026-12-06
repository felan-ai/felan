# Changes in the merged TypeScript recordings

Node 22.23.4 ran both captures with Felan 0.42.2 and daemon 0.8.15. The existing ACP comparison rules, including the terminal login read rule, were unchanged. The classification below substitutes only 0.41.1 and 0.8.11 in the old captures. The scenarios did not change.

Of the 52 exchanges, only `invalid-initialize` is unchanged. Thirty differ only by versions and 21 have another change.

The version-only cases are `authenticate-unsupported`, `cancel-unknown-session`, `close-unknown-session`, `initialize-default`, `initialize-file-terminal-form`, `initialize-legacy-terminal-auth`, `initialize-newer-version`, `initialize-terminal-auth`, `list-unsupported`, `load-active`, `load-legacy`, `load-missing`, `login-api-key`, `login-cancel-api-key`, `login-cancel-menu`, `login-invalid-selection`, `new-additional-directories`, `new-and-close`, `new-bad-cwd`, `new-missing-mcp-servers`, `new-with-mcp-descriptor`, `prompt-empty`, `prompt-image-rejected`, `prompt-nul`, `prompt-resource-block-rejected`, `prompt-unknown-session`, `set-config-option-unsupported`, `set-mode-unsupported`, `set-model-unsupported`, `unknown-method`.

Each remaining case first changes the same bash tool description in its provider request. `5037eae2` changed `packages/ext-background-bash/src/index.ts` to say `Seconds, not milliseconds, to wait` and describe the configured timeout as the default and cap.

| Cases | First difference |
| --- | --- |
| `ask-user-decline`, `ask-user-form`, `cancel-while-form-open`, `read-tool`, `stream-message` | `provider-requests.jsonl:1:13570` |
| `cancel-during-reply` | `provider-requests.jsonl:1:13576` |
| `cancel-during-tool`, `permission-allow`, `permission-cancel`, `permission-deny` | `provider-requests.jsonl:1:13572` |
| `prompt-busy` | `provider-requests.jsonl:1:13574` |
| `prompt-max-tokens` | `provider-requests.jsonl:1:13562` |
| `prompt-resource-link` | `provider-requests.jsonl:1:13658` |
| `prompt-text` | `provider-requests.jsonl:1:13580` |
| `prompt-unicode-and-blocks` | `provider-requests.jsonl:1:13586` |
| `slash-plan` | `provider-requests.jsonl:1:13559` |
| `slash-tasks` | `provider-requests.jsonl:1:13560` |
| `stream-thought`, `task-create`, `two-sessions` | `provider-requests.jsonl:1:13568` |
| `task-list` | `provider-requests.jsonl:1:13565` |

## TypeScript replay

Both recording captures agreed for all 52 exchanges. The full TypeScript replay matched 51. `permission-allow` differed at `daemon-frames.jsonl:7:97`: `session.history` used revision 22 instead of 20. The exchange also differed at `exchange.jsonl:10:175`. The replay sent the `Edit <root>/work/fixture.txt` title and location where the reference sent a completion with no title. `apps/felan/src/acp/protocol-updates.ts` can emit tool completion from the tool projection or the history entry. The history reader uses the current snapshot revision. The replay shows a different order between those paths. The recording and comparison rules were left as captured.
