# Decisions for the Rust port

Short ADRs, numbered in order and never renumbered. A changed decision gets a new ADR that supersedes the old one. The plan with evidence is `migration/docs/plan.html`.

## ADR-001: Felan owns its engine in Rust
Status: accepted (2026-12-02)
Context: Felan composes eight pinned `@earendil-works/pi-*` packages inside the daemon process. They supply the agent loop, model provider clients, session files, the extension API and TUI widgets. No Rust version exists, and keeping Pi means keeping Node in every deployment.
Decision: Write a Felan-owned engine in Rust. `felan-engine` holds the agent loop, tools and extension trait. `felan-models` holds provider adapters. `felan-session` holds transcript files.
Consequences: This reverses the "wrap Pi, do not fork" decision in `docs/concepts/architecture.md`. Upstream Pi fixes must be ported by hand. Work stops at milestone M1 for a decision on the rest.

## ADR-002: Protocol version 1 wire stays, with a language-neutral contract
Status: accepted (2026-12-02)
Context: The protocol is defined by TypeBox objects and hand-written parsers in `packages/session-protocol`. The browser code in `felan-platform/apps/web` imports that package, and the platform stores rows in its shapes.
Decision: Export the TypeBox schemas as JSON Schema and keep a set of conformance cases in `contract/protocol-v1/`. Both implementations must pass every case. The wire format does not change. Protobuf is deferred to a possible version 2.
Consequences: Old and new daemons and clients interoperate. Rust types are written by hand and checked against the schema and cases. After `felan-protocol` passes, the Rust types can become the source for generated schema and TypeScript.

## ADR-003: Cloud providers are a Rust crate in felan-platform
Status: accepted (2026-12-02)
Context: `felan-platform/apps/agent` embeds the daemon as a TypeScript library and injects its own providers through `host.json` module specifiers.
Decision: `felan-daemon` is a library crate with provider traits. The platform implements those traits in a Rust crate and builds its own daemon binary. `host.json` selects among providers compiled into the binary.
Consequences: Provider traits take and return data, never closures over engine internals. `felan-platform` gains a Rust build.

## ADR-004: JavaScript-only features
Status: accepted (2026-12-02)
Context: The Claude Code provider calls the JavaScript Claude Agent SDK. User and project Pi extensions are JavaScript files loaded by Pi.
Decision: Keep the Claude Code provider through an optional Node helper process over stdio. The Rust engine does not load user or project Pi extensions.
Consequences: Dropping Pi extensions is a known behavior difference. Neither feature is in scope before M1.

## ADR-005: Equivalence bar
Status: accepted (2026-12-02), amended by ADR-021
Context: A port is only useful if behavior is the same.
Decision: Server frames, transcript files and control store rows must be equal after normalizing IDs, timestamps and temporary paths. Request bodies sent to the model must be byte-identical. Command-line output must be byte-identical. The TUI must pass the parity scripts and a review by the user.
Consequences: A mismatch is a defect in the port. Recorded cases change only with the user's approval and a new ADR.

## ADR-006: On-disk and wire compatibility
Status: accepted (2026-12-02)
Context: Users have existing sessions and settings, and both daemons will be available for a while.
Decision: Keep these formats unchanged: Pi transcript JSONL, `daemon-control/control.sqlite` schema and pragmas, `auth.json`, `models.json`, `settings.json`, `host.json`, the socket path and peer checks, the Windows pipe handshake, and the command-line flags.
Consequences: Either daemon can open a store the other wrote.

## ADR-007: The client and daemon boundary is where implementations are swapped
Status: accepted (2026-12-02)
Context: Clients and daemon are separate processes that speak protocol version 1.
Decision: A Rust daemon serves the current TypeScript clients, and later Rust clients attach to either daemon. No bridge between Rust and Node exists inside a process. For M1 the reference TypeScript daemon runs with a reduced host config that loads only `ext-background-bash`, `ext-ask-user` and `ext-tasks`, so both daemons compose the same tools and prompt.
Consequences: The session comparison cases in `migration/session-cases/` define the scope of M1.

## ADR-008: Isolated namespaces only
Status: accepted (2026-12-02)
Context: The production daemon socket path is derived from the real account, not from `HOME` or `TMPDIR`. The user runs a local daemon that must not be interrupted.
Decision: Every daemon or client started by this work uses an explicit isolated runtime directory under a fresh `/tmp` directory with isolated `HOME` and `FELAN_AGENT_DIR`. The Rust daemon rejects a `production` target until cutover. Nothing reads or writes `~/.felan`.
Consequences: Tests and comparison runs pass `--daemon-runtime` or a serialized isolated target. A command that could reach the production namespace is not run.

## ADR-009: Workspace layout and ownership
Status: accepted (2026-12-02)
Context: Many agents work in one checkout at the same time.
Decision: The Cargo workspace root is `rust/` (since ADR-038 the repository root). Product crates live in `crates/`. Unit crates scaffolded by rust-anything live in `migration/units/` and are excluded from the workspace. The coordinating session owns `Cargo.toml`, `docs/rust/DECISIONS.md`, `docs/rust/GLOSSARY.md` and `migration/MAP.md`. A task owns one crate or directory and may edit that crate's own `Cargo.toml`.
Consequences: A task that needs a change in another crate records the need in its result.

