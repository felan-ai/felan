You are implementing unit PF3n of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read crates/AGENTS.md, migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-033, ADR-038 and ADR-050 in docs/rust/DECISIONS.md, the section "The original leaves the branch, and the third sync" of migration/MAP.md, and the rows of migration/research/main-sync3-felan.md that your task names. That note is a source review of main's commits `92bcfcc8..4706dedd`: its TypeScript paths and line numbers are those of `original/`, which is at `4706dedd`, and its Rust line numbers are from before this round, so find the code again.

Do not use the session task tools: the task graph is full. Your final message is the report. Do not ask questions: pick the most reasonable option, continue, and list each assumption in the report.

## Rules that matter most here
- You own `crates/felan-client` (its source and tests), and the callers of what you change there in `crates/felan-cli` and `crates/felan-tui` if a signature changes. The worktree holds uncommitted work of others: changes in `crates/felan-daemon`, `crates/felan-ext-insights`, `crates/felan-extension` (a unit works there now), recorder scripts and recordings inside `crates/*/tests` and `crates/*/cases`, and `migration/tools/recorders`. Leave all of it alone, including `crates/felan-daemon/src/session_threads.rs`, which makes four session threads the default on purpose.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/pf3j CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true`, from the repository root, with `--locked` and only `-p <crate>`. If a build fails in a file that is not yours, another unit is in the middle of an edit: wait two minutes and build again, up to three times.
- Runtime speed matters: no sleeps or polling.
- The coordinating session runs the verification tiers. Do not run `node migration/tools/verify/run.mjs` in any tier, and never run a whole catalog or a whole workspace: run the single scenarios, cases and crates your task names. `migration/AGENTS.md` and the READMEs of `migration/tools/tui-compare` and `migration/tools/session-compare` say how to run one scenario or one case.
- Other work goes on in this machine and worktree at the same time: a verification in another copy of the tree, and two other units. Start every cargo command with `nice -n 15`, run one build at a time, and never create load on purpose.
- Export `FELAN_COMPARE_SLOT=6` in every shell that runs a comparison. Never use another slot. See `migration/AGENTS.md` for fixed-port limits: the host `k8` uses fixed ports, so run one comparison of that host at a time, and do not start one while `/tmp/felan-verify-locks/port-41081.lock` or `/tmp/felan-verify-locks/port-41082.lock` exists (the verification holds those ports then; it is a matter of a minute).
- Expected values come from running the original under Node 22.23.4. The original is the built checkout `original/` at the commit in `migration/ORIGINAL`. Never write an expected value by hand, never edit a recording to make the port pass, never edit `original/`, and do not run pnpm.
- No access to real services, no real credentials, never read ~/.felan or a .env file. Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory, and never touch the production daemon (two `daemon-host.js` processes of the sibling checkout `felan` are the user's: leave them).
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names.
- Do not commit, stash, reset or check out anything. Do not edit migration/MAP.md, migration/BUGS.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, Cargo.toml or anything under `original/`. If you need a change outside your scope, do not make it. Report it.

## Budget and report
You have 45 minutes and at most 60 assistant turns. Run `date` in your first command and note the time. Batch commands. At 36 minutes or at turn 50, whichever comes first, stop starting new work: make what you changed compile and pass format and lint, remove the scratch directories you created under /tmp (keep the build directory), confirm with `ps` that no process you started is still running, and write the final report. A cause that is found and proven with no fix is a good result: say exactly where it is. A unit that runs over its time is stopped and its work is set aside.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.
7. Defects you found and fixed, in the Rust port, in the original or in a comparison tool, each with the symptom, how you found it, the cause, and the test or scenario that holds it now. The coordinating session copies them into migration/BUGS.md.

## Task: the client's stop of a daemon fails with `Socket is not connected` when the daemon has already closed the connection

With four session threads in the daemon (the default in this worktree, uncommitted), the tmux scenarios `shell`, `tool`, `k8-mcp` and `k7-providers` ended with `daemon stop: Socket is not connected (os error 57)` in about one run of thirty, with every screen matching. The unit PF3l reproduced it on the third run of `shell` and found the place, and did not fix it because the crate was not its own:

- `crates/felan-client/src/transport.rs:77` asks for the peer's credentials with tokio's `peer_cred()`, which on macOS queries `LOCAL_PEEREPID`. When the peer has already closed the socket, that query fails with error 57 (`ENOTCONN`). A separate experiment with two sockets reproduced exactly that error.
- `crates/felan-client/src/control.rs:340` passes the error on from the probe that the stop makes to see whether the daemon is gone.

So the stop succeeded, the daemon closed first, and the client reports its own probe's failure as the failure of the stop. With one thread the daemon closes later and the query succeeds.

1. Read how the original's client decides that a stopped daemon is gone and what it does when a connection it opens for that is closed at once (`original/apps/felan/src`, search for the stop and the status probe; `original/packages` for the transport).
2. Fix the client: a connection whose peer is gone before its credentials can be read is a closed connection, and the probe of a stop treats it as the original treats a closed or refused connection. Do not weaken the check of the peer's user: a connection is never used for anything before its peer's user is verified, and every other error of the query stays an error. Look at the other callers of the same transport function: decide for each whether a peer that closed at once is an error there, and say what you decided.
3. A test in `crates/felan-client` that makes the condition without a daemon (a listener that accepts and closes at once, in a private temporary directory) and fails without the fix. If the condition cannot be made reliably that way, say what you tried, and hold it with a test at the level where it can.
4. Run `shell` ten times with the Rust client on its own daemon on the first host: build the release binary with `nice -n 15 cargo build --locked --release -p felan-cli` and name it in `FELAN_TUI_RUST_CLIENT`. Then the tests of `felan-client`, format and lint for it.
