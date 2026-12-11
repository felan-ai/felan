# Port map

The plan and the claims. `rust-anything map --write` generates `PORT_MAP.md` with the measured state of unit crates.

## Goal

A standalone Rust Felan that behaves like the TypeScript original, reached in stages. Milestone M1 was reached on 2026-12-02. The user then told the coordinating session to continue and to decide the open questions itself (ADR-021). The stage that made the Rust daemon a full replacement for the TypeScript daemon under the TypeScript clients closed with M4 on 2026-12-04. The last stage covers the clients, the cloud host, the platforms, the remaining adapters and packaging (ADR-031). Each milestone ends with a tmux comparison (ADR-024).

## Decisions

See `DECISIONS.md`: ADR-001 engine, ADR-002 protocol contract, ADR-003 cloud providers, ADR-004 JavaScript-only features, ADR-005 equivalence bar, ADR-006 formats, ADR-007 swap boundary, ADR-008 isolation, ADR-009 layout, ADR-010 dependencies, ADR-011 adapters, ADR-012 toolchain, ADR-013 changes on main, ADR-014 slice scope, ADR-015 crates and parallel work, ADR-016 coordinator isolation, ADR-017 declared differences, ADR-018 crates and unsafe, ADR-019 readiness descriptor, ADR-020 event batching (superseded), ADR-021 compatibility rule, ADR-022 streaming snapshots, ADR-023 composition identity, ADR-024 tmux gate, ADR-025 core and leaf tasks, ADR-026 to ADR-030 comparison rules and the fixture host, ADR-031 parallel streams of the last stage, ADR-032 TUI renderer, ADR-033 one binary.

## Units up to M1

State is `open`, `claimed`, or `done` with results. The session task list holds the live state during a run. This table is updated at each checkpoint.

| Key | Unit | Scope | Needs | State |
| --- | --- | --- | --- | --- |
| A1 | Protocol schema export and conformance cases | `contract/protocol-v1/`, `migration/tools/protocol-contract/` | | done |
| A2 | Cargo workspace, decisions, glossary, rules | `Cargo.toml`, the port's documents, crate stubs | | done |
| A3 | Session comparison runner and reference transcripts | `migration/tools/session-compare/`, `migration/session-cases/` | | done |
| A4 | Command-line cases | `migration/app-cases/`, `migration/tools/cli-cases/` | | done |
| A5a | Research notes for the engine | `migration/research/engine/` | | done |
| A5b | Research notes for the daemon host | `migration/research/daemon/` | | done |
| B1 | `felan-protocol` | `crates/felan-protocol/` | A1 | done |
| B3 | `felan-runtime` | `crates/felan-runtime/` | | done |
| B4 | `felan-store` | `crates/felan-store/` | | done |
| B5 | `felan-session` | `crates/felan-session/` | | done |
| B6 | `felan-models` with the completions adapter | `crates/felan-models/` | | done |
| B7 | First pure units through rust-anything | `migration/units/` | | done |
| C1a | `felan-agent` | `crates/felan-agent/` | B6, A5a | done |
| C2 | `felan-tools` | `crates/felan-tools/` | C1a, B3, A5a | done |
| C1b | `felan-extension` | `crates/felan-extension/` | C1a, B1, B3, B5, A5a | done |
| C1c | `felan-engine` | `crates/felan-engine/` | C1b, C2 | done |
| C6a | `felan-ext-background-bash` | `crates/felan-ext-background-bash/` | C1b | done |
| C6b | `felan-ext-ask-user` | `crates/felan-ext-ask-user/` | C1b | done |
| C6c | `felan-ext-tasks` | `crates/felan-ext-tasks/` | C1b | done |
| C3 | `felan-daemon` target, ownership, IPC, admission | `crates/felan-daemon/` | B1, B4, A5b | done |
| C5 | `felan-daemon` lifecycle, host config, provider traits | `crates/felan-daemon/` | C3 | done |
| C4a | `felan-daemon` projection, history, UI vocabulary | `crates/felan-daemon/` | C5, C1c | done |
| C4b | `felan-daemon` registry, broker, operations, and the binary | `crates/felan-daemon/`, `crates/felan-daemon-bin/` | C4a, C6a, C6b, C6c | done |
| M1 | Integration, comparison run, review, report | whole workspace | C4b, A3 | done |

## Units after M1

The session task list holds the live state. "Kind" follows ADR-025: one core task runs at a time, leaf tasks run beside it.

| Key | Unit | Scope | Needs | Kind | State |
| --- | --- | --- | --- | --- | --- |
| K0 | Complete the extension contract | felan-extension, felan-agent, felan-engine, daemon |  | core | done |
| T1 | tmux comparison tool and scenarios | migration/tools/tui-compare/ |  | leaf | done |
| P1 | OpenAI Responses and Codex adapters | felan-models-responses |  | leaf | done |
| P2 | Anthropic Messages adapter | felan-models-anthropic |  | leaf | done |
| P3 | Logins, token refresh, credential storage | felan-auth |  | leaf | done |
| P4 | Built-in catalog and model resolution | felan-catalog |  | leaf | done |
| L1 | Compaction and branch summaries | felan-compaction |  | leaf | done |
| R1 | Remote connector library | felan-remote |  | leaf | done, gaps in R2 |
| K1 | Run control, configuration, shell, commands, self-contained host | core crates | K0 | core | done |
| K2 | Session tree and session files | core crates, felan-session | K1 | core | done |
| K3 | Processes, restart recovery, run hold, eviction | core crates | K2 | core | done |
| M2 | tmux scenarios match with the three-extension host config | coordinating session | K3, T1 | gate | reached, 24 of 25 tmux scenarios |
| X1 | context, context-view, output-style, model-tools, discretestack | five extension crates | K0 | leaf | done |
| X2 | session-title, prompt-history, felan-api | three extension crates | K0 | leaf | done |
| X3 | subagents | felan-ext-subagents | K0 | leaf | done |
| X4 | fusion, codex | two extension crates | K0 | leaf | done |
| X5 | markitdown, powerline | two extension crates | K0 | leaf | done |
| X6 | prewalk | felan-ext-prewalk | K0 | leaf | done |
| X7 | codebase-memory | felan-ext-codebase-memory | K0 | leaf | done |
| X8 | browser | felan-ext-browser | K0 | leaf | done |
| X9 | web-access | felan-ext-web-access | K0 | leaf | done |
| X10 | mcp | felan-ext-mcp | K0 | leaf | done |
| X11 | session-compaction | felan-ext-session-compaction | K0 | leaf | done |
| X12 | insights | felan-ext-insights | K0 | leaf | done |
| X13 | rtk-optimizer | felan-ext-rtk-optimizer | K0 | leaf | done |
| X14 | claude-code through a Node helper | felan-ext-claude-code | K0 | leaf | done, gaps in X14b |
| X15 | memory | felan-ext-memory | K0 | leaf | done |
| X15b | memory part 2: coordinator, dreaming, runs, scheduler service | felan-ext-memory | X15 | leaf | done, gaps in X15c |
| X15c | Close the verification gaps in the memory crate | felan-ext-memory | X15b | leaf | done |
| X14b | Close the verification gaps in the Claude Code crate | felan-ext-claude-code | X14 | leaf | done |
| X14c | Port the last portable Claude Code cases | felan-ext-claude-code | X14b | leaf | done |
| K4 | First extension wave in the binary | core crates | K3, X1, X2, X5, X6 | core | done |
| K5 | Compaction in the engine, compact operation | core crates | K4, L1, X11 | core | done |
| K6 | Executions and subagents | core crates | K5, X3, X4 | core | done |
| K6b | tmux scenarios for subagents and fusion, detached processes without a PTY | core crates | K6 | core | done |
| K7a | Real provider adapters, the built-in catalog and credentials in the daemon | core crates, felan-models, adapters, felan-catalog, felan-auth | K6b, P1, P2, P3, P4 | core | done |
| K7b | Setup and login operations, first-launch checklist, credential bindings, Claude Code | core crates | K7a, X14 | core | done |
| K7c | Host-owned dependency list, machine-independent setup fixtures, OAuth callback pages, Claude Code comparison | core crates, felan-ext-markitdown, felan-ext-discretestack | K7b | core | done |
| K7d | Codex WebSocket at daemon level, token refresh during a run, DiscreteStack command keys, MarkItDown install cancel | core crates, felan-models-responses, felan-ext-discretestack, felan-ext-markitdown | K7c | core | done |
| K8a | rtk-optimizer, web-access, codebase-memory and browser in the binary | core crates, the four extension crates | K7d, X7, X8, X9, X13 | core | done |
| K8b | Owner and host forms, browser consent | core crates | K8a | core | done |
| K8b2 | MCP in the binary with the OAuth callback service | core crates, felan-ext-mcp | K8b, X10 | core | done |
| K8b3 | Insights in the binary | core crates, felan-ext-insights | K8b2, X12 | core | done |
| K8b4 | Existing-browser authorization: consent and setup forms, Chrome discovery, connection lease, policy persistence | core crates, felan-ext-browser | K8b3 | core | done, not run against a real Chrome |
| K8c | Memory in the binary with its scheduler service | core crates, felan-ext-memory | K8b4, X15b, X15c | core | done, rest in K8c2 |
| K8c2 | Memory dreaming runs, restart locks and `/memory open` in the binary | core crates, felan-ext-memory | K8c | core | done |
| K8d | The default host configuration | core crates | K8c2 | core | done, tmux on the packaged host in K8e |
| K8e | The tmux catalog passes reliably on the packaged host | core crates, felan-ext-powerline | K8d | core | done |
| M3 | tmux catalogs A to D match with the scripted model and the default host config | coordinating session | K8 | gate | done |
| R2 | Close the gaps in felan-remote | felan-remote | R1 | leaf | done |
| K9 | Remote connector in the daemon | core crates, felan-remote, felan-store | K8d, R1, R2 | core | done |
| M4 | Live run with real credentials and paid prompts, allowed by the user on 2026-12-02 | coordinating session | K8 | gate | done for openai-codex and discretestack |

## Units of the last stage

Started on 2026-12-04 (ADR-031). The streams run at the same time. "core" and "leaf" follow ADR-025. The session task list holds the live state.