## ADR-010: Core dependencies
Status: accepted (2026-12-02)
Context: Several choices affect every crate.
Decision: `tokio` for async, `serde` and `serde_json` with `preserve_order`, `thiserror` for error types, `rusqlite` with bundled SQLite, `tracing` for logs. Output that is compared with the original goes through the JavaScript-compatible JSON writer in `felan-protocol`, not `serde_json::to_string`.
Consequences: A crate that affects compared behavior gets a research note in `migration/research/` before code depends on it.

## ADR-011: First provider adapters
Status: accepted (2026-12-02)
Context: Pi ships about 40 provider definitions over about ten wire API adapters. The scripted provider used in comparison runs speaks OpenAI chat completions.
Decision: OpenAI-compatible completions is on the path to M1. OpenAI Responses including Codex and Anthropic Messages follow in the same crate. The rest wait until after the checkpoint.
Consequences: M1 runs only against the scripted provider.

## ADR-012: Toolchain
Status: accepted (2026-12-02)
Context: rust-anything needs cargo 1.97 or newer. Homebrew provides Rust 1.100.1. A separate rustup install pins 1.96.1, and `cargo clippy` and `cargo fmt` resolve to its proxies.
Decision: Edition 2024, minimum Rust 1.97. Run lint and format as `cargo-clippy clippy` and `cargo-fmt fmt` so the Homebrew toolchain is used.
Consequences: The rustup default toolchain is left as it is.

## ADR-013: Changes on main during the port
Status: accepted (2026-12-02)
Context: The TypeScript code keeps changing.
Decision: No freeze. On every rebase of the port branch, run the comparison cases and `rust-anything app drift`, then record and port each changed unit again.
Consequences: The TypeScript original stays the reference until cutover.

## ADR-014: Scope of the thin slice
Status: accepted (2026-12-02)
Context: M1 runs only against the scripted provider, which speaks OpenAI chat completions. The reference scenarios are short and never compact.
Decision: Before the checkpoint, `felan-models` implements the OpenAI-compatible completions adapter only. The OpenAI Responses, Codex and Anthropic Messages adapters, compaction, the remote connector, Windows IPC, subagents and the process panel wait until after the checkpoint.
Consequences: This narrows ADR-011 and the task table in `migration/docs/plan.html`. The M1 report lists these as not started.

## ADR-015: Crates are the unit of parallel work
Status: accepted (2026-12-02)
Context: Tasks share one checkout. A half-written crate breaks the build of every task that depends on it or shares it.
Decision: Tasks that run at the same time never share a crate, and a task depends only on crates whose owning tasks are complete. The engine is split into `felan-agent` (loop and tool contract), `felan-tools` (built-in coding tools), `felan-extension` (extension contract and hook runner) and `felan-engine` (agent session).
Consequences: The workspace has more crates than the table in `migration/docs/plan.html`. They can be merged after cutover.

## ADR-016: The Rust daemon stays out of the account coordinator before cutover
Status: accepted (2026-12-02)
Context: The TypeScript daemon keeps account-wide claims and lifetime locks in `/private/tmp/felan-<uid>-daemon-v1` on macOS and `/tmp/felan-<uid>-daemon-v1` on Linux. Isolated daemons write `claims.json` there too, and the user's production daemon depends on that file.
Decision: The ownership and claims code is ported with the coordinator directory as a parameter. Until cutover the Rust daemon and its tests place the coordinator inside the isolated fixture directory, never in the account directory.
Consequences: A defect in the port cannot damage the production daemon's claims. Two Rust daemons on different fixtures do not see each other's claims, which is acceptable for disposable test roots. Cutover needs a separate review of this code against the TypeScript ledger format.

## ADR-017: Declared differences in the session comparison
Status: accepted (2026-12-02) through ADR-021. ADR-023 changes how the provider digest is supplied. Narrowed on 2026-12-03: the Rust daemon advertises every operation the TypeScript daemon does, in the same order, except `session.remote`, `remote.status` and `remote.configure`. The advertised-operations difference now removes only those three names from both lists, so an extra, missing or reordered operation is a difference again. Removed on 2026-12-04: the Rust daemon implements the three operations and the `advertised-operations` difference no longer exists.
Context: Three things in the reference cannot be equal for a Rust thin slice. The hello result lists 53 advertised operations, and the slice implements 11. `composition.providerDigest` hashes the resolved module URLs of the TypeScript providers. Because that digest differs, the real TypeScript client sends one extra `host.status` request after each hello, which it skips when the digests are equal.
Decision: `migration/session-cases/declared-differences.json` names these three. `compare --daemon-cmd` replaces the two values with tokens on both sides and drops the extra request with its reply, only on connections of the real client and only directly after hello. It prints each declared difference it applied. The Rust daemon advertises only operations it implements. It reports the `daemonVersion` and manager package and version of the TypeScript build it is ported from, so the TypeScript client attaches without trying to replace it.
Consequences: Every comparison report lists the declared differences. No other value may be added without a new ADR. A TypeScript client attached to a Rust daemon makes one extra read-only request per connection until both sides are Rust.

