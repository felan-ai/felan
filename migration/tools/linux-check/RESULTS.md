# Linux verification

## Snapshot for the arm64 release and session comparisons

Docker 29.10.1 ran the arm64 checks in its Linux VM with eight CPUs and 8,215,052,288 bytes of memory. Cargo used two build jobs, and the tests ran as UID 1000. The comparison used the existing macOS recordings unchanged. It did not use real services or credentials.

The checkout was at `3375b27516aa5d44b33b8b8b5d0de8ac0cecf803`. The copied regular-file digest was `511669aeb048da9bb89806569fc6069afe2c24607b1fcc81e3dc17e088a7e206`. The copied `Cargo.lock` digest was `035ae8390031a8f61a04bd7616b08cbb9a37acbf8431c7639dc4190599b313a3`. The snapshot included ongoing agent, engine and daemon policy edits. The four new TUI crates, `felan-tui-agents`, `felan-tui-dialogs`, `felan-tui-forms` and `felan-tui-panels`, all compiled and ran. The source copy was not a clean checkout of the commit.

## Rust tests and arm64 release

The first image ran 59 crates. There were 55 passing crates, 4 failing crates and 0 skipped crates. Cargo reported 757 tests passed, 4 failed and 3 ignored. The arm64 `felan-daemon` release build passed in 4m 38s. The TypeScript reference built inside the snapshot with Node 22.23.4 and pnpm 9.15.5.

| Failed test | Class and cause |
| --- | --- |
| `felan-runtime`, `real_pty_io_unicode_ctrl_c_and_cwd_containment` | Rust Linux difference. The live TypeScript oracle returned `chdir(2) failed.: No such file or directory\r\n` and exit 1 for a missing working directory. Rust returned exit 1 without the 45 bytes of PTY output. `crates/felan-runtime/src/terminal.rs:115` completes an empty handle when the directory or program is missing. `packages/agent-core/src/host-agent-runtime.ts:370` lets node-pty report the child startup error. The Rust Linux path should preserve the startup diagnostic without allowing `portable-pty` to fall back to `HOME`. |
| `felan-models-google`, `matrix::replay` | macOS recording value. The first difference in 517 of 534 cases was `/requests/0/headers/user-agent`. `crates/felan-models-google/src/http.rs:198` emits `linux` on Linux. Pi 1.7.0 uses `process.platform` in `dist/utils/identity.js:45` and also emits `linux` on this Node runtime. The recording expects `darwin`. The report does not imply the remaining fields in those 517 cases were verified after the first difference. |
| `felan-ext-memory`, `recorded_processing_cases_match_live_typescript` | The TypeScript recording oracle also differs on Linux. `control-active` in `crates/felan-ext-memory/tests/processing.json:2818` expects `idle`. The live TypeScript original returned `processing` at byte 564924. The oracle starts a second `/memory run` asynchronously in `processing-oracle.mjs:395` before it releases the first worker and captures the first run's returned status at line 405. A new active attempt makes `packages/ext-memory/src/local/coordinator.ts:304` report `processing`. This points to a fixture ordering race rather than a Rust result. The fixture should synchronize both runs before asserting the status, without changing its assertions. |
| `felan-tools`, `replay::pi_fixture_matrix` | Container dependency. Cases 38, 39, 40, 41, 42, 44 and 45 returned `spawn rg ENOENT`. `crates/felan-tools/src/listings.rs:59` calls `rg`. Debian Bookworm's `rg` removed six mismatches but still formatted case 42's invalid regex differently. The final image uses ripgrep 14.1.1 with PCRE2, the version and build capability on the recording host. The targeted `felan-tools` parity tests then passed 2 of 2. |

## Committed session recordings

The first two match columns compare each Linux daemon with the committed macOS references. The last column compares the two Linux captures with the existing declared differences applied. No cases were recorded or excluded.

| Host | Recorded cases | Rust matched | TypeScript matched | Linux pair matched |
| --- | ---: | ---: | ---: | ---: |
| `m1` | 34 | 0 | 0 | 33 |
| `k4` | 43 | 0 | 0 | 43 |
| `k4-title` | 2 | 0 | 0 | 2 |
| `k7` | 10 | 0 | 0 | 5 |
| `k7b` | 4 | 0 | 0 | 4 |
| `k8` | 36 | 0 | 0 | 29 |
| `k9` | 7 | 0 | 0 | 7 |
| `packaged` | 11 | 2 | 2 | 11 |
| Total | 147 | 2 | 2 | 134 |

