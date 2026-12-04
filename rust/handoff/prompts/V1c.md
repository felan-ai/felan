You are implementing unit V1c of the Rust port of Felan. Work only in the git worktree /Users/milkoslavov/workspace/felan-ai/felan-rust (not in the sibling directory `felan`). Read rust/AGENTS.md, rust/RULES.md and rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in rust/DECISIONS.md, and the table "Units of the last stage" in rust/MAP.md.

Claim session task T-0A80BB first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: the new crate rust/crates/felan-tui-panels. Do not edit rust/Cargo.toml, rust/MAP.md, rust/DECISIONS.md, rust/INCOMPATIBILITIES.md, rust/AGENTS.md, any other crate, any existing tool or recording, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <your crate>` cargo commands, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/v1c CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from rust/, as rust/AGENTS.md shows.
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

## Task: felan-tui-panels
Felan's TUI is built on pi-tui, which is ported and committed in six crates you build on without changing them: felan-tui-core, felan-tui-input, felan-tui-widgets, felan-tui-editor, felan-tui-markdown and felan-tui-screen. felan-tui-view holds the theme, the transcript, the presenters and the top-level renderer files, and left a seam for every panel: read its README ("Use from the application") and `src/renderers/` (`powerline_inputs`, `panel_actions`, `prepare_prewalk`, `prewalk_answer`, `PromptHistoryPages`, `AgentTranscript::set_message_presentation`) first. felan-client holds `ui.rs`. The extension crates hold the data each panel shows: felan-ext-powerline (`data.rs`, `presentation.rs`), felan-ext-insights (`data.rs`, `view.rs`), felan-ext-tasks (`data.rs`), felan-ext-prewalk, felan-ext-background-bash (`data.rs`, `view.rs`), felan-ext-prompt-history (`view.rs`). felan-cli/src/savings.rs holds the savings command: read it to see what of apps/felan/src/savings is already ported, and do not depend on felan-cli. Another task is writing felan-tui-forms now: do not depend on it.

Port the panels, in this order, and keep the crate compiling at every step. Each is a component that takes data and keys and renders lines:
1. Powerline: apps/felan/src/tui/renderers/powerline/ (colors.ts, config.ts, symbols.ts, segments.ts, footer-renderer.ts, projected-footer.ts, 748 lines). It is on screen all the time, so it comes first.
2. Tasks: tui/renderers/tasks/tasks-overlay.ts (444 lines) with what tasks.ts registers.
3. Processes: tui/renderers/processes/completion-message.ts and process-view.ts (291 lines) with what processes.ts registers.
4. Plan review: tui/renderers/prewalk/plan-review.ts (456 lines).
5. Prompt history: tui/renderers/prompt-history/picker.ts (467 lines).
6. Insights: tui/renderers/insights/charts.ts and panel.ts (396 lines).
7. Savings: tui/renderers/savings/panel.ts (325 lines), and of apps/felan/src/savings/dashboard.ts and data.ts whatever the panel needs that no crate you may depend on has. If felan-cli holds it and you need it, port it again here and report the duplication. Do not edit felan-cli.

Not in this crate: opening and closing a panel, the screen, the controller, commands, dialogs, navigators and the ask-user form. Where the original takes `ExtensionContext['ui']` or a TUI handle, define the smallest trait or callback the panel needs and say in the report what the application must implement.

Rendering is on the hot path for the powerline: no allocation of the whole footer per segment, cache by width and input revision where the original recomputes.

Recording: Node scripts in rust/crates/felan-tui-panels/cases/ import the built original (apps/felan/dist mirrors src) and record rendered lines at widths 40, 80 and 120 with both Felan themes, and for the interactive panels (tasks overlay, plan review, prompt history picker, process view, insights and savings panels) key scripts with the lines after every key and the final result. rust/crates/felan-tui-screen/cases/record.mjs shows how to drive pi-tui with a scripted terminal, and rust/crates/felan-tui-view/cases/ shows the theme setup and how to turn the server frames in rust/session-cases/reference*/ into presentation states. Take the inputs from those frames (powerline status, task lists, plan reviews, process lists, insights and savings views, prompt history pages) and add generated inputs for what they lack: every powerline segment and symbol set and every config option, empty and very long lists, wide and multi-line text, every status, scrolling past the viewport, every key each panel handles, and narrow widths where segments are dropped. `cargo test` replays everything without Node.

Acceptance: `cargo-fmt fmt -p felan-tui-panels --check`, `cargo-clippy clippy -p felan-tui-panels --all-targets -- -D warnings` and `/opt/homebrew/bin/cargo test -p felan-tui-panels` pass, every recorded render and key script replays byte for byte or is listed with its reason, and the report lists per TypeScript file whether it is fully ported, partly ported or left for the application.