## ADR-018: Third-party crates and the one unsafe exception
Status: accepted (2026-12-02)
Context: A task added a crate with a few hundred downloads to start child processes in a new session, because the safe standard library API cannot call `setsid` in the child and `unsafe` is denied workspace-wide.
Decision: A new third-party crate must be widely used and actively maintained. A crate is never added to avoid a small, well-understood `unsafe` block. `felan-runtime` contains one such block: a `pre_exec` closure that calls `setsid` and resets signal dispositions, with a safety comment and `#[expect(unsafe_code)]`. Any further exception needs a new ADR.
Consequences: Task results name every third-party crate they add, and the coordinating session checks each one before committing.

## ADR-019: Adopting the inherited readiness descriptor
Status: accepted (2026-12-02)
Context: The launch contract passes a connected, bidirectional socket to the daemon as file descriptor 3. Rust has no safe API that takes ownership of an inherited descriptor by number. `OwnedFd::from_raw_fd` and `BorrowedFd::borrow_raw` are both unsafe, and opening `/dev/fd/3` fails for sockets on Linux.
Decision: `felan-daemon` may contain one more `unsafe` block, in the supervisor module: a function that adopts descriptor 3 with `OwnedFd::from_raw_fd`. It must be called once at process entry, before a Tokio runtime starts and before any other code opens a descriptor, and only when the launch mode expects the descriptor. Immediately after adoption it must check with `fstat` that the descriptor is an open socket. If it is not, it must release ownership without closing and return an error. The block carries a safety comment and `#[expect(unsafe_code)]`.
Consequences: The workspace has two unsafe blocks, both listed in ADR-018 and this ADR. Foreground mode never calls the function.

## ADR-020: Provider events are batched until the pipeline is idle
Status: superseded by ADR-022 (2026-12-02)
Context: Pi queues streaming events that all point at one live message object. A listener that serializes an event later sees every change made since, so what a client receives depends on which provider chunks arrived in the same network read. The recorded cases include this: the last text delta already carries the final usage. Rust events hold owned snapshots.
Decision: `felan-engine` collects provider events that are ready together and gives each the latest snapshot in the batch. Because the HTTP client passes each body chunk through its own task, the batch stays open until three scheduler passes bring nothing new.
Consequences: The nine cases match. The boundary depends on the Tokio current-thread scheduler and on the HTTP client's internals, so an upgrade of either can move it. In the original the same values depend on network timing, so clients cannot rely on them. If the user decides intermediate snapshots are not part of the contract, remove the batching and declare the difference instead.

## ADR-021: Compatibility may break for a fix or for speed, and every break is recorded
Status: accepted (2026-12-02)
Context: At the M1 checkpoint the user told the coordinating session to continue, to decide the open questions itself, to prioritize speed, and that breaking compatibility is fine when it improves the product or fixes a bug, as long as each incompatibility is recorded. ADR-005 and the port rules required equality, including known bugs.
Decision: The default is still to match the original, because the comparison against the original is how defects in the port are found. A difference is allowed when it fixes a bug in the original, makes the Rust build faster, or removes dependence on JavaScript runtime behavior that no client can rely on. Each difference gets an entry in `INCOMPATIBILITIES.md` and, when a comparison tool has to tolerate it, a named rule that the tool prints on every run. A task never widens a comparison rule by itself. It reports the difference in its result and the coordinating session records it. The three differences of ADR-017 are accepted under this rule.
Consequences: "Speed" is read as the runtime speed of the Rust build first. Wire format, stored formats and command-line flags stay as ADR-006 says unless an entry in the register says otherwise. A difference that is neither a fix nor a speed gain is still a defect in the port.

## ADR-022: A streaming event carries the message as of that event
Status: accepted (2026-12-02), supersedes ADR-020
Context: ADR-020 reproduced a JavaScript effect. Pi hands listeners one live message object, so a streaming event that is serialized later shows usage and content from provider chunks that arrived after it. Which chunks those are depends on network timing. Reproducing it needed a batch that stayed open across scheduler passes and depended on Tokio and hyper internals.
Decision: The engine forwards provider events unchanged. Every event holds the message as it was when the event was produced. The batching module is removed. The session comparison declares `streaming-usage`: usage on a `message_update` for a delta or start is replaced by a token on both sides. The engine fixture test compares deltas, final messages and transcripts, and skips the message snapshot inside streaming updates.
Consequences: Output no longer depends on scheduler behavior. The final usage arrives on the end event, one event later than the TypeScript daemon sometimes shows it. The owned snapshot per delta costs a copy of the partial message. That cost is to be measured before the engine is used for long responses.

## ADR-023: The host binary supplies the composition identity
Status: accepted (2026-12-02)
Context: The TypeScript daemon reports a provider digest that hashes the file URLs of its provider modules. The M1 binary rebuilt those URLs from the TypeScript checkout it was compiled in, so it could not run anywhere else, and its digest still differed. A TypeScript client that sees a different digest shows a build warning, asks `host.status` after every hello, and offers a restart that would replace the Rust daemon with the TypeScript one.
Decision: A Rust host computes its provider digest from the manager package and version, the service configuration, and the compiled identity of each provider. It reads nothing from a TypeScript installation. The daemon accepts two optional launch arguments, `--provider-digest <hex>` and `--config-digest <hex>`, with which a launcher states the digests its clients expect. The daemon then reports those values while the configuration loaded at launch is current. Only a TypeScript client that manages a Rust daemon uses it, which today means the comparison tools. A Rust client and a Rust daemon built together agree without it.
Consequences: The mixed pair used for every comparison shows no build warning and sends no extra request. Without the argument a TypeScript client treats a Rust daemon as a different build. `INCOMPATIBILITIES.md` records that. The daemon keeps reporting the `daemonVersion` and manager version of the TypeScript release it is ported from until the Rust client exists.

