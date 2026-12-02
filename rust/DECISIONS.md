# Decisions for the Rust port

Short ADRs, numbered in order and never renumbered. A changed decision gets a new ADR that supersedes the old one. The plan with evidence is `docs/rust-port/plan.html`.

## ADR-001: Felan owns its engine in Rust
Status: accepted (2026-12-02)
Context: Felan composes eight pinned `@earendil-works/pi-*` packages inside the daemon process. They supply the agent loop, model provider clients, session files, the extension API and TUI widgets. No Rust version exists, and keeping Pi means keeping Node in every deployment.
Decision: Write a Felan-owned engine in Rust. `felan-engine` holds the agent loop, tools and extension trait. `felan-models` holds provider adapters. `felan-session` holds transcript files.
Consequences: This reverses the "wrap Pi, do not fork" decision in `docs/concepts/architecture.md`. Upstream Pi fixes must be ported by hand. Work stops at milestone M1 for a decision on the rest.

## ADR-002: Protocol version 1 wire stays, with a language-neutral contract
Status: accepted (2026-12-02)
Context: The protocol is defined by TypeBox objects and hand-written parsers in `packages/session-protocol`. The browser code in `felan-platform/apps/web` imports that package, and the platform stores rows in its shapes.
Decision: Export the TypeBox schemas as JSON Schema and keep a set of conformance cases in `rust/contract/protocol-v1/`. Both implementations must pass every case. The wire format does not change. Protobuf is deferred to a possible version 2.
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
Status: accepted (2026-12-02)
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
Consequences: The session comparison cases in `rust/session-cases/` define the scope of M1.

## ADR-008: Isolated namespaces only
Status: accepted (2026-12-02)
Context: The production daemon socket path is derived from the real account, not from `HOME` or `TMPDIR`. The user runs a local daemon that must not be interrupted.
Decision: Every daemon or client started by this work uses an explicit isolated runtime directory under a fresh `/tmp` directory with isolated `HOME` and `FELAN_AGENT_DIR`. The Rust daemon rejects a `production` target until cutover. Nothing reads or writes `~/.felan`.
Consequences: Tests and comparison runs pass `--daemon-runtime` or a serialized isolated target. A command that could reach the production namespace is not run.

## ADR-009: Workspace layout and ownership
Status: accepted (2026-12-02)
Context: Many agents work in one checkout at the same time.
Decision: The Cargo workspace root is `rust/`. Product crates live in `rust/crates/`. Unit crates scaffolded by rust-anything live in `rust/units/` and are excluded from the workspace. The coordinating session owns `rust/Cargo.toml`, `rust/DECISIONS.md`, `rust/GLOSSARY.md` and `rust/MAP.md`. A task owns one crate or directory and may edit that crate's own `Cargo.toml`.
Consequences: A task that needs a change in another crate records the need in its result.

## ADR-010: Core dependencies
Status: accepted (2026-12-02)
Context: Several choices affect every crate.
Decision: `tokio` for async, `serde` and `serde_json` with `preserve_order`, `thiserror` for error types, `rusqlite` with bundled SQLite, `tracing` for logs. Output that is compared with the original goes through the JavaScript-compatible JSON writer in `felan-protocol`, not `serde_json::to_string`.
Consequences: A crate that affects compared behavior gets a research note in `rust/research/` before code depends on it.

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
Consequences: This narrows ADR-011 and the task table in `docs/rust-port/plan.html`. The M1 report lists these as not started.

## ADR-015: Crates are the unit of parallel work
Status: accepted (2026-12-02)
Context: Tasks share one checkout. A half-written crate breaks the build of every task that depends on it or shares it.
Decision: Tasks that run at the same time never share a crate, and a task depends only on crates whose owning tasks are complete. The engine is split into `felan-agent` (loop and tool contract), `felan-tools` (built-in coding tools), `felan-extension` (extension contract and hook runner) and `felan-engine` (agent session).
Consequences: The workspace has more crates than the table in `docs/rust-port/plan.html`. They can be merged after cutover.

## ADR-016: The Rust daemon stays out of the account coordinator before cutover
Status: accepted (2026-12-02)
Context: The TypeScript daemon keeps account-wide claims and lifetime locks in `/private/tmp/felan-<uid>-daemon-v1` on macOS and `/tmp/felan-<uid>-daemon-v1` on Linux. Isolated daemons write `claims.json` there too, and the user's production daemon depends on that file.
Decision: The ownership and claims code is ported with the coordinator directory as a parameter. Until cutover the Rust daemon and its tests place the coordinator inside the isolated fixture directory, never in the account directory.
Consequences: A defect in the port cannot damage the production daemon's claims. Two Rust daemons on different fixtures do not see each other's claims, which is acceptable for disposable test roots. Cutover needs a separate review of this code against the TypeScript ledger format.

## ADR-017: Declared differences in the session comparison
Status: proposed (2026-12-02), needs the user's approval before M1 is accepted
Context: Three things in the reference cannot be equal for a Rust thin slice. The hello result lists 53 advertised operations, and the slice implements 11. `composition.providerDigest` hashes the resolved module URLs of the TypeScript providers. Because that digest differs, the real TypeScript client sends one extra `host.status` request after each hello, which it skips when the digests are equal.
Decision: `rust/session-cases/declared-differences.json` names these three. `compare --daemon-cmd` replaces the two values with tokens on both sides and drops the extra request with its reply, only on connections of the real client and only directly after hello. It prints each declared difference it applied. The Rust daemon advertises only operations it implements. It reports the `daemonVersion` and manager package and version of the TypeScript build it is ported from, so the TypeScript client attaches without trying to replace it.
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
Status: accepted for M1 (2026-12-02), to be revisited at the checkpoint
Context: Pi queues streaming events that all point at one live message object. A listener that serializes an event later sees every change made since, so what a client receives depends on which provider chunks arrived in the same network read. The recorded cases include this: the last text delta already carries the final usage. Rust events hold owned snapshots.
Decision: `felan-engine` collects provider events that are ready together and gives each the latest snapshot in the batch. Because the HTTP client passes each body chunk through its own task, the batch stays open until three scheduler passes bring nothing new.
Consequences: The nine cases match. The boundary depends on the Tokio current-thread scheduler and on the HTTP client's internals, so an upgrade of either can move it. In the original the same values depend on network timing, so clients cannot rely on them. If the user decides intermediate snapshots are not part of the contract, remove the batching and declare the difference instead.
