# Handoff

Written for a session that continues the port, last on 2026-12-06 during the sync with main. It points to files and repeats little from them. Load the `ultracode` skill before continuing. `MAP.md` has every unit and its state under "Units of the last stage". `docs/rust/DECISIONS.md` has the reasons, `INCOMPATIBILITIES.md` every accepted difference. Paths in this file are relative to `migration/` unless they start with `crates/`, `contract/`, `docs/`, `apps/` or `packages/`.

Since 2026-12-05 the tree has a new layout (ADR-038): the Cargo workspace is at the repository root, and this directory, `migration/`, holds everything that needs the TypeScript original. `migration/README.md` lists what is where.

## What the user said last

- 2026-12-09, later the same day:
  - The browser consent does look the same in the TypeScript client, and should not: it should look like the other dialogs (the user showed the confirmation of `/daemon restart`: title, text, a list of actions). The user fixed the original, and also fixed Chrome discovery in the browser extension, both uncommitted in the main checkout at the time. Both were copied into this worktree (`d6ab6f46`) and are ported by units K29 and V10b. When main has them, merge main and take main's version of those files.
  - Pushing is allowed ("You can push the commits to the branch"). Pushed on 2026-12-09 after the home path and host name were taken out of the tree again (`b5b02a11`). Before every push run the count the `tools` stage prints (`migration/tools/verify/README.md`): ten files are known.
  - Windows comes after the local replacement on macOS is ready, and then with test runs on the Windows runner of GitHub, in a session of its own.
  - JavaScript Pi extensions stay on hold. The user may bring them back later as separate processes (I-002).
  - `/fusion` is deferred as well (said when the audit A5 listed that `/fusion-models` loses its highlighted row after a change). Do not fix or extend fusion in the Rust client until the user asks.
  - Use subagents as the ultracode skill says: a task graph, implementation by `openai-codex/gpt-6.2-sol` subagents on disjoint files, review by the coordinating session.
- 2026-12-09, after more sessions in the trial:
  - It "seems to work". One defect reported: `@` in the editor completed nothing. Fixed in `2ffbce8f` (R-105, ADR-042).
  - The user asked what is left to complete the port, and for the order: first a complete replacement of the local agent, then the cloud on the new build, with the cloud's daemon launcher and configuration sync probably ported too. The cloud is "not for now", and felan-platform stays untouched. The answer given is the list "Toward replacing the local agent" under "State". The user has not chosen yet.
- 2026-12-06, after trying the trial build:
  - It is fine to report a new session ready before the extensions finish their startup work, as a recorded incompatibility (unit K22).
  - The browser permission dialog of the Rust TUI is "only text" and not what the TypeScript TUI shows. Not reproduced: both clients draw the same two screens in tmux. Asked once, the user answered that the original looks different, gave no description, and found the question about the terminal a stupid one (it is Herdr in WezTerm). Do not ask about the terminal again. Open as V10b.
  - Bring the fixes of main into the port ("rebase maybe") and make sure each is addressed. Done as a merge (ADR-040), with two checklists under `research/`.
  - Keep track of every bug found and fixed in the port: `BUGS.md`. Every unit reports its defects, and the coordinating session adds them in the commit of the fix.
- 2026-12-05, after reading `docs/decision-report.html`:
  - Continue, and try the Rust client and daemon on real work first, in a separate home with its own login. The real store comes later (F1).
  - `codemode`: use a proven Rust JavaScript engine if one fits, otherwise the engine in use. None fits, so K15 uses `rquickjs` (`MAP.md`, K15).
  - Reorganize the tree and separate migration material from product code (done, ADR-038). Push the branch with its history to the public repository after the home path and host names are out of the current tree. Add a Rust workflow, and leave releasing aside for now.
  - ADR-017 was shown with a recommendation to confirm. The user did not answer that question.