## ADR-024: The tmux comparison is the end-to-end gate
Status: accepted (2026-12-02)
Context: The session comparison checks frames, transcripts, stored rows and model requests. It does not show what a person sees. The repository has a tmux harness, `scripts/tui-parity`, that compares the released in-process TUI with the daemon TUI using real credentials and paid prompts. The user asked for end-to-end testing through tmux.
Decision: `migration/tools/tui-compare` runs the current TypeScript TUI twice in tmux, once attached to the TypeScript daemon and once to the Rust daemon, with the scripted model and isolated fixtures. It takes scenarios in the step format of `scripts/tui-parity`, captures each checkpoint as text and as ANSI, normalizes values that differ between two TypeScript runs, and fails on any other difference. On the Rust side a Node module loader hook redirects the client's daemon entry point to a small script that replaces itself with the Rust binary, so the real client starts, stops and restarts the Rust daemon through its own code. No TypeScript source changes.
Consequences: A milestone is reached only when its tmux scenarios match. On 2026-12-02 the user allowed real credentials and paid prompts for testing. Such runs still copy credentials into a sandbox and never write to the real `~/.felan`, keep the expiry and refresh guards of `scripts/tui-parity`, never touch the production daemon, and use short prompts.

## ADR-025: Core tasks own several crates, and adapters are separate crates
Status: accepted (2026-12-02), extends ADR-015
Context: `felan-daemon` depends on every other crate, so a task that edits a lower crate breaks the daemon build while it works. Before M1 this forced one task at a time through the daemon and engine.
Decision: At most one core task runs at a time. It owns `felan-daemon`, `felan-daemon-bin` and `felan-engine`, and may own `felan-extension`, `felan-agent`, `felan-session`, `felan-models` or `felan-store` when its description says so. Leaf tasks run beside it. A leaf task owns one new crate or one tool directory and reads the lower crates without changing them. A leaf task that needs a change in a lower crate reports the need. While leaf tasks that depend on a lower crate are running, no core task may own that crate. Each provider adapter after completions is its own crate.
Consequences: Extension crates and adapter crates can be written while the daemon grows. Changes to the extension contract are collected and applied between waves.

## ADR-026: A transport failure diagnostic is compared without its stack, error text and key position
Status: accepted (2026-12-03). The user left the decision to the coordinating session.
Context: When a Codex WebSocket connection fails before the stream starts, the adapter records a `provider_transport_failure` diagnostic on the assistant message and falls back to SSE. Both daemons do this and send identical provider requests and frames. The stored message differs in three ways. Pi stores the JavaScript error's stack trace, which also names the absolute path of the checkout. Pi stores the text its WebSocket runtime gives ("WebSocket error"), and Rust stores its HTTP client's text ("HTTP error: 503 Service Unavailable"). Pi adds the `diagnostics` key when the failure happens, before `responseId`, and Rust serializes a struct whose `diagnostics` field comes after `rawStopReason`. Pi adds other diagnostics after the response, so one fixed field position cannot match both.
Decision: The session comparison normalizes a `stack` string in a stored diagnostic on both sides, because it depends on the recording machine. It declares `transport-failure-diagnostic` for the Rust comparison: on an assistant message with such a diagnostic, the stack is dropped, the error text is replaced by a token and the `diagnostics` key is moved to the end, on both sides. The diagnostic type, its details and their key order are still compared.
Consequences: A transcript line written after a WebSocket fallback is not byte-identical between the daemons. Both read each other's line. Matching the key position would need a hand-written serializer and deserializer for the assistant message that record when the key was first added, about 100 lines in `felan-models`. That alternative was rejected: it adds a second, hand-written codec for one message type to fix the position of one key on a rare path, and neither daemon depends on that position.

## ADR-027: The daemon binary replaces OS-level host I/O when FELAN_DAEMON_FIXTURE_HOST_IO is 1
Status: accepted (2026-12-03), on the condition below. The user left the decision to the coordinating session.
Context: The TypeScript host stores secrets in the OS keyring (`@napi-rs/keyring`, service `felan.<namespace>`) and opens URLs with the system opener. The Rust host binary does the same on macOS through `security-framework`. A comparison must not write to the developer's keychain or start a browser. The comparison tools replace two TypeScript modules when the daemon loads them. A compiled binary has no such point.
Decision: `felan-daemon` reads `FELAN_DAEMON_FIXTURE_HOST_IO`. When it is `1`, secrets live in memory for the life of the process, opening an application fails with the text the TypeScript stand-in uses, and existing-browser authorization gets no command runner, so it reports that this host cannot verify Chrome and never lists processes, reads Chrome's files or opens a connection. The session comparison and the tmux comparison set the variable for every run of either daemon, and their TypeScript stand-ins check the same variable. A stand-in that does not find the code it replaces stops the TypeScript daemon. Nothing else reads the variable.
Consequences: The shipped binary carries a test switch. It cannot leak a secret, because it only makes storage shorter-lived and disables opening. A user who sets it loses stored MCP credentials at every daemon restart. Condition: only an isolated target may honor the variable. Today `DaemonTarget::parse` rejects the production kind, so every target the binary runs is isolated. The change that lets the binary accept a production target must make it ignore the variable there and add a test for that. `rejects_production_before_accessing_a_runtime` in `felan-daemon-bin/tests/target.rs` carries this condition as a comment, because that is the test such a change has to edit. The keychain code itself is not run by any test. The alternative is a second binary built from the same library with the stand-ins compiled in, which would mean comparing a binary that does not ship.