Both daemons matched `user-host-missing-service` and `user-host-wrong-major`. The other 145 cases failed on both daemons against macOS, with the same sets of unequal artifacts per case. Every failed case showed at least one of the recorded values `/private/tmp`, UID `501`, or namespace `cli-8dfa3cf7124bf122b374e87a131209d4`. The corresponding Linux values were `/tmp`, UID `1000` and `cli-e4b8455948533233af35d002ebdf2ee3`. The runner builds the namespace from the canonical fixture path in `migration/tools/session-compare/isolation.mjs:42` and `:76`. The TypeScript server constructs the local principal in `apps/daemon/src/daemon/server.ts:93`. These are macOS recording differences, not evidence that Linux IPC authentication failed. Neither side failed to capture a case.

There were 13 remaining Linux pair differences. Each was limited to `server-frames.jsonl`. Requests, transcripts and stores matched under the existing rules. These cases point to timing in the comparisons. The run did not establish that frame order differs deterministically on Linux.

| Cases | First differing frame and cause |
| --- | --- |
| `m1/shell` | `24:209`. The foreground `printf violet` was still `running` in the TypeScript frame and already `exited` in Rust. `apps/daemon/src/daemon/processes.ts:517` registers the running view and Rust uses the status of the first output read in `crates/felan-daemon/src/shell.rs:89`. The same fixture matched in `k4`. A fixture that waits for an explicit input before exit can distinguish a lifecycle error from scheduling. |
| `k7/codex-responses-sse`, `k7/codex-websocket-continuation`, `k7/codex-websocket-fallback`, `k7/codex-websocket-reconnect`, `k7/codex-websocket-tool` | `7:82` in each case. TypeScript emitted `message.completed` first and Rust emitted `branch.updated` first. |
| `k8/browser-authorize-always`, `k8/codex-startup-memory-continuation`, `k8/rtk-absent` | `19:83`, `7:83` and `13:83`. TypeScript emitted `message.completed` first and Rust emitted `branch.updated` first. |
| `k8/rtk-streaming`, `k8/web-html`, `k8/web-llms` | `13:83` in each case. TypeScript emitted `branch.updated` first and Rust emitted `message.completed` first. |
| `k8/web-pdf` | `14:83`. TypeScript emitted `message.completed` first and Rust emitted `tool.updated` first. |

For the 12 projection cases, both daemons coalesce changes on a 25 ms timer. See `apps/daemon/src/daemon/projection.ts:252`, `:258`, `:417` and `crates/felan-daemon/src/projection.rs:233`, `:535`, `:863`, `:882`. An event on either side of the flush changes which frame appears first. Use explicit gates or put the fixture's scripted reply on a known side of the flush before deciding whether the daemon needs a fix. No comparison rule changed here.

## amd64

The standalone cross-build used checkout `d79fc8ca26c970f8628fdb26e57cea44992df011`, copied regular-file digest `19c98aa7b18faa3a259ed0bf9903fded1a9dfd736a07ef379a116292ae3b25aa` and copied lockfile digest `b99c922c08ff55fab124659f135c981ce7239351d2e45512234cedc78acb7491`. It included ongoing agent, engine and daemon edits, new Bedrock and TUI files, eight uncommitted K4 cases and recordings, and ACP compare documentation edits. This run did not use the uncommitted recordings.

The cross-build for `x86_64-unknown-linux-gnu` passed in 4m 03s. The amd64 container ran the binary and got exit 1 and `Felan daemon could not start. Inspect its private runtime diagnostics.` The binary wrote no stdout and did not create its runtime or coordinator directory. The production refusal is at `crates/felan-daemon/src/target.rs:17`. The Debian slim base did not include `libssl3`. The tool now installs the amd64 OpenSSL development package in the builder and the runtime library in the smoke image. This check does not exercise amd64 session startup or the system keyring.

## Follow-up verification

The standalone arm64 test run also used `d79fc8ca26c970f8628fdb26e57cea44992df011`. The copied regular-file digest was `c67f6d4719caba6a64e8e43fdaaee3e5a1d6886d64ea89c73005c41380365b2d` and the lockfile digest was `4f730d819721f70a1c9569cf4f49ef97e0a9c210ef354769741d5d478d4ac6e5`. It included the same work in progress as the amd64 copy. Cargo reported 56 passing crates, 5 failing crates, 0 skipped crates, 761 passing tests, 5 failing tests and 3 ignored tests. The four original crate failures persisted. The unfinished `felan-tui` crate did not compile. It was not on the supplied skip list. `crates/felan-tui/src/lib.rs:8` declared a missing `commands` module. `src/screen.rs:138` and `:165` had type errors. Complete that crate or name it in `FELAN_LINUX_CHECK_WIP` during development.