| Key | Unit | Scope | Needs | Kind | State |
| --- | --- | --- | --- | --- | --- |
| U1 | Text measuring, wrapping, colors, fuzzy match, word navigation, terminal images, component contract and container | felan-tui-core |  | leaf | done |
| U2 | Key parsing, input buffer, keybindings, kill ring, undo stack | felan-tui-input |  | leaf | done |
| U3 | Markdown and LaTeX rendering | felan-tui-markdown | U1 | leaf | done |
| U4 | Editor, single-line input, autocomplete, settings list | felan-tui-editor | U1, U2, U5 | leaf | done |
| U5 | Text, box, stacks, layout, scroll view, select list, loader, image | felan-tui-widgets | U1, U2 | leaf | done |
| U6 | TUI runtime, terminal, main screen | felan-tui-screen | U1, U2 | leaf | done |
| U7 | Alternate screen, search, wheel scroll. Felan's TUI runs in this mode (`apps/felan/src/tui/run.ts`). | felan-tui-screen | U6, U4, U5 | leaf | done |
| C1 | Session client: transport, client, reducer, daemon launch | felan-client |  | leaf | done |
| T2 | Command-line and headless comparison, cases recorded from TypeScript | migration/tools/cli-compare |  | leaf | done |
| T3 | ACP comparison, exchanges recorded from TypeScript | migration/tools/acp-compare |  | leaf | done |
| T4 | Client side in the tmux comparison | migration/tools/tui-compare |  | leaf | done |
| C2 | The `felan` binary: command line, headless, update, savings, daemon commands | felan-cli | C1, T2 | leaf | done, the four TUI start cases and the real update wait for V3 and E1 |
| C3 | ACP server | felan-acp | C1, T3 | leaf | done, 52 of 52 with both daemons |
| K11 | The `acp-strict` policy in the Rust daemon: strict admission on `sessions.create` and policy tightening on `attach` | core crates | C3, PF1 | core | done, eight policy scenarios match on both daemons |
| A1 | ACP login with the Rust daemon: `login-cancel-api-key` lacks the last `host.setup.read`, and under load the 500 ms job poll lands before the answer or the cancel in two login cases | felan-acp, felan-daemon setup jobs, migration/tools/acp-compare | K11 | core | done, the comparison joins a run of setup job polls (ADR-036); no code changed |
| V1 | Theme, tool activity, transcript components, presenters and the small renderers | felan-tui-view | U3, U5 | leaf | done, the ask-user tool block and the panels wait for V1b and V1c |
| V1b | The ask-user form and the generic form UI | felan-tui-forms | U4, U5, V1 | leaf | done, 70 key scripts and the 24 tool block renders match |
| V1c | Powerline, insights, savings, tasks, plan review, prompt history and process views | felan-tui-panels | U4, U5, V1 | leaf | done, 250 recorded cases with 2,072 frames match |
| V2a | Dialogs, keybindings, command help, theme picker, settings menu, setup UI, session and tree navigators | felan-tui-dialogs | V1, U4, U6 | leaf | done, 474 of 480 recorded runs match; six differ at one step with a lone surrogate (I-006) |
| V2b | Agent navigator | felan-tui-agents | V1, U4, U6 | leaf | done, 16 of 18 scripts match; one waits for the forms renderer in V2, one for a fix in felan-tui-view |
| V2 | TUI application: controller, screen, commands, interactions, preferences, setup, remote | felan-tui, `run_tui` in felan-cli | V1, V1b, V1c, V2a, V2b, U4, U6, U7, C1 | leaf | done in five rounds, see M5 |
| V3 | TUI and ACP in the binary, tmux scenarios with the Rust client | felan-cli, client crates | V2, C2, C3, T4 | core | done as part of V2 and by the coordinating session: `run_tui` and `run_acp` call the crates, and the four `tui-*` command-line cases match. The tmux scenarios are counted under V2 |
| M5 | Command-line cases, ACP exchanges and tmux catalogs match with the Rust clients | coordinating session | V3 | gate | closed on 2026-12-04 at `a13f0dc9`, see "State after M5" |
| P5 | Google Generative AI and Vertex adapters | felan-models-google |  | leaf | done |
| P6 | Bedrock Converse adapter | felan-models-bedrock |  | leaf | done, 318 recorded cases match; bearer token, static keys and shared profiles, no SSO or metadata credentials |
| P7 | Mistral adapter, and a survey of the catalog APIs without an adapter | felan-models-mistral |  | leaf | done, 208 recorded cases match; the survey is `crates/felan-models-mistral/SURVEY.md` |
| K10 | The new adapters in the daemon | core crates | P5, P6, P7 | core | done, five scenarios match on both daemons, one with a declared difference (ADR-035); tmux catalogs to rerun when the tool is free |
| P8 | Radius chat adapter (`pi-messages`) | felan-models-pi-messages |  | leaf | done, all 336 recorded requests match and 301 of 343 cases byte for byte; 38 error cases differ only in the place of `errorMessage` |
| P9 | The three classifier APIs and OpenRouter images | felan-models-classifiers |  | leaf | done, 299 recorded cases match with all 157 catalog models of these APIs; the runtime's classifier interface cannot carry image inputs |
| K12 | Radius, classifiers and built-in image models in the daemon | core crates | P8, P9 | core | done, five scenarios on a ninth host match on both daemons; Radius prompts and successful classify and image calls are covered by daemon tests because their requests hold a timestamp, a port or a random path |
| K13 | Gaps under the model list: `minimatch` syntax in model scopes, live catalog discovery as a library, the older Radius credential cache, OAuth refresh for a Radius alias, hiding built-in image models of a replaced provider | felan-catalog, felan-auth, felan-extension, felan-daemon | K12 | core | done |
| K14 | Refresh model catalogs from the providers after login and logout, with offline mode and cancellation | core crates | K13 | core | done, three scenarios match on both daemons; the public shards and the OpenRouter personalization are covered by daemon tests |
| L0 | Linux build, tests and session comparison in a container | migration/tools/linux-check |  | leaf | done, findings in `tools/linux-check/RESULTS.md`; the follow-up is L1 |
| L1a | The Linux test failures: PTY output for a missing working directory, a replay that held the macOS user agent, three races in the TypeScript oracles of the memory tests | felan-runtime, tests of felan-models-google and felan-ext-memory | L0 | core | done, the unit ran the four crates in the Linux container with no failure |
| L1b | Session comparison across platforms: values of the recording machine (paths, user id, namespace and what is derived from them) are verified and replaced | migration/tools/session-compare, migration/tools/linux-check | L0 | core | done on macOS, both daemons match 165 of 165; the Linux container run has not been read yet |
| L1c | Frame order under other timing: a Rust-only projection flush for Codex removed, sixteen scenarios gated on events and recorded again | core crates, session-cases | L1b | core | done on macOS, both daemons match 168 of 168 in two rounds. The Linux container run is under L1e |
| L1e | What is left on Linux: races in ten scenarios that both daemons share, gated on events and recorded again, and a rule for the Chrome warning of the recording platform | session-cases, migration/tools/session-compare | L1c | core | done, no daemon change. In the Linux container the two daemons agree on 168 of 168 and each matches 166 of the macOS recordings; the other two hold a context token count that depends on the length of the temporary path |
| L1d | The TLS library of the Linux binary (system OpenSSL 3 or rustls), a decision for the user with the measurements in `packaging/RESULTS.md` | packaging | E1 | leaf | with the user |
| W0 | Windows type check in a container and the list of what does not compile | migration/tools/windows-check | L0 | leaf | done, 58 of 62 crates compile for Windows; `tools/windows-check/WORKLIST.md` splits W1 into seven follow-ups |
| W1 | Named pipe IPC, ACL checks, ConPTY, store lock on Windows | core crates, felan-runtime, felan-store, felan-client | W0, K10, C1 | core | open, held for the user |
| D0 | Research note and task list for the cloud host | migration/research/cloud-host.md |  | leaf | on hold |
| D1 | Cloud providers and the cloud daemon binary. Split after D0. | felan-platform worktree | D0 | leaf | on hold |
| M6 | A cloud session runs on the Rust daemon against a loopback platform | coordinating session | D1, L0 | gate | on hold |
| E1 | Release builds, npm platform packages, release workflow, install paths | packaging | C2, L0 | leaf | done, four targets build, pack and install offline; open decisions and gaps in `packaging/README.md`, `RESULTS.md`, `install-assets.md` and `update.md` |
| F1 | Opt-in to the Rust daemon on the real store | TypeScript launcher, felan-daemon | M5, E1 | core | open, needs the user's confirmation |
| R1 | The Rust workspace at the repository root, migration material under `migration/`, tests that need the TypeScript original behind the `migration` feature, a Rust workflow on GitHub (ADR-038) | whole tree | | core | done on 2026-12-05 (`750dda32`, `8bb5153d`). Checked on that commit: both daemons match 198 session recordings on thirteen hosts, ACP 52 of 52 on both, the command line 156 of 156 and 151 of 151, the six tmux catalog runs 38, 61 and 87, and the package build, pack and install for this machine. Not run: the Linux container check, the performance comparisons, and the GitHub workflow before the first push |
| T1 | A second installation for a trial on real work: its own Felan directory, store, socket and keychain namespace, with the user's real home. The Rust build so far runs only as a fixture under `/tmp` with `HOME` inside it | core crates | R1 | core | done on 2026-12-05 (ADR-039). `FELAN_RUST_TRIAL_HOME` selects the `trial` target, `migration/TRIAL.md` has the steps. Not done: no real provider login was made by the unit, and the TUI's log hint still names `felan daemon logs` |
| X12 | The command-line case `tui-dependency-defer` sends SIGTERM when the greeting appears, and its recording ends before `attach`. The Rust client sometimes sends `attach` first. On the Rust daemon 5 of 7 full runs failed on 2026-12-05, and 1 of 6 with the binaries from before the reorganization | migration/tools/cli-compare, one recording | R1 | leaf | done on 2026-12-05 (`3414e89c`). The case runs with `--verbose` and ends at the daemon notice, which both clients print after the attach. Recorded again from the original |
| X13 | The fixture cleanup of the command-line comparison reported `kill EPERM` in about one full run of seven, on varying cases. Cause: the wrapper and the daemon of a case share a process group, and the cleanup signalled a group once for every member it found. A failing run listed both members of the group in the state `E` (exiting) when the second signal was refused. The cleanup now signals each group once | migration/tools/cli-compare | X12 | leaf | done: 40 full runs after the change, 20 on each daemon and half of them next to a release build, without a cleanup error and with the expected counts (156 of 156, 151 of 151). Before the change one of 11 runs failed. A test program could not reproduce the refusal with two processes in 20 attempts, so the cause rests on the one failing run and the 40 clean ones |
| L1g | The Linux container run of the reorganized tree (2026-12-05, clean clone of `caa94de9`): 715 Rust tests pass, and the session comparison leaves eight findings. `k16` on the TypeScript daemon holds the checkout path, three `k16` scenarios publish fewer frames on one daemon, `k7b` `catalog-refresh-agent-offline` reads `running` for `waiting`, `k8` `codex-startup-memory` and `codex-startup-memory-tool` differ in frame order on Rust, `m1` `process-control` has two start times in one millisecond on Rust, `k7` `codex-websocket-connect-timeout` and two `packaged` scenarios hold values derived from a path length, and `k18` `subagent-max-depth` failed once on macOS on the TypeScript daemon | migration/tools/session-compare, migration/tools/linux-check, migration/session-cases | L1f, R1 | leaf | done, `e41768f8`. None of the eight findings was a difference of the Rust daemon. Values of the recording machine are verified against the capture and replaced, and shared races are gated on events and recorded again (`tools/linux-check/RESULTS.md` has each cause). The container matches 198 of 198 on each daemon and between the two, with `k18`, `k19` and `k20` added to its list. The Rust count of that run came from a build cache older than the sources; `4599dae9` corrects the tool, and the rerun with a correct build matches 199 of 199 on each daemon (one scenario more, from K21). On macOS each daemon matches 182 of 182 twice and the 16 cases of the three added hosts. One observation went to K21 |
| K21 | After an answered interaction the Rust daemon resolves the requester, yields once and then writes the reply (`crates/felan-daemon/src/broker.rs`). In the Linux container, with an earlier form of `k18/subagent-max-depth` that answered a question of the child session, it published `executions.changed` before the reply, where the TypeScript daemon replied first. On macOS it matched. No recording pins this order now | felan-daemon, a new scenario on `k18` | L1g | core | done, `631426a5`. A difference of the port, not timing: with the new scenario `k18/child-question-answer` the Rust daemon published `executions.changed` first in 20 of 20 runs on macOS and the TypeScript daemon replied first in 10 of 10. A live, local, deferrable form of a child session now takes its answer after the reply is queued. Other requesters keep the single yield and are pinned only where a recording exists. Both daemons match every comparison, the tmux catalogs included, and 199 of 199 in the Linux container |
| B1 | Performance comparison of the two daemons | migration/tools/perf-compare |  | leaf | done |
| PF1 | Streaming path: merge queued deltas as the original does, encode a frame once, no copy of the partial reply per delta, no file checks per event | second worktree, core crates and adapters | B1, B2 | core | done, merged as `e2106ce0` |
| PF2 | Request and session path: shared history, Prewalk copies, attach budget, JSON writer, large-session reload, session create | second worktree, core crates | PF1 | core | done, merged as `94fe35db`; session create was profiled and left as it is |
| PF3 | Sessions on several threads with explicit per-session ordering | second worktree, core crates | PF2 | core | open, held by the coordinating session: its gain is for many concurrent sessions, which is the cloud case |
| B3 | Performance comparison of the two clients | migration/tools/client-perf | V2 | leaf | done, first run archived; it found the Rust TUI using 19 percent of a core when idle and drawing six times the bytes during a fast stream (PF4) |
| PF4 | Client performance: no work when idle, and renders coalesced as the original does | felan-tui, felan-tui-screen | B3 | leaf | done, `2163d79f`; the tmux catalogs pass with it, and the full client run of M7 completes 440 of 440 workloads with no measurable idle CPU |
| B2 | Audit of decisions that pay performance for compatibility, for the user's review | migration/research/compat-vs-performance.md, migration/tools/perf-audit |  | leaf | done, decisions with the user |
| M7 | Final verification on the unified binary and the report | coordinating session | M5, E1 | gate | done, see "State after M7" |
| V4 | Mermaid diagrams in the TUI: `lovely-mermaid` 0.3.3 and Pi's Markdown transformer, wired into the three places that build a transcript style | felan-tui-mermaid, felan-tui, felan-tui-markdown | V3 | leaf | done, `6c8a17c7`: all nine diagram types, 48,300 recorded transformer results match, and the three tmux catalogs pass with one more scenario each (32, 52, 78) |
| V5 | Terminal capabilities in every Markdown view: a link is an OSC 8 hyperlink when the terminal supports it, as in the original | felan-tui-view, felan-tui-panels, felan-tui-forms, felan-tui | V4 | leaf | done, `a946b378`: sixteen cases recorded with hyperlinks on match, the startup detects the capabilities once for the theme and the screen, and the three tmux catalogs pass |
| A2 | Audit of every setting, preference, environment variable, flag, command and host key: does the Rust build act on it | read only | | leaf | done, six of seven kinds. Findings in I-005 and in the task result of T-AFF5FA. Units K17, K18 and V6 fix them |
| K17 | The daemon loads the agent directory's `.env`, and `httpProxy`, `websocketConnectTimeoutMs`, the body-idle part of `httpIdleTimeoutMs` and `PI_OFFLINE` act as in the original | core crates | A2 | core | done, `84094add`: the daemon replaces its own process image with the merged environment, without `unsafe`; eight scenarios, both daemons match 182 recordings |
| K18 | Settings and host keys the daemon stores and does not apply: `cacheWarming`, `images.autoResize`, subagent concurrency and depth, nested legacy Powerline settings, the readback of a session-only `codex.priority`, Claude Code in the default host, `remote.share`, `remote.projects`, `policy.interactionHoldSeconds`, the proxy of the platform connector | core crates, felan-tools, felan-remote | K17 | core | done, `0e625717`: seven scenarios on host `k18`, both daemons match 189 recordings on eleven hosts. Already equal: the default host of the shipped binary, `remote.share`, `remote.projects`. Left for K20: a row order in a concurrency scenario, queued images, plain HTTP through the proxy |
| V6 | The TUI mounts the Prewalk plan review and tool result images, handles `/remote login`, applies keybindings without a restart and saves preferences as the original does | felan-tui and hooks in the view crates | V5 | leaf | done, `d595bcb0`: three Prewalk scenarios, the tmux catalogs pass with 32, 55 and 81. Its inventory of what the original mounts is in the result of T-DF540D |
| V7 | The shortcuts the screen dispatches itself: thinking cycle, model picker, model cycle, and new, tree, fork and resume | felan-tui | V6 | leaf | done, `2c8ef860`: the scenario `shortcuts` fails before and passes after, the tmux catalogs pass with 33, 56 and 82 |
| A3 | Audit of the "Not ported" bullets in the READMEs of the extension, adapter and core crates: which still hold | read only | A2 | leaf | done. Findings in I-005 and in the result of T-7FA2FF, with the README bullets that no longer hold |
| A4 | The same for the TUI and client crates, the keys and mouse actions the screen handles, and three switch kinds: provider environment aliases, manifest options, arguments of extension commands | read only | A3 | leaf | done. Findings in I-005 and in the result of T-AE0875. The API-key environment table, the 26 extension manifests and the 14 extension commands with their arguments are equal. Units V8, K20 and X11 follow from it |
| P11 | Anthropic workload federation, and `models.json` overlays for DiscreteStack | felan-auth, felan-catalog, felan-models-anthropic, felan-ext-discretestack | A3 | leaf | done, `dcbcb399`: 20 recorded cases match. The daemon does not call the overlay yet (K20), and overlay credentials, headers and another API at request time are not ported |
| X10 | MCP Streamable HTTP: resume of a broken stream and the stream a server opens on its own | felan-ext-mcp | A3 | leaf | done, `e851e906`: five recorded cases with 37 requests match |
| K19 | Dynamic thinking (a thinking level chosen per turn when a classifier is available, on by default) | core crates | K18, A3 | core | done, `47156f23`: five scenarios on a twelfth host `k19`, both daemons match 194 of 194. The fallback classifier moved to P12. Open from it: classification in a child session, the savings record and resumed sessions have no recording, and the abort text when a root closes under a pending question differs (K20, item 7) |
| P12 | The llama.cpp fallback classifier API `llama-cpp-classify`, with cases recorded from the original | felan-models-classifiers | P9, K19 | leaf | done, `7f2e13a3`: 23 cases with 166 requests recorded from the original replay. The daemon using it has no test yet (K21) |
| K20 | The daemon calls the DiscreteStack overlay of P11; Cloudflare account and gateway values in chat endpoints; the llama.cpp command source must not hold the checkout the binary was built in (`felan-daemon/src/provider/local/llama.rs:28`, needs a declared difference); and what K18 left: the row order in the concurrency scenario, queued images normalized on delivery, plain HTTP through the proxy | core crates, migration/tools/session-compare | K19 | core | done in part, `76506b84`: command source (ADR-037), overlays, Cloudflare chat and the abort text for Anthropic. Both daemons match the 194 earlier recordings, on the new host `k20` the Rust daemon matches 2 of 4. The concurrency order is timing in the original too. Plain HTTP through a proxy stays a listed difference. The rest is K21 |
| V8 | Paths of the original's screen that no scenario pressed: Alt+Up restores queued messages, Esc restores them before it cancels, the follow-up shortcut, a submit during a submission, the thinking toggle notice, the terminal title, late terminal colors, the build-mismatch warning, Herdr status with executions | felan-tui | A4 | leaf | done, `e11e85e3`: five scenarios fail before and pass after, the tmux catalogs pass with 38, 61 and 87 on the TypeScript daemon and with 38 and 61 on the client's own daemon. The packaged host on its own daemon was not run |
| X11 | The powerline footer after an assistant message while a tool waits, and the race it causes in the three `prewalk-review` scenarios on the packaged host | felan-ext-powerline, one scenario file | V6 | leaf | done, no Rust change: in both builds the footer redraws only when the git probe or the savings query ends, so either can show the estimate or the reported usage while a form is open. The three scenarios are gated on the screen and pass 3 rounds on the TypeScript daemon and 10 with the client on its own daemon on both hosts. Full catalogs with the client on its own daemon: 38, 61 and 87 |
| R1 | The README bullets that the audits A3 and A4 found stale | 18 crate READMEs | A3, A4 | leaf | done, `07f9dd96`. Left: the READMEs of felan-daemon, felan-daemon-bin, felan-engine, felan-models-classifiers, felan-ext-powerline and felan-tui |
| K21 | What K20 left: the order of the model list with an extension provider, the frame order when a root closes under a child's question, queued images normalized on delivery, a daemon test for the fallback classifier | core crates, felan-extension, session-cases/k20 | K20, P12 | core | done, `bfe4f088`: both daemons match 198 recordings on thirteen hosts, tmux catalogs with the client on its own daemon 38, 60 of 61 and 87. `close-child-question` is timing in the original and out of the recorder's list |
| V9 | The tmux scenario `k6-subagent-complete` failed once at the checkpoint `rail` in a full k4 run (line 34 empty against a rule line) and passes alone | migration/tools/tui-compare, felan-tui if the client differs | K21 | leaf | done, `56ff14b4`: a race both clients share, the checkpoint now waits for the memory status. 20 of 20 and 10 of 10 under load, k4 catalog 61 of 61 |
| L1f | 28 session scenarios still have a scripted reply that follows a tool call without a gate (`s02`, `s04` and `restart-question` on `m1`, three on `k12`, five on `k4`, three on `k7`, thirteen on `k8`, one on `packaged`). `s04` failed once on the TypeScript daemon against its own recording. Gate each and record it again | migration/session-cases, migration/tools/session-compare | L1c, K20 | leaf | done, `5d198233`: 33 scenario files gated, 36 recordings recorded again, both daemons match 198 of 198 at a load of 11 to 20. Not done: the repeated rounds per scenario, and the Linux container run with the new recordings |
| P10 | llama.cpp provider: the client of a local `llama-server`, its model list and the Hugging Face lookups, and a note on what the daemon and the TUI need | felan-models-llama | | leaf | done, `5f724c4b`, 89 recorded cases with 81 requests match; not wired in |
| K16 | llama.cpp in the daemon behind `piExtensions.llamaCpp`: the gate for root sessions, discovery through the catalog, chat through the completions adapter, the management command | core crates, felan-catalog, felan-models-llama | P10 | core | done, `7edfa514`, six scenarios on host `k16` match on both daemons (174 in all). The original cannot reach a login for this provider, so there is none. The fallback classifier API `llama-cpp-classify` is not ported |
| K15 | The `codemode` tool. Needs a JavaScript engine in the binary: QuickJS compiled in, a Rust engine, or the optional Node helper | core crates | | core | done on 2026-12-05 (`19f24190`, `d83df174`, `9c8adbdb`). Engine by the user's rule (a proven Rust engine if one fits, else the one in use): `rquickjs` 0.15.0, which compiles QuickJS-NG, the engine the original runs as WebAssembly, into the binary. `boa_engine` 0.22.0 has no heap limit and no interrupt. The crate `felan-ext-codemode` replays 31 cases recorded from the original with two listed differences (I-030). The tool is registered under `codemode.mode` and off by default. `bash` carries the original's `outputSchema`, so the tool description has the same bytes. Three scenarios on host `k15` match on both daemons in repeated rounds; they hold the script's start and its last nested call on events, because the original needs about 90 ms to start its engine and the Rust engine starts within one 25 ms batch of tool frames. The daemon binary grows by 4.7 MB and links system libraries only. Both settings screens show `on` for an unset mode while the daemon treats unset as `off`, in the original too |

