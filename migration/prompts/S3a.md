You are writing the checklist for the third sync of the Rust port of Felan with `main`. This is a source review. You write one file and change nothing else.

Work only in the git worktree <worktree> (branch `feat/rust-port`). Do not edit, build or run anything in the sibling directory `felan`. Read crates/AGENTS.md, migration/AGENTS.md and docs/rust/GLOSSARY.md first, then `migration/research/main-sync2-felan.md`, which is the checklist of the previous sync and the model for yours: same sections, same table columns, same plain sentences.

## The range
`92bcfcc8..4706dedd` on `main`, 13 commits. The port's TypeScript tree is identical to `92bcfcc8`. Read the original only through git, from the port worktree: `git --no-pager log 92bcfcc8..4706dedd`, `git --no-pager show <commit>`, `git --no-pager diff 92bcfcc8 4706dedd -- <path>`, `git --no-pager show 4706dedd:<path>`. Use the commit `4706dedd` by its hash, not the name `main`, because `main` moves. Do not check anything out.

## What you own
Only the new file `migration/research/main-sync3-felan.md`. Do not edit any other file, do not commit, do not run pnpm, cargo builds, daemons, clients or comparisons. Do not use the session task tools: the task graph is full, your final message is the report.

## What the note must contain
1. One section for each of the 13 commits, in order, oldest first. Say in two or three sentences what a user or a client sees differently after the commit. Then one table row for each change in behavior, with the columns of the previous checklist: Change, Group (`Must change`, `Already equal`, `Tests or docs only`, `Deferred`), TypeScript lines (file and lines at `4706dedd`), Rust files (the file and lines of the port that hold the corresponding behavior today, found by reading the port), What will show it (an existing recorded case, scenario or test that should change, or the new case that is needed), State (`open`).
2. The Voice client itself is the subject of another note (`migration/research/voice.md`, written at the same time by another agent). Do not inventory `packages/voice/**`, `apps/felan/src/voice/**`, `apps/felan/src/tui/voice.ts` or `apps/felan/src/providers/host-voice.ts`. You do cover everything else those commits changed: `packages/session-protocol/**` (the new `voice.ts`, `commands.ts`, `config.ts`, `envelopes.ts`), `apps/daemon/**`, the other files of `apps/felan/src/**` (command line, client application, build mismatch and relaunch, providers, TUI commands, dialogs, keybindings, run, screen), every changed extension package, `scripts/**`, the workflows, and user documentation that describes behavior.
3. A section "Protocol and contract": every change to the session protocol (new commands, fields, capabilities, envelopes, limits, version numbers) with the file of `contract/protocol-v1/` and of `crates/felan-protocol` that must follow, and whether an old client or an old daemon still interoperates.
4. A section "Versions and dependencies": every `package.json` version that changed, every dependency that changed in `pnpm-lock.yaml` and matters at runtime, whether any `@earendil-works/pi-*` package changed, the pinned `agent-browser` version, and where the port holds each of these constants today (grep the port for the old value).
5. A section "Recordings that will no longer match": for each group of changes, the recorded cases, scenarios and hosts under `migration/` and `crates/*/cases` or `crates/*/tests` that will stop matching the original at `4706dedd`, as a prediction from the source, with the reason. Say which are predictions you are unsure of.
6. A section "Units": a proposed split of the `Must change` rows into units that can run at the same time, each with the crates and directories it owns (disjoint between units), what it depends on, and a size estimate (small: under 200 lines of Rust, medium: under 800, large: more). Deferred by the user and to be listed as such without a unit: `/fusion` and `packages/ext-fusion`, JavaScript Pi extensions, Windows, the cloud host and `felan-platform`.
7. A last section "Not determined", with what you could not settle from the source.

Be exact: every claim about the original names a file and lines at `4706dedd`, every claim about the port names a file and lines in the worktree. Do not guess what the port does. Read it.

## Budget and report
You have at most 70 assistant turns. Batch commands. By turn 58 stop reading and finish the note. Your final message: the path of the note, the count of rows by group, the proposed units in one line each, and what is not determined.