The extra failing test was `felan-ext-memory`'s `recorded_coordinator_cases_match_live_typescript`. The live oracle threw `Coordinator recording changed`. A diagnostic that printed the first difference without editing the test or recording confirmed a fixture race in `writer-resume`. Two of three runs read `null` at `/cases/writer-resume/disk/4` while the recording expected `success`. The third matched. `coordinator-oracle.mjs:439` waits only for pending checkpoints to become empty. `packages/ext-memory/src/local/coordinator.ts:999` commits those checkpoints before line 1007 writes the run outcome. The fixture should wait for both facts before taking the snapshot.

The final targeted diagnostics copied checkout `d79fc8ca26c970f8628fdb26e57cea44992df011` with regular-file digest `c81516ba30ee7745de481642df1c2e30d39285993730679732b2aebfac44dc43` and lockfile digest `6fe9170573d195041b68abf3af62fe9fec4de9746516338e34b0865b5e82c69a`. This included ongoing Bedrock, Mistral, TUI, CLI and strict policy changes. The two `felan-tools` tests and all 34 session and TUI comparison helper tests passed in Linux. On the host, two of those helper tests reported `EEXIST` because another session owned the fixed `/private/tmp/felan-session-compare-m1` directory. Docker isolated that path without touching the other run.

The final `all` invocation has not run on one snapshot. The final script refuses `all` and `compare` while the eight new K4 reference directories remain uncommitted. Run `all` after those references land. The four steps did run across the snapshots listed above. The first combined run ran the first three steps; an edit to the executing shell script interrupted it before the fourth. The standalone command completed the cross-build and smoke test.

## Session comparison after the fixture ordering fixes

The initial Linux arm64 run copied clean commit `3217cab20a1fb657e00b8ae92ce3b8e735fe19ce`. Rust matched 155 of 168 macOS recordings and TypeScript matched 157. The Linux daemons matched each other on 165. All 168 cases captured on both daemons.

The final Linux arm64 run copied commit `3f739d6a6c6dd2cf95a55f29bbf3358d66bc3e16` with the uncommitted fixture, comparison tool and recorder output changes. The copied regular-file digest was `b08735956750500f4deaf1e0d939b8daba71a14e7158101da48affd77cf0a8f4`. The run used `FELAN_LINUX_CHECK_DIRTY_REFERENCES=1 migration/tools/linux-check/run.sh compare`. All recordings came from TypeScript on macOS.

| Host | Recordings | Rust vs macOS | TypeScript vs macOS | Linux pair matched |
| --- | ---: | ---: | ---: | ---: |
| `m1` | 34 | 34 | 34 | 34 |
| `k4` | 51 | 51 | 51 | 51 |
| `k4-title` | 2 | 2 | 2 | 2 |
| `k7` | 15 | 15 | 15 | 15 |
| `k7b` | 7 | 7 | 7 | 7 |
| `k8` | 36 | 36 | 36 | 36 |
| `k9` | 7 | 7 | 7 | 7 |
| `packaged` | 11 | 9 | 9 | 11 |
| `k12` | 5 | 5 | 5 | 5 |
| Total | 168 | 166 | 166 | 168 |

Both macOS daemons matched 168 of 168 recordings. Each of the 10 refreshed cases matched five times in a row on each macOS daemon during release CLI builds. No Rust runtime code changed.

Both daemons batch projection changes for 25 ms. TypeScript publishes the message completions, tool updates and cursor in `apps/daemon/src/daemon/projection.ts:252-271` and schedules the flush at line 417. Rust sets the same interval at `crates/felan-daemon/src/projection.rs:233`, batches tool events at lines 626-656 and publishes tool updates and the cursor at lines 878-912. The following differences depended on when the scenario took its next step relative to that flush.