## ADR-028: The write order of a child session and its parent's streamed message is not compared
Status: accepted (2026-12-03). The user left the decision to the coordinating session.
Context: The control store numbers every row write with one counter, `ord`. When a tool call starts a subagent, two writes follow the assistant message. The daemon writes the child session's row when the tool runs, about 20 ms after the message starts. It writes the parent's projection row for that message when its 25 ms projection timer fires. In about one of eight full runs of the k4 host the timer fires first, and the two rows exchange their numbers in `execution-child-tool` or `execution-steer`. It happened on the Rust daemon and on the TypeScript daemon, which then failed its own recording. A slower stub cannot separate the two writes, because both follow the same provider response.
Decision: Before comparing a control store, the session comparison puts the pair in one order. When the projection row of a streamed message (keyed `message:<uuid>`) of the parent session was written directly before the child session's row, their two `ord` values are exchanged. The rule applies to recordings, TypeScript runs and Rust runs alike.
Consequences: A daemon that always wrote the message row first would also match. Both orders occur in the TypeScript daemon, so neither is a difference. The rule changes none of the 112 recorded stores. Every row, its content and every other `ord` are still compared, including the order of a child's row and a transcript message row of its parent.

## ADR-029: The order of a run's idle frame and its last flush is not compared when memory is loaded
Status: accepted (2026-12-03). The user left decisions of this kind to the coordinating session.
Context: A daemon reports a run idle when the session settles, after the extensions' settle handlers have returned. It publishes the run's last messages when its 25 ms projection timer fires. Without the memory extension the settle handlers return at once and the idle frame always comes first. The memory extension records a checkpoint in its settle handler, with a state lock and an atomic file replacement. That takes 10 to 30 ms, so the idle frame comes before or after the flush depending on the run. In one full pass the TypeScript daemon failed two of 32 k8 recordings this way (`mcp-tools`, `web-pdf`). Holding the memory state lock for 600 ms during the settle reproduced the other order on the TypeScript daemon in `web-html`: the three last frames arrive as message, branch, idle, and no other artifact differs. A scenario cannot separate the two timers, because both start at the end of the last reply.
Decision: In a capture whose attach snapshot lists the `memory` command, the session comparison moves a `run.updated` idle frame behind the `message.completed`, `branch.updated` and `tool.updated` frames that directly follow it in the same session with consecutive revisions, and renumbers `rev` and the branch history revision of that group. A capture without the memory command is compared as before.
Consequences: On a host with memory, a daemon that always published the last flush before the idle frame would also match. Both orders occur in the TypeScript daemon there. Frame content, the frames of the group and every other order are still compared, and so is the order itself on hosts without memory.

## ADR-030: The boundaries between a session's publish requests are not compared
Status: accepted (2026-12-04). The user left decisions of this kind to the coordinating session.
Context: The remote connector sends a session's changes to the platform with `publish_session_events`. The TypeScript connector starts a publish on a 0 ms timer after the first change and puts whatever arrives while that request is in flight into the next one (`wakePublish` in `apps/daemon/src/remote/connector.ts`). Where one request ends therefore depends on the Node event loop and on the round trip to the platform. In the recorded remote prompt it sends events 7 to 13 as three requests: 7 and 8, then 9 to 11, then 12 and 13. The Rust connector is one task that first takes every queued change and then publishes. It sends 7 to 11 and then 12 and 13. The events, their order, sequence numbers, revisions and content are identical.
Decision: `migration/session-cases/declared-differences.json` declares `publication-batches`. Before comparing `platform-http.jsonl`, the comparison joins consecutive `publish_session_events` requests for one session into one request with all their events in order and the session row of the last request. Any other request in between ends the group. The remote prompt scenario waits until the platform has received the last event, so both daemons have published everything when the capture ends.
Consequences: The number of publish requests and the session rows sent with the earlier requests of a group are not compared. A missing, extra, reordered or changed event is still a difference, and so is the last session row. Matching the TypeScript boundaries would mean rebuilding the Rust connector around separate claim and publish tasks with the same timers, to reproduce a split that the platform does not depend on. That alternative was rejected.