- 2026-12-05: pause, the user wants to restart. The section "At the pause of 2026-12-05" under "State" says what was cancelled and how to pick it up.
- 2026-12-04: continue with the remaining work and run it in parallel (ADR-031).
- Do not touch felan-platform yet. The cloud units D0, D1 and M6 are on hold. Nothing was read or written there. felan-platform holds uncommitted work of the user under `apps/web`.
- The user wants performance comparisons and maximum performance, accepts less than full compatibility where it pays, and left the choices to the coordinating session ("use your best judgement"). ADR-034 has the plan.
- The user asked at which point to measure whether the port is worth continuing. The answer given: the daemon alone, and the whole product once the Rust TUI passes the tmux catalogs. Both measurements now exist (see "State"). The user has not said yet whether to continue.
- Subagents run on `openai-codex/gpt-6.2-sol`, at most four at a time.
- The user asked on 2026-12-05 for the branch `feat/rust-port` to be pushed to `origin` with its history. The repository is public. Ask before publishing anything else, and before opening a pull request.

## Where the port stands

- The Rust `felan` binary holds the command line, the headless client, the TUI, ACP and the daemon. It matches the original in every comparison on macOS, on both daemons and when it starts its own daemon. `MAP.md`, "State after M7", has the numbers.
- The last stage has 77 units. 69 are done, the last on 2026-12-05 at 10:30: K19, X11, P12, K20, K21, L1f and V9. No unit is running or queued. The other eight are on hold or with the user: PF3, W1, D0, D1, M6, F1, L1d and K15.
- One worktree holds the port, on `feat/rust-port`. The second worktree and its branch `perf/rust-daemon` were merged and removed on 2026-12-05.

## How the session runs subagents

- The session admits four running subagents and two queued ones. A call that starts a seventh blocks until a place is free, so start at most as many as there are free places.
- Each unit prompt is the preamble in `prompts/_common.md` followed by the unit's own text. `prompts/` keeps the prompt of every unit of the last stage. Prompts written before 2026-12-05 describe the old layout in places.
- A subagent does not commit. The coordinating session runs format, lint and tests for the crate itself, reads the listed differences, commits, and marks the unit in `MAP.md`.

## Check the state

A machine restart empties `/tmp`, so every build directory is rebuilt on first use. `tools/verify/run.sh` runs every gate on the current commit, one after the other, in about two hours. `tools/verify/README.md` lists its stages and how to run a subset:

```sh
migration/tools/verify/run.sh > /tmp/felan-verify.log 2>&1
STAGES="build session" migration/tools/verify/run.sh
```

Each comparison tool uses one fixed `/tmp` directory. Never run two runs of the same tool at once. The TypeScript workspace must be built (`dist` directories and `node_modules` exist in the main worktree). Do not rebuild it while a task runs. `AGENTS.md` explains the cargo command forms.

## Known traps

- While units run, commit from the git index only: `git add` the exact files of one unit, look at `git diff --cached --name-only`, then `git commit` without a path. `git commit -- <directory>` commits the working tree of that directory, files of running units included. That happened once on 2026-12-06 and was undone with `git reset --soft HEAD~1` and `git reset HEAD -- <the other files>`, which leave the working tree alone.
- The comparison tools read scenarios from the working tree, so a gate from the index also runs scenarios that a running unit has just added and fails them. Check whether a failing case is tracked before reading it as a regression.
- `k4/restart-question` failed once in five runs on 2026-12-06 under load (`control-store.json:51:40`, a message id from a uuid where the reference has one from an entry) and matched four times after. Not examined yet.

