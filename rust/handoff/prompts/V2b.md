You are implementing unit V2b of the Rust port of Felan. Work only in the git worktree /Users/milkoslavov/workspace/felan-ai/felan-rust (not in the sibling directory `felan`). Read rust/AGENTS.md, rust/RULES.md and rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in rust/DECISIONS.md, and the table "Units of the last stage" in rust/MAP.md.

Claim session task T-328C7B first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: the new crate rust/crates/felan-tui-agents. Do not edit rust/Cargo.toml, rust/MAP.md, rust/DECISIONS.md, rust/INCOMPATIBILITIES.md, rust/AGENTS.md, any other crate, any existing tool or recording, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <your crate>` cargo commands, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/v2b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from rust/, as rust/AGENTS.md shows.
- Expected values come from running the original under Node 22. Keep the recording script and the recorded cases inside your scope so anyone can record again. Never write an expected value by hand and never edit a recording to make the port pass. The TypeScript workspace is built. Do not run pnpm install or pnpm build.
- No access to real services, no real credentials, never read ~/.felan or a .env file. Never start a daemon or a client outside an isolated runtime directory under a fresh /tmp directory, and never touch the production daemon.
- Runtime speed matters: no sleeps or polling to imitate JavaScript timing, no copies of large values per frame or per key.
- A difference from the original is fixed or reported. Never hidden.
- Comments only where the reason is not obvious, in plain sentences, without task names. A README.md in your scope says how to record and how to check, in plain sentences.

## Budget and report
You have at most 100 assistant turns. Batch commands. By turn 86 stop starting new work: make your scope compile, pass format and lint, remove scratch directories you created under /tmp (keep your CARGO_TARGET_DIR), confirm no process you started is still running, and write the final report. A partial result with an exact report is better than running out of turns.

Final report, in plain sentences:
1. What you ported or built, with the original files and their Rust modules, and line counts.
2. Checks you ran, with real counts (cases recorded, cases matching, tests passing, format, lint).
3. What is not done, and why.
4. Changes outside your scope (there should be none), changes you need in other crates, and every third-party crate you added with its version and why it is widely used.
5. Differences from the original that remain, each with file, line and column or a failing case name.
6. What the tasks that build on your work need to know: the public API in at most 30 lines.

## Task: felan-tui-agents
Felan's TUI is built on pi-tui, which is ported and committed in six crates you build on without changing them: felan-tui-core, felan-tui-input (keys, keybindings), felan-tui-widgets (Text, Box, SelectList, Loader), felan-tui-editor (Editor, Input, autocomplete, SettingsList), felan-tui-markdown and felan-tui-screen (the `Tui` runtime with main and alternate screen, focus, overlays). felan-tui-view holds the theme, the transcript components and the presenters. felan-client holds the session client and `ui.rs`. Read the READMEs and public API of felan-tui-view, felan-tui-screen, felan-tui-editor and felan-tui-widgets first. felan-tui-view already holds the subagent transcript pieces this unit builds on: `subagents::types`, `subagents::transcript_components`, `subagents::completion_presentation` and `subagents::agent_transcript` (`AgentTranscript`, `AgentToolPresentation`). Three other tasks are writing felan-tui-forms, felan-tui-panels and felan-tui-dialogs now: do not depend on them.

Port apps/felan/src/subagents/agent-navigator.ts (857 lines): the navigator over the root agent and its subagents, its list and tree, the live transcript of the selected agent, status and usage lines, the keys it handles, steering and cancelling where it offers them, and how it follows live updates. Read how apps/felan/src/tui/screen.ts opens it and what it passes in. It uses parts of pi-coding-agent (find them under node_modules/.pnpm/@earendil-works+pi-coding-agent@1.7.0*/node_modules/@earendil-works/pi-coding-agent/dist) and `ExtensionContext['ui']` of @felan-ai/agent-core: port what the navigator calls, and where it takes the screen, the controller or a dialog, define the smallest trait or callback it needs and say in the report what the application must implement.

The navigator redraws on every streamed delta of the selected agent. Do not rebuild the list or the transcript for a delta that changes neither: follow how `AgentTranscript` caches, and update in place.

Recording: Node scripts in rust/crates/felan-tui-agents/cases/ import the built original (apps/felan/dist mirrors src) and drive the real navigator with scripts of updates and keys on a pi-tui `TUI` with a scripted terminal. rust/crates/felan-tui-screen/cases/record.mjs and record-alternate.mjs show how, and rust/crates/felan-tui-view/cases/ shows the theme setup and how to turn the server frames in rust/session-cases/reference*/ into presentation states. After every step record the rendered lines, and at the end the result. Use the recorded sessions that contain subagents (search the frames for the subagents extension's updates), and add generated ones: no subagents, one, many, nested to three levels, every status, long descriptions, an agent that finishes, fails or is cancelled while selected, a transcript longer than the viewport with scrolling, widths 40, 80 and 120, both Felan themes, every key the navigator handles. `cargo test` replays everything without Node.

Acceptance: `cargo-fmt fmt -p felan-tui-agents --check`, `cargo-clippy clippy -p felan-tui-agents --all-targets -- -D warnings` and `/opt/homebrew/bin/cargo test -p felan-tui-agents` pass, every recorded script replays with the same lines after every step and the same result, or is listed with its reason.