Not part of this stage: publishing, pushing, a deployed preview environment, and any run on Windows (ADR-031).

On 2026-12-04 the user said not to touch felan-platform yet. The cloud stream (D0, D1, M6) is on hold, and the research note that was queued was cancelled before it started. The same day the user asked for performance comparisons and for a review of every decision that trades run time for compatibility. B1 and B2 produce both. A decision the user takes from that review becomes a new unit.

## Sync with main (2026-12-06)

The user tried the trial build and asked for three things: bring the fixes of main into the port and make sure each holds in the Rust build, make the browser consent form look like the original, and keep a record of every defect found and fixed. The user also accepted that a new session may be reported ready before the extensions finish their startup work. ADR-040 has the procedure for main. The session task list holds the live state.

| Key | Unit | Scope | Needs | Kind | State |
| --- | --- | --- | --- | --- | --- |
| S0 | Main merged into the branch, TypeScript workspace installed and built again | repository |  | coordinating session | done, `003a09a4`. No conflicts. Pi 1.8.0, `@felan-ai/felan` 0.42.2, daemon 0.8.15 |
| S1a | Survey: what each of the ten commits of main needs in the Rust build | migration/research/main-sync-felan.md | S0 | leaf | done, `ca70e46c`. 31 changes: 5 the Rust build already has, 17 it must take, 4 that do not apply, 5 new. Nine port units |
| S1b | Survey: what Pi 1.8.0 changes for the crates that copy Pi | migration/research/main-sync-pi.md | S0 | leaf | done, `47b159b4`. pi-ai, pi-tui, pi-coding-agent and pi-codemode need changes; pi-mcp has no Rust copy; the catalog changes 26 provider payloads |
| S2 | Every session reference recorded again from the merged build | migration/session-cases | S0 | coordinating session | done, `13bb6fb9`. Under the comparison's rules, with versions, the bash description and digests substituted, 166 of 190 cases are otherwise unchanged; the rest follow Antigravity, the catalog of Pi 1.8.0 and the HTML export. Before any port unit the Rust daemon matched 10 cases, because the changed bash declaration is in almost every recording |
| S2b | Command-line, ACP and application references recorded again | migration/cli-cases, migration/acp-cases, migration/app-cases, recordings inside felan-cli, felan-client, felan-acp | S0 | leaf | done, `bb613135`. 209 references. The Rust client matches all but `daemon-restart-running` (C7) and all 52 ACP exchanges on both daemons. `permission-allow` differed once between two runs of the original |
| Q1 | Ledger of the defects found and fixed during the port | migration/BUGS.md |  | leaf | done, `ca70e46c`. 98 defects of the port, 8 of the original, 39 of the tools, three of them false matches |
| V10 | The browser consent form in the Rust TUI. Reported by the user: it shows only text, unlike the original | felan-tui-forms, tmux scenarios | S0 | leaf | not reproduced. Four new tmux scenarios (`v10-browser-deny`, `-dismiss`, `-cancel-action`, `-scroll`) show both clients drawing the same two screens, the text and then the list of actions, on both daemons. The user's installed original is the build of main, with the same three source files. Asked on 2026-12-06, the user said the original looks different and did not say how. One difference found on the way and fixed in the Rust client: page keys now page the text (I-031, T-009 in `BUGS.md`). Open: what the user sees in the original |
| K22 | A new session is reported ready before the extensions finish their startup work. Accepted by the user as an incompatibility | core crates | the daemon units that follow S1a | core | closed without a change (ADR-041). The unit measured first: about 140 of the 185 ms were the first run of the benchmark's new `git` stub script. With the stub warm the Rust daemon creates a packaged session in 42 ms, the TypeScript daemon in 96 ms. The benchmark now warms the stub |

| X16 | The bash wait is capped at the configured value and its declaration says so; codemode follows Pi 1.8.0 | felan-ext-background-bash, felan-ext-codemode, k15 |  | leaf | done, `e025f61b`. With this change alone the Rust daemon matches 172 session recordings of the merged build, where it matched 10 before. New scenario `k15/bash-foreground-cap` |
| X17 | The Antigravity provider as a crate | felan-ext-antigravity (new) |  | leaf | done, `b7103811`. 78 cases recorded from the original against a stub `agy` replay in Rust. Not in the host yet (K26) |
| K23 | Finished children are unloaded, their summaries reused, the execution list keeps paging, a new session directory is created safely | named files of felan-daemon, felan-store |  | core | done, `8cd03bc0`. Proof by counting tests and tests with a controlled clock; the session-directory scenario and the paging case are recorded from the merged build. Found and fixed: a child's process row carried the child as root (R-099) |
| K24 | Older history keeps paging while a session runs, in the daemon and every client | felan-daemon, felan-client, felan-tui, felan-acp | K23 | core | done, `e214953b` and `f6bbc9b1`. `live-history` matches on m1 and k4. An ACP load with a concurrent append matches in all three pairs with a Rust side, and two tmux scenarios match on both daemons |
| K25 | Savings scans are shared and read archives; a child's Powerline does no shared work | felan-daemon usage, felan-cli savings, felan-ext-powerline | K23 | core | done, `8e129ae1`. Open: the packaged savings cases and the child footer scenario with the Rust build wait for K26 |
| C7 | Restart from the CLI and the TUI holds running work before it drains | felan-client, felan-cli, felan-tui | K24 | leaf | done, `5ae09a9c`. Nine cases match on both daemons. One has no reference: the original's terminal client stays on Reconnecting after an in-place restart with a held run (T-010 in `BUGS.md`) |
| P13 | The model catalog of Pi 1.8.0 and the auth version gate | felan-catalog, felan-auth |  | leaf | done, `a3771264`. 43 providers, 1,666 chat models, 75 image models, 104 classifiers. The 14 new static Radius entries are in the raw catalog and not exposed |
| P14 | The chat adapters follow Pi 1.8.0, llama.cpp included | felan-models, felan-models-responses, -google, -anthropic, -bedrock, -mistral, -pi-messages, -llama |  | leaf | done, `b304c9f1`. 1,792 recorded cases. Two faults of the port found and fixed (R-100, R-101) |
| P15 | The classifier and image adapters follow Pi 1.8.0 | felan-models-classifiers |  | leaf | done, `7276eb1b`. 398 recorded cases with 507 loopback requests |
| P16 | Compaction follows Pi 1.8.0 | felan-compaction |  | leaf | done, `85d18b71`. 161 recorded cases replay. The engine's own copy of the patterns is K28 |
| U8 | The terminal crates follow Pi 1.8.0, with coverage for ignored key releases | felan-tui-input, -editor, -markdown, -core, -screen, -widgets, -dialogs |  | leaf | done, `b3360093`. Seven behaviour changes of pi-tui with recorded cases; the screen and widget recordings did not change. The tmux catalogs run with G2 |
| K27 | The daemon's model host, OAuth callbacks and HTML export template follow Pi 1.8.0 | named files of felan-daemon, k12 | P13, P15 | core | done, `30532471`. All of k7, k12, k19 and both export cases match |
| K28 | The engine, session storage and the extension contract follow Pi 1.8.0 | felan-engine, felan-session, felan-extension | K23 | core | done, `857150aa`. Found and fixed: selecting a branch without a recorded tool set switched a tool back on (R-102) |
| K26 | Antigravity in the default host of the Rust build | Cargo.toml, felan-daemon-bin, felan-daemon setup and workers, host files | X17, K25, K27 | core | done, `e76b84bd`. With it the Rust daemon matches every session recording of the merged build: 210 cases on 14 hosts |
| X18 | Source review: the Claude Code worker hooks in worker sessions | migration/research/claude-code-worker-hooks.md | K26 | leaf | done, `9c8d02f8`. A gap older than the merge: the Rust binary attaches Antigravity's worker hooks only |
| X19 | The Claude Code worker hooks are attached to worker sessions | felan-daemon-bin, felan-daemon workers | X18 | core | done, `29d6749a`. Before, a memory dream on a Claude Code model failed in the Rust daemon with a `prompt-capture` error (R-103). Two cases with a fake SDK match on both daemons |
| S3 | The State column of the two checklists | migration/research | all port units | leaf | done, `8fd63694`. Main: 18 done, 5 already, 4 not applicable, 4 open. Pi 1.8.0: 34 done, 6 already, 27 not applicable, 4 open |
| C8 | An in-place relaunch from the Rust terminal client failed once in 13 runs against the TypeScript daemon (`ownership_lost`) | felan-client, felan-tui, felan-cli restart path | C7 | leaf | done, `c932070e`. The client read the old daemon's removed socket as lost ownership and did not start the replacement, 3 of 10 runs on the TypeScript daemon (R-104). 30 of 30 after the fix |
| D2 | The decision report after the sync | migration/docs/decision-report.html | G2 | leaf | done, `e59d9587` |
| G2 | Full verification after the sync, and the trial binary installed again | repository | all of the above, K22 | coordinating session | done on `e924dfd6`, see the state below. The new trial binary is built from `c932070e` and waits beside the installed one, because the user was working in the trial |