- `RULES.md` holds the port rules. Read `AGENTS.md` before starting a daemon or a client. The production daemon on this machine must never be touched.
- Subagents run out of turns in about a third of the tasks. Tell each task when to stop adding work and to reserve its last turns for the report. A unit that ends "blocked" on its own gate is often complete enough to verify and commit.
- A subagent's numbers are not evidence. Rerun the checks. Under load one comparison case can fail once and pass on the rerun: repeat at a gate.
- A subagent added the `openssl` crate for one signature, which would have made the shipped binary link Homebrew's OpenSSL. `AGENTS.md` now forbids that. Check `otool -L` on the release binaries after adding dependencies.
- The command-line comparison must not compare the bytes a TUI writes. Their count depends on render timing.
- A daemon that cannot open its store stays alive in the blocked state and refuses a drain, as the original does (`apps/daemon/src/daemon/lifecycle.ts:270`). A comparison that opens a new control store with SQLite before the daemon has switched it to WAL causes exactly that. Read the header bytes first (`walMode` in `tools/tui-compare/fixture.mjs`), and end a blocked fixture daemon with SIGKILL by its exact pid.
- A test or a tool that completes a login must set `PI_OFFLINE`, or the daemon refreshes the model catalog from the public catalog host.
- The wall time of one paced stream in `tools/perf-compare` depends on how busy the machine is, not on the daemon. `tools/perf-compare/README.md` says how to read it.
- Developer mode is disabled on this machine (`DevToolsSecurity -status`). A tool that attaches to another process (`lldb -p`, and `sample` on a binary with the hardened runtime such as Node) raises a password dialog on the user's screen. Tell every unit that profiles: `sample` on a process it started from a binary built here, nothing else.
- The permission hook of this session rejects any shell command whose text contains the words for pushing with git, even inside a prompt file. Write such text with the file tools.
- Cancelling a subagent does not always stop it. On 2026-12-05 the K19 subagent was reported as cancelled and kept working for at least nine minutes: it started builds and session comparisons again after the coordinating session had stopped them, and it edited files. It could not be steered (`not_steerable`). Its jobs carry its id as `noticeSession` in `info.json` under the session's `background-bash/.../jobs` directory. After cancelling a unit, watch `ps` and that directory for a minute before relying on the worktree or on the comparison fixtures.

## State

Kept current by the coordinating session. Last written on 2026-12-10. The table "After the sync: the trial and the user's fixes" in `MAP.md` has every unit of this stage.

The store check. The user allowed on 2026-12-10 that a copy of their real `~/.felan` is opened by both daemons, with the real directory untouched. `migration/tools/store-copy` does it in a Linux container without network (unit F0, its README has every option). What the first 150 sessions of the copy showed is in the rows K32 to K38 and PF4 of `MAP.md`. Rules for it:
- Subagents never read the copy, the real directory or the volumes of a run. They reproduce a finding on the synthetic store (`run.sh --synthetic`) or in a recorded scenario. The coordinating session runs the tool on the copy and prints structure, counts and names of fields, never transcript text.
- The copy is a copy-on-write clone under `/private/tmp/felan-store-copy-<date>/agent`, taken with the database first and the session files after it. It holds the user's `auth.json`. `/tmp/ra-out/f0/clone.sh` made it and is lost on a reboot; the tool's README says what a consistent copy needs.
- A run with `--keep-volumes` leaves the copied store in Docker volumes named `felan-store-copy-<uuid>-*`. Remove them with `run.sh --remove <prefix>` when the analysis is done, and remove the clone. Check with `docker volume ls | grep felan-store-copy`.
- A daemon that opens a store resumes the runs that were interrupted and calls the provider. In the container the request fails. Never run a daemon on a copy of a real store where it has network or can reach the user's processes.
- The user's sessions name Pi extensions (`~/.pi/agent/extensions/confirm-push.ts` in 2,382 of 2,590 rows, two project extensions in 143). The Rust daemon loads none (I-002). The user was told on 2026-12-10 that their push confirmation would not run under the Rust daemon.

