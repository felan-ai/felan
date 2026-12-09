# Prewalk

`PrewalkExtension` registers `/prewalk`, `enter_prewalk` and `exit_plan_mode`. Load it once per session with `Runner::load`. It reads the optional Sessions service to distinguish a child session from its root. A child removes both tools from its active tools on `session_start` and refuses model-requested entry. The capability text comes from the original registration, including its description of subagents.

The extension keeps its phase in memory and refuses `felan:run-hold` while active. It keeps planning guidance at one position in the request context. It removes successful entry controls from that context and retains the plan review tool call. Neither operation rewrites the transcript.

Entry requires a mutation tool and a planning model on the current provider that supports at least high effort. A successful `edit`, `write` or `apply_patch` can trigger handoff. If both Tasks tools were active at entry, the run also needs a successful `TaskCreate` and an in-progress `TaskUpdate`. Plan approval is a handoff condition when review is enabled. It is not a filesystem permission check. A dismissed, unavailable or deferred review does not approve the plan.

| Config field | Default | Effect |
| --- | --- | --- |
| `targetModel` | `low` | Select this tier on the planner's provider, or use an exact `provider/model-id` in scope. |
| `targetThinking` | `medium` | Request this implementation effort, clamped to the target model's supported levels. |
| `restorePlanner` | `true` | Restore the pre-entry model and effort when the run finishes or the session shuts down. |
| `entryApproval` | `deny` | Reject model-requested entry. Use `/prewalk` to enter, or set `ask` to approve each model request or `allow` to enter without asking. |
| `planReview` | `inherit` | Ask for review if `entryApproval` is `ask`. Explicit `ask` and `skip` override this. |

When bound, turn classification supplies entry guidance and the planner profile. The runtime classifier supplies exploration depth, advisory implementation recommendations and completion checks. A `done` answer still requires evidence of successful verification after the last mutation. There is no shell command, network client or classifier provider in this crate. Classification during a run reads the session transcript projection. Model and thinking changes use `update_default: false`. Bind selection automation to support session-only changes. The extension releases its selection claim on exit.

## Verification

Run `node crates/felan-ext-prewalk/tests/generate.mjs` at the repository root to compare the recording with the built TypeScript package. Add `--write` to regenerate the files. The generator creates its own home, agent and temporary directories and removes them on exit. It does not start a client or daemon.

`tests/cases.mjs` invokes the default TypeScript extension with a recording host. It also runs the package's planner, reducer and classifier functions. Rust replays 20 lifecycle sequences, 66 planner-profile inputs, 18 reducer sequences with 37 turn decisions, four arming checks, two verification histories and two cancellation sequences. The tests compare JSON through `felan-json`. They replace the injected context timestamp with zero. For large plan forms they compare the SHA-256 digest and UTF-8 length of the complete Markdown and compare every other field directly. The generator also checks the compiled-in definitions, classifier questions and prompt text. A missing Node executable or missing TypeScript build skips only the live comparison.

The Rust fixture records status changes, UI requests, nested lifecycle events and model and effort selection. It uses a temporary model registry and a fake runtime classifier. The fake runtime rejects process and filesystem calls. `public_extension_metadata` loads the public extension. The lifecycle fixture injects an idle-session query and the root or child identity so it does not need a daemon or engine dependency.

## TypeScript test map

Paths in the table are relative to `packages/ext-prewalk`. Line numbers identify the start of each `it` or `it.each` declaration.

| TypeScript file and lines | Rust test | Behavior |
| --- | --- | --- |
| `src/__tests__/state.test.ts` 31, 35 | `arming_tools` | Accept each explicit mutation tool and reject shell-only arming. |
| `src/__tests__/state.test.ts` 44, 51, 62, 72, 80, 87 | `turn_reduction` | Match call IDs and successful mutation results, delay tool entry by a turn, reject non-mutations and wait for approval. |
| `src/__tests__/state.test.ts` 101, 118, 130, 143 | `turn_reduction` | Require successful creation and claim across turns. Ignore failures, non-claims and unrelated task calls. |
| `src/__tests__/state.test.ts` 158, 167, 177, 185, 199, 208 | `turn_reduction` | Continue once without progress, rearm on success only, enforce the cap, and exclude handoff and ineligible completions. |
| `src/__tests__/planner-profile.test.ts` 23, 35, 42 | `planner_profiles` | Promote low effort, retain supported high effort and prefer an already capable model. |
| `src/__tests__/planner-profile.test.ts` 47, 51, 58, 64, 72, 80 | `planner_profiles` | Use authenticated models in scope on the current provider, find capable alternatives, omit unsupported efforts and handle no model. |
| `src/__tests__/classification-evidence.test.ts` 30 | `verification_evidence`, `classifier_requests` | Match the conversation, call inputs, results and exit code. Keep tool output private. A failed verification changes `done` to `unsure`. |
| `test/service.test.ts` 21, 30 | `public_extension_metadata`, `lifecycle` | Optional Sessions service, config, hook and tool definitions, child tool inventory and refusal. |
| `test/service.test.ts` 39, 50, 60 | `lifecycle` | Unavailable approval, explicit entry in print mode and denial without a dialog. |
| `test/service.test.ts` 67, 88, 103 | `lifecycle` | Full plan and actions, feedback, resubmission, duplicate approval and explicit cancellation. |
| `test/service.test.ts` 111, 128, 146, 164 | `lifecycle` | Non-approval replies, escaped Markdown, multibyte and byte-limit cases, explicit review in print and JSON modes. |
| `test/service.test.ts` 176, 199 | `cancelled_reviews_drain_before_shutdown` | Cancel a pending form through shutdown or the tool signal and reject late approval. Wait for the UI request to finish on shutdown. |

`lifecycle` also checks an active run's hold refusal, stable context placement, a classifier-selected entry route, a manual selection during handoff, target thinking and restoration. `live_oracle` checks the recorded files against Node. None of the TypeScript tests were changed.

## Not ported

The public entry point is the native extension with the package's default generic UI host. The JavaScript factory for injecting a different plan-review host, its legacy dialog fallback, and its TypeBox exports for JavaScript consumers are not Rust APIs. The packaged daemon loads the extension, and the TUI renders the plan review. Live-provider benchmarks are outside this crate. The existing Prewalk evaluation is under `evals/cases/prewalk`.

## Differences

- Rust strings cannot contain a lone surrogate. When a classifier text limit falls inside a UTF-16 pair, Prewalk stops before that character. Plan length validation still counts UTF-16 code units, and form byte limits count UTF-8 bytes.
- Cancellation returns the abort message through the extension's string error type, not a JavaScript `AbortError` object.
- A background `/prewalk <task>` user-message submission failure goes to the runtime logger. The TypeScript loader emits a Pi extension runtime error. No classifier, selection or review error is treated as approval.
