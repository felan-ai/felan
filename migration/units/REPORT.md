# Three unit ports

`rust-anything` 5.1.0 scaffolded seven of the thirteen functions declared and exported in these three files. The final gates passed all 1,258 recorded calls with exact comparison, including the exception type and message. No cases were dropped, no known differences were accepted, and no tolerance or key-order override was used. The application still runs the TypeScript implementations. No shadow or switch was installed.

| Unit | Generated | Test calls | Extra inputs | Exact diff | Threw | Gate |
| --- | ---: | ---: | ---: | ---: | ---: | --- |
| `model-tiers` | 623 | 59 | 46 | 728/728 | 15 | 19/19 checks |
| `data` | 24 | 9 | 18 | 51/51 | 40 | 18/18 checks |
| `cli-command-suggestions` | 432 | 22 | 25 | 479/479 | 0 | 19/19 checks |

## What the bridge carried

`model-tiers` ports `parseModelReference`, `formatModelReference` and `getModelFamily`. The bridge declined `isModelTier`, `getModelStrength` and `selectModelForTier` because it could not resolve the type derived from the `MODEL_TIERS` const tuple. The selector can also take a classifier callback. The constant and the type declarations remain in TypeScript. The original combines the model ID, a space and the name before testing token boundaries. Consequently `openrouter/o3` with no name yields `openrouter`, not `openai`. The recording keeps this result. The named-provider map and the aggregate-provider set have no entries in common in the source revision tested.

`data` ports `parseTaskViewRequest` and `parseTaskViewAction`. The bridge declined `createTaskViewPublication`, `parseTaskViewFrame` and `assembleTaskView` because their `TaskState` or `Task` contracts depend on the `TASK_STATUS_VALUES` tuple. It did not bridge the constants `TASK_VIEW_PAGE_BYTES`, `MAX_TASK_VIEW_PAGES` and `TASKS_HINT`, or re-exports. Those include the status and view tuples, `emptyTaskState`, `listTasks`, `taskAvailability`, `formatTaskDetails`, `formatTaskLine`, `formatTaskSummary`, `taskGraphLayers` and `readTaskDetailData`. Type-only exports have no runtime binding. The two parsers do not constitute a port of task publication or graph assembly.

`cli-command-suggestions` ports both functions, `suggestCommand` and `suggestTopLevelCommand`. `DAEMON_COMMANDS` remains a TypeScript constant, with the same vocabulary in the Rust implementation. The port checks for one UTF-16 insertion, deletion, substitution or adjacent swap. It does not need the reference's full edit-distance matrix.

## Recording and limits

`record-tests.sh` runs the existing specs against disposable copies of the sources. `record --from-tests` instruments the target file. It must not be pointed at the live TypeScript tree during this port. The script compares the source copies after recording, then copies the tool's intact `cases.jsonl` and `recorded-from.json` into each unit. Extra inputs contain arguments only. Rust integration tests replay every recorded return or exception, independent of the Node bindings. `felan-json` parses the cases and writes the comparison strings.

* The model spec ran all 28 tests. The recorder reached 96 of the file's 264 executable lines. Most of the file implements exports the bridge declined. The final gate also matched 103 fresh and 50 perturbed inputs. It excluded 13 fresh inputs outside the TypeScript parameter types.
* The task view spec ran all four tests. All 24 generated calls threw. Existing tests and domain inputs supplied successful close, detail and selection requests, invalid IDs, unknown keys and length boundaries. The final gate found no new held-out inputs. It reported no intentional throws despite the `invalid()` helper. The 40 recorded exceptions and the Rust replay check their messages. The tool provided no line coverage for this unit.
* The CLI spec ran its ten tests that call only the suggestion functions. The other 34 exercise client or daemon-command entry points and were not run. The test resolver makes those entry points throw if called. The final recording covered 54/54 executable lines, and the final gate matched 84 fresh and 100 perturbed inputs.

The first model and CLI gates passed without finding a lone-surrogate mismatch. Direct comparison found that generated `String` and `Vec<String>` guards rejected valid JavaScript strings. A structured model ID with a lone surrogate even formatted as `[object Object]`. The revised signatures carry the tool's UTF-16 marker values. `refresh` regenerated the wrappers. Nine extra recorded calls cover the corrected behavior. No failing recording was edited.