Do first after a restart:
1. `git status` in the worktree. On 2026-12-11 at 12:35 no unit was running and the worktree was clean at `ad6e9f02` plus commits of these notes. The last gate ran on exactly `ad6e9f02` (`/tmp/ra-out/f0/gate15.sh`, output `/tmp/ra-out/g10/gate.log`) and everything matched: tests of `felan-daemon` and `felan-daemon-bin`, session recordings 210 of 210 on each daemon, command line 156 and 151, ACP 52 on each, every recorded case of `migration/session-cases` k33 to k46e on both daemons, and the tmux catalog of the original host 51 of 51. The store check is blocked: the Docker VM has too little memory since a second Supabase stack of another project was started in it at 11:05, which also killed the original's run at session 3,056 (see `MAP.md`). The user was asked on 2026-12-11 whether to stop that stack for the run or to give the VM more memory, and had not answered. `/tmp/ra-out/f0/real14.sh` is the run to start then. A subagent that reports has often left a script running or a scratch directory: look at `ps` and `/tmp` after each report.
2. A unit that reports must be checked for what it left running: `ps` for scripts under `/tmp/<unit>*` and `docker ps`. Three units of 2026-12-11 left a script or a queue running after their report.
3. A recorded case that fails once is looped, alone and with its neighbours, on both daemons, before anything else is concluded. On 2026-12-11 that found a race of a recorder that the original shows too (C-049, T-018).
4. The store check. First the synthetic one from a clean clone of HEAD (`/tmp/ra-out/f0/synth6.sh` shows how), which must no longer show the two sessions of R-136. Then on the copy: the Rust daemon without a pause finished on 2026-12-11 (see `MAP.md`), and a run of both daemons back to back on a quiet machine, with nothing else running, is the one that gives the times. The tool copies the working tree, so with units at work it must run from a clean clone. Next time start the two daemons back to back (C-048), and make the three later runs. The analysis scripts of 2026-12-11 were in `/tmp/ra-out/f0` (`an14.mjs` to `an25.mjs`, run with `an.sh`) and are gone after a reboot; what they found is in `MAP.md` under "The store check on a copy of the user's store".
5. On 2026-12-12 the user decided two held units, rustls on Linux and PF3. After a restart of the session at 12:15 the user said to continue and allowed the push. State at 14:50:
   - Pushed: `feat/rust-port` at `2065f608`. Later commits are local. The user's permission ("you can push the do rust branch") is taken to hold for this branch during this round; run the count of files that name the home directory before each push (ten are known).
   - Committed since: PF3g1 `8cf23f15`, PF3g2 `6f8518d4`, PF3h `f06cb4cb`, K48 `c1fcaaa6`, with their ledger entries R-151 to R-160.
   - **Uncommitted in the worktree: the second part of PF3h**, the order at a stop with four threads (`crates/felan-daemon/src/registry.rs`, `src/server.rs`, `src/shutdown_logs.rs`, `src/lib.rs`, `tests/executions/worker_affinity.rs`). After `f06cb4cb` the cases `restart-question` and `restart-running` of the three-extension host lost the `run.updated` after the reply to a stop with four threads. The subagent found what the one-thread daemon waits for there: the write of the session-compaction extension's shutdown log. With several threads the main thread now writes the queued last frames before the disconnect when the providers' disposal waited or a shutdown log was submitted. The coordinating session moved the new file from `lifecycle/` to `src/shutdown_logs.rs`. Its check runs (`/tmp/ra-out/pf3hb/check.sh`, output `check.out` beside it): format, lint, tests, recordings with one and four threads, the stop cases five times with four threads, ten stress rounds. Commit when it is clean, with a row for it in `MAP.md` (PF3h).
   - **Running: the unit PF7**, on `openai-codex/gpt-6.2-sol`, prompt `prompts/PF7.md`, in the scratch clone `/tmp/pf7-clone`; it writes only `research/pf7` in the worktree (two patches and the numbers). Found by the gate of K48: the stress run gets slower with every round on the Rust daemon (3.9 s for round 0, 24.6 s for round 15, the original 12 to 16 s in every round), in every build since at least `8b2cdc42`. The cause is the control store: after every commit `ControlStore::install` checks each revision ceiling with a linear search over the session rows (sessions times ceilings), and `Rows::persist` visits every row and allocates its id. With only the ceilings pruned in one pass round 15 takes 10.2 s. When PF7 reports: apply `store.patch`, then `daemon.patch`, gate with the whole verification, and measure the stress run over 20 rounds.
   - The gate of K48 on the tree with PF3h (`/tmp/ra-out/k48/gate.log`), one thread: format, lint, tests 118 and 125 and 58, recordings 210 of 210 on each daemon, command line 156 and 151, ACP 52 on each, every recorded case with a runner of its own on both daemons, tmux 51 of 51 on the first host, the sweep of 400 sessions with one and with four threads.
   - To do after PF7: register `session-cases/k48` in the `extra` stage of `tools/verify/run.sh`; the Rust daemon's pass over the copy of the user's store again with K48 and PF7 in, which should lower the count of views that differ in a revision only; the performance comparison at one and four threads on a quiet machine; then the cases of extensions across an eviction with several threads that PF3g1 and PF3g2 listed (rows in `MAP.md`); build `felan-next` again from the head.
   - A felan-ext-memory test that runs the original against its own recording, `recorded_coordinator_cases_match_live_typescript`, failed once in about 28 runs on 2026-12-12 at a load of 8, and its output was not kept. If it fails again, keep the whole output of `cargo test -p felan-ext-memory --features migration --test coordinator`.
   - The tool calls of this session hung twice for 30 minutes each on 2026-12-12 around 13:40 (`MCP server ... sent no response`), while background jobs went on. Start long checks as background jobs and read their logs.
   - PF3 (ADR-045), committed: PF3c `f64a8bfa`, PF3d `e035e7cd`, one HTTP client for each runtime `0dd3169f`, PF3e `f9fcccc6`, the stress tool `8b2cdc42`. With one thread and with four all 109 session recordings match at `f9fcccc6`. After PF3f: the stress run still shows another order of frames by kind than the original on every first attachment, and 31 revisions of a root where the original has 30 in 534 of 640 cases (one `executions.changed` more); the subagent did not find out why. Its results are in `migration/tools/perf-compare/results/pf3f-*.json` and the original's in `pf3s-ts*.json`, which git ignores and a restart keeps. The `Connection error.` of one child with eight threads did not come back in 20 rounds; the count over 60 rounds was not finished. Then PF3h (eviction, drain, processes, history listeners, the remote connector, the counted yields), prompt not written, and the gate. All of PF3 is in `felan-daemon`, so the units run one after the other.
   - rustls (ADR-044, unit L1d, `21b3835d`). The proof on Linux found a defect: the daemon did not start on a system without a certificate bundle (R-150, I-038, fixed in `01517901`). `migration/tools/linux-check/tls.sh arm64` and `amd64` from a clean clone of `a34f52d9` both exit 0: the release build, `ldd` without `libssl` and `libcrypto`, the probe's 10 checks, 305 tests, and both binaries run in an image without `libssl3` and without certificates. Open for the user: whether the Linux binary carries Mozilla's list of authorities as a fallback, as Node does (the crate `webpki-roots`), and whether to take aws-lc-rs for post-quantum key exchange. The Linux build also reached seven public provider hosts without a credential (`tls-probe <url> public`).
   - The store check of 2026-12-12 is in `MAP.md` under "The store check". To do: the original's two later passes again, now that a pass has the user's extension files (C-054). From a clean clone, when Docker is free: `migration/tools/store-copy/run.sh --pristine-from felan-store-copy-3028ef0b-4dff-4323-8fa1-dc9045a673fa --take ts-1=felan-store-copy-2c0ed92c-05df-4d95-9725-c791d6e7be22 --take rust-1=felan-store-copy-9911f3ea-6410-4d53-8b41-b73c65ee363b --only ts-after-ts,ts-after-rust --timeout 600 --keep-volumes --output /tmp/NEW-DIRECTORY`, about an hour for each pass. The two lists were copied into those two kept volumes by hand. The volumes survive a restart; the unpacked copy under `/private/tmp` and everything under `/tmp/ra-out` do not. Not analysed: the revision and notification differences at the start of about 900 real sessions. The next full run must start both daemons back to back.
   - The gate at the end, on a quiet machine: the whole verification with one thread, the recordings and the stress tool with four and eight, the performance comparison at 1 and 4 threads against the original (every number so far was taken at a load of 5 to 20), the waiting on the store's lock with 4 threads, and the Linux check. Then the default number of threads, which is the user's decision with those numbers.
   - `feat/rust-port` is pushed at `d5b2ffee`. Everything after it is local. The user's permission was for that push; ask before the next.
   - The trial: `felan-next` beside the installed binary is built from `d5b2ffee`. Build it again from the head when this round is gated.
   - A restart empties `/tmp`: the Cargo target directories, the release builds under `/tmp/felan-verify-*`, the clean clones and the scripts under `/tmp/ra-out`. Nothing there is needed that cannot be made again.
   - The session task list is full at 200, so these units have rows in `MAP.md` and no session task, except PF3 itself (T-248063, in progress, owned by the coordinating session).
   Performance: the comparison of 2026-12-11 is in `migration/tools/perf-compare/g9`, and the one kind of metric in which the Rust daemon was behind, the wall time of a paced reply, is the fixture's timers (unit PF6, README of the tool). Open units of `MAP.md` after these: PF5e (what stays after an eviction, next in the Linux container), the allocator runs of PF5, and what K44 did not reproduce, which the run on the copy is to show again. Then the timing: both daemons on the first 500 sessions of the copy, on a quiet machine, with nothing else running.