| Case | Initial first difference in `server-frames.jsonl` | Cause and change |
| --- | --- | --- |
| `m1/s03`, `k4/s03` | `13:83` in Rust on both hosts. In TypeScript `m1` the first difference was `14:83`. | The fast Bash tool and the next reply could advance the branch before the assistant tool call or the running tool frame. The shell waits for the fixture's marker, and the provider waits for the projected tool result before the next reply. |
| `k4/acp-strict-child` | `14:35` in the Linux pair. | The fixture answered the broker before or after the pending assistant frame. It now waits for the assistant tool call before approving the child. |
| `k4/acp-strict-allow` | `16:83` on both daemons against macOS. | The approved shell could complete before the running tool frame flushed. The fixture waits for that frame before approving, then waits for the result before releasing the next reply. |
| `k4/progressive-context` | `12:83` on both daemons against macOS. | The quick seed shell and following read let the branch advance before the earlier message flush. The fixture gates shell exit on the running tool frame and releases each reply after the previous result. |
| `k8/mcp-oauth` | `13:35` in the Linux pair. | The host form raced the assistant and tool frames. TypeScript runs discovery before presenting the form at `packages/ext-mcp/src/oauth-host.ts:194-202`. Rust discovers at `crates/felan-ext-mcp/src/oauth.rs:334` and presents at line 419. The loopback server holds its discovery reply until the running tool frame arrives. |
| `m1/s08`, `k4/s08` | `24:1` on both daemons against macOS. | The last branch publication could arrive after the fixture stopped reading. The next replies wait for the projected tool results and the fixture waits for the final branch. |
| `m1/compact-overflow`, `k12/k12-image-list` | `44:1` and `17:1`, respectively, on both daemons against macOS. | The fixture closed its connection on either side of the final branch publication. It now waits for the final assistant's branch. The driver closes its capture sockets at `migration/tools/session-compare/driver.mjs:338-341`. |

`k8/browser-authorize-always` matched between the Linux daemons at baseline. Against macOS, `server-frames.jsonl:20:197` first differed at the Chrome ownership warning. Both implementations check the platform before the fixture's command availability. See `apps/felan/src/providers/browser/chrome-devtools.ts:38-49` and `crates/felan-daemon-bin/src/browser_authorization/chrome_devtools.rs:43-55`. The comparison replaces only the exact warning text for the recorded platform. The test verifies that the macOS warning in a Linux capture still differs from the Linux warning.

The memory status gate in `k8/browser-authorize-always` matched in both Linux runs, as did `k7/provider-switch`, `m1/shell`, and the three `k7b/catalog-refresh-*` cases. The earlier provider-switch difference did not recur, so its cause remains unconfirmed. For the earlier shell timestamp difference, both implementations sample the millisecond clock before and after creating the process. See `apps/daemon/src/daemon/processes.ts:511,517` and `crates/felan-daemon/src/shell.rs:183,204`. The two reads can land in the same millisecond. Neither implementation reuses the first reading. There is no new clock read, delay or comparison rule for that case.

### Remaining differences against macOS

The final Linux comparison returned exit 1 for the following two cases. Both Linux daemons returned 1871 context tokens and 1.46171875 percent, while macOS recorded 1883 and 1.47109375 percent. Each recorded transcript has one projected memory context message with six occurrences of `/private/tmp`. Substituting `/tmp` removes 48 UTF-16 code units. Dividing the two lengths by four and rounding up gives the exact two reported counts. TypeScript Powerline gets the count at `packages/ext-powerline/src/runtime.ts:93` and writes it at line 117. Rust estimates it in `crates/felan-engine/src/session_access.rs:144-235`. The comparator leaves both counts and percentages exact.

| Case | First difference on both Linux daemons |
| --- | --- |
| `packaged/packaged-catalog` | `server-frames.jsonl:4:32640`, Powerline context usage. |
| `packaged/user-host-disabled-extension` | `server-frames.jsonl:3:28356`, Powerline context usage. |

All 35 session comparison tool tests passed with TypeScript selected for the live tests. The 13 TUI comparison helper tests passed without running tmux. A separate Rust run of the three live-process tests passed two. `list, read, write and stop the same live background PTY` expected `cmVhZHk=` and got an empty read. Its list request checks that the process is registered, not that the child has produced output. The immediate read at `crates/felan-daemon/src/processes.rs:358-368` does not wait for output. TypeScript also reads without a wait at `apps/daemon/src/daemon/processes.ts:290-291`. The test uses neither the recording driver setup in `capture.mjs` nor the comparator. This is separate from the 168 recorded cases.