## ADR-031: The last stage runs as parallel streams
Status: accepted (2026-12-04). The user asked to continue and to do the remaining work in parallel.
Context: With M4 the Rust daemon replaces the TypeScript daemon under the TypeScript clients. What is left was listed as "not planned yet": the clients and the TUI, the cloud host in felan-platform, Windows, the remaining provider adapters, distribution and cutover. These touch different crates, so they do not have to wait for each other.
Decision: Five streams run at the same time: clients, provider adapters, platform checks (Linux and Windows), cloud, and distribution. ADR-025 still holds. One core task runs at a time, and every other task owns one new crate or one tool directory. The session runs four tasks at a time and holds two more in its queue, so a new task starts as soon as one ends. The session comparison and the tmux comparison use fixed directories, so a task that needs one waits for it.
Three things cannot be finished from this machine. They are prepared and reported, not done: publishing packages or pushing branches, a deployed preview environment for the cloud host, and running anything on Windows. Windows code is type-checked for a Windows target in a container and stays marked "not run on Windows" until a Windows runner executes its tests. The Rust daemon keeps refusing the production store. The opt-in that lifts the refusal is written last and is not used against the real `~/.felan` without the user's confirmation.
Consequences: `MAP.md` lists the units under "Units of the last stage". The gates are M5 (clients), M6 (cloud) and M7 (packaging).

## ADR-032: The Rust TUI ports the line renderer of pi-tui
Status: accepted (2026-12-04). Replaces the "ratatui and crossterm" row in section 5 of the plan.
Context: A pi-tui component returns lines of text with ANSI sequences for a given width, and the TUI writes the difference between two frames to the terminal. Felan's TUI is about 16,600 lines of pi-tui and about 11,000 lines of its own renderers and controllers. From pi-coding-agent it imports only the theme and key helpers. ratatui draws into a cell buffer. With it a component's output could not be compared with the original, and tmux screenshots would be the only check.
Decision: Port pi-tui's model as it is: a component trait with `render(width)` that returns lines, the same text measuring, wrapping and key parsing, and the same differential writer for the main and the alternate screen. Record each component's lines, and the bytes the TUI writes to a fake terminal, from the original and compare them byte for byte. The tmux comparison stays the end-to-end gate, now with the Rust client on one side.
Consequences: The library is split into six crates so tasks can run in parallel: `felan-tui-core`, `felan-tui-input`, `felan-tui-markdown`, `felan-tui-editor`, `felan-tui-widgets` and `felan-tui-screen`. `felan-tui-view` holds Felan's renderers and `felan-tui` the application. ratatui and crossterm are not used unless a task shows a need.

## ADR-033: One `felan` binary, and the daemon entry point takes its arguments
Status: accepted (2026-12-04)
Context: The plan ships one `felan` binary with the clients and the daemon. The daemon's entry point was a `main` generated by `daemon_main!` in the `felan-daemon` binary crate, and it read the process arguments itself.
Decision: `daemon_entry!` generates `daemon_entry(args)`, and `daemon_main!` is that plus a `main`. `felan-daemon-bin` is a library that exports `daemon_entry` and keeps a three-line `felan-daemon` binary for the comparison tools. The `felan` binary crate calls `daemon_entry` for its daemon process before it creates a runtime or opens a descriptor, because a detached daemon adopts descriptor 3 at entry.
Consequences: The `felan` binary crate does not own a core crate. A Rust client starts the daemon from its own executable. For comparisons it starts the executable named by the environment variable `FELAN_DAEMON_COMMAND` instead, with the standard daemon arguments and descriptor 3, and only when the target is an explicitly isolated runtime directory. The comparison tools set that variable to the Rust daemon or to a wrapper that starts the TypeScript daemon.

## ADR-034: Performance work keeps the output identical and runs in a second worktree
Status: accepted (2026-12-04). The user asked for maximum performance, accepted less than full compatibility where it pays, and left the choices to the coordinating session.
Context: `research/compat-vs-performance.md` lists where the port spends run time to reproduce the original. `tools/perf-compare` measured both daemons. The Rust daemon is faster on 38 of 44 workloads with the same hosts, but it copies the partial reply on every streamed delta, encodes each frame once per attached client, converts text to UTF-16 and back per delta, and checks files during streaming. It also lacks one behavior of the original: the TypeScript daemon merges text deltas that wait in a client's queue (`apps/daemon/src/daemon/fanout.ts`), so a fast stream of 20,000 deltas reaches a client as 6 to 77 frames. The Rust daemon sends 20,000, and a client that drains slower than 1,024 queued frames is disconnected with `resync_required`. Reloading and forking a large session are 12 to 24 percent slower than in TypeScript.
Decision: First do everything that keeps the output byte for byte: PF1 for the streaming path, PF2 for requests and sessions. Every session recording must still match, and each unit reports before and after numbers from `tools/perf-compare` and `tools/perf-audit`. PF3 then lets sessions run on several threads, which needs an explicit order per session for attach, projection and publication. The 25 ms flush window and the wire and file formats stay as they are until the numbers after PF2 show that they matter.
Performance units change the core crates that almost every running task builds. They work in a second worktree of the same repository, `<perf worktree>`, on the branch `perf/rust-daemon`, and run the comparison tools from the main worktree against their own binary. The coordinating session verifies each unit and merges the branch into `feat/rust-port`.
Consequences: A provider adapter written while PF1 runs is adapted when PF1 is merged, because PF1 changes how streaming events carry the partial message. The Bedrock and Mistral adapters start after PF1.