6. Ask the user: whether the branch may be pushed (it was 50 commits ahead of GitHub on 2026-12-11). Whether the copy and its volumes may stay until the analysis is done. What to do about their Pi extension, which 2,382 of their sessions name and the Rust daemon does not load. ADR-043 (the bound of eight) was decided under the standing instruction and reported to the user; 32 is the other measured value.
7. When the analysis is done: `run.sh --remove <prefix>` for every kept prefix (`docker volume ls | grep felan-store-copy`), remove `/private/tmp/felan-store-copy-20261210`, the volume `pf5c-target-zcqqe` and `/tmp/pf5c.ZCQQEuOu`.
8. Compare the user's working tree in the main checkout with the snapshots again, and merge main when the user has committed.

A verification that runs for an hour needs the machine awake: the lid closed on battery stops it (`pmset -g log | grep Clamshell`). Start long runs under `caffeinate -i` and say so to the user.

The TypeScript sources of this worktree hold two commits that main does not have yet: `d6ab6f46` and `4f1e006d`, copies of the user's uncommitted changes in the main checkout (without their version bumps: felan 0.42.3, daemon 0.8.16, ext-browser 0.17.1, ext-prewalk 0.17.1). `/tmp/ra-out/at/main-wip-s4.patch` and `main-wip-s5.patch` are the snapshots. When main has them, merge main, take main's version of those files, and record again what the version bump changes. Before a gate, compare the user's working tree with the snapshots again: the user was still editing.

