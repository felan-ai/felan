# Voice engine

The engine takes the sessions, broker, media factory, optional key monitor and monotonic clock through `felan-voice-protocol` traits. It does not open devices, sockets, credentials or session stores. Call `create_voice_engine` inside a Tokio runtime, then use the returned `VoiceEngineHandle`. `barrier` acknowledges commands already in the actor queue. It does not wait for outstanding broker or media operations.

`SettingsStore` is an optional application adapter. It loads resolved settings, validates and saves updates, and supplies choices. Without it, settings commands report the original unsupported-settings error. A supplied key monitor is an existing port instance. The engine arms it only for `right-option` while the window has focus and closes it when disabled or at shutdown. Re-enabling a closed monitor needs an adapter whose `arm` can restart it. The original creates a new monitor through a factory, but the injected protocol port is an instance. A factory adapter is still needed for a terminal monitor that cannot restart. Platform selection and permission acquisition belong to the adapter.

One actor owns call state. Async operations return generation-tagged completions. A lifecycle lock prevents a new peer from being created until the previous peer closes. The event and settings queues are unbounded, as in the original. The recorded `event-queue-burst` and `settings-queue-burst` cases exercise 1,024 focus commands and 40 settings updates. Delegations have eight waiting requests, at most 4,096 identities per attempt, six router steps, four remembered exchanges, and a 60-second deadline that includes queue time. A session tool has a 30-second deadline. Every deadline uses the injected clock.

## Source mapping

The source files are under `original/apps/felan/src/voice/engine/` at the commit in `migration/ORIGINAL`.

| Original | Rust |
| --- | --- |
| `index.ts` | `src/engine.rs` |
| `gesture.ts` | `src/gesture.rs` |
| `captions.ts` | `src/captions.rs` |
| `conversation.ts` | `src/conversation.rs` |
| `delegation.ts` | `src/delegation.rs` and the actor's queue |
| `instructions.ts` | `src/instructions.rs` |
| `protocol.ts` | `src/protocol.rs` |
| `speech.ts` | `src/speech.rs` |
| `timers.ts` | `Clock` and `SystemClock` in `src/engine.rs` |

## Record and check

The recorders execute the built original with scripted peers, sessions and brokers. They need Node.js 22.23.4 and no devices, network services or credentials. Run them from the repository root. They write only fixtures in this crate.

```sh
node crates/felan-voice-engine/tests/pure-record.mjs
node crates/felan-voice-engine/tests/record-engine.mjs
node crates/felan-voice-engine/tests/record-delegation.mjs
```

