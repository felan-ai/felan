You are implementing unit L1f of the Rust port of Felan. Work only in the git worktree <worktree> (not in the sibling directory `felan`). Read migration/AGENTS.md, migration/RULES.md and docs/rust/GLOSSARY.md first. They are binding. Then read ADR-021, ADR-025, ADR-031, ADR-032 and ADR-033 in docs/rust/DECISIONS.md, and the table "Units of the last stage" in migration/MAP.md.

Claim session task T-2CCF17 first (TaskUpdate, status in_progress). At the end complete it with your verified result, or set it to blocked with the exact reason.

## Rules that matter most here
- You own only: scenario files and recordings under migration/session-cases (you may change and record again the 28 scenarios named below, and no other), and the provider fixture and README of migration/tools/session-compare (add a gate kind if one is missing, never change what an ungated scenario relies on). Do not edit Cargo.toml, migration/MAP.md, docs/rust/DECISIONS.md, migration/INCOMPATIBILITIES.md, migration/AGENTS.md, any other crate, any existing tool or recording, or any TypeScript source. Do not commit, stash, reset or check out anything. If you need a change elsewhere, do not make it. Report it.
- Other tasks work in this worktree at the same time. A new crate's Cargo.toml must be valid, with a compiling src/lib.rs, from its first write, because a broken manifest stops every cargo command in the workspace. Copy the package fields and `[lints] workspace = true` from an existing crate. Depend on a sibling crate that has no entry in `[workspace.dependencies]` with `path = "../<crate>"`. Use only `-p <your crate>` cargo commands, never `--workspace`.
- Build into `export CARGO_TARGET_DIR=/tmp/felan-rust-target/l1f CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0`, from rust/, as migration/AGENTS.md shows.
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

## Task: gate the last session scenarios that depend on timing
The session comparison (read migration/session-cases/README.md and migration/tools/session-compare/README.md first, all of both) is the gate of every daemon change. Two units before you (commits `7bdd90eb` for L1c and the one for L1e, read their messages and `git show --stat` them) gated scenarios on events: a scripted provider reply is released only after a named frame or tool result has arrived (`startAfter`, `after`), so the order of frames no longer depends on how busy the machine is. They did this only for the scenarios that had failed.

An audit then counted 28 scenarios that still have a scripted reply following a tool call without a gate: `s02`, `s04` and `restart-question` on host `m1`, three on `k12`, five on `k4`, three on `k7`, thirteen on `k8`, one on `packaged`. Two of them have failed once each on the TypeScript daemon against its own recording, both while a tmux catalog loaded the machine: `m1/s04`, and `k8/browser-authorize-deny` (`server-frames.jsonl:17:83`, a `branch.updated` where the recording has a `message.completed`).

Do this:
1. Make the list yourself: every scenario file of every host in which a reply follows a tool call (or a tool result, or a reply of a child) without a gate. Name the rule you used so the list can be made again. If your count is not 28, say which differ and why.
2. For each, add the gate that pins the order the recording already has, in the way L1c and L1e did. Prefer the gate kinds the fixture has. Add a kind only if none fits, with a test in the tool's test file.
3. Record each changed scenario again from the TypeScript daemon (the READMEs give the command per host; `k12` and `k19` have their own README and recorder). The recorder must capture twice and agree before it writes. Look at the diff of each recording: with a correct gate the only changes are those the gate explains. A recording that changes in another way shows a race that was recorded on its losing side before, or a mistake. Say which, per scenario.
4. No daemon change is expected and the daemon crates are outside your scope. If a scenario shows a real difference between the two daemons once gated, do not hide it with a gate or a rule: report it with the first difference and the place in both daemons.

Proof, one command at a time (the comparison uses a fixed /tmp directory per host: check `ps` for `session-compare/run.mjs` and `record.mjs` before each run and never run two at once):
- Build the release Rust daemon in the worktree itself (not from a copy: the llama.cpp command source holds the build path and the `k16` recordings fail otherwise).
- Every host on both daemons (`--daemon-cmd <your release daemon>` and `--daemon ts`). Both match every recording. Give the count per host and the total, and the total before your change.
- Each scenario you changed: five times in a row on both daemons while a release build loads the machine (`cargo build --release -p felan-cli` into a scratch target directory, removed afterwards), and once under `nice -n 19`.
- `node --test` passes for every test file under migration/tools/session-compare.
Do not run the tmux, command-line, ACP, performance or Linux container comparisons. Do not attach a debugger or any tool that asks for privileges to any process. A daemon that could not open its store stays alive in the blocked state and refuses a drain: end such a daemon of your own with SIGKILL, by its exact pid, and never a process you did not start.

Acceptance: the proof points above, and a report with one line per scenario: host, name, the gate added, and what changed in the recording.