The coordinating session ran that test afterwards: the Rust daemon failed it 6 times out of 6 and the TypeScript daemon passed 3 of 3, because only the TypeScript daemon is slow enough for the shell to print first. The test now makes the command touch a file and waits for it before the read, as the test for the detached process does. With that the three live tests pass on both daemons. `cleanup` in `migration/tools/session-compare/isolation.mjs` now also ends a tool command that still waits under the fixture: an interrupted run of `s03` had left its shell looping on a release file for half an hour.

## Session comparison after the reorganization, 2026-12-05

The baseline used the clean `caa94de9` checkout. It passed 715 Rust tests and failed the session comparison. The table counts matches out of the selected recordings. The Linux pair compares the live TypeScript and Rust captures from the same run.

| Host | Baseline recordings | Baseline Rust vs macOS | Baseline TypeScript vs macOS | Baseline Linux pair |
| --- | ---: | ---: | ---: | ---: |
| `m1` | 37 | 36 | 37 | 36 |
| `k4` | 54 | 54 | 54 | 54 |
| `k4-title` | 2 | 2 | 2 | 2 |
| `k7` | 16 | 15 | 15 | 16 |
| `k7b` | 8 | 8 | 7 | 7 |
| `k8` | 36 | 34 | 36 | 34 |
| `k9` | 7 | 7 | 7 | 7 |
| `packaged` | 11 | 9 | 9 | 11 |
| `k12` | 5 | 5 | 5 | 5 |
| `k16` | 6 | 6 | 0 | 3 |
| Total | 182 | 176 | 172 | 175 |

Both earlier macOS daemons matched all 182 cases. The Linux TypeScript comparison did not save a `k7b/catalog-refresh-agent-offline` capture because it sampled the authentication worker while it was still `running`. TypeScript only publishes the prompt state in the response to `host.setup.read`. See `apps/felan/src/providers/setup/manager.ts:127-148,183-193` and `packages/session-protocol/src/commands.ts:122`. The scenario now samples that read until the worker reaches the expected state. It records the first nonpending response. A rejection or unexpected transition still fails the case.

The Linux `m1/process-control` difference was between the clock reads before and after the same shell launch, not between two separate processes. See `apps/daemon/src/daemon/processes.ts:511,517` and `crates/felan-daemon/src/shell.rs:183,204`. The comparator verifies the pending update against the later launch. It allows the two reads to share a millisecond on Linux and still checks that observations after the launch share its timestamp.

In `k7/codex-websocket-connect-timeout` the upgrade stalled rather than returning a refusal. The comparator now verifies the diagnostic's size against the adjacent fallback POST in both cases. It compares the size with the fixture paths replaced. In `packaged-catalog` and `user-host-disabled-extension` the comparator reruns Pi's context estimator on the single hidden memory entry in the attach branch. The Linux and macOS estimates were 1871 and 1883 tokens before path replacement. They both give 1848 after replacement. The comparator verifies the exact raw count, percentage and fallback text before making the replacement.

The `k8/codex-startup-memory` and `codex-startup-memory-tool` reply gates used to hold only the content. Both daemons process the assistant start before that content. Their projections publish the branch at assistant start or when the 25 ms flush fires. See `apps/daemon/src/daemon/projection.ts:237-271,375-377,416-418` and `crates/felan-daemon/src/projection.rs:253-259,583-586,844-863,912`. The fixtures now hold response headers until the preceding completion frame.

The `k16` command source contains the TypeScript checkout path. The comparator checks the path and its 128-byte limit against the capture's checkout before replacing it. The separate, declared difference for the compiled-in Rust command source still applies.

The old `llama-management-refused`, `llama-management-success` and `llama-refresh-failure` recordings ended at idle. The TypeScript daemon refreshes the projection immediately after publishing idle in `apps/daemon/src/daemon/registry.ts:808-815`. The Rust daemon stages the changed catalog and schedules another projection in `crates/felan-daemon/src/commands.rs:149-165` and `crates/felan-daemon/src/registry.rs:127-140`. The driver closed the socket before that update could arrive. In the first worktree run, the Linux Rust captures ended at lines 18, 18 and 11 on `run.updated` at revisions 15, 15 and 10. TypeScript captured `catalog.updated` on the next line in each case. Both macOS daemons published those same updates when the scenario waited for them. The recordings now include the updates.

In `k8/mcp-oauth-denied`, the host authorization form could arrive before the assistant's tool-call projection. The form goes to host listeners directly in `apps/daemon/src/daemon/registry.ts:931-935`. Assistant completion and tool updates go through the projection in `apps/daemon/src/daemon/projection.ts:237-259`. The loopback OAuth fixture now holds discovery until the running tool frame arrives. The new recording keeps both the tool frames and the form in that order.