Rust replays the checked-in fixtures without Node or the original checkout, except the engine script marked `originalOnly`.

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/vo4b
export CARGO_INCREMENTAL=0 CARGO_PROFILE_DEV_DEBUG=0 CARGO_NET_OFFLINE=true CARGO=/opt/homebrew/bin/cargo
cargo-fmt fmt -p felan-voice-engine --check
cargo-clippy clippy --locked -p felan-voice-engine --all-targets -- -D warnings
/opt/homebrew/bin/cargo nextest run --locked -p felan-voice-engine --no-fail-fast --test-threads 2
export FELAN_COMPARE_SLOT=9
node migration/tools/verify/run.mjs fast
```

The recorder names and fixture metadata identify the scripts and original commit. The `provider-transcript` and `caption-append` surrogate recordings show JavaScript retaining a lone UTF-16 surrogate after a cut. Rust strings cannot represent it and use U+FFFD. `recorded_split_surrogates_report_string_incompatibility` compares the original Buffer UTF-8 result and asserts that serialized strings differ. Ordinary Unicode strings, UTF-8 byte budgets and JSON escaping also have recorded coverage. The engine replay compares the full subscriber status sequence for each recorded script as well as ordered effects. These cases do not prove parity for every possible event interleaving.

The fixtures contain 189 pure-component cases, two separate surrogate cases, 72 delegation cases and 93 engine scripts. The 92 replayable engine scripts contain 2,606 ordered effects, including 173 named status checkpoints, and 537 subscriber notifications. The original-only `append-failure-reconnect-retry` script adds 23 effects, two checkpoints and four notifications. Across all 93 scripts, the original recordings contain 2,629 effects, 175 checkpoints and 541 notifications. The original-only script is not replayed because `AudioPeer.send` cannot return an error. The migration feature also runs a recorder-reproduction test.

## Original test coverage

The table maps every test declaration in `original/apps/felan/test/voice/engine.test.ts`. It has 64 literal `it` declarations and 10 parameterized declarations. Parameterized titles retain their original placeholders, and each row covers all variants only when stated. E names `fixtures/engine.json`, P names `fixtures/pure.json`, and D names `fixtures/delegation.json`. C means the recorded scenario covers the original behavior. P means partial coverage and names the missing scenario. U means uncovered. I names an original implementation detail outside the engine port boundary. A pure or delegation case alone does not establish engine integration.

| Original test title | Coverage |
| --- | --- |
| starts on macOS, remains unarmed without focus, and only arms on focus transitions | C: E `key-focus-permission-and-cancel` |
| never starts outside macOS | I: Platform selection belongs to the adapter; the original checks its macOS factory gate. |
| starts and closes the monitor when the key changes on settings reload | P: E `monitor-disable-enable` covers disable and re-enable while off. The original creates a fresh monitor; the adapter must restart the supplied instance after close. |
| closes a monitor that finishes starting after shutdown without arming it | I: A pending original monitor factory is not represented by the injected monitor instance. An adapter test must cover late factory completion and shutdown. |
| routes down/up/cancel and does not let chords start a call | C: E `native-chords-cancel-and-blur`, `key-focus-permission-and-cancel` |
| publishes the initial permission status, clears it, and reports a failure | C: E `key-focus-permission-and-cancel` |
| connects on demand, mutes on release, reuses the warm connection, then closes it | C: E `warm-reuse-and-expiry` |
| leaves the mic muted if the key is released while connecting, and shows the short tap hint | C: E `release-during-answer` |
| reloads settings on the next connect without changing the current call | C: E `settings-full-reload-next-connect` |
| saves a client settings change, publishes choices and applies the language to the next call | C: E `settings-choices-refresh`, `settings-language-next-call-and-save-error` |
| fails with the setup hint and does not create a peer when no model is configured | C: E `settings-missing-model` |
| publishes the settings loader error without opening a peer | C: E `settings-load-error` |
| honors a release while settings load and shows the new key in the hint | C: E `settings-held-release` |
| ignores a stale settings load after an attempt ends | C: E `settings-stale-load` |
| double %s starts and ends a call | C: E `double-tap-call-toggle`, `double-press-call-toggle` |
| publishes the broker error and tears down the peer | C: E `broker-connect-error` |
| aborts in-flight setup and ignores a late broker answer | C: E `setup-cancel-late-answer` |
| does not open a second peer until the previous audio peer closes | C: E `factory-close-serialization` |
| declines delegation before user speech and again after an update, then routes a real request | C: E `decline-after-update` |
| routes a push-to-talk request that arrives before its transcript | C: E `delegation-before-transcript` |
| joins the request and routes through multiple tool steps before replying on that delegation | C: E `delegation-tools-and-transcript` |
| instructs the router to list sessions and ask which one when there is no focus | C: E `delegation-no-focus` |
| bounds requests and answers and chunks the answer on UTF-8 character boundaries | C: E `delegation-unicode-chunks` |
| returns an unknown-tool result without invoking the session adapter | C: E `delegation-unknown-tool` |
| returns a timed-out output, aborts that tool and ignores its late result | C: E `tool-timeout-and-late-result` |
| speaks a safe router failure without ending the call and logs the daemon message | P: E `delegation-router-failure` covers safe reply and call survival. The original log assertion checks its logger, which is not an engine port effect; D `broker diagnostics remain private` covers the delegated failure output. |
| stops after six routing steps | C: E `delegation-six-steps` |
| enforces a total 60-second budget, including time queued, and ignores a late result | C: E `delegation-budget-includes-queue` |
| keeps the warm push-to-talk peer open long enough to speak a delegation timeout | C: E `warm-delegation-timeout` |
| routes in arrival order, ignores repeated delegation IDs and remembers completed exchanges | C: E `delegation-serial-dedup-and-memory` |
| remembers only the last four completed exchanges | C: E `delegation-four-exchanges` |
| ignores malformed or non-client delegations and obsolete Responses events | C: E `delegation-obsolete-events` |
| aborts routing and drops queued requests when the call ends | C: E `delegation-cancel-queue` |
| aborts tools on a dropped peer and retains conversation and completed exchanges | C: E `drop-tool-retains-memory` |
| includes earlier turns and actions at connect and in the router after call.end | C: E `caption-folding-reconnect` |
| reads the focused exchange while the offer is pending and includes it at connect | C: E `focus-context-offer-pending` |
| connects without focused context when the read %s | C: E `focus-context-error`, `focus-context-timeout` |
| keeps an available focused exchange when the session overview wait expires | C: E `session-start-timeout-retains-context` |
| waits for the first session sample before connecting, but not forever | C: E `session-first-sample`, `session-start-timeout-retains-context` |
| merges by turn, finalizes both speakers, bounds captions, and coalesces status | C: E `status-batch-and-caption-bound` |
| starts a new caption after a pause on a transcript-only stream | C: E `caption-pause-whitespace-fold` |
| folds a delta before turn.created into the final assistant caption | C: E `caption-delta-before-created` |
| folds captions split by a pause and ignores whitespace differences when matching | C: E `caption-pause-whitespace-fold` |
| records a repeated final event with the same turn ID only once | C: E `caption-final-ids-and-boundaries` |
| folds a user caption when the transcript item and final turn IDs differ | C: E `caption-final-ids-and-boundaries` |
| keeps an unmatched caption from an interrupted assistant turn | C: E `caption-unmatched-interrupted` |
| closes an open caption that does not match and appends the final transcript | C: E `caption-final-ids-and-boundaries` |
| keeps an action caption between folded pieces | C: E `caption-folding-reconnect` |
| captions a question read with the session title | C: E `read-question-caption` |
| treats a transcriptless turn.done as a boundary only for its speaker | C: E `caption-final-ids-and-boundaries` |
| cuts the speaker for key presses or incoming speech, not for deltas from the interrupted reply | C: E `playback-and-transcript-interruptions` |
| delivers announcements once and waits for release, user speech and speaker playback | C: E `immediate-announcement-gates-and-dedup` |
| updates focus without sending a router event to GPT-Live | C: E `call-history-and-focus` |
| retries an update on reconnect only if its single append failed | P: E `append-failure-reconnect-retry` records the original throw and retry, but Rust cannot replay it because `AudioPeer.send` is infallible. Replay requires a fallible adapter API; no public API change is made here. |
| sends one bounded update after the %s turn and any reply have finished | C: E `bounded-update-after-user`, `bounded-update-after-assistant` |
| waits for the reply even when there is a silent gap after the user turn | C: E `announcement-silent-gap` |
| delivers after five seconds if no reply starts | C: E `announcement-reply-fallback` |
| waits for pending delegation even after the reply timer expires | C: E `announcement-pending-router` |
| reloads after-you-speak and holds each queued update until the next finished user turn | C: E `after-you-speak-settings-reload` |
| does not count a late final transcript as new speech for after-you-speak | C: E `late-final-does-not-release-update` |
| reports provider errors: %j | C: E `top-level-provider-error`, `connection-drop-and-provider-error` |
| keeps work from %s open and returns the router reply as commentary | C: E `work-commentary-send_message`, `work-commentary-create_session`, `work-commentary-answer_question` |
| does not bind an unsuccessful or missing session result %s | C: E `work-unbound-result-0`, `work-unbound-result-1`, `work-unbound-result-2`, `work-unbound-result-3` |
| speaks a later %s result on the same delegation and clears voice ownership | C: E `voice-work-binding-progress-and-result`, `work-failed-result` |
| keeps the binding and voice ownership for a waiting question | C: E `voice-work-binding-progress-and-result` |
| uses the newer delegation for the same session | C: E `work-new-binding` |
| remembers voice ownership across connections but sends the result without the old delegation binding | C: E `work-reconnect` |
| routes an ambient %s update through session context with its channel | C: E `ambient-update-finished`, `ambient-update-failed`, `ambient-update-question` |
| forwards only the last six spoken transcript lines to session tools | C: E `tool-last-six-lines` |
| keeps a router %s silent after work has started | C: E `work-failure`, `work-timeout`, `work-steps` |
| chunks long router commentary on UTF-8 boundaries | C: E `work-unicode` |
| coalesces, dedupes and gates bound progress while dropping unbound progress | C: E `work-progress` |
| holds progress while %s | C: E `work-gate-key`, `work-gate-user`, `work-gate-reply`, `work-gate-router`, `work-gate-deferred` |
| uses a fallback progress title when the bound session is absent from the snapshot | C: E `work-fallback-title` |

### Gesture and conversation tests

`engine-gesture.test.ts` uses `recognizes $name` for each row below. These pure fixtures run the same gesture sequences. `cancel second press` and `cancel pending tap` are the recording names for the longer original names.

| Original test title | Recorded pure case |
| --- | --- |
| recognizes single short tap | `single short tap` |
| recognizes 250 ms hold | `250 ms hold` |
| recognizes double at the limit | `double at the limit` |
| recognizes two separate presses | `two separate presses` |
| recognizes key repeat | `key repeat` |
| recognizes tap latch | `tap latch` |
| recognizes tap double | `tap double` |
| recognizes tap during a call | `tap during a call` |
| recognizes two cancelled presses | `two cancelled presses` |
| recognizes cancel during the second press | `cancel second press` |
| recognizes cancel while a tap is pending | `cancel pending tap` |

| `conversation.test.ts` title | Coverage |
| --- | --- |
| ignores blank speech, actions and updates | P `blank entries` |
| keeps the newest 80 entries in order and bounds their text | P `ordered bound` |
| preserves the %s origin of an update | P `voice origin` and `ambient origin` |

### Instruction tests

These entries refer to `instructions.test.ts`. A partial entry identifies inputs not represented by a fixture, even when related behavior has a recording.

| Original test title | Coverage |
| --- | --- |
| labels a %s %s update and describes the run or question | P `voice finished false`, `voice failed false`, `voice question false`, `ambient finished false`, `ambient failed false`, `ambient question false` |
| fits a %s update in 500 bytes without breaking JSON strings | P `original title 0`, `original title 1` and `original title 2` cases for each voice and ambient origin and each finished, failed and question kind. |
| marks a declined delegation as a Felan note | P `declined delegation` |
| puts the overview, focused exchange and update/action history in a background block without spoken turns | P `call 2` |
| omits empty background sections | P `call 0` |
| omits empty or mismatched focused exchanges and accepts either side alone | P `call 3` through `call 7` |
| keeps the newest history and at most 12 sessions within the call byte budget | P `call 8` |
| removes history before removing details from an oversized overview | P `call 9` |
| drops history before the latest exchange and drops the exchange before snapshot details | P `call 10`, `call 11` |
| preserves the router snapshot and marks updates and actions as Felan notifications | P `router 2` |
| bounds update history to 300 bytes with its origin wording | P `router 3`, `router 4` |
| quotes and bounds progress to 500 bytes | P `progress 152`, `progress 153` |
| maps spoken turns into initial items, bounds UTF-8 text and drops blanks and trailing user turns | P `initial 176`, `initial 177` |
| keeps only the last 40 spoken initial items in order | P `initial 178` |
| fits escaped router context below 32 KiB | P `router 5`, `router 6` |
| pins the call and the router reply to a chosen language only when one is set | P `call 0`, `call 1`, `router 0`, `router 1` |
