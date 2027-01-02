# Changelog

## Workspace repositories release

| Package | Previous | Release | Changes |
| --- | --- | --- | --- |
| `@felan-ai/session-protocol` | 0.8.1 | 0.8.2 | Adds the `git.repositories` view, the `workspace.repositories` capability, and optional repository selectors for Git methods. The wire version remains 1. |
| `@felan-ai/session-client` | 0.1.5 | 0.1.6 | Adds client support for workspace repositories and updates the exact session-protocol dependency. |
| `@felan-ai/agent-core` | 0.19.17 | 0.19.18 | Updates the exact session-protocol dependency. |
| `@felan-ai/ext-ask-user` | 0.16.14 | 0.16.15 | Updates the exact session-protocol dependency. |
| `@felan-ai/ext-fusion` | 0.8.14 | 0.8.15 | Updates the exact session-protocol dependency. |
| `@felan-ai/ext-prompt-history` | 0.13.16 | 0.13.17 | Updates the exact session-protocol dependency. |
| `@felan-ai/ext-background-bash` | 0.20.15 | 0.20.16 | Updates the exact session-protocol dependency. |
| `@felan-ai/daemon` | 0.13.1 | 0.13.2 | Runs Changes in direct child Git worktrees and recognizes plain folders in cloud runtimes that combine stdout and stderr. |
| `@felan-ai/voice-app` | 0.1.13 | 0.1.14 | Updates the exact session-protocol and ext-ask-user dependencies. |
| `@felan-ai/felan` | 0.47.23 | 0.47.24 | Passes negotiated features to workspace clients and updates exact workspace dependencies. |

## Workspace views release

| Package | Previous | Release | Changes |
| --- | --- | --- | --- |
| `@felan-ai/session-protocol` | 0.8.0 | 0.8.1 | Adds workspace calls, framing, capabilities, remote workspace operations, and optional session Git metadata. Requires `control` for every terminal method. |
| `@felan-ai/session-client` | 0.1.4 | 0.1.5 | Adds a browser-compatible workspace client and Realtime transport for shared sessions. |
| `@felan-ai/agent-core` | 0.19.16 | 0.19.17 | Adds runtime options for directory watches, interactive terminals, and loopback WebSockets. Host `exec` accepts per-command environment values. |
| `@felan-ai/ext-ask-user` | 0.16.13 | 0.16.14 | Updates the exact session-protocol dependency. |
| `@felan-ai/ext-fusion` | 0.8.13 | 0.8.14 | Updates the exact session-protocol dependency. |
| `@felan-ai/ext-prompt-history` | 0.13.15 | 0.13.16 | Updates the exact session-protocol dependency. |
| `@felan-ai/ext-background-bash` | 0.20.14 | 0.20.15 | Updates the exact session-protocol dependency. |
| `@felan-ai/ext-browser` | 0.18.2 | 0.18.3 | Documents that the managed browser port belongs to the reporting session's runtime. |
| `@felan-ai/daemon` | 0.13.0 | 0.13.1 | Hosts Files, Changes, Terminal, and Browser on local sockets and private Realtime channels. Adds remote access controls, shared project worktree operations, session Git metadata, and workspace diagnostics. Lets short Realtime bursts send immediately within the host cap and sends terminal events only to control channels. Keeps viewed sessions out of idle eviction and lets host providers observe stream counts. |
| `@felan-ai/voice-app` | 0.1.12 | 0.1.13 | Updates the exact session-protocol and ext-ask-user dependencies. |
| `@felan-ai/felan` | 0.47.22 | 0.47.23 | Routes workspace calls to the local daemon or the shared session's host and adds `felan remote workspace`. |

See the [workspace protocol](docs/reference/workspace-protocol.md) and the
[release prerequisites](docs/maintainers/releasing.md#workspace-views-release-prerequisites).

Files hides `.git` even when a caller requests it directly or through a link.
Git diffs only return reported working tree or commit changes. Automatic Git
metadata reads do not refresh the index or count changes. Files, Git reads and
workspace watches do not count as active work when the runtime supports passive
operations. Realtime limits open streams per requester and sends per host.
When a host is busy, interactive replies and terminal echo take priority over
waiting browser frames, and queued terminal output combines without gaps.