In `k18/subagent-max-depth`, Pi's `api/lazy.js:41-58` timestamps a failed setup before it constructs `AssistantMessageEventStream`. `utils/event-stream.js:89-117` omits `durationMs` when the message predates the stream. A Node 22 probe reproduced both outcomes with clock samples in the same or adjacent milliseconds. Answering a child question first exposed a separate race between its acknowledgement and `executions.changed`. The Rust broker resumes the requester before it writes the reply in `crates/felan-daemon/src/broker.rs:455-460`. The scenario now asserts the child's `depth_exceeded` result and waits for its branch and next loopback request before cancelling. It holds that response, so the child cannot finish first.

The first worktree run selected 198 recordings after adding `k18`, `k19` and the four active `k20` cases. Rust matched 196, TypeScript matched 194, and the Linux pair matched 194. The only mismatches were the three `k16` catalog updates, the old `mcp-oauth-denied` recording on both daemons and the `subagent-max-depth` acknowledgement on Rust. All of the original path, setup, Codex and shell findings matched in this run.

The second worktree run was taken after the last change to a scenario or a recording. Every host matched on both daemons, and the two Linux captures agreed on every case. The Rust column of this run and of the first worktree run is not valid on its own: the build cache held `felan-engine` and `felan-daemon` from the clean `caa94de9` checkout, and Cargo reused them because the copied sources kept older file times. The third run below repeats the comparison with a correct build.

| Host | Recordings | Rust vs macOS | TypeScript vs macOS | Linux pair |
| --- | ---: | ---: | ---: | ---: |
| `m1` | 37 | 37 | 37 | 37 |
| `k4` | 54 | 54 | 54 | 54 |
| `k4-title` | 2 | 2 | 2 | 2 |
| `k7` | 16 | 16 | 16 | 16 |
| `k7b` | 8 | 8 | 8 | 8 |
| `k8` | 36 | 36 | 36 | 36 |
| `k9` | 7 | 7 | 7 | 7 |
| `packaged` | 11 | 11 | 11 | 11 |
| `k12` | 5 | 5 | 5 | 5 |
| `k16` | 6 | 6 | 6 | 6 |
| `k18` | 7 | 7 | 7 | 7 |
| `k19` | 5 | 5 | 5 | 5 |
| `k20` | 4 | 4 | 4 | 4 |
| Total | 198 | 198 | 198 | 198 |

On macOS the same tree matched 182 of 182 on each daemon in two full passes, and `k18` (7), `k19` (5) and `k20` (4) on each daemon in both.

One observation of the first worktree run is not closed by this change. An earlier form of `k18/subagent-max-depth` answered a question of the child session. In the container the TypeScript daemon wrote the reply to that answer and then published `executions.changed`. The Rust daemon published `executions.changed` first (`server-frames.jsonl:34:39` of the Linux pair). The scenario no longer answers a question, so no recording holds this order. `MAP.md` lists it as K21.

### Third worktree run, with the build cache corrected

`run.sh` now gives each copied file the time at which the build cache first saw its content (see the README). The third run rebuilt every workspace crate, `felan-engine` and `felan-daemon` included, from the worktree at `7c308991` with the K21 change and its new scenario `k18/child-question-answer`. It selected 199 recordings. Rust matched 199, TypeScript matched 199, and the Linux pair matched 199. The command exited 0.

K21 is closed by that change: on macOS the Rust daemon published `executions.changed` before the reply in 20 of 20 runs and the TypeScript daemon replied first in 10 of 10. A child session's answered form now waits until the reply is queued.

### After the sync with main

On 2026-12-06 main was merged into the port branch and every reference was recorded again on macOS from the merged TypeScript build (`@felan-ai/felan` 0.42.2, daemon 0.8.15, Pi 1.8.0). The run was taken from a clean clone at `8fd63694`, after the port units for main's changes and before the Claude Code worker hooks and the earlier ready session. The build cache had 2,187 of 7,190 files to rebuild. It selected 207 recordings on 13 hosts. Rust matched 207, TypeScript matched 207, and the Linux pair matched 207. The command exited 0.

### Concurrent llama.cpp property requests after the second sync

At `f7082e51`, five Linux passes of `k16` with the old fixture produced three missing Rust captures for `llama-management-refused`. The Rust daemon matched 27 of 30 comparisons against the recordings. The TypeScript daemon matched all 30.