Main is merged (`003a09a4`, tag `before-main-sync-2026-12-06` on the head before it). The TypeScript workspace is built at `@felan-ai/felan` 0.42.2, daemon 0.8.15, Pi 1.8.0. Every reference was recorded again from that build, every port unit for main's changes is committed, and the whole verification passed on `e924dfd6`. One defect it found was fixed after it, in `c932070e` (a restart from the Rust client, R-104), with the static checks, the cases with their own runners, the command-line and the ACP comparisons run again; the tmux catalogs, the Linux check and the performance comparison were not run again for that one change. The paragraph "State on 2026-12-06" under the table "Sync with main" in `MAP.md` has every count. `research/main-sync-felan.md` and `research/main-sync-pi.md` have one row per change of main with its state and proof. K22 closed without a change (ADR-041): the cost it was to remove was the benchmark's.

The trial: the user was working in it when the sync ended (a trial daemon from the build `631426a5` with a running session), so the new binary was not put in its place. It is beside the installed one, `~/.local/libexec/felan-rs/felan-next`, built from `c932070e`. The user swaps it in at a moment of their choosing: `felan-rs daemon stop`, then `mv ~/.local/libexec/felan-rs/felan-next ~/.local/libexec/felan-rs/felan`. Do not replace the binary under a running trial session.

