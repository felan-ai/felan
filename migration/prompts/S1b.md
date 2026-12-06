You are working on unit S1b of the Rust port of Felan. Work only in the git worktree /Users/milkoslavov/workspace/felan-ai/felan-rust (not in the sibling directory `felan`). Read migration/AGENTS.md, migration/RULES.md, docs/rust/GLOSSARY.md and migration/README.md first. They are binding.

Claim session task T-D24201 first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason. Do not ask questions. Pick the most reasonable option, keep going, and record each assumption in the task result.

## Rules that matter most here
- You own only: the new file migration/research/main-sync-pi.md. Change no other file. Do not commit, stash, reset, check out or merge anything. Do not run pnpm install or pnpm build. Do not run cargo build or cargo test, other tasks will.
- No access to real services, no real credentials, never read ~/.felan or a .env file, never start a daemon or a client.
- Evidence only. Every statement about what code does cites a file and line, or a commit hash that `git cat-file -e` accepts. Where you could not find out, write that. Never guess and never fill a gap with what is usual.
- Write in plain whole sentences a reader new to the project can follow. No em dashes, no arrows, no bold labels with colons, sentence case headings. Keep identifiers, paths, commands and hashes exact.

## Budget and report
You have at most 90 assistant turns. Batch commands. By turn 78 stop reading and finish the file. A complete file about fewer items, with the unread items listed, is better than running out of turns.

## Task: what Pi 1.8.0 changes for the Rust crates that copy Pi
Felan builds on the Pi packages `@earendil-works/pi-*`. Main moved from 1.7.0 to 1.8.0 (commit db3ff284), and that is now merged into this worktree. Several Rust crates are ports of Pi code at 1.7.0: the terminal crates (`felan-tui-core`, `felan-tui-input`, `felan-tui-widgets`, `felan-tui-editor`, `felan-tui-markdown`, `felan-tui-screen`), the model adapters (`felan-models*`), the agent loop and session code (`felan-agent`, `felan-engine`, `felan-session`, `felan-compaction`, `felan-tools`), `felan-ext-mcp` and `felan-ext-codemode`. The user wants the Rust build to follow 1.8.0. Your file is the checklist the port units will work from, so a wrong "not ported, nothing to do" costs more than a wrong "check this".

Both versions are unpacked, compiled JavaScript with type declarations:
- /tmp/ra-out/sync/pi-1.7.0/<package>
- /tmp/ra-out/sync/pi-1.8.0/<package>
for pi-agent-core, pi-ai, pi-codemode, pi-coding-agent, pi-mcp, pi-schema, pi-telemetry and pi-tui. A first count of changed lines in `dist`, without source maps and declarations: pi-ai 414, pi-coding-agent 617, pi-mcp 449, pi-tui 63, pi-codemode 4, the others 0. Check the declarations (`*.d.ts`) and `package.json` of all eight too, since a changed type or dependency can matter. Read the changelog of each package if one is shipped.

For every changed file:
1. Read the diff (`diff -u`, ignoring `*.map`). Say what behaviour changed: an input that is handled differently, an output that differs, a request field, a default, a model list entry, an error text. Changes that only rename, reformat or move code are listed in one line as such.
2. Decide whether a Rust crate copies that code. The README of each crate and `migration/PORT_MAP.md` name the originals, and many Rust modules carry the name of the Pi file. Search the crates for function names, constants, header names, model ids and message texts from the changed lines. Give the Rust file and lines, or state that the code is not ported and why that is right (for example code Felan never calls: say how you know, by naming the Felan import or its absence).
3. Name what will show the difference: the recorder of that crate (`crates/<crate>/cases/record*.mjs` or the script its README names), or a session, command-line, ACP or tmux comparison under `migration/`. Say whether existing recorded cases reach the changed lines, or whether a new case is needed.

Two lists matter most and must be complete:
- Model catalog data in pi-ai (generated model lists, prices, context sizes, new or removed models, new providers). `crates/felan-catalog` and the adapters carry such data. Say exactly how the Rust side gets its catalog (generated from Pi at build time, recorded, or copied by hand) and what has to be regenerated.
- Every recorder in this worktree that imports a Pi package: `grep -rl "@earendil-works/pi-" crates migration --include=*.mjs --include=*.ts` outside node_modules. For each, the crate, the Pi modules it imports, and whether the 1.8.0 diff touches those modules. This list tells the port units which recordings to make again.

Also check `packages/agent-core/src/index.ts`, the one place where Felan composes Pi, for what it newly uses from 1.8.0 in commit db3ff284 (`git show db3ff284 -- packages/agent-core`).

## The file
`migration/research/main-sync-pi.md`: a short introduction (what it is, the versions, the date 2026-12-06), one section per package with a table (changed file, behaviour change, Rust file or "not ported" with the reason, what will show it, state "open"), the two complete lists, and a section "Port units" that groups the required changes into units by crate with scopes that do not overlap, each with its size.

## Final report
1. Per package: files changed, behaviour changes, how many of them the Rust crates copy.
2. The port units you propose, one line each.
3. What you could not determine.