A request trace reproduced the failure twice more. The fixture had already bound `127.0.0.1:39180` and served both `GET /models` requests and `GET /props`. The next request in each failure was `GET /props?model=sleeping&autoload=false`, 44.0 and 45.0 ms after the fixture seeded the environment. Seeding follows the `listening` event in `migration/tools/session-compare/provider.mjs:363-364,433`. The peer was `127.0.0.1` over IPv4, the expected `Bearer local` was present, and the daemon environment had no proxy variables. The request arrived before the request for `loaded`. The old fixture's FIFO assertion in `migration/tools/session-compare/llama-fixture.mjs:29-32` failed, and `provider.mjs:90-94` destroyed the response. The Rust client reported `client error (SendRequest)` before the scenario timed out waiting for the management dialog.

Pi 1.10.0 uses `Promise.all` in `dist/extensions/llama/provider.js:285`. The Rust port uses `try_join_all` in `crates/felan-models-llama/src/provider.rs:237`. Neither guarantees the arrival order of the per-model requests. In the TypeScript Linux traces the request for `loaded` arrived first, which is also the only order the old fixture accepted on macOS. The fixture now accepts either arrival order for adjacent property requests for distinct models. It still checks the individual requests and the order between groups. It emits each group's records in script order, so the existing recordings and comparison rules did not change.

```sh
FELAN_LINUX_CHECK_REPEATS=5 migration/tools/linux-check/run.sh compare k16 k12
```

All five passes matched 13 of 13 recordings on each daemon, including `llama-management-refused`, `k12-radius-error` and `k12-radius-text-tool`. Each pass printed the same pair lines:

```text
Linux pair k16: 6 matched, 0 differed, 0 missing
Linux pair k12: 7 matched, 0 differed, 0 missing
```

## Parallel workspace and daemon checks, 2026-12-16

Three `all` runs used the worktree at `4b1b0970dadf12023ef824f0e92b995d3419fa11`, including uncommitted changes. The first used the original serial script. The next two used one workspace test invocation and concurrent Rust and TypeScript comparisons. Cargo used two build jobs, and test binaries used two test threads. Only one Linux check invocation ran at a time. No image tools, recordings or comparison rules changed.

The 2026-12-13 baseline at `/tmp/felan-verify-g15/linux.log` took 24.5 minutes. The current-tree serial run took 920 seconds and exited 1. The first parallel run took 1,020 seconds and exited 0. It rebuilt the workspace's unified test features. The warm parallel run took 614 seconds and exited 0, or 10 minutes 14 seconds. That is 306 seconds less than the current-tree serial run and 856 seconds less than the dated baseline.

Build caches and host load differed between runs. These wall times do not isolate the effect of scheduling. In particular, both parallel release builds reused the serial run's outputs. The serial comparison pass took about 618 seconds, measured by one-second log monitoring. The parallel passes took 389 and 376 seconds.

### Check times

The parallel script measures elapsed whole seconds. A zero means the check finished within the timer's one-second resolution. The comparison pass includes the Linux capture pairs, so those rows must not be added together.

| Check | First parallel run, seconds | Warm parallel run, seconds |
| --- | ---: | ---: |
| arm64 image | 2 | 1 |
| Source snapshot | 5 | 4 |
| Cargo fetch | 1 | 1 |
| TypeScript install | 4 | 3 |
| TypeScript build | 79 | 53 |
| Rust workspace tests | 538 | 173 |
| arm64 release build | 0 | 0 |
| Session comparison pass | 389 | 376 |
| Linux capture pairs | 2 | 2 |
| amd64 release build | 0 | 1 |
| amd64 image | 1 | 0 |
| amd64 smoke | 0 | 1 |
| Total, including cleanup | 1,020 | 614 |

Cargo reported 361.00 seconds of test compilation in the first parallel run and 0.72 seconds in the warm run. The dated serial baseline reported 365.33 seconds across its 68 test compilations. The current-tree serial run reported 49.69 seconds. These are Cargo's compilation times, not the whole test stage.

### Test and comparison counts

| Run | Cargo test invocations | Passed tests | Failed tests | Ignored tests |
| --- | ---: | ---: | ---: | ---: |
| 2026-12-13 serial | 68 | 828 | 0 | 151 |
| Current-tree serial | 68 | 829 | 0 | 151 |
| First parallel | 1 | 829 | 0 | 151 |
| Warm parallel | 1 | 829 | 0 | 151 |