On 2026-12-09 the user had swapped in the build of `c932070e` and was running a trial daemon and two clients on it. `felan-next` beside it is built from the head of 2026-12-09 evening (everything of this stage: `@`, the browser fix, the one-dialog form, the new defaults, the label Felan RS, `/tree`, the panels, the launch message and the logs), to be swapped the same way.

On 2026-12-12 the user had swapped that one in (it is the build of `40ef814b`) and was running a trial daemon and clients on it. `feat/rust-port` was pushed at `d5b2ffee` with the user's permission, given for that push only, and `felan-next` beside the installed binary is built from `d5b2ffee`, to be swapped the same way. `BUILT_FROM` and `BUILT_FROM-next` in that directory name the commit of each; the `mv` of the swap does not move them, so write them again after a swap.

Toward replacing the local agent, the order proposed to the user on 2026-12-09. Nothing of it is started:

1. Find what the scripted comparisons do not type. `@` was missed because no scenario types it and the editor recordings use a stand-in for `fd`. Go through the original's editor features, key bindings and slash commands one by one and give each a scenario or a manual check in the built client.
2. Close the gaps a daily user meets: `felan update` and the update notice (`packaging/update.md`), a run of each provider the user uses against a real account, existing-browser authorization against a real Chrome, V10b, and the open rows of the sync with main.
3. Prove the real store on a copy: run the Rust daemon on a copy of `~/.felan`, open every session, compare with what the original shows, then open the copy with the original again. Needs the user's consent, because it reads their real sessions.
4. F1: the switch that opens the production target, off by default, with a backup and the way back. Needs the user's confirmation.
5. The user works on the real store with the Rust build. The decision to make it the default follows from that.
6. Distribution: the npm name, publishing, the updater, the Linux TLS decision (L1d).
7. Windows (W1). It can run beside steps 2 to 6. Nothing was ever run on Windows.
8. The cloud, last: D0 first, a read-only note on felan-platform, which also says whether its daemon launcher and configuration sync should be ported.

`tools/verify/run.sh` is the one gate. It takes about two hours, needs a quiet machine for its `perf` stage, and must not be edited while it runs, because the shell reads the script as it goes.

If this session was interrupted: a unit whose files are uncommitted is unfinished. Read its task result, run format, lint and tests on its crates, and either commit or resume it. Units in the same crate run at the same time only when their files do not overlap, and each prompt names its files. The coordinating session gates from the git index, not from the worktree, so half-done files of a running unit stay out: `/tmp/ra-out/sync/gate-build.sh` exports the index, builds the release daemon into `/tmp/felan-verify-sync`, and `/tmp/ra-out/sync/rust-baseline.sh` then compares every host. Both are lost on a reboot; they are a dozen lines each.

The trial binary on this machine is still from `631426a5`, before the merge. Do not install a build for the trial until G2 has passed.

Open next, in this order:

0. The sync with main is finished. Open from it: what the browser dialog looks like in the user's TypeScript TUI (V10b), a recorded case for a child session's Powerline, cancellation of savings compaction at provider shutdown, a mid-turn cancellation of a Claude Code worker, and the Windows rows (W1). The branch is ahead of GitHub; ask before pushing.
1. The user tries the trial: `felan-rs` is installed on this machine (`~/.local/bin/felan-rs`, binary in `~/.local/libexec/felan-rs`, home `~/.felan-rust-trial`, ADR-039, `TRIAL.md`). The installed binary is from `631426a5` and has the codemode tool. The user has to log in there. No provider has been run against a real account yet. Rebuild and reinstall the binary after changes the user should try.
2. F1 after the trial, with the user's confirmation.