## ADR-035: The place of the diagnostics key of a Bedrock response failure is not compared
Status: accepted (2026-12-04). The user left such choices to the coordinating session.
Context: When Bedrock rejects a request, pi-ai sets `errorMessage` on the assistant message and then adds a `bedrock_response_failure` diagnostic, so the stored transcript line has `errorMessage` before `diagnostics`. Rust serializes a struct whose `diagnostics` field comes before `errorMessage`. The diagnostic, the error message, the wire frames, the provider requests and the control store are equal. ADR-026 met the same question for the transport failure diagnostic, where pi-ai adds the key before `responseId`, and rejected a hand-written codec for the assistant message that records when a key was first added.
Decision: The session comparison declares `response-failure-diagnostic-position` for the Rust comparison. On an assistant message with such a diagnostic the `diagnostics` key is moved to the end on both sides. The diagnostic, the error message, every other key and their order are still compared.
Consequences: A transcript line written after a Bedrock response failure is not byte-identical between the daemons. Both read each other's line. If a third diagnostic needs this, make one rule for the place of the key instead of a third name.

## ADR-036: The ACP comparison compares a run of setup job polls as one request
Status: accepted (2026-12-04). The user left such choices to the coordinating session.
Context: During a terminal login the client reads the setup job every 500 ms while it waits for input, and once more after a cancellation unless the job is already finished. How many reads fall before the answer or the cancel depends on scheduling. The original's own recordings vary: three recording rounds under load held one to three reads before the answer and two to three before the cancel. After `host.setup.cancel` the TypeScript daemon reports `cancelling` until its sign-in subprocess has exited and then `cancelled`, so the original client reads twice. The Rust daemon signs in inside its own process (I-018), has nothing to wait for, and reports `cancelled` on the first read. With the Rust daemon the exchange `login-cancel-api-key` therefore held one read fewer than the recording, and under load two login cases differed against the TypeScript daemon too.
Decision: In terminal login cases `tools/acp-compare` joins consecutive `host.setup.read` requests of one connection for one job into one. A run must still be present where the recording has one, so a missing read after an answer or a cancel still fails, and every other frame keeps its place. The tool prints the rule as `setup-read-runs`. The Rust daemon keeps reporting `cancelled` at once.
Consequences: The ACP comparison proves that polls happen and where, not how many. The Rust ACP client matches 52 of 52 exchanges against both daemons, also under build load. A client that waits for `cancelling` before `cancelled` would not see it from the Rust daemon. None does: both clients poll until a final state.

## ADR-037: The llama.cpp command reports an inline source, and the comparison does not compare it
Status: accepted (2026-12-05). The user left such choices to the coordinating session.
Context: Each command in the catalog has a `source`. For the llama.cpp command the original reports the path of its installed module (`apps/daemon/src/daemon/projection.ts:564`). The Rust daemon compiles the command in and had built that path from the directory it was compiled in, so a shipped binary would have reported a path of the build machine, and a daemon built from a copy of the sources failed the six recordings of host `k16`. The TUI uses a command's name and kind, and shows the source only.
Decision: The Rust daemon reports `<inline:@felan-ai/felan/providers/llama>`, the form the built-in savings command already has. `tools/session-compare` replaces the source of that one command, in a snapshot and in a `catalog.updated` frame, with a token on both sides when it compares a Rust daemon. The rule is `llama-command-source` in `session-cases/declared-differences.json` and has a test.
Consequences: A client that opened the source path of a command would find no file for this one. None does. A daemon built anywhere matches the `k16` recordings.

## ADR-038: The Rust workspace is at the repository root, and migration material has its own directory
Status: accepted (2026-12-05), decided by the user
Context: Everything the port produced was under `rust/`: the crates, the tools that compare against the TypeScript build, their recordings, and the port's plan and working documents. Tests in the crates ran the TypeScript original, and three product sources read TypeScript files at compile time. The user asked for product code to be separate from what exists only for the migration, and for the work to be pushed to the public repository.
Decision: `Cargo.toml`, `Cargo.lock` and `crates/` are at the repository root, beside `apps/` and `packages/`. `contract/` holds the protocol contract that product code and tests read. `docs/rust/` holds this file and the glossary. Everything that needs the TypeScript original is under `migration/`: the comparison and performance tools, their recordings, the container checks, the map, the handoff, the rules, the register of differences, research and subagent prompts. Inside `migration/` the tools and recordings keep the relative positions they had under `rust/`. Product source reads nothing outside `crates/` and `contract/`: the default host configuration is a copy in `felan-daemon-bin`, and the versions of the TypeScript release are constants in `felan_protocol::release`. A test that runs the TypeScript original, starts Node, or reads a file outside `crates/` and `contract/` is ignored unless the crate's `migration` feature is on.
Consequences: `cargo build` and `cargo test` need only Rust, and the GitHub workflow `rust.yml` runs them with format and lint on Linux and macOS. `cargo test --workspace --features migration` and the tools under `migration/tools` need Node and the built TypeScript workspace, and no workflow runs them. In earlier decisions a path that starts with `tools/`, `session-cases/`, `research/` or names `MAP.md`, `RULES.md` or `INCOMPATIBILITIES.md` is now under `migration/`. Recorder scripts stay beside the data they write inside the crates. They and the marked tests are deleted with `migration/` when the TypeScript build is retired. The comparison's `legacyCheckout` setting and eight recordings still hold the absolute path of the checkout the recordings were made in, because recorded digests hash that path.