The one additional test is `detect::tests::activation_reuses_completed_probes_until_the_executable_changes`, from the existing Claude Code detection changes. No test from the dated baseline disappeared. All 68 crates remain selected. Neither parallel run named a work-in-progress crate.

The three parallel columns below apply to both changed runs. Each selected case captured on both daemons. Neither run had a missing capture or a difference against the references or between Linux captures. Both packaged cases with path-dependent token counts matched too.

| Host | Selected cases | Dec 13 Rust | Dec 13 TypeScript | Dec 13 Linux pair | Parallel Rust | Parallel TypeScript | Parallel Linux pair |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `m1` | 42 | 42 | 42 | 42 | 42 | 42 | 42 |
| `k4` | 56 | 56 | 56 | 56 | 56 | 56 | 56 |
| `k4-title` | 2 | 2 | 2 | 2 | 2 | 2 | 2 |
| `k7` | 17 | 17 | 17 | 17 | 17 | 17 | 17 |
| `k7b` | 10 | 10 | 10 | 10 | 10 | 10 | 10 |
| `k8` | 40 | 38 | 38 | 40 | 40 | 40 | 40 |
| `k9` | 7 | 7 | 7 | 7 | 7 | 7 | 7 |
| `packaged` | 12 | 12 | 12 | 12 | 12 | 12 | 12 |
| `k12` | 7 | 5 | 5 | 5 | 7 | 7 | 7 |
| `k16` | 6 | 5 | 6 | 5 | 6 | 6 | 6 |
| `k18` | 8 | 8 | 8 | 8 | 8 | 8 | 8 |
| `k19` | 5 | 5 | 5 | 5 | 5 | 5 | 5 |
| `k20` | 4 | 4 | 4 | 4 | 4 | 4 | 4 |
| Total | 216 | 211 | 212 | 213 | 216 | 216 | 216 |

The current-tree serial run matched every selected case on Rust. TypeScript and the Linux pair matched every case except `k8/browser-setup-denied` and `k8/markitdown-read-setup-denied`, so each matched 214 of 216 overall and 38 of 40 on `k8`. Both differences started at `server-frames.jsonl:14:83`. TypeScript emitted `tool.updated` where the recording and Rust emitted `message.completed`. Each case then matched alone on TypeScript with the slot unset and with slot 2, four successful standalone comparisons in all. The diagnostic took 52 seconds including its private snapshot, install and build. The frame-order variation predates this script change. Its cause remains unconfirmed. No retry or broader normalization was added.

### Isolation and failure checks

Rust used slot 1 and TypeScript used slot 2 inside the container. Every host finished before the next started. Both sides of `k9` and `k18` ran serially for port 39179. Both sides of `k16` ran serially for port 39180. The arm64 and amd64 builds remained separate from comparisons. Both changed runs passed the amd64 production-target refusal smoke test.

`bash -n migration/tools/linux-check/run.sh`, `node --check migration/tools/linux-check/run.test.mjs` and all eight helper tests passed. The helper tests cover one locked offline workspace invocation, work-in-progress exclusions, duplicate and unknown names, compiler-error skips, dependency failures, test failures without retries, overlapping comparison slots, fixed-port serialization and continued checks after a failed side.

The work-in-progress dry case excluded the synthetic `wip` crate from the workspace command, invoked its test command twice with one simulated 120-second build wait, printed `error[E0308]: mismatched types`, then printed:

```text
SKIP wip: compiler error in a named work-in-progress crate
Rust test groups: 1 passed, 0 failed, 1 skipped
```

The matching dependency-error dry case exited 1 without a skip. The test-failure dry case also exited 1, reported the failed test count and did not retry. No product crate was edited to introduce a compiler error.

The serial snapshot digest was `5c93ea16f07b5a1299017f10771e2954b08a074df7affd4f8c8cab826beb0a08`. The first parallel digest was `f84b60338bd9f24aa305ff65d79238e8e133ead6e970cc5c7355441446f38c86`. The warm digest was `d653a3ecb8808210669266bb86983dab9870d36feacd4e85f04b45afead4524e`, with 0 of 7,582 copied files new to the build cache. All three used `Cargo.lock` digest `93ef1b5e05f45c5d86a6fe17c1d4f8ca01b4eb6860fe1f48b48a1d6014051cc5`. These are worktree snapshots, not clean checkouts. The script, its documentation and tests changed between the serial and parallel snapshots. No check container or temporary source volume remained after cleanup.