Held with W1: the Windows session directory protection of `db3ff284` and the runtime comparison of native Windows Bash lookup.

State on 2026-12-06 at `e924dfd6`, the last commit that changes Rust code, from one run of `tools/verify/run.sh` (`1565dc6f` has the corrections that run led to):

- Format and lint clean, with and without the `migration` feature. 754 tests pass without Node, 901 with the feature.
- Session recordings of the merged TypeScript build: 210 of 210 on each daemon, 14 hosts, on macOS. In the Linux container each daemon and the pair match 207 of 207.
- Cases with a runner of their own: 17 of 18 runs. The terminal client's relaunch on the TypeScript daemon failed once. That was a defect of the Rust client (R-104), fixed in the commit after: 18 of 18 then, with 757 tests without Node, 904 with the feature, and the command-line and ACP comparisons unchanged.
- Command line: 156 of 156 on the TypeScript daemon and 151 of 151 on the Rust daemon. ACP: 52 of 52 on both.
- tmux, Rust client against the TypeScript client, on the TypeScript daemon and on its own: 39, 68 and 94 scenarios.
- Package for this machine: built, links `libSystem` only, packed and installed offline. The binary is 91.2 MiB.
- Performance, ten trials on a quiet machine (`tools/perf-compare/sync`, `tools/client-perf/sync`): session create on the packaged host 42 ms against 93 ms, daemon start to first reply 59 ms against 640 ms, 16 concurrent streams 1.70 s against 2.75 s, peak daemon memory 215 MiB against 390 MiB. One long paced stream is slower on the Rust daemon, 473 ms against 419 ms.
- Open from the sync: the Windows rows (W1), cancellation of savings compaction at provider shutdown, a native adapter for copying from the tree view, a mid-turn cancellation of a Claude Code worker, a recorded case for a child session's Powerline, and the user's report about the browser dialog (V10b).
- Found in the original and not fixed there, all seen in fixtures only (`BUGS.md`): the terminal client stays on Reconnecting after an in-place restart with a held run (T-010), it repeats the request for a child's older history (T-011), page keys do not page the text of a generic form (T-009), and the ACP exchange `permission-allow` differed once between two runs.

## After the sync: the trial and the user's fixes (2026-12-09)

The user worked in the trial build, reported that `@` completion did not work, asked what is left before the Rust build replaces the TypeScript one for local use, and then changed the original in four places while this stage ran: Chrome discovery, the browser consent as one dialog, ten subagents at once, and Prewalk entered by the user. Those changes were not committed on main yet. They are copied into this worktree (S4, S5) so that the port can be compared with the original it copies, and the next merge of main replaces them. The subagents follow the ultracode skill: one task per unit, disjoint files, review and gate by the coordinating session.