The passing cases cover data values, not arbitrary JavaScript objects with prototypes, getters or methods. For example, TypeScript accepts `parseTaskViewRequest(Object.create({viewId:'inherited'}))`. The native binding drops the inherited property and rejects the request. The generated bridge transmits object data, not its prototype. Calls outside the declared model and CLI types do not have a general equivalence guarantee. Each generated standalone N-API wrapper contains three documented unsafe buffer accesses. The handwritten ports forbid unsafe code. Do not copy the temporary bindings into product crates.

## Wall time

Seconds measured on this machine with `/usr/bin/time -p`. The first build column includes dependency compilation when needed. The last gate ran in a disposable copy with the same sources, Cargo lockfiles, recordings and tests, so its audit log could not write outside this task's directories. Final `cargo-fmt fmt --check`, `cargo-clippy clippy --locked --all-targets -- -D warnings` and `cargo test --locked` also passed against the actual worktree manifests.

| Unit | Bridge | Generated record | Final record with tests and inputs | First build | Refresh and rebuild | Final diff | Final bench | Final gate |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `model-tiers` | 0.47 | 0.18 | 0.70 | 2.54 | 0.06 + 0.54 | 0.36 | 1.37 | 16.38 |
| `data` | 0.33 | 0.15 | 0.77 | 7.20 | not needed | 0.07 | 1.08 | 14.94 |
| `cli-command-suggestions` | 0.32 | 0.16 | 0.59 | 3.11 | 0.05 + 0.46 | 0.35 | 1.00 | 14.79 |

Elapsed time from each scaffold to its final gate was 10m57s, 11m12s and 11m27s respectively. This includes work on the other units, test isolation and investigation. Handwriting time was not timed separately. The test-only captures before adding domain inputs took 0.53s, 0.51s and 0.40s. The model and CLI gates before the UTF-16 repair took 4.61s and 2.39s. `data` first passed in 2.28s. `map . --write` took 0.43s and `map . --check` took 0.37s. The generated map lists 3 of 376 analyzed units. This counts unit crates, not the rest of the Rust workspace.

| Function | TypeScript ns/call | Rust through Node ns/call |
| --- | ---: | ---: |
| `parseModelReference` | 18 | 241 |
| `formatModelReference` | 54 | 875 |
| `getModelFamily` | 588 | 1,645 |
| `parseTaskViewRequest` | 1,062 | 2,109 |
| `parseTaskViewAction` | 1,373 | 1,978 |
| `suggestCommand` | 211 | 1,983 |
| `suggestTopLevelCommand` | 231 | 419 |

With the crossing included, the benchmark's geometric means were 8.4x slower for model references, 1.7x slower for task view data and 4.1x slower for suggestions. These measurements do not measure a Rust caller. None of the bindings should be enabled for speed.

## Reproduction notes

The three bridges used `rust-anything bridge . <source.ts> -o migration/units/<name> --end-state scaffold`. The references were Node 22.23.4 and the workspace TypeScript sources. `data` also recorded successfully against `packages/ext-tasks/dist/data.js` on its first generated run. The final recordings used source, not a rebuilt workspace. Use these commands for the recorded units:

```sh
export CARGO_TARGET_DIR=/tmp/felan-rust-target/B7
migration/units/record-tests.sh
for unit in model-tiers data cli-command-suggestions; do
  rust-anything build "migration/units/$unit"
  rust-anything diff "migration/units/$unit"
  rust-anything bench "migration/units/$unit"
done
rust-anything map . --write
rust-anything map . --check
```

`rust-anything gate <unit>` writes `rust/audit.jsonl` even on failure. Run it in a disposable copy when only `migration/units/` belongs to the task. This run's audit entries are in `migration/units/audit.jsonl`, including the failed first gates. All three initial gates failed only at Clippy after 7.09s, 1.95s and 2.74s. The temporary Cargo home had Homebrew `cargo-clippy` but not its sibling `clippy-driver`. Pointing both at the same Homebrew installation fixed it. `RUSTFMT` pointed to the Homebrew formatter. No final check used the old rustup toolchain. The first successful data and CLI gates refreshed their lockfiles after the test dependency changed. The final gates found all lockfiles current. The gate counts zero assertions in the unit itself because the replay's assertions are in the shared test helper. The direct Cargo run executed that replay in each crate.
