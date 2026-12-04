You are implementing unit V1b of the Rust port of Felan. Work only in the git worktree /Users/milkoslavov/workspace/felan-ai/felan-rust (not in the sibling directory `felan`). Read rust/AGENTS.md, rust/RULES.md and rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in rust/DECISIONS.md, and the table "Units of the last stage" in rust/MAP.md.

Claim session task T-738053 first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: the new crate rust/crates/felan-tui-forms. Do not edit rust/Cargo.toml, rust/MAP.md, rust/DECISIONS.md, rust/INCOMPATIBILITIES.md, rust/AGENTS.md, any other crate, any existing tool or recording, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <your crate>` cargo commands, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/v1b CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from rust/, as rust/AGENTS.md shows.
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

## Task: felan-tui-forms
Felan's TUI is built on pi-tui, which is ported and committed in six crates you build on without changing them: felan-tui-core, felan-tui-input, felan-tui-widgets, felan-tui-editor (Editor, Input, autocomplete, SettingsList), felan-tui-markdown and felan-tui-screen (the `Tui` runtime with main and alternate screen, focus, overlays). felan-client holds the session client and `ui.rs` (`GenericUiDriver`, `present_ui_form`, `present_ui_element`, `ui_text`). felan-tui-view holds the theme, the transcript and `client::presenters` (`prepare_interaction`, `InteractionDialog`), and `AgentToolPresentation`. felan-ext-ask-user holds the form data (`data.rs`, `normalize.rs`). Read the READMEs and public API of felan-tui-view, felan-tui-editor, felan-tui-widgets and felan-tui-screen first.

Port, in this order, and keep the crate compiling at every step:
1. apps/felan/src/tui/ask-user-preferences.ts (19 lines) and apps/felan/src/tui/renderers/ask-user/single-select-layout.ts (157 lines).
2. apps/felan/src/tui/renderers/ask-user.ts (1,452 lines): the form component with single select in both layouts, multiple select, freeform answers, the optional comment, the wizard of up to four questions with headers and navigation, inline and overlay display, the overlay and comment toggle keys, the timeout, cancellation, `createTuiAskUserPresenter`, `presentAskUserForm`, and `askUserToolPresentation` (the tool block in the transcript).
3. apps/felan/src/tui/generic-ui.ts (106 lines): `createGenericTuiDriver`, as an implementation of felan-client's `GenericUiDriver`.

The original talks to its host through `InteractionPresenterUi` and `ExtensionContext['ui']` (`custom`, `onTerminalInput`, `notify`, `select`, `input`). The implementation is `TerminalDialogs` in apps/felan/src/tui/dialogs.ts, which a later crate (the application) ports. Define the host as a trait in this crate with exactly what the form uses, and say in the report what the application must implement. Do not port dialogs.ts, interactions.ts, the controller or the screen.

Not blocking, and synchronous where the original awaits only to yield: the form is a component that takes keys and renders lines. Completion is a callback or a channel, never a sleep or a poll.

Recording: Node scripts in rust/crates/felan-tui-forms/cases/ import the built original (apps/felan/dist mirrors src) and drive the real component with key scripts. rust/crates/felan-tui-screen/cases/record.mjs and record-alternate.mjs show how to drive pi-tui with a scripted terminal, and rust/crates/felan-tui-view/cases/ shows the theme setup. Use the original `TerminalDialogs` as the host if it can be built without a daemon, otherwise the smallest host that mounts the component, and say which. After every key record the rendered lines, and at the end the answer or the cancellation. Record at widths 40, 80 and 120, both Felan themes, inline and overlay, both single-select layouts, and include: one question of every kind, a wizard with four questions and back and forward navigation, options with long descriptions that wrap, a context text with Markdown, freeform text with editing keys and a paste, the comment toggled on and off, a custom toggle key from the config, the timeout firing, Escape and Ctrl+C at every stage, an answer that fails validation, and for generic-ui every driver method. Take real forms from the server frames in rust/session-cases/reference*/ (search for `ask_user`) and add generated ones for what they lack. `cargo test` replays everything without Node.

The transcript recording `reference-k4/execution-steer/final` in rust/crates/felan-tui-view/cases/ holds 24 renders of the `ask_user` tool block that felan-tui-view cannot draw. Add a test in your crate that reads that recording (do not change it), prepends your tool presentation as the felan-tui-view README describes, and matches those renders byte for byte.

Acceptance: `cargo-fmt fmt -p felan-tui-forms --check`, `cargo-clippy clippy -p felan-tui-forms --all-targets -- -D warnings` and `/opt/homebrew/bin/cargo test -p felan-tui-forms` pass, every recorded key script replays with the same lines after every key and the same answer, or is listed with its reason, and the 24 tool block renders match.
