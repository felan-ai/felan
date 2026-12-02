# Incompatibilities with the TypeScript original

Every known difference in behavior between the Rust build and the TypeScript original. ADR-021 sets the rule: a difference is allowed when it fixes a bug, makes the Rust build faster, or removes dependence on JavaScript runtime behavior. Anything else is a defect.

The coordinating session maintains this file. A task reports a difference in its result and does not edit this file.

Each entry says what differs, who notices, why, and whether it is permanent.

## Permanent

### I-001 Usage on streaming events is the usage at that event
- **What differs.** A `message_update` for a text, thinking or tool call delta reports the usage known when the delta was produced. The TypeScript daemon can report later values on the same event, depending on which provider chunks arrived in one network read.
- **Who notices.** A consumer of JSON mode output or presentation events that reads `usage` before the end event. The end event and the final message carry the same totals in both.
- **Why.** The original value depends on network timing. Reproducing it needed scheduler-dependent batching (ADR-022).
- **Tolerated by.** `streaming-usage` in `session-cases/declared-differences.json`.

### I-002 User and project Pi extensions are not loaded
- **What differs.** `piExtensions.user` and `piExtensions.project` have no effect.
- **Who notices.** A user who wrote a JavaScript Pi extension.
- **Why.** The Rust engine does not run JavaScript (ADR-004).

## Until the Rust client replaces the TypeScript client

### I-003 A TypeScript client treats a Rust daemon as a different build
- **What differs.** The Rust daemon reports a provider digest computed from compiled-in provider identities, not from module file URLs. A TypeScript client shows a build warning, sends `host.status` after every hello, and offers a restart that starts the TypeScript daemon.
- **Who notices.** Anyone who attaches a TypeScript client to a Rust daemon without the launcher argument of ADR-023.
- **Why.** A native binary has no module URLs.
- **Tolerated by.** `provider-digest` and `client-build-probe` in the session comparison. The comparison tools pass `--provider-digest`, so neither occurs there once the daemon supports the argument.

## Until the port is complete

### I-004 The Rust daemon advertises fewer operations
- **What differs.** The hello result lists only implemented operations. `crates/felan-daemon/src/commands.rs` has the list. The TypeScript daemon advertises 53.
- **Who notices.** A client that calls an operation the Rust daemon lacks gets a rejection.
- **Tolerated by.** `advertised-operations` in the session comparison.

### I-005 Features not ported yet
`MAP.md` lists the units that are open. The "Not ported" sections of `crates/felan-engine/README.md`, `crates/felan-extension/README.md` and `crates/felan-models/README.md` list gaps inside finished units.

## Small differences in diagnostics

- Invalid model configuration and invalid JSON report the Rust parser's wording, not the TypeBox or V8 text. Error codes are equal.
- Network error details and randomized retry delays come from the Rust HTTP client.
- The Rust HTTP client follows only same-origin redirects and does not read ambient OpenAI organization or project variables.