| Key | Unit | Scope | Needs | Kind | State |
| --- | --- | --- | --- | --- | --- |
| V11 | `@` in the editor lists files | felan-tui-editor, felan-tui | | coordinating session | done, `2ffbce8f`. The client searches itself and runs no `fd` (ADR-042, I-032, R-105) |
| G3 | The home path and the host name out of the tree again, and the branch pushed | recordings, prompts, session-compare | | coordinating session | done, `b5b02a11`, pushed. Recording again for the sync had brought both back (C-045) |
| S4 | The user's fixes of the browser extension and of the generic form, copied from the main checkout | TypeScript sources | G3 | coordinating session | done, `d6ab6f46` |
| K29 | Chrome discovery by pgrep and the host's reason in the tool result | felan-daemon-bin, felan-ext-browser, one session reference | S4 | leaf | done, `39d8e9ad` (T-013) |
| V10b | A short form with actions only is one dialog | felan-client, felan-tui-forms, tmux scenarios | S4 | leaf | done, `4edf090a` (T-014). The browser consent now looks like the other dialogs in both clients |
| A5 | Audit: what of the terminal client's interactive surface no comparison exercises | migration/research/tui-untested-surface.md | | leaf, read only | done, `9096f5dc`. 213 items, 107 without an end-to-end scenario, nine suspected defects at the composition root |
| G4 | Gate, review and push of K29 and V10b | repository | K29, V10b | coordinating session | done, pushed at `3299b4d0`. See the state below |
| S5 | The user's new defaults, copied from the main checkout | TypeScript sources | G4 | coordinating session | done, `4f1e006d` |
| K30 | Ten subagents at once by default, Prewalk entry denied by default | felan-daemon, felan-ext-prewalk, references that hold the defaults | S5 | leaf | done, `223086a4`. The default also lives in a table of the daemon recorded from the TypeScript packages, which the coordinating session changed |
| V14 | The trial build says "Felan RS" in the status bar and the header | felan-tui-panels, felan-tui-view, felan-tui, felan-cli | | leaf | done, `80a76194`. The label shows in the trial target only, so that the comparisons with the original still compare equal screens (I-029) |
| V12a | `/tree` copies to the clipboard and shows label times (A5, rows 1 and 4) | felan-tui commands, a clipboard module, felan-tui-dialogs | A5 | leaf | done, `725096fb` (R-106, R-107) |
| V12b | `/tasks`, `/processes` and `/savings` keep their place (A5, rows 2, 3 and 5) | felan-tui panels, felan-tui-panels | A5 | leaf | done, `1b8cc200` (R-108) |
| V12c | The launch message in editor history, the client log, `PI_TUI_WRITE_LOG` (A5, rows 7 to 9) | felan-tui run, felan-cli, felan-tui-screen | V14 | leaf | done, `afd9424e` and `e4485e8c` (R-109 to R-111). The headless and ACP clients of the original mount no client log either |
| V13 | tmux scenarios for the most used features that none exercises (A5, "Untested but apparently wired") | one scenario file | A5 | leaf | done, `4a409cc4` and `9ab5ebf2`. Ten scenarios with 61 checkpoints; nine in the catalogs (two of them on the original host only, C-046), one held back: `v13-ask-user-overlay` catches the working indicator at another animation frame with the Rust client on its own daemon |
| G5 | Gate, review and push of the units above; trial binary | repository | all of the above | coordinating session | done, see the second state below |
| K31 | Test daemons are stopped, and a daemon whose directory is gone stops | felan-cli tests, felan-daemon | | core | done, `0fd92fa7` (T-015, C-047, I-033). The original never exits in that case either. Not tested: a daemon with a running turn when the directory disappears, and the path where cleanup fails |
| F0 | A tool that opens a copy of a production store with both daemons in a container without network and compares what they show (`migration/tools/store-copy`) | new tool, felan-daemon, felan-daemon-bin | | core | done, `0dd4ba43`, `e8fd95b2`, `94d2834a`. The cargo feature `production-target` lets the Rust daemon start a production target on Linux only. The user allowed the run on a copy of their store on 2026-12-10; its findings are the rows below |
| K32 | Reopening a closed session writes the store as the original does: open first, warm after, and closed again when the open fails. Rust makes one update, so the revision is one lower | felan-daemon | F0 | core | done, `ce162b5f` (R-113). Open: after a failed reopen the original still lists its cached preview and Rust lists none (`crates/felan-daemon/src/commands.rs`); the case `reopen-failed` keeps failing until that is ported or declared |
| K33 | The codemode tool is last in the tool catalog, as in the original. With codemode on in the packaged host Rust has it at position 8, after `ls`. Tool order reaches the provider request | felan-daemon, felan-ext-codemode | F0 | core | done, `b713bbe5` (R-114) |
| K34 | Powerline at the attach of a stored session with a long transcript: the original has the view in the snapshot, Rust sends it as the first notification after; the original has one revision more before the snapshot; a root gets the status block twice in the original and three times in Rust. ADR-041 declares no difference at session start | felan-ext-powerline, felan-daemon | F0 | core | done for the view, `07638c6d` (R-116). Not reproduced on a synthetic store and open: the third status block for a root, and one more revision of the original before the snapshot. The fix holds updates of other tasks until a restored session is bound, and it relies on the socket task taking the snapshot before a spawned task runs; unit PF3 (several threads) must keep that order |
| K35 | A page of `session.tree` stays valid while the revision advances. Rust answered `resync_required` on a later page for 2 of 150 sessions | felan-daemon | F0 | core | closed without a change. Both daemons reject a tree cursor after the revision advanced (case `tree-and-history`, `63077f52`). On the user's copy the revision advanced during paging only in Rust, because of the extra status block of K34 |
| K36 | Process output of a restored root is readable. For 2 roots Rust answered `not_found` to `processes.read` of resources that `processes.list` names | felan-daemon | F0 | core | done, `63077f52` and `07638c6d` (R-115, R-119) |
| K37 | What a daemon delivers to a session that was active when the daemon died: the original appended an execution completion notice where Rust appended a background process completion notice, for the 2 sessions that were running when the copy was taken | felan-daemon, felan-store | F0 | core | done, `a417aced`, `07638c6d` and `eb8881f0` (R-117, R-118): the two crash cases and `reopen-failed` match on both daemons |
| PF4 | Memory of a loaded session: on the user's copy Rust grew about 20 MiB per opened session (477 to 3,451 MiB over 150 sessions), the original under 3 MiB. Find out whether it is the size of a loaded session or memory that eviction does not free | felan-daemon, felan-engine | F0 | core | investigated, `cb47ad4a`, `migration/research/session-memory.md`. Nothing leaks: eviction frees the session and the allocator keeps the pages (glibc: 419 MiB resident, 87 MiB after `malloc_trim`). A loaded session costs Rust 1.5 to 3 times what it costs the original (18.8 against 6.7 MiB at 100 KiB of transcript, 282 against 125 MiB at 50 MiB). The changes it ranks are unit PF5 |
| K38 | A session whose store root is gone keeps its row. The user's `daemon-store-roots.json` names a root under `/private/tmp` that no longer exists, and one session row has its file there. The original keeps the row. The Rust daemon deleted it at start (`own_persisted_roots` in `crates/felan-store/src/store.rs`, known roots in `crates/felan-daemon/src/ownership.rs` near line 376, which need the path to exist) | felan-daemon, felan-store | F0 | core | done, `ce162b5f` (R-112) |
| PF5 | Less memory per loaded session, in the order of `migration/research/session-memory.md`: drop the projected history when the last client detaches (9.8 MiB per session of 10 MiB), share identical catalogs, then share message content between the session and the agent (high risk). Decide what the Linux build does about pages the allocator keeps after eviction | felan-daemon, felan-engine, felan-session | PF4 | core | partly done, `beca04b6` and `89133186` (PF5b): sessions share the model catalog, a session without a client drops its history pages, and opening a session allocates less. On a synthetic sweep of 200 small child sessions the peak fell from 442 to 189 MiB (the original 355). On the user's copy the daemon is still killed for memory, at session 160 where it was 141. Then the cause was found to be how many sessions are loaded at once, not the size of one: PF5c (`89880485`) measured a sweep of 400 sessions of the real size, and the bound of eight sessions without a client was shipped as `ef4c21f9` (ADR-043, I-037, R-129): peak 1,603 to 293 MiB on macOS and 2,612 to 246 MiB on Linux, the sweep 57 to 68 s down to 26 to 28 s. Open: the same on the user's copy without a pause (started on 2026-12-11), and the runs with mimalloc and jemalloc, whose patches are in `migration/research/session-memory` |
| F1a | Before a Rust daemon may open the real store: the production lock file has the original's name (`production.lock`; `crates/felan-daemon/src/ownership.rs` near line 28 uses the isolated form), so that the two daemons exclude each other; the user's Pi extensions are not loaded (I-002) and 2,382 of the user's 2,590 sessions name one; a daemon that opens the store resumes interrupted runs and calls the provider | felan-daemon | F0 | core | open, part of F1, needs the user's decisions |
| K40 | The active tools of a restored child session. A stored `profile.allowedTools` is not applied: 157 sessions restricted to five file tools have 28 active tools in the Rust daemon, with the shell, subagents and the browser. And 170 child sessions have nine active tools in Rust where the original has 28 (many have `execution.request.excludedTools` of nine entries). A safety matter | felan-daemon, felan-engine, subagent extension | F0 | core | done, `9a9ff208` (R-120, R-121, T-016). Seven cases recorded from the original. The original gives a finished subagent the tools it was denied when it is prompted again; the Rust daemon copies that, and the user was told. Confirmed on the copy on 2026-12-11: no session differs in its active tools, where 327 did |
| K34b | Still open of K34 on the user's copy: every stored session gets one store update fewer in Rust before an attachment (10 against 9 for a typical child), and a root gets a third Powerline status block (25 notifications against 16). Neither shows on a synthetic store | felan-daemon, felan-ext-powerline | K34 | core | folded into K44 |
| K41 | Legacy session files: the Rust daemon makes six more updates than the original before the snapshot (19 against 13) and sends two more notifications (18 against 16), for about 390 files | felan-daemon | F0 | core | folded into K44 |
| K42 | During the sweep the original created three child sessions that the Rust daemon did not: closed, with a parent, a title of 13 characters and no execution. Probably the memory extension's own runs. Find what starts them | felan-daemon, felan-ext-memory | F0 | core | partly done, `2a68b960` (R-124): the three are memory runs, which both daemons start for an idle root that a client attaches to; the Rust scheduler found no session at the start of the daemon and does now. Three cases recorded in `migration/session-cases/k42`, of which the Rust daemon matches one. The rest is K42b |
| K43 | Rows of finished detached processes: the Rust daemon removed 26 of 1,249 resource rows at start, the original 18, and four rows have a `notice` in Rust and none in the original | felan-daemon, felan-store | F0 | core | closed on 2026-12-11, no defect of the port (C-048). Both daemons remove the rows of finished processes and of message identifiers seven days after their last update, at start. The compared runs started hours apart (the Rust run of 2026-12-10 at night ten hours after the original's), so the later one removed more: 49 rows against 18, every one of the 31 between six and seven days old. The same explains the process lists of 258 snapshots (a list of 256 that lost four rows shows four older ones), the message identifiers of six sessions and about 100 projection rows on each side. The four rows with a `notice` are unit K45 |
| K44 | The updates of a session's start under the user's settings, measured on the copy on 2026-12-11 with the final build. Three differences, none on a synthetic store with default settings. (1) Every session, stored or legacy, root or child: the original makes one store update more before the snapshot of an attachment, and the snapshots are equal otherwise. (2) A legacy session file: the original's snapshot has the first Powerline status block and the other seven follow as notifications; the Rust daemon's snapshot has all eight. (3) A stored root: after the attachment the original sends seven status blocks, the view and eight blocks (16 notifications); the Rust daemon sends that and then the view and eight blocks again (25). Children agree: 8 or 17 notifications in both. (4) In 378 snapshots of roots and legacy files a warning notice of an extension (`ui:…:notice:…`, 215 characters, roots only) and the Powerline view stand in the other order: the original has the view first. Six roots have that notice in the Rust daemon only. The user's settings name 21 packages, a skill directory, an extension file, `enableSkillCommands`, a Powerline of three lines, a custom output style, codemode and `piExtensions` with `user`, `project` and `llamaCpp`; the shape is in the prompt | felan-daemon, felan-ext-powerline | K34 | core | done for three of the four, `9e73d9b9` (R-130, R-131, R-132): the update that was missing everywhere is the catalog that the original publishes while codemode activates. Nine cases recorded in `migration/session-cases/k44`. Not reproduced: the third round of view and statuses for a stored root (difference 3) and the six roots with the notice in the Rust daemon only. To see on the next run on the copy |
| K45 | Completions that are pending when a daemon starts, two cases from the copy. (1) A child whose execution is finished and has `completionPending: true`, with a parent that is open and idle: after the parent was attached and read, the original has `completionPending: false` and the Rust daemon still `true` (two children, one completed, one cancelled). (2) A root with a running run, its child with a running run, and two running children of that child: after the start the original has cancelled the grandchildren, delivered both completions to the child (`felan-execution-completion` entries) and the child's run is `running` at its attachment; the Rust daemon cancels the grandchildren, leaves `completionPending: true` on both, sets their runs to `idle` where the original has `interrupted`, and the child stays `interrupted` with nothing delivered. And four finished detached processes of a root keep `notice: "pending"` in the Rust daemon where the original clears it | felan-daemon, felan-store | K37 | core | done, `3ae09e15` (R-125, R-126, R-127), `cbff9238` (unit K45b, R-128) and `c67986d8` (the recorder, C-049). Five cases recorded in `migration/session-cases/k45`, all match on both daemons. Not reproduced: the four finished jobs of the copy that kept `notice: "pending"`; a root with four such jobs, one older, one without its completion file, cleared them on both daemons |
| K46 | Files that the two daemons leave different after the sweep of the copy, apart from session files and the control database. (1) `storage/sessions/<session>/savings/explore-routing/<id>.json`: the original wrote 29 such files for 14 sessions, the Rust daemon none. (2) `storage/agent/savings/v1/writers`: the original removed ten writer directories that the Rust daemon kept, and the Rust daemon removed two files of one writer that the original kept; both wrote an archive for the same three days. The two files may be the ten hours between the runs (C-048). (3) `legacy-session-summaries.json`: the original rewrote it shorter, the Rust daemon left it as it was | felan-daemon, felan-ext-subagents | F0 | leaf | reproduced and recorded, `042083ee`: three cases in `migration/session-cases/k46`, of which the Rust daemon matches none. The fixes are K46b |
| K42b | The session of a memory run is a registered child: the original opens a worker that a session starts through the registry, as a child with the parent's policy and the worker's allowed tools and no execution, and closes it through the registry, so its row stays, closed and evicted. The Rust launcher (`crates/felan-daemon/src/workers.rs`) opens an engine without a registry entry. Also: the fix of R-124 moves from the memory provider into the host reader | felan-daemon, felan-daemon-bin | K42 | core | done, `65d1eca4` (R-133). Four more cases recorded (`lifecycle.mjs`). Of the three first cases the Rust daemon matches two; the third is K42c |
| K47 | A background job's record is written to a new file and renamed, so that a kill or a concurrent read never sees it empty (T-018). The original truncates and rewrites it in place, and the port copied that | felan-ext-background-bash, felan-daemon-bin | K45 | leaf | done for the launcher and the runner, `604dd7be` (T-018). The daemon's own rewrites are K47b |
| K42c | The rest of the memory cases: with the provider unreachable the Rust daemon reports `fetch failed: error sending request` where the original reports `fetch failed: connect ECONNREFUSED 127.0.0.1:<port>` (`crates/felan-models-responses/src/http.rs` near line 298), and the journal of a memory run generates its own entry identifiers where the original's are those of the session (`crates/felan-ext-memory/src/local/run.rs` near line 196) | felan-models-responses, felan-ext-memory | K42b | leaf | done for the text and for an extra notification, `719ea2d9` (R-134, R-135): all seven cases of `migration/session-cases/k42` match on both daemons. A DNS failure and a TCP connect timeout keep the HTTP library's words. The journal's identifiers are K42d |
| PF5e | What stays after a session is evicted: on the copy the Rust daemon grows by about 0.27 MiB for each session opened after the first thousand (1,098 MiB after 1,000 sessions, 1,673 after 3,167), with the bound of eight in place | felan-daemon | PF5 | core | running on 2026-12-11, prompt `migration/prompts/PF5e.md`. It measures and proposes, and changes no crate |
| K45c | The run state a restored session is left with: on the synthetic store with the two shapes of K45, two roots stored as `running` end `idle` in the original and `interrupted` in the Rust daemon after a sweep and a stop. Perhaps the limit of eight evicts them where the original closes them in its drain | felan-daemon, felan-store | K45, PF5 | core | done, `f75047cd` (R-136). The eviction by the limit keeps `interrupted`; the end of a drain settles the rows of sessions the limit evicted less than 60 s before. Nine cases of `migration/session-cases/k45` match on both daemons |
| K47b | The daemon's own rewrites of a job's `info.json` and `completion.json` replace the file as a whole: a write that renames in the runtime's storage contract, forwarded by the daemon's process storage, used by the store of the background jobs extension | felan-runtime, felan-daemon, felan-ext-background-bash | K47 | core | done, `b857bb21` (T-018) |
| K42d | The journal of a memory run carries the identifiers and parents of its session's entries, as in the original: the worker interface gives the extension the transcript entries, and the recorder of K42 checks the relation | felan-extension, felan-daemon, felan-ext-memory | K42c | core | done, `5ddad04a` (R-138). An early version of the new fixture made both Rust builds fall back from the Codex WebSocket to HTTP where the original did not; not analysed, see K42e |
| K46b | The three cases of K46 match: a savings reporter for the explore tracker, the removal of a savings writer's emptied directory, and the cache of legacy session summaries with its warm-up at startup | felan-daemon, felan-ext-subagents | K46 | core | done, `a76ebfa6` (R-139, R-140, R-141, T-019, C-051): twelve of thirteen cases match on both daemons. The thirteenth is K46c |
| K31b | A daemon whose runtime directory is removed in more than one step never stops. Since K31 (`0fd92fa7`) an isolated daemon retires when its runtime directory is gone, which the original does not do. `ownership.rs` decides whether the directory is gone once, at the moment a pinned file first fails its check (`runtime_removed`, near line 281), and `monitor` in `lifecycle/service.rs` near line 470 reads that once. A recursive removal deletes the lock file before the directory, so a check that falls in between fences the daemon and leaves it running for good, silent. Reproduced on the build of `042083ee`: start an isolated daemon as `crates/felan-daemon-bin/tests/shutdown.rs` does, delete the files of its directory, wait 3 s, delete the directory: still running after 20 s, where a removal in one go stops it at once. Seen as one failure of `remove_fixture_and_coordinator_idle` in a gate under a load of 15, which passed four times alone. To do: after the loss keep looking for the directory to disappear, and a test that removes it in two steps | felan-daemon | K31 | core | done, `62ef9d8a` (R-137) |
| K46c | A child that is attached before its root: the original restores the root first and binds the child with the root's model catalog. The Rust daemon leaves the root evicted (`session_lifecycle.rs`, before the child takes the opening lock near line 223). Seen as a savings receipt that is not written (case `explore-receipt-child-first` of `migration/session-cases/k46`). Restoring a root loads one session more, which counts against the limit of ADR-043: find out what else of the root the original's child uses, and what the root's attach snapshot shows afterwards | felan-daemon | K46b | core | done, `1c77a880` (R-143). The guess about the copy held in part: the order of attachments changes what a client is sent (none against 16 notifications on the later attachment to the root), but it gives neither the 25 against 16 nor the notice in the Rust daemon only. Those two are to be read from the next run on the copy. A restored root is one loaded session more (a sweep of 200 children peaks at 91.0 MiB against 78.3) |
| K46d | The stored revision of a root after its child was attached first: 4100 in the original, 4099 in the Rust daemon, with the live revision equal (10). The original stores the title before it reserves the transient revisions; the Rust daemon reserves first. Case `child-first-listing` of `migration/session-cases/k46`, at `$["afterAttach"]["root"]["revision"]` | felan-daemon | K46c | core | running on 2026-12-11, prompt `migration/prompts/K46d.md` |
| K42e | A memory run over the Codex WebSocket: in an early fixture of K42d both Rust builds fell back to HTTP where the original stayed on the WebSocket. Reproduce it, and say whether it is the fixture or the transport | felan-models-responses, felan-ext-memory | K42d | leaf | done, `75e6c77a` (R-142). It was the transport: a session without a transport setting did not get Pi's default `auto`, so a worker did not continue on its socket. The upgrade headers of the two clients also differ (Node sends `connection: upgrade`, `sec-websocket-extensions` and five more headers); the recorded provider accepts both, and no real provider was tried |
| V15 | The Rust terminal client reloads the tree at once after a label is saved, meets the connection the daemon closes by design, and shows `Rejected: Daemon is not connected`. `v13-session-tree-views` fails three times in eight since `f335dd3b`; the gates ran it once each and passed by chance | felan-tui | | leaf | done, `b4eba289` (R-123, I-035) |

Left out on the user's word of 2026-12-09: `/fusion-models` (A5, row 6) with everything else of fusion, Windows until the local replacement on macOS is ready, and JavaScript Pi extensions.

State on 2026-12-09 at `9096f5dc`, from one run of `tools/verify/run.sh` on the tree with K29 and V10b (stages build, static, tools, session, extra, cli, acp, tmux), and the `linux` stage after the commits, because it needs committed references:

- Format and lint clean, with and without the `migration` feature. 760 tests pass without Node, 907 with the feature.
- Tool tests pass, 38 in the session comparison. Ten tracked files name the home directory, the known ones, and none the host name.
- Session recordings: 210 of 210 on the Rust daemon and 210 of 210 on the TypeScript daemon.
- Cases with a runner of their own: 18 of 18 runs.
- Command line: 156 of 156 on the TypeScript daemon, 151 of 151 on the Rust daemon. ACP: 52 of 52 on each.
- tmux: 39, 68 and 94 scenarios pass with the Rust client on the TypeScript daemon, and again with the Rust client on its own daemon.
- Linux container: exit 0, every host pair agrees.
- Not run: the performance comparison and the package stage. Neither unit changes a measured path or the package.

State on 2026-12-09 at `8a63903e`, from one run of `tools/verify/run.sh` on a clean worktree (stages build, static, tools, session, extra, cli, acp, tmux, linux), with K30, V14, V12a, V12b, V12c and V13:

- Format and lint clean, with and without the `migration` feature. 766 tests pass without Node, 913 with the feature.
- Tool tests pass. Ten tracked files name the home directory, the known ones, and none the host name.
- Session recordings: 210 of 210 on the Rust daemon. 209 of 210 on the TypeScript daemon: `google-generative-ai` of host k7 differed once in the order of two frames, against the original's own recording, and matched in four runs after. It had matched in both gates earlier that day.
- Cases with a runner of their own: 20 of 20 runs, with the two new runs of the launch message and the client log.
- Command line: 156 of 156 and 151 of 151. ACP: 52 of 52 on each daemon.
- tmux: 51 of 51 on the original host with the Rust client on the TypeScript daemon and on its own. 79 of 81 on the K4 host and 106 of 108 on the packaged host, on both: the two failing ones were `v13-session-tree-views` and `v13-mouse-input`, which hold on the original host only (C-046) and were moved after the run.
- Linux container: exit 0, every host pair agrees.

After that run two commits followed, `9ab5ebf2` (the two scenarios) and `e4485e8c` (the write log's file name). Checked for them: format, lint, 36 tests in the three crates, the 13 tests of the tmux tool, and the original host's catalog with the Rust client on the TypeScript daemon, 51 of 51. The same catalog with the Rust client on its own daemon was started that evening and was no result: the laptop's lid was closed four minutes into it (`Clamshell Sleep` at 18:50:14 in `pmset -g log`), and the machine slept through the night. Run again on 2026-12-10 with the machine awake: 51 of 51, and host k7 on the TypeScript daemon 17 of 17.

Found on the way and open (unit K31): the trial tests of `crates/felan-cli/tests/trial.rs` leave the daemons they start running, and a Rust daemon whose directory has been removed neither exits nor stops on SIGTERM. Fifty-seven of them, up to four days old, were killed on 2026-12-09.

The store check on a copy of the user's store, 2026-12-10 (unit F0, `migration/tools/store-copy`). The copy has 2,590 session rows, 35,000 message rows and 3,167 sessions that a daemon lists, with the legacy session files.

- The original read all 3,167 sessions: 3,020 fully, 52 partly, 95 rejected, with a peak of 3,276 MiB of resident memory, in five hours on a machine that other work shared.
- The Rust daemon of that day's first build was killed for memory (SIGKILL, 3.4 GiB available in the container) at session 141, in three runs, also with glibc told to return freed pages. With the driver waiting one second after each session it read all 3,167 with the same three counts as the original and a peak of 2,072 MiB. That run used the build with K32 to K38 and without PF5.
- Of 38,943 views 26,664 match and 12,279 differ. Most of those differ in a revision number and nowhere else: the Rust daemon makes one store update fewer before an attachment on real sessions, which no synthetic store reproduced. Analysed since: the `source` of the command `llama` in 897 sessions (I-034, declared); the `active` flag of tools in 327 child sessions (unit K40, a safety matter); presentation items of the snapshot in 386 to 555 sessions, which come from the pacing of the Rust run and are no finding. Open: the process list of the snapshot (254 sessions) and the titles of 31 tree entries. 266 sessions differ in an identifier generated when a legacy session file is imported, which is expected.
- Control database: 321,054 rows match, 2,799 differ. Both daemons register the legacy session files a client attaches to, about 550 rows. The original has three session rows more (K42) and eight resource rows more (K43); the rest is the order of rows after those, generated identifiers and timestamps. Files: the Rust daemon's result has 20 more, 69 fewer and 289 changed, not analysed yet.
- Timing on a quiet machine, first 150 sessions: start and first session 57.2 s against 5.7 s, median per session 424 ms against 377 ms.
- After PF5 and PF5b (`89133186`) the Rust daemon without pacing was killed again, at session 160 where it had been 141: 544 MiB after the first session, 1,397 after 50, 2,345 after 100, 3,061 after 140, about 18 MiB per session. The sweep of 200 synthetic child sessions that PF5 brought from 442 to 189 MiB does not stand for the user's sessions, whose transcripts average 1.2 MiB. PF4 measured 22.6 MiB resident and 8.4 MiB live for a transcript of 1 MiB, so about two thirds of the growth are pages the allocator keeps, and glibc's settings by environment did not return them. What is left to try is a `malloc_trim` after a session is opened or evicted, or another allocator, which is the user's decision (ADR-018), and a synthetic sweep with transcripts of the real size.
- The paced Rust run of 2026-12-10 at night, with the build of `9a9ff208`: all 3,167 sessions, 3,019 read, 53 partly, 95 rejected, peak 2,164 MiB, 3,074 s of reading against 3,997 s for the build of the morning. No session differs in its active tools. Without revisions, the `llama` source and clocks: settings, model, tasks, interactions, detach and the listing agree for every session; 1,065 of 3,167 attach snapshots, 273 history views and 291 tree views differ. Sorted: 546 legacy snapshots hold eight Powerline blocks where the original's hold one (K44); 258 snapshots differ in the process list and six sessions in message identifiers because the runs started ten hours apart (K43, C-048); 266 sessions differ in the branch identifier that is generated when a closed or legacy session is imported; about 377 snapshots have a notice and the Powerline view in the other order (not analysed); the titles of 33 `read` results in the tree differ by design (I-036, T-017); one child answers `resync_required` on history in the Rust run and not in the original's, a race of the driver with a turn that both daemons start for a background job that is gone; four executions and four process rows are unit K45.
- The Rust daemon without a pause, 2026-12-11, build of `89880485` with the bound of eight sessions: all 3,167 sessions, 3,021 read, 51 partly, 95 rejected, no error, in 55 minutes. Resident memory after 1, 100, 1,000 and 3,167 sessions: 803, 993, 1,098 and 1,673 MiB, peak 1,681. The original at the same points: 1,338, 1,573, 1,951 and 2,803, peak 3,276. The times of the two runs are not comparable: the original's five hours were on a machine that four units shared.
- The synthetic store of the check gained two shapes from unit K45 (a finished child whose receipt is owed, a finished job whose notice is owed). With them the two daemons ended two sessions differently: run `idle` in the original, `interrupted` in the Rust daemon. That was R-136, fixed in `f75047cd`, and the shapes are committed with it. The synthetic check has not been run again since.
- For the next run on the copy: start the two daemons back to back, so that the seven days of retention fall on the same rows, and record each start time in `run.json` (open, C-048).
- Not run on the copy: the three later runs (`ts-after-ts`, `ts-after-rust`, `rust-after-ts`).

The kept Docker volumes hold the copied store: `felan-store-copy-3028ef0b…-pristine` (the unpacked copy), `felan-store-copy-2c0ed92c…-ts-1` (the original's run) and the volumes of the paced Rust run. The prefixes are in `/tmp/ra-out/f0/` (`pristine-prefix`, `full-prefix`) until a reboot; `docker volume ls | grep felan-store-copy` finds them after it.

## State after M7 (2026-12-04)

Measured by the coordinating session on `a2be8234`, each command run alone at a load average of 2 to 5, with one `felan` binary and one `felan-daemon` built from that commit. Both link system libraries only. The workspace has 64 crates and about 247,000 lines in `src`.

- Format and lint are clean on the workspace. 797 tests pass, none fails, 3 are ignored.
- Session recordings: the Rust daemon matches 168 of 168 on nine hosts, and so does the TypeScript daemon. The three live process tests of the comparison pass on both.
- Command-line comparison with the Rust client: 156 of 156 on the TypeScript daemon, 151 of 151 on the Rust daemon with six skipped by design.
- ACP comparison with the `felan` binary: 52 of 52 on each daemon.
- tmux comparison with the Rust client, each catalog once in full without a rerun: 31, 51 and 77 on the TypeScript daemon. The same three with `FELAN_TUI_RUST_DAEMON=self`, where the client starts the daemon from its own executable with `--internal-daemon` as an installed build does: 31, 51 and 77. No test and no comparison had run that launch path before.
- The package for this machine (`packaging`, target `aarch64-apple-darwin`, default release profile) builds from the commit, links system libraries only, installs offline and matches the three recorded cases. Its archive is 33.5 MB.
- Linux container (`tools/linux-check/run.sh all`): the two daemons agree on 168 of 168 scenarios and each matches 166 of the macOS recordings (the other two hold a token count that depends on the length of the temporary path). The amd64 build starts and refuses the production target. 797 tests pass and one fails. That test completes a scripted login, and it passed on macOS only because the daemon's catalog refresh reached the public catalog host. Its harness is offline since `ed5b2345`, and with internet blocked the test passes on macOS.
- Performance of the daemons (`tools/perf-compare/m7`, quiet machine): the Rust daemon is better on 67 of 76 time, CPU and memory metrics, within 3 percent on 3 and worse on 6. Five of the six are the wall time of a single paced stream, which the README there explains, and one is `sessions.list` at 0.264 against 0.247 ms. On the packaged host: start to hello 56 against 617 ms, attach with a 300-turn history 57 against 96 ms, 16 concurrent streams 1.54 against 2.90 s, 20,000 deltas without pauses 192 against 437 ms, daemon CPU for the paced long reply 0.225 against 0.52 s, peak memory 214 against 392 MiB.
- Performance of the clients (`tools/client-perf/m7`): 440 of 440 workloads complete and all 200 measured Rust outcomes match. The Rust client on the Rust daemon against the TypeScript client on the TypeScript daemon: ready after a cold start in 156 against 999 ms, a 300-turn history open in 184 against 1,134 ms, 76 against 346 MiB for client and daemon together, no measurable CPU while idle against 0.135 s in 30 s.
- Faults of the tools that the gate found, all fixed: the client benchmark blocked the daemon it waited for (`9114f26f`), a live process test passed only on the slower daemon, and the session comparison left a tool command running after an interrupted run (`eecf5357`).
- Not part of this gate: remote pairing against a real platform, any real provider account, a real Chrome, Windows, and the cloud host.
- Found after the gate, by reading `packaging/install-assets.md` against `INCOMPATIBILITIES.md`: three features of the original that the Rust build lacks and that no comparison covers, because none appears in a default scripted session. Mermaid diagrams in the TUI (on by default in the original), the `codemode` tool and the llama.cpp provider (both off until set). Units V4, K15 and P10, and I-005.

## State after M5 (2026-12-04)

Measured by the coordinating session with one `felan` binary and one daemon built from `a13f0dc9`, each command run alone, at a load average of 4 to 8. Both binaries link system libraries only.

- Command-line comparison with the Rust client: 156 of 156 on the TypeScript daemon. On the Rust daemon 151 of 152. The other, `tui-extension-local`, starts a session with a JavaScript extension, which a native daemon does not load (I-002): the TypeScript client fails it against the Rust daemon in the same way, and the tool now prints it as skipped for that pair. Five more cases are skipped for the pair by design.
- ACP comparison with the `felan` binary: 52 of 52 on each daemon (ADR-036).
- tmux comparison with the Rust client (`--clients ts,rust`), each catalog once in full without a rerun: 31 of 31, 51 of 51 and 77 of 77 on the TypeScript daemon, and the same on the Rust daemon. 318 scenario runs.
- The Rust daemon matches 165 session recordings on nine hosts (measured at `bf714268`, the last change of the daemon).
- One failure on the way was the comparison's own: its readiness check opened a new control store before the daemon had switched it to WAL (`6c203815`).
- Not equal by measurement, although the screens are: the Rust client used 19 percent of a core when idle and drew six times the bytes during a fast stream (`tools/client-perf/first-run`, unit PF4).
- Not part of this gate: remote pairing against a real platform, a restart by re-execution outside the comparison's fixture, and anything on Linux or Windows.

## State after M3 (2026-12-04)

Measured by the coordinating session on a release build of the commit that fixes the Prewalk context hook.

- The old tmux catalogs `scripts/tui-parity/scenarios/A.mjs` to `D.mjs` hold 41 scenarios. `migration/tools/tui-compare/README.md` maps each to the checkpoints that cover it. 26 scripted scenarios in `scenarios/m3.mjs` were added for the packaged host, which now runs 77.
- The new scenarios found three gaps in the Rust daemon, all fixed: `/savings` was listed but rejected; a workspace skill under `.agents/skills` was not discovered; `command.invoke` did not run skill commands, locally or through the platform. Eleven session scenarios cover them, including the savings report as text for a client that cannot show documents.
- Not compared: the trust prompt for project Pi extensions. The Rust daemon never loads JavaScript extensions (I-002).
- The live check for M4 found a fourth defect that no scripted scenario showed. The TypeScript Prewalk hook returns deep copies of the conversation on every request. Pi's extension runner sees new message objects and replays the system prompt sections and tool declarations into one leading system message. The Rust hook returned the handles it was given, so the Rust runner skipped the replay. A model that accepts system messages mid-conversation (the built-in Codex models) then got the hidden memory message first and the system prompt after it as "Updated system prompt section" notices. The scripted completions model merges system messages itself, which hid it. The hook now returns new messages. `codex-startup-memory` on the k8 host records the request.
- Verification, each command run alone: format on every crate and workspace lint are clean. 149 tests pass on felan-daemon, felan-daemon-bin, felan-engine, felan-remote, felan-store, felan-ext-prewalk and felan-extension. The Rust daemon matches 142 of 142 session recordings on eight hosts (34, 43, 2, 10, 4, 34, 8, 7). tmux: 31 of 31 on the three-extension host, 51 of 51 on the k4 host, and 77 of 77 in each of three consecutive full runs on the packaged host.

## State after M4 (2026-12-04)

Live checks with `tools/tui-compare/live.mjs` on the packaged host, each daemon in the sandbox with a copy of the stored credential. Prompts are one line.

- `openai-codex`, model `gpt-6-luna`: a one-word reply and a `read` tool call succeed on both daemons. `host.subscriptions` returns the same structure on both. In one pair of runs both daemons reported the same token counts for both requests (8,255 and 234 input tokens).
- Request bodies were compared without a provider: a loopback recorder stands in for the built-in provider with a synthetic token. Both daemons send byte-identical first and follow-up requests apart from generated identifiers.
- Open observation: on the tool call check the follow-up request of the Rust daemon was served from the provider's prompt cache in 4 of 6 runs, and the TypeScript daemon's in 4 of 4. The two misses were the first two runs of the build. The recorded requests are identical, including the WebSocket continuation on the k8 host, so the misses are not attributed.
- `xai`: the stored login is expired. Not run.
- `discretestack`, model `discretestack-compact`: the first run failed on Rust. The TypeScript daemon replied and the Rust daemon refused `sessions.create` with "No model is available". The TypeScript host registers DiscreteStack as a native provider in the host model runtime, and the Rust host knew it only through the session extension. The binary now passes the extension's provider and its credential reader to the host model runtime through an adapter-neutral type, so the daemon crate still has no dependency on the extension. After the fix a one-word reply and a `read` tool call succeed on both daemons, and both follow-up requests were served from the provider's cache (8,704 tokens each).
- `host.status` now lists what setup still needs, as TypeScript does: a model provider when none is available, and the remote connector when it has stopped. It always returned an empty list before.
- Three network-free scenarios on the packaged host cover this with a synthetic key and no prompt: DiscreteStack as the only credential, the built-in switched off, and the setup need in `host.status`. The fixture refuses any step that could reach a model.
- Verification on the final build, each command run alone: format on every crate and workspace lint are clean. 158 tests pass on eight crates. The Rust daemon matches 147 of 147 session recordings on eight hosts (34, 43, 2, 10, 4, 36, 11, 7). tmux: 31 of 31, 51 of 51, and 77 of 77 in each of three consecutive full runs on the packaged host.
- Not covered by a live run: Anthropic, OpenAI API keys and the Claude Code provider (no stored credential), and `xai`.

## State after K9 (2026-12-04)

Measured by the coordinating session on a release build of the commit that wires the connector.

- The Rust daemon implements `session.remote`, `remote.status` and `remote.configure` with `felan-remote` and advertises the same 53 operations as the TypeScript daemon, in its order. The `advertised-operations` declared difference is removed.
- An eighth session host, `k9`, runs the three-extension host against a loopback platform (`migration/tools/session-compare/platform-fixture.mjs`, HTTP and the Phoenix WebSocket on a fixed port). Five scenarios: configure, pair, publish a shared session, accept a prompt claimed through the platform, and replay the outbox after a crash. Both daemons match all five. The HTTP requests, WebSocket frames, `remote_outbox` and `remote_records` rows are compared.
- The connector runs on its own thread with a second connection to the control database (`felan-store`, ownership-checked). It observes the frames a session publishes.
- `occurredAt` joined the named clocks the comparison replaces. A backfilled message carries its own timestamp instead of the publication clock, and a test in `felan-remote` checks that.
- One new declared difference, `publication-batches` (ADR-030, I-021): TypeScript and Rust cut a session's changes into publish requests at different points.
- Shutdown: the daemon stops the connector after it disposes the sessions, because the connector records their eviction for the next start. It does not wait for a connector that was never used. Waiting lengthened every shutdown and let three session frames reach a client after the `host.stop` reply on the three-extension host, where the TypeScript recording has none (I-022).
- Session comparison: the Rust daemon matches every recording, 31, 40, 2, 10, 4, 33, 5 and 5 on the eight hosts, 130 in total. Format and workspace lint are clean. 132 tests pass on felan-daemon, felan-daemon-bin, felan-engine, felan-remote and felan-store.
- Not done: a skill command invoked through the platform. The TypeScript daemon lets a remote `command.invoke` run skills only. The Rust daemon rejects every remote command, because it does not run skill commands locally either. That gap is tracked with M3.

## State after K8e (2026-12-04)

Measured by the coordinating session on a release build of the commit that fixes `attach`.

The packaged-host tmux catalog failed a different scenario on each full run. There were three causes. One was a defect in the Rust daemon and two were races in the comparison.

- **A client that attached could miss an event (Rust daemon, fixed).** `attach` took the session snapshot, awaited a flush of the queued frames, and only then added the client to the session's attachments. A frame published while the flush awaited went to the earlier attachments only, so the new client had a snapshot from before it and never received it. The TypeScript daemon takes the snapshot and subscribes in one synchronous call. The Rust handler now takes the snapshot, sends the queued frames to the earlier attachments and inserts the new one with no await in between (`server.rs`, `Entry::publish_queued`). The daemon runs on a current-thread runtime, so no publish can interleave.
  - Evidence: in `session-fork` the Rust footer showed `savings …` from the fork until the next prompt 3.5 s later, in 3 of 24 full or grouped runs and in none of 12 runs of the scenario alone. A build with timing output in the powerline worker showed the worker publishing the loaded value 24 ms after the forked session started, and the publish returning without error, in the failing run exactly as in a passing one. The client attaches to the forked session in those same milliseconds.
  - No test reproduces the lost frame on demand. It needs a publish inside a window of a few milliseconds. The `session-fork` scenario is the check, and it now fails with a timed-out wait when the footer stays in its loading state.
- **The driver sent input before the client had attached (comparison, fixed).** Readiness meant a session row in the control store and a screen that had not changed for 450 ms. The daemon stores the row before the client attaches. Under load the TypeScript side was still unattached when the driver typed. `slash-list` then listed only the client's built-in commands, which made the name column 7 characters narrower (`progressive-context` is the widest extension command). `daemon-status` showed `1 active tasks · 0 attachments` on TypeScript against `0 active tasks · 1 attachments` on Rust. The `tasks` failure, where neither side showed the reply in 20 s, fits a prompt typed before attach, but its artifacts were not kept and this is not confirmed. The driver now asks the daemon through the client's own `daemon status --json` and waits for an attachment, and for a first client also for no active work.
- **A checkpoint taken while a tool call is pending shows the footer of the last background refresh (comparison, fixed).** `restart-question` failed the same way `ask-user` did in K8d: `ctx 15` on TypeScript, `ctx 11k` on Rust. Both scenarios now start the reply that makes the call after 500 ms.

Two changes make the next mismatch easier to read. A `settle` or `idle` wait no longer returns while the footer shows `savings …`. The timelines showed that indicator for about 465 ms on the TypeScript side in `restart-question` in three runs, longer than the 450 ms window. Each scenario directory now holds a per-side timeline of the screen changes the driver saw.

Verification, each command run alone:

- Format and workspace lint are clean. 103 tests pass on felan-daemon and felan-daemon-bin.
- The Rust daemon matches all 125 session recordings on the seven hosts.
- tmux: 31 of 31 on the three-extension host, 51 of 51 on the k4 host, and 51 of 51 in each of five consecutive full runs on the packaged host. Ten more runs of the nine scenarios from `resume` to `session-fork` passed 90 of 90.
- Still open in the core: the remote connector (K9).

## State after K8d (2026-12-03)

Measured by the coordinating session on a release build of the commit that adds the packaged host.

- The binary's compiled-in host configuration is `apps/felan/src/host.json` itself (`include_str!`): 15 services, 26 extensions, the policy block. A unit test checks that the registered extensions are the listed ones in the same order.
- A seventh session host, `packaged`, runs that file unmodified. Both daemons match its five recordings: tools, slash commands, config and host status; a prompt with a tool call with byte-identical provider requests (powerline switched off by a user setting, see I-015); a user host file with a missing service, with a wrong service major, and with an extension disabled through `builtinExtensions`.
- Session comparison: both daemons match every recording (31, 40, 2, 10, 4, 33 and 5 on the seven hosts), 125 in total. Format and workspace lint are clean and 103 tests pass on felan-daemon and felan-daemon-bin.
- The Rust daemon advertises every operation the TypeScript daemon does, in its order, except `session.remote`, `remote.status` and `remote.configure`. The declared difference removes only those three names now.
- An unknown extension in a user host file stops both daemons at startup with different messages (I-020). No scenario compares the text.
- tmux comparison: 31 of 31 on the three-extension host and 51 of 51 on the k4 host. On the packaged host three full runs passed 49, 50 and 50 of 51, each with different failures: `slash-list` and `tasks`, then `session-fork`, and before that `ask-user`. Each passes when run alone.
  - `ask-user` is fixed. Its checkpoint is taken while the tool call is pending, and the footer showed whichever state the last background refresh had left. The scripted reply arrived within a few milliseconds, before that refresh on one daemon and after it on the other. The reply now starts after 100 ms, and both daemons show the same footer on all three hosts.
  - `session-fork`: after the fork the Rust footer still showed `savings …` at the checkpoint, which is taken once the screen has not changed for 450 ms. TypeScript showed the loaded value.
  - `slash-list`: the command list was 7 columns narrower on TypeScript, so one side listed a longer command name than the other when the list opened right after startup.
  - `tasks`: neither side showed the scripted reply within 20 s.
  K8e found the causes, see the next section.
- Still open in the core: the packaged-host tmux catalog (K8e), the remote connector (K9).

## State after K8c2 (2026-12-03)

Measured by the coordinating session on a release build of the commit that adds the memory run scenarios.

- Memory is complete in the binary. New scenarios: a dreaming run that publishes a summary and a page (`memory-dream`), the same run cancelled when the daemon stops (`memory-stop`), writer locks kept across a crash and restart (`memory-restart-lock`), and `/memory open` with a stub opener that succeeds (`memory-open`) or fails (`memory-open-failed`). The retained run manifest, the worker's journal and the canonical wiki are compared.
- Session comparison: both daemons match every recording (31, 40, 2, 10, 4 and 33 on the six hosts), 120 in total, and TypeScript reproduced the k8 host a second time. tmux comparison: 31 of 31 and 51 of 51. Format and workspace lint are clean and 203 tests pass on felan-daemon, felan-daemon-bin, felan-ext-memory and felan-runtime.
- Defects fixed in Rust, each found by a scenario or a test:
  - The worker journal used a UUIDv4 session identifier and lacked the model-change, thinking-level-change and system-message entries.
  - A drain did not interrupt host workers, so `host.stop` waited for a dreaming run that could not finish. `HostWork::interrupt` ports `HostWorkers.interrupt`, and an interrupted worker reports the abort the way the original does, which the coordinator records as cancelled.
  - `/memory open` requested its host form before the reply to the command was written. The original resolves the project with file I/O first.
  - Two tasks taking a released memory lock over at once could leave a fresh lock directory without an owner. Memory processing then paused. The TypeScript lock has the same race. Tasks of one process now take turns on a lock directory.
  - A lock heartbeat in the millisecond its directory was created compromised its own lock, because macOS moves a directory's birth time back when the modification time is set before it. Only a paused test clock reaches that.
  - A state or control read that overlapped an atomic replacement of the file reported it as malformed.
  - The scheduler copied the set of blocked checkpoints before a store read and used it after. It now reads the set when the store has the state, as the original does.
- felan-ext-memory's test files are stable: the processing file failed 1 or 2 of 10 runs before these fixes and passed 60 of 60 after, and the whole crate passed 6 of 6.
- Comparison rules added, all for values that differ between two TypeScript runs: the file name, start and finish times of a retained memory run, the worker's staging directory in its system prompt, and the order of a run's idle frame and its last flush on a host with memory (ADR-029). `session-cases/README.md` describes each.
- Still open in the core: the default host configuration (K8d), the remote connector (K9).

## State after K8c (2026-12-03)

Measured by the coordinating session on a release build of the commit that adds the memory scenarios.

- The daemon registers 26 extensions. New: memory, with a worker factory in `felan-daemon-bin/src/memory.rs`, host workers and maintenance in `felan-daemon/src/workers.rs`, and the `felan.memory.scheduler` service.
- Session comparison: both daemons match every recording (31, 40, 2, 10, 4 and 28 on the six hosts), 115 in total. tmux comparison: 31 of 31 and 51 of 51. Format and workspace lint are clean and 188 tests pass on felan-daemon, felan-daemon-bin and felan-ext-memory.
- Memory scenarios: the canonical wiki projected into a new session's context with the Markdown files compared byte for byte, a memory note recorded as a pending checkpoint, the status shown by `/memory`, and a tmux scenario with the history view and the summary in a new session. TypeScript shows status in bare `/memory`; `/memory status` prints usage.
- One comparison rule was added. The hidden memory context message names the session's own storage path, which contains a session identifier allocated at run time. The comparison replaces that identifier in the message and in the exact copy of the message in the provider request. It is the first rule that touches the provider request, and its unit test shows that a change to the system prompt, to the message text or to a path of another session still counts.
- With memory registered, seventeen existing k8 scenarios needed their last scripted reply split by 100 ms to keep their frame order outside the daemon's 25 ms projection interval. All 25 were recorded again.
- Found by the coordinating session's full pass and fixed: `coordinator_retries_external_writer_lease_like_typescript` in felan-ext-memory failed 5 of 12 runs of its test file. The coordinator publishes the state file first and the outcome second, and the test waited only for the first. It now waits for both, and passed 25 runs.
- Not done, moved to K8c2: a dreaming run compared end to end, its cancellation by daemon stop, locks across a restart, and `/memory open`. In a dreaming run both daemons publish the scripted summary, but the Rust worker's retained journal lacks the model-change, thinking-level-change and system-message entries and uses a UUIDv4 session identifier where TypeScript uses UUIDv7. The Rust extension does not open the memory directory after the host form is confirmed.
- Still open in the core: the rest of memory (K8c2), the default host configuration (K8d), the remote connector (K9).

## State after K8b4 (2026-12-03)

Measured by the coordinating session on a release build of the commit that adds the always-allow scenario.

- Existing-browser authorization is ported in `felan-daemon-bin/src/browser_authorization/`: Chrome discovery, the one-use loopback connection lease, the consent, setup and ready forms for the session owner, and saving the always-allow policy through the new session config writer in `felan-daemon`.
- Session comparison: both daemons match every recording (31, 40, 2, 10, 4 and 25 on the six hosts), 112 in total. tmux comparison: 31 of 31 and 50 of 50. Format and workspace lint are clean and 108 tests pass on felan-daemon, felan-daemon-bin and felan-engine. The 25 browser tests passed ten runs in a row.
- Nothing ran against a real Chrome or a real `agent-browser`. Discovery tests inject command output and use temporary directories, and lease tests connect to a loopback listener the test holds. With `FELAN_DAEMON_FIXTURE_HOST_IO=1` both daemons report that this host cannot verify Chrome, the TypeScript one through a stand-in that stops the daemon if it cannot be applied (ADR-027).
- That stand-in made two "allow" scenarios safe to record. `browser-authorize-always` answers "Always allow", reads the saved policy back, and shows that a session created afterwards skips the consent form. On TypeScript a second request in the same session asks again, because the extension reads its policy when the session is created. Rust does the same.
- Found in review and fixed: an invalid connection to the lease could hide a valid client that had connected before it, so the lease waited until it was cancelled. A test reproduces it.
- Found by the always-allow scenario and fixed: the Rust daemon published the "Checking Chrome" status before the reply to the consent answer. The original saves the policy after file I/O, so the reply is written first. The config writer now lets the reply go first.
- The scripted provider has a `startDelay` option. A reply that starts inside the daemon's 25 ms projection interval records an order no real provider produces. The first request of a daemon is slow enough by itself, and a session created later is not.
- The known intermittent in `execution-child-tool` and `execution-steer` is closed by ADR-028: the comparison accepts the two racing writes in either order.
- Still open in the core: memory (K8c), the default host configuration (K8d), the remote connector (K9).

## State after K8b3 (2026-12-03)

Measured by the coordinating session on a release build of the commit that adds the insights scenarios.

- The daemon registers 25 extensions. New: insights. It needed no new host service.
- Session comparison: the Rust daemon matches every recording (31, 40, 2, 10, 4 and 23 on the six hosts). TypeScript reproduces every recording except one run of `execution-child-tool`, the known intermittent described under "State after K8a". It passed three times alone afterwards. That is the second occurrence in about fifteen full runs, and the first on the TypeScript daemon. tmux comparison: 31 of 31 and 50 of 50. Format and workspace lint are clean and 92 tests pass on felan-daemon, felan-daemon-bin and felan-ext-insights.
- Insights scenarios: a report saved as HTML and Markdown from two sessions, the report opened after a host form is confirmed (a stub opener checks the path it is given), and the notice shown when no client can present that form. The tmux scenario resumes a session dated 2022 and switches the dashboard to all time.
- Found by the new scenarios and fixed: for a range without sessions the Rust dashboard printed `Messages: -0` and `Tokens: -0`. `Iterator::sum` of no floats is negative zero. The totals now add from positive zero as the original does.
- Two comparison rules were added, both for values that differ between two TypeScript runs: the random element identifier in a `ui.action` request, and the generation time with the range bounds computed from it in an insights dashboard. `session-cases/README.md` describes both. Session times, totals, rows and the notice are compared, because the scenarios seed a transcript with fixed dates.
- Build directories: with `CARGO_INCREMENTAL=0` and `CARGO_PROFILE_DEV_DEBUG=0` the coordinating session's target directory is 4 GB after a full pass. Without them it had grown to 63 GB, and the directories of finished tasks held another 85 GB. `migration/AGENTS.md` now sets both variables and tells a task to delete its directory when done.
- Still open in the core: the rest of browser authorization (K8b4), memory (K8c), the default host configuration (K8d), the remote connector (K9).

## State after K8b2 (2026-12-03)

Measured by the coordinating session on a release build of the commit that adds the denied-authorization scenario.

- The daemon registers 24 extensions. New: MCP, with the loopback OAuth callback service and secret storage in the host binary.
- Session comparison: TypeScript reproduces every recording (31, 40, 2, 10, 4 and 20 on the six hosts) and the Rust daemon matches all of them. tmux comparison: 31 of 31 and 49 of 49. Format and workspace lint are clean and 118 tests pass on felan-extension, felan-daemon, felan-daemon-bin and felan-ext-mcp.
- MCP scenarios: tools listed and called, a server that cannot initialize, authorization with no eligible console, authorization through the host form to a stored token that the next request reuses, and a denial at the authorization server. The host form scenario is the first that routes a host-audience form to a client end to end.
- Every comparison run sets `FELAN_DAEMON_FIXTURE_HOST_IO=1`: secrets stay in memory and no application is opened, in both daemons (ADR-027, proposed). The keychain code is not run by any test.
- Found in review, not by a comparison, and fixed: a denial in the OAuth callback was reported as a failed request, because the callback contract lost the authorization server's error code. The callback contract now carries it.
- Still open in the core: insights (K8b3), the rest of browser authorization (K8b4), memory (K8c), the default host configuration (K8d), the remote connector (K9).

## State after K8b (2026-12-03)

Measured by the coordinating session on a release build of commit `cef70ca4`.

- Session comparison on the Rust daemon: 31, 40, 2, 10, 4 and 15 scenarios on the six hosts, all matching. tmux comparison: 31 of 31 and 48 of 48. Format and workspace lint are clean and 83 tests pass on felan-extension, felan-daemon and felan-daemon-bin.
- The daemon routes owner and host forms. An owner form is a session interaction with `authority: "owner"`: every client on the session receives it and any of them may answer. A host form goes to local connections that can present it. No extension in the k8 host sends a host form yet, so host routing and expiry are checked by a Rust test against a recording of the TypeScript broker. MCP (K8b2) is the first real sender.
- The browser authorization service asks for consent. Three scenarios cover deny, the only client detaching, and a second client answering after the first detached. An approval reports unavailable until K8b4.
- The first version of this task tied an owner form to the attachment that asked, because the task description said so. The TypeScript broker does not. `migration/AGENTS.md` now says the code decides when a description disagrees with it.
- Still open in the core: MCP (K8b2), insights (K8b3), the rest of browser authorization (K8b4), memory (K8c), the default host configuration (K8d), the remote connector (K9).

## State after K8a (2026-12-03)

Measured by the coordinating session on a release build of commit `a7732ea2`.

- The daemon registers 23 extensions. New in K8a: rtk-optimizer, web-access, codebase-memory and browser.
- Session comparison on the Rust daemon: 31 of 31 with three extensions, 40 of 40 with sixteen, 2 of 2 session-title scenarios, 10 of 10 provider scenarios, 4 of 4 setup and Claude Code scenarios, 12 of 12 on the new k8 host with twenty extensions. tmux comparison: 31 of 31 with three extensions and 48 of 48 with twenty-two.
- Format and workspace lint are clean and 230 tests pass across the core crates, felan-runtime and the five extension crates K8a touched.
- The daemon lists a session's stdio child as a foreground process, as the TypeScript daemon does. A Rust-only helper opts out with `StdioProcessOptions.unlisted`.
- The engine publishes tool updates and results after hooks change them.
- The binary passes every extension's config definition to the local provider. The schemas of the four new extensions equal TypeScript's (scenario `config-definitions`).
- Browser authorization stops at consent. Consent and setup forms, Chrome discovery, the connection lease and policy persistence are K8b4.
- Known intermittent, older than K8a: in one of eight full runs of the k4 host, `execution-child-tool` and `execution-steer` differed in `control-store.json` by the order of two rows. The child session's row must be written before the parent's 25 ms projection timer fires. Twelve measured runs wrote it about 20 ms after the prompt, and the timer is due at about 30 ms. The two scenarios passed 30 times alone and 8 times with every core busy, so the trigger is a stall of about 10 ms during child creation, most likely storage. TypeScript races the same timer, so the scenario cannot be redesigned around it. Open decision for the user: accept it, or compare that row order as unordered.
- Still open in the core: host-console and owner forms (K8b), MCP (K8b2), insights (K8b3), the rest of browser authorization (K8b4), memory (K8c), the default host configuration (K8d), the remote connector (K9).

## State after K7d (2026-12-03)

Measured by the coordinating session on a release build of commit `0d2e1a8a`.

- Session comparison on the Rust daemon: 31 of 31 with three extensions, 40 of 40 with sixteen, 2 of 2 session-title scenarios, 10 of 10 provider scenarios, 4 of 4 setup and Claude Code scenarios. tmux comparison: 31 of 31 with three extensions and 44 of 44 with eighteen. The tmux catalogs ran before the binary test for install cancellation was added. No daemon source changed after them.
- Codex WebSocket is compared at daemon level: one connection for two prompts with a continuation, a tool call on the same connection, a new connection after the server closes one, a refused upgrade with the SSE fallback, and no connection with transport `sse`. The adapter watches a parked connection for a close.
- One provider scenario matches only with the declared difference `transport-failure-diagnostic` (ADR-026, proposed, waiting for the user's approval).
- A key written as `!command` runs once per process, as in Pi, for `models.json` keys, stored keys and the DiscreteStack stored key. Before this the daemon ran the command for every model request.
- Cancelling a setup job stops a running installer command. The setup manager wraps the runtime as the TypeScript manager does. The TypeScript installer removes nothing on cancel, so the Rust one does not either.
- A token that expires between two model requests of one prompt is refreshed once (daemon test with an injected OAuth runtime).
- Still open in the core: seven extensions and the default host configuration (K8a to K8d), the remote connector (K9).

## State after K7c (2026-12-03)

Measured by the coordinating session on a release build of commit `a335d1ee`.

- Every comparison passes. Session comparison on the Rust daemon: 31 of 31 with three extensions, 40 of 40 with sixteen, 2 of 2 session-title scenarios, 6 of 6 provider scenarios, 4 of 4 setup and Claude Code scenarios. tmux comparison: 31 of 31 with three extensions and 44 of 44 with eighteen.
- Format and lint are clean and 450 tests pass across the core, the model crates, the registered extension crates and the three extension crates the host probes.
- The host binary owns the setup dependency list and calls the extension crates. Setup scenarios run with a fixture `PATH`. OAuth callback pages are Pi's HTML.
- The provider header hook runs before adapter dispatch, as in Pi.
- Live checks with a real `openai-codex` login in the sandbox: a prompt, a tool call and `host.subscriptions` each gave the same result on both daemons.
- Still open in the core: Codex WebSocket scenarios at daemon level, a token refresh during a run, DiscreteStack command keys and MarkItDown install cancellation (K7d), seven extensions and the default host configuration (K8a to K8d), the remote connector (K9).

## State after K7b (2026-12-03)

Measured by the coordinating session on a release build of commit `049ff9cd`.

- The daemon registers 19 extensions and advertises 50 of 53 operations. The three missing ones are the remote operations (K9).
- The built-in model catalog, the Responses, Codex and Anthropic adapters, credential storage and the setup, login, dependency onboarding and subscription operations are in the daemon.
- Session comparison on the Rust daemon: 31 of 31 with three extensions, 40 of 40 with sixteen, 2 of 2 session-title scenarios, 6 of 6 provider scenarios against loopback servers, 1 of 2 setup scenarios. The setup scenario that differs was recorded with the developer's `PATH` and is re-recorded in K7c.
- tmux comparison: 31 of 31 with three extensions, including the first-launch checklist, and 43 of 44 with eighteen. The one failure is a fixture defect: the loopback provider closes the connection on both daemons (K7c).
- Format and lint are clean and 357 tests pass across the core, the model crates and the registered extension crates.
- Live check with a real `openai-codex` login in the sandbox (`tools/tui-compare/live.mjs`): a one-word reply and a `read` tool call succeeded on both daemons with equal total tokens, and the provider served the Rust request from the prompt cache the TypeScript request had filled.
- Known defects, each with a task: the dependency list and three probe messages live in the daemon crate, OAuth callback pages are plain text (K7c), and the provider header hook runs inside the adapters instead of before dispatch (K7d).

## State after K6b (2026-12-03)

Measured by the coordinating session on a release build of commit `be8a5c19`.

- The daemon registers 18 extensions and advertises 43 operations.
- Session comparison on the Rust daemon: 31 of 31 scenarios with three extensions, every scenario but one with the sixteen deterministic extensions (the Codex scenario needs the built-in model catalog, K7a), 2 of 2 dedicated session-title scenarios.
- tmux comparison: 27 of 28 scenarios with three extensions and 40 of 41 with eighteen. The one difference in both is the first-launch "Manage optional extensions" checklist (K7b). The eighteen-extension catalog includes a subagent shown in the rail and the navigator, steering and cancelling one, a parent cancel while a child runs, and a fusion request through to the review view.
- Format and lint are clean and 297 tests pass across the core and the registered extension crates.

## State after K5 (2026-12-02)

Measured by the coordinating session on a release build of commit `ec8af611`.

- The daemon registers 15 extensions and advertises 39 operations.
- Session comparison on the Rust daemon: 30 of 30 scenarios with three extensions, 33 of 33 with the thirteen deterministic extensions, 2 of 2 dedicated session-title scenarios.
- tmux comparison: 27 of 28 scenarios with three extensions and 35 of 36 with fifteen. The one difference in both is the first-launch "Manage optional extensions" checklist (K7).
- All 26 extension crates exist. Eleven are not registered yet: subagents, fusion and codex (K6), claude-code (K7), codebase-memory, browser, web-access, mcp, rtk-optimizer, insights and memory (K8).
- Comparisons run against the release build. Frame comparison uses the deterministic extensions only. Powerline and session-title publish from background work and are covered by tmux and by dedicated scenarios (see `session-cases/README.md`).

## State at milestone M2 (2026-12-02)

Measured by the coordinating session on commit `81cf0ebb`.

- The tmux comparison passes 24 of 25 scenarios against the Rust daemon under the strict sandbox, with the three-extension host configuration and the scripted model. The one difference is the first-launch "Manage optional extensions" checklist (K7).
- 25 session comparison scenarios match on both daemons.
- The Rust daemon advertises 38 operations and starts with nothing from a TypeScript checkout.
- Ten extension crates beyond the first three are written and tested against recordings of the TypeScript packages. None is loaded by the daemon until K4.
- Both provider adapters, logins, the catalog, compaction and the remote library exist as crates and are not wired in yet (K5, K7, K9).

## State at the M1 checkpoint (2026-12-02)

- Workspace: 15 crates, about 52,600 lines of Rust in `src`, 151 tests, format and lint clean.
- Session comparison: all nine cases match against the `felan-daemon` binary.
- The real TypeScript client attaches in JSON mode (case s09) and as the interactive TUI.

## Open questions

- The cost of an owned message snapshot per streaming event (ADR-022) has not been measured.
