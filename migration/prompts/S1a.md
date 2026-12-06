You are working on unit S1a of the Rust port of Felan. Work only in the git worktree /Users/milkoslavov/workspace/felan-ai/felan-rust (not in the sibling directory `felan`). Read migration/AGENTS.md, migration/RULES.md, docs/rust/GLOSSARY.md and migration/README.md first. They are binding.

Claim session task T-0EB28A first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason. Do not ask questions. Pick the most reasonable option, keep going, and record each assumption in the task result.

## Rules that matter most here
- You own only: the new file migration/research/main-sync-felan.md. Change no other file. Do not commit, stash, reset, check out or merge anything. Do not run pnpm install or pnpm build. Do not run cargo build or cargo test, other tasks will.
- No access to real services, no real credentials, never read ~/.felan or a .env file, never start a daemon or a client.
- Evidence only. Every statement about what code does cites a file and line, or a commit hash that `git cat-file -e` accepts. Where you could not find out, write that. Never guess and never fill a gap with what is usual.
- Write in plain whole sentences a reader new to the project can follow. No em dashes, no arrows, no bold labels with colons, sentence case headings. Keep identifiers, paths, commands and hashes exact.

## Budget and report
You have at most 90 assistant turns. Batch commands. By turn 78 stop reading and finish the file. A complete file about fewer items, with the unread items listed, is better than running out of turns.

## Task: what the ten commits on main need in the Rust port
The port branch started from commit 6936aa85 of main. Main has ten commits since then, and they are now merged into this worktree (merge commit 003a09a4). The Rust crates under `crates/` still copy the TypeScript behaviour of 6936aa85. The user wants every fix on main to hold in the Rust build too. Your file is the checklist that the port units will work from, so a wrong "nothing to do" costs more than a wrong "check this".

The commits, oldest first:
- 5037eae2 fix: cap the foreground bash wait at 600 seconds and state its unit (BUG-496)
- e0f148f0 fix: give the packed PTY smoke a time-based exit wait on Windows
- b644dff8 fix: unload finished subagents and stop per-session savings rescans
- 77ce3c09 fix: ignore key releases for tui shortcuts
- db3ff284 chore: upgrade Pi runtime to 1.8.0 (only the changes in Felan's own files; another unit reads the diff of the Pi packages themselves)
- b8d5446e fix: stop re-parsing finished subagent transcripts on every child turn
- 109abfbe feat(ext-antigravity): add session files and tool bridge tests
- b92ba8b8 fix: keep paging the subagent list while running subagents change
- b4f8b0a3 fix: restart the daemon without interrupting running work
- 0116c53a fix(ext-antigravity): run only the tests Windows can run there

For each commit:
1. Read it with `git show <hash>` (use `--stat` first, then the files). Say in two or three sentences what a user or a client saw before and sees after.
2. Find the Rust code that copies each changed TypeScript file. `migration/PORT_MAP.md` and the README of each crate name their originals. Search the crates for the function names, message texts and constants the commit touches.
3. Put each behaviour change in one of four groups, with the evidence:
   - The Rust build already behaves the new way. Cite the Rust lines, or the test that shows it.
   - The Rust build copies the old behaviour and must change. Name the Rust files and functions, and the TypeScript lines that define the new behaviour.
   - The change does not apply to the Rust build. Say why (a Node memory problem that the Rust design does not have, a packaging script of the TypeScript build, a test of TypeScript code only). For a performance fix this needs proof from the Rust code, not an assumption: three of these commits fix work the TypeScript daemon repeated (finished subagents kept loaded, savings rescanned per session, finished subagent transcripts parsed again on every child turn), and a port that copied the old code faithfully repeats that work too.
   - New behaviour to port.
4. For every change that the Rust build must take, name what will show the difference: a host and scenario of `migration/session-cases`, a case of `migration/cli-cases` or `migration/acp-cases`, a scenario of `migration/tools/tui-compare`, or a recorder `crates/<crate>/cases/record*.mjs`. Say whether an existing recording changes when it is recorded again from the merged TypeScript build, and whether a new scenario is needed because nothing covers the change.

Three commits need more:
- 109abfbe adds `@felan-ai/ext-antigravity` to `apps/felan/src/host.json`, the default host. `crates/felan-daemon-bin` composes the Rust host and `migration/INCOMPATIBILITIES.md` I-020 describes what happens with an unknown extension name. Find out and state what the Rust daemon does today with the merged host.json (read the code that reads it, including how the file is embedded). Describe the extension: what it registers (provider, models, tools, commands, settings), which external program it runs, what it stores, and what a session sees when that program is not installed. `crates/felan-ext-claude-code` is the port of a similar extension; say what of its structure a port of ext-antigravity can follow, and give the size of the work in source lines per TypeScript file.
- b4f8b0a3 changes how the daemon restarts. The Rust build is one binary with its own launch and update path (ADR-033 in docs/rust/DECISIONS.md, `crates/felan-client/src` for launch, `crates/felan-daemon-bin`, `packaging/update.md`). Map each part of the commit to that design.
- db3ff284 touches 54 files. Separate version and manifest changes from changes of behaviour in Felan's own code, and list only the second kind in detail.

Also report anything in the merged tree that makes a statement of `migration/AGENTS.md`, `migration/PORT_MAP.md` or `docs/rust/DECISIONS.md` untrue (a Pi version, a path, a count of extensions).

## The file
`migration/research/main-sync-felan.md`: a short introduction (what it is, the commit range, the date 2026-12-06), then one section per commit with a table of its behaviour changes (change, group, TypeScript lines, Rust files, what will show it), then a section "Port units" that groups the required changes into units with file scopes that do not overlap, each with its size and the checks that prove it, in the order they should run. Leave a last column "State" in each table with the value "open".

## Final report
1. The number of behaviour changes per group.
2. The port units you propose, one line each.
3. What you could not determine.