## ADR-039: A trial installation before the Rust daemon may open the production store
Status: accepted (2026-12-05), decided by the user
Context: The Rust build ran only as a fixture: a runtime directory under `/tmp` with `HOME` and the agent directory inside it. Every proof of the port used scripted providers. The user wants to use the Rust client and daemon on real work beside the production TypeScript installation, and chose a separate installation with its own login before the production store is opened (unit F1).
Decision: The environment variable `FELAN_RUST_TRIAL_HOME`, an absolute path, selects a third daemon target, `trial`, when `--daemon-runtime` is not given. The directory is the agent directory, with the layout the original has under `~/.felan`, and its `runtime/` holds the socket and the coordinator. `HOME`, `TMPDIR` and the working directory stay the user's. The client starts the daemon from its own executable, and both validate the target. The trial keeps the original's checks for a target and lifts only the fixture guards. Both refuse a trial home that is, is inside, or contains a production `.felan` directory or the production coordinator directory `felan-<uid>-daemon-v1`, following symlinks, and one that is relative, not owned by the account, or writable by group or others. Session stores must stay inside the trial home. A session whose working directory would make project lookup reach a production `.felan` is refused. The keychain service is `felan.rust-trial-<hash of the path>:<namespace>`, which the original cannot produce. The production target stays refused.
Consequences: `migration/TRIAL.md` says how to install, log in, copy transcripts for reading and remove the trial. The two installations share what is outside Felan's own directory: project `.felan` and `.agents` files, the user's `.agents` directory, git, ssh and shell configuration, and the environment. `felan login` exists only for the trial, as an alias of the ACP login. The variable and the target are removed or renamed when F1 opens the production target.

## ADR-040: The references follow main, and main is merged, not rebased
Status: accepted (2026-12-06), on the user's instruction to bring the fixes of main into the port
Context: The port branch started from `6936aa85`. Every recording was made from that TypeScript build: `@felan-ai/felan` 0.41.1, daemon 0.8.11, Pi 1.7.0. Main has ten commits since, among them the Pi runtime at 1.8.0, a new extension in the default host (`ext-antigravity`), a cap on the foreground bash wait, a daemon restart that keeps running work, and three fixes for work the daemon repeated on finished subagents. The user asked for a rebase "maybe" and for every fix to hold in the Rust build. Main and the port change no file in common. The branch is published, has 349 commits, and the migration documents cite their hashes.
Decision: Main is merged into the branch (`003a09a4`), so no hash changes and no forced push is needed. The tag `before-main-sync-2026-12-06` marks the head before the merge. Every reference is recorded again from the merged TypeScript build (`@felan-ai/felan` 0.42.2, daemon 0.8.15, Pi 1.8.0), and the Rust build is ported until it matches them. The version constants in `crates/felan-protocol/src/release.rs` move to the new versions together with the new recordings, because every recording carries them and a port unit could not see its own cases match otherwise. The Rust build therefore reports the new versions while it still lacks some of main's changes, and it is not installed for the trial until the comparisons match again. A later sync with main repeats the same steps: survey the commits and the Pi diff, record again, port, compare.
Consequences: Between the new recordings and the last port unit the comparisons fail on what main changed, and the list of failing cases is the work list. `migration/research/main-sync-felan.md` and `migration/research/main-sync-pi.md` hold one line per change of main with its state. A recording that changes for a reason other than a change of main is a finding and is examined before it is accepted.

## ADR-041: Session start stays as it is, because its measured cost was the benchmark's
Status: accepted (2026-12-06). The user had approved the opposite on the same day, on a figure that turned out to be wrong.
Context: The audit of what compatibility costs (`migration/research/compat-vs-performance.md`) named session creation as the largest cost left: 185 ms on the packaged host against 17 ms with three extensions. The proposed change was to report a session ready before the extensions finish their startup work, at the price of different first frames, and the user accepted that incompatibility. The unit that was to build it measured first. Each trial of the benchmark creates a new `git` stub script, and on macOS the first run of a new script under the sandbox takes 123 to 144 ms. The memory extension looks up the project with `git` when a session starts, so every measured session paid that once. With the stub run once before the daemon starts, the same Rust binary creates a session on the packaged host in 42 ms (TypeScript 96 ms), and on the three-extension host in 22 ms (TypeScript 47 ms). Of the 42 ms, engine activation takes about 19: memory recall 10, background bash 5, RTK 3. Recall writes hidden context that the first model request uses, and the other hooks register tools and settings a prompt needs.
Decision: Session start is not changed. No startup work is deferred, and no difference is declared. `migration/tools/perf-compare` runs the fixture's Git stub once before it starts a daemon, so its workloads measure the daemon. `startup.mjs` beside it measures session creation alone, with the stub cold or warm, and `startup/spans.patch` adds timing spans to a scratch build.
Consequences: The 185 ms and 238 ms in earlier reports overstate both builds by about 140 ms and are replaced by the next measurement. Deferring recall would move its time to the first prompt or change what the model receives, so it is not worth an incompatibility. If session creation is to become faster still, the candidate is the project lookup in `felan-ext-memory`, which starts a process.