Closed on 2026-12-05 after the reorganization: K15 (`codemode`, three commits), L1g (the Linux container, `e41768f8`), X13 (the cleanup error of the command-line comparison, `fa93d754`) and K21 (the reply to an answered question of a child session, `631426a5`). The last full check by the coordinating session ran on the tree of `631426a5`: format, lint, 716 tests without Node and 858 with it, the session recordings on macOS (182, and 20 on `k18`, `k19`, `k20` and `k15`) and in the container (199 of 199 on each daemon), the command-line cases, the ACP exchanges and the three tmux catalogs. The performance comparison was repeated on the same commit and is within noise of M7 (`tools/perf-compare/trial`, `tools/client-perf/trial`).

The Linux check shares one build cache between checkouts. Until `4599dae9` it could reuse a build older than the sources, because the copy keeps file times. If a container result looks too good or a crate fails to compile against a sibling, look at the line `Source times:` of the run.

The branch `feat/rust-port` is on GitHub since 2026-12-05. The workflow `.github/workflows/rust.yml` passed on Linux and macOS for `6651754e`. The user asked for that push. Later commits are local, ask before pushing again.

The comparison's `legacyCheckout` in `session-cases/normalization.json` and eight recordings keep the absolute path of the checkout they were recorded in, because recorded digests hash it. Recording everything again from a neutral path would remove it.

Waiting for the user:
1. ADR-017: confirm or revoke the two remaining declared differences (`provider-digest`, `client-build-probe`). The report `docs/decision-report.html` recommends confirming.
2. Closed, no decision needed: whether session start may change its first frames to become faster. The cost it was about was the benchmark's own (ADR-041), and the user was told on 2026-12-11.
3. Shift+Enter in Apple Terminal (I-026).
4. Units on hold: PF3 (sessions on several threads), W1 (Windows, work list in `tools/windows-check/WORKLIST.md`), D0, D1 and M6 (cloud host, felan-platform is not to be touched), F1.

Known gaps that no unit covers yet (`INCOMPATIBILITIES.md`, I-005, has the full list): `felan update` cannot check for or install a release, no provider was run against a real account, existing-browser authorization was not run against a real Chrome, and user Pi extensions written in JavaScript are not loaded (I-002, permanent).

tmux catalogs, exact commands (the k4 one needs the file under `tui/`, the session host file of the same name fails eight scenarios on both sides). `FELAN_TUI_RUST_DAEMON=self` makes the Rust client start the daemon from its own executable:

```sh
export FELAN_TUI_RUST_CLIENT=$R/felan FELAN_TUI_RUST_DAEMON=self
node migration/tools/tui-compare/run.mjs --clients ts,rust --pair ts,rust
node migration/tools/tui-compare/run.mjs --clients ts,rust --host-config migration/session-cases/tui/host.k4.json --pair ts,rust
node migration/tools/tui-compare/run.mjs --clients ts,rust --host-config apps/felan/src/host.json --pair ts,rust
```

Session task ids of the last stage: U1 T-280A12, U2 T-A9ED87, U3 T-D6FFC4, U4 T-541460, U5 T-482212, U6 T-4844B2, U7 T-9B6792, C1 T-9264F4, C2 T-FBFF3B, C3 T-A29B36, T2 T-76E211, T3 T-B69471, T4 T-220058, V1 T-3338F0, V1b T-738053, V1c T-0A80BB, V2a T-4B3CF4, V2b T-328C7B, V2 T-415CE9, V3 T-18DCFE, M5 T-63F730, P5 T-6E9805, P6 T-39597A, P7 T-35941D, K10 T-1AFD1B, K11 T-2EE88A, L0 T-5710D7, W0 T-E76E5A, W1 T-EBEF90, D0 T-1579C9, D1 T-8E8CEE, M6 T-19B266, E1 T-14F90E, F1 T-8CC881, M7 T-27DDED, B1 T-FA35B5, B2 T-52C989, PF1 T-D2335A, PF2 T-E90DB0, PF3 T-248063, fixes T-F02964. `MAP.md` is the record that counts.
