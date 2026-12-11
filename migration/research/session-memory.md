# Loaded-session memory and eviction

The largest effect measured here is a limit on how many sessions stay loaded without a client: with a limit of eight, opening 400 sessions quickly peaks at 321 MiB where it peaked at 1,603 MiB (the last section, shipped as ADR-043). The sections before it are about the size of one session. Start by freeing the projected history cache when the last attachment detaches. The scratch change removed 78.1 MiB of live allocations across eight 10 MiB sessions, or 9.8 MiB each. Sharing immutable message content between the transcript and the agent would save more for a long history, but touches the path that builds model requests. The same daemon can keep a high RSS after eviction even when it has freed most of the live session allocations.

## Method

The Rust release build came from an archive of `6eea422e`. The reference ran under Node 22.23.4. Both used the packaged host, including codemode, with the Powerline footer off. The generator made version 3 Pi JSONL root sessions with 16 KiB unescaped ASCII text blocks in alternating user and assistant messages. It seeded the model and thinking entries. It ran a loopback scripted provider with no allowed requests. No real store, model, credentials or other fixture runs entered the measurement.

Each size got a new daemon. The driver sampled RSS after readiness, after a cold `sessions.list`, and after attach and a complete paginated walk of `session.history` and `session.tree`. It waited 350 ms before each sample. It confirmed the seed entries and warm residency before measuring a loaded case. For eviction it held all eight attachments through the loaded sample, then detached and waited for `sessions.list` to report `evicted` for all eight. It did the same thing twice. A separate diagnostic used eight new sessions in round two. It read Darwin allocator counters or glibc `mallinfo2`, tested allocator reclamation after eviction, and asked V8 to collect in the TypeScript daemon. `malloc_history`, `heap` and `vmmap` on a separate Rust run identify live allocation stacks.

All rows below are single runs, including each side of an A/B pair. Numbers are MiB unless labelled otherwise. Mac RSS is `ps` RSS and Linux RSS is `VmRSS`. RSS includes resident allocator pages that do not contain live objects, and it can fall under compression or memory pressure without a free. Other builds and Docker were active. The report does not draw conclusions from run time. Live allocator bytes are a better guide to attribution than small RSS differences. These are independent root sessions, not a reconstruction of the earlier child-session-heavy store run. Transcript byte count is not a universal predictor for tool results, images, branch-heavy transcripts, or projects with large context files. The earlier coordinator run reported 1,664 MiB of original RSS and 3,451 MiB of Rust RSS after 150 sessions. Those supplied single-run numbers are not a baseline for this experiment. Eviction timing can account for part of that gap, but the same-cohort macOS result also shows a difference in RSS after both daemons evict.

## 1. What one loaded session costs

Subtract the listed baseline to get the marginal RSS of opening and paging one session. This includes the effects of parse and response allocations that the allocator may keep after the response. It is not a count of the session's heap objects.

| JSONL size | macOS original, listed to loaded | macOS Rust, listed to loaded | macOS original delta | macOS Rust delta |
| --- | ---: | ---: | ---: | ---: |
| 100 KiB | 195.0 to 201.7 | 56.4 to 75.1 | 6.7 | 18.8 |
| 1 MiB | 195.6 to 205.0 | 56.4 to 79.0 | 9.4 | 22.6 |
| 10 MiB | 199.3 to 256.4 | 55.9 to 144.5 | 57.1 | 88.6 |
| 50 MiB | 196.2 to 320.7 | 57.0 to 339.3 | 124.5 | 282.3 |

Linux ran in an arm64 Docker container with glibc 2.36 and networking disabled apart from loopback. The Rust probe was loaded, but did not call `malloc_trim` in a one-session case.

| JSONL size | glibc original | glibc Rust, listed to loaded | glibc Rust delta |
| --- | --- | ---: | ---: |
| 100 KiB | Not measured | 59.2 to 76.0 | 16.8 |
| 1 MiB | Not measured | 59.7 to 82.5 | 22.8 |
| 10 MiB | Not measured | 59.7 to 130.6 | 70.9 |
| 50 MiB | Not measured | 59.7 to 271.6 | 211.9 |

The available build of the original had the macOS Koffi binary. The original Linux daemon could not start without its Linux binary. An offline build of the pinned Koffi source failed on `napi_float16_array` and `Napi::Value` errors. No install or TypeScript build ran, and no glibc numbers were inferred for the original.

## 2. What eviction gives back

The ordinary macOS run used eight 10 MiB transcripts and replayed the same eight in round two. There was no forced collection or allocator reclaim in this run.

| Daemon | Listed | Loaded 1 | Evicted 1 | Loaded 2 | Evicted 2 | RSS drop in rounds 1 and 2 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Original | 197.8 | 336.4 | 117.1 | 339.5 | 114.6 | 219.3 and 224.9 |
| Rust | 56.2 | 448.0 | 324.5 | 430.7 | 329.2 | 123.6 and 101.6 |

The Rust daemon did not return to startup RSS. It did return to roughly the same level after both evictions. That observation alone does not distinguish an allocator that keeps pages from a live cache or leak. Compare the live allocator samples below before interpreting the RSS. The original dropped below the initial RSS, so the drop cannot be assigned entirely to the eight sessions.

The probe run below opened a disjoint second cohort with the same transcript sizes. It used the loaded and evicted samples to measure what remained live. V8 numbers are after forced GC. Darwin native numbers are in-use malloc bytes, not VM reservations. V8 and native numbers measure different allocator views. Do not add them to estimate RSS.

| macOS diagnostic | Ready | Loaded 1 | Evicted 1 | Loaded 2 | Evicted 2 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Original V8 live | 71.6 | 164.0 | 74.3 | 165.8 | 76.7 |
| Original native live | 12.2 | 35.3 | 11.3 | 35.6 | 11.7 |
| Rust native live | 21.7 | 335.0 | 27.5 | 341.1 | 31.9 |
| Rust native reserved | 62.4 | 405.6 | 374.4 | 411.3 | 378.4 |
| Rust RSS before reclaim | 55.8 | 452.3 | 394.7 | 452.9 | 376.9 |

Rust freed 307.5 MiB and 309.1 MiB of live allocations at the two evictions. At least 374.4 MiB of native allocator space remained reserved. The Darwin pressure-relief call returned zero at both Rust checkpoints and did not move RSS there. In the original, V8 still reported 165.5 and 168.8 MiB in use at the two eviction checkpoints before explicit GC. After collection it reported 74.3 and 76.7 MiB. The Rust gap between reserved and live bytes is allocator retention, not another live copy of all eight transcripts. These two rounds do not prove the absence of a smaller leak.

The glibc run repeated the same eight sessions. `malloc_trim` ran only after the evicted RSS sample. The TypeScript glibc comparison was unavailable for the reason above.

| glibc Rust | Listed or ready | Loaded 1 | Evicted 1 | Loaded 2 | Evicted 2 |
| --- | ---: | ---: | ---: | ---: | ---: |
| RSS before trim | 59.7 | 419.7 | 419.0 | 417.9 | 416.6 |
| RSS after trim | Not called | Not called | 86.6 | Not called | 87.5 |
| Native live bytes | 26.0 | 353.5 | 32.4 | 353.5 | 32.4 |

Before trim, RSS barely moved although the allocator reported about 321 MiB fewer live bytes after each eviction. Trimming returned 332.4 MiB and 329.0 MiB of RSS in the two rounds. The second round returned to the first round's live and post-trim RSS levels. That separates page retention from a leak of the released session payload in this fixture. It does not show that calling `malloc_trim` on each eviction is a good shipping policy.

## 3. What the session holds

The macOS Rust stack profile used one 10 MiB transcript. `malloc_history -callTree` reported 22.6 MiB live at readiness and 68.9 MiB after the walk. `vmmap` reported physical footprint of 38.8 and 142.0 MiB. The native counter measured 22.6 and 68.9 MiB. Stack logging was active for most of the run and changes RSS. A separate normal Rust allocation probe gave 21.7 to 60.6 MiB. Use the stack samples to identify owners, not as exact allocator-independent costs.

| Held data | Original | Rust on one 10 MiB fixture |
| --- | --- | --- |
| Parsed transcript | Pi `SessionManager` keeps entries and a by-ID map in `core/session-manager.js`. | About 14.8 MiB under `Transcript::open_with` and `load_entries`. `felan-session/src/transcript.rs` keeps `file_entries`, `entries`, an ID index and labels. The two vectors share entry allocations. `SessionView::read_transcript` shares the visible `Arc<Vec<Arc<Value>>>`. |
| Agent message context | In Pi, the ordinary message projection keeps `entry.message` references. Edited and synthesized messages can differ. The V8 probe measured 71.1 MiB at startup and 85.1 MiB live after full GC with the session attached. It did not break that 14.1 MiB increase down by type. | About 14.0 MiB under `MemoryContext::hook` through `AgentSession::append_custom` and `build_session_context`. `felan-session/src/context.rs` creates owned `Value`s. `felan-agent/src/contract.rs` stores `Vec<AgentMessage>` and `AgentMessage` is `Value`. Composition sets it in `felan-engine/src/lib.rs`; appending the memory message replaces it in `felan-engine/src/run.rs`. This is a second message representation, not a second `Transcript`. |
| Wire history and tree | `apps/daemon/src/daemon/projection.ts` holds a per-session message cache and builds a page from the current branch. Tree queries are separate from that cache. | About 11.6 MiB attributed to `SessionProjection::message` under the two history paths. `crates/felan-daemon/src/projection.rs` keeps `Cached` projected `Value`s, with an encoded cap of 12 MiB and a count cap of twice the page limit. `projection/snapshot.rs` constructs pages on demand. `session_tree.rs` walks a temporary tree and renders a page. The profile did not show a retained copy of that tree. Its transient work can still grow RSS. |
| Tool, command and model descriptions | `projection.ts` caches a serialized catalog, its digest and the parsed value per projection. The fixture returned 31 tools, 16 commands and one model. | About 206 KiB in the catalog build stack, before other tool and model state. `session_lifecycle.rs` keeps an `Arc<Value>` per session plus registered descriptions and sources, command values, a watched `Arc<Vec<Value>>` of available models, and model and skill generation state. `felan-engine/src/tools.rs` and `felan-extension/src/runner.rs` separately hold executable tools and hooks. The process-wide `BuiltinCatalog` was already 17.3 MiB at readiness and is shared. |
| System prompt and context files | The fixture had no project instructions or skills. It still got the packaged memory context at startup. | `PromptOptions` in `felan-engine/src/lib.rs` holds the preamble, paths, skill metadata and the append text. The built-in preamble is 2,555 bytes. Prompt assembly in `felan-engine/src/prompt.rs` and per-turn project data are not an extra persistent copy of transcript messages. The fixture had zero project context files. There is no measured saving for sharing variable instructions or skills. |
| Extension state | The same packaged extensions ran. The startup memory context adds one custom tree entry per opening in the measured fresh cases. The experiment did not take a per-extension V8 heap snapshot. | `registry::Entry` keeps scoped services, `AgentSession`, process runtime and UI. Each session loads the runner and registrations in `session_lifecycle.rs`. `ext-context` owns its session state, `ext-mcp` owns a lifecycle and server config, `ext-insights` owns a session view and queue, and `ext-prompt-history` owns presentation state. `ext-subagents` binds tool handlers to session services. `ext-codemode` installs declarations and execution closures. We did not invoke those tools. `ext-powerline` did not start its footer worker. The memory extension's 14.0 MiB stack is nearly all the agent context rebuild above, not 14.0 MiB of its own state. The remaining extension bytes were not isolated from registrations and other session state. |
| SQLite and store | `DaemonControlStore` retains the committed object rows and serialized persistence records, including after eviction. Its JavaScript rows are part of the V8 heap, not native `malloc` bytes. | `ControlStore` owns one SQLite connection and global `ControlState` and `Rows`. The exported SQLite allocator counter was 595,344 bytes ready, 667,024 bytes with one session warm, and 1,179,024 bytes with eight warm in the scratch control. These are process totals. `ControlState` and `Rows` use Rust allocations outside that counter. |

For a finer view of extensions, the table below groups inclusive live allocation stacks by the first resolved `felan_ext_*` frame on each branch of the same macOS profile. It excludes descendants of an already counted frame. A state allocation can be attributed to the caller, a generic registration or an inlined function, so these one-run numbers describe stack attribution, not sizes of extension structs.

| Rust extension stacks | Attributed live KiB |
| --- | --- |
| Memory | 14,431, almost all the agent context rebuild |
| Subagents, RTK optimizer | 341, 317 |
| Background bash, tasks, web access, ask user, Prewalk, browser | 79, 72, 57, 48, 42, 35 |
| Codex, session compaction, Claude Code, fusion | 21, 18, 13, 6 |
| Codebase Memory, DiscreteStack, MCP, MarkItDown, context, output style | 5.4, 4.2, 3.4, 3.3, 3.0, 2.8 |
| Context view, prompt history, insights, Antigravity, model tools, session title | 2.1, 1.9, 1.8, 1.5, 1.2, 1.0 |
| Felan API, codemode, Powerline | No distinct attributable stack. This does not imply zero bytes. |

The other call stacks include per-session providers and services, projection IDs and indexes, request and socket state, and allocations without an identified owner. The named buckets are rounded inclusive stack totals. They are not exhaustive object accounting, and nested labels in the same stack must not be added twice. The extension service cache in `session_history.rs` is not the `session.history` wire operation. Its `Loaded` entries are bounded to 32 entries and 64 MiB with a 30-second idle timer, per service instance. The fixture did not call it.

## 4. What survives a session

| State after opening | Original | Rust |
| --- | --- | --- |
| Control rows | `apps/daemon/src/daemon/control-store.ts` keeps `state` and `PersistedRows` for the daemon lifetime. Rows do not disappear on ordinary eviction. | `felan-store/src/store.rs` keeps `ControlState.sessions`, including committed projections. `felan-store/src/rows.rs` keeps serialized `Cached.data` and row identity separately to avoid rewriting unchanged rows. The eight-session scratch control had 8 session rows, 2,048 projection rows, and 280,192 bytes of serialized row data in those two tables. There were no durable requests, interactions, continuations, or resources in this fixture. |
| Legacy discovery and previews | `registry.ts` retains previews by session ID and deletes them on deletion or discarded drafts. Its legacy lookup may allocate while finding unregistered files. | `legacy.rs` builds its listing from owned headers on demand. It does not keep a parsed legacy transcript cache. Execution `Summaries` in `executions/records.rs` is separate and does not populate from this root-only walk. |
| Logs, processes and remote state | The fixture had no commands, resumed executions, or remote session publication. | `agent_logs.rs` sends log items through bounded subscriber queues and reads files on demand. Registry `Executions`, processes and remote indexes may hold state for their own lifetimes. The fixture does not exercise those paths. |

The distinct-cohort diagnostic left 4.4 MiB more Rust native allocations live after opening eight new sessions in round two. SQLite accounted for 599,040 more bytes of live native allocations. The original left 2.4 MiB more post-GC V8 heap live and 0.4 MiB more native heap live. This is a net difference between checkpoints. It includes metadata, caches and other daemon state, and does not assign all remaining bytes to store rows. The glibc Rust repeat kept 8 session rows and 2,048 projection rows after both evictions. Their serialized data totalled 280,024 bytes each time. The small control rows show why freeing the loaded registry entry does not restore a new daemon byte for byte. They do not account for hundreds of MiB of persistent Rust RSS in this fixture. A store with many rich projections or pending requests can retain more. The experiment does not bound cold memory for all such stores.

## 5. What to share or free first

| Rank | Change and files | Scratch result, one run per side | Behavior risk and check |
| --- | --- | --- | --- |
| 1 | Drop `SessionProjection::cache` on the last detach in `felan-daemon/src/registry.rs` and `projection/live.rs`. Also consider a total byte budget for warm sessions if many clients remain attached. | 78.1 MiB fewer live bytes across eight 10 MiB sessions after detach, or 9.8 MiB per session. In that run the variant's own RSS fell from 451.5 to 408.6 MiB on detach. The 32-session 100 KiB case saved 3.7 MiB live, about 118 KiB per session. | Low for idle detached sessions. Rebuilding must use the same source, message ID, origin, projector and byte counts. An active detached run can repopulate the cache. Record reconnects, projection edits and streamed frames before shipping. |
| 2 | Share immutable text and content between `felan-session/src/context.rs`, the `AgentContext` in `felan-agent`, and `felan-engine/src/{lib,run}.rs`. Keep per-branch edited messages and per-request hook mutations separate. | Omitting the agent history in a diagnostic build removed 11.5 MiB live at 10 MiB and 57.2 MiB at 50 MiB. It removed 91.7 MiB across eight 10 MiB sessions. Omitting messages is not a usable fix. | High. Keep the same compaction boundaries, extension context, model request bytes and native event bytes. Use an owned copy only where a hook changes the message. Prove this against the model request recordings, including edits and compaction. |
| 3 | Share identical rendered catalogs across sessions using weak references in `felan-daemon/src/session_lifecycle.rs`. The fixture catalog is 30,428 wire bytes in both daemons. | Sharing by ordered serialized bytes removed 5.7 MiB live across 32 sessions with the same catalog, about 183 KiB per session across the cohort. The eight-session case saved 1.2 MiB. | Low for the final immutable JSON if equality includes key and list order. Keep invalidation for tool names, skill generation, and available models. The scratch build interns the rendered value only. Tool and command handlers still belong to the session. |
| 4 | Share static schema and prompt fragments after the above changes. Consider `Arc` or static references for built-in declarations and the preamble. | No separate schema or prompt A/B. The 2,555-byte preamble is the maximum raw text saving from sharing that preamble per additional session. | Do not pool whole prompts by root ID alone. Model and tool selection, skills, settings, working directory, child instructions and context edits may differ. Do not share tool executors, UI registrations or mutable extension state. |

The scratch comparisons matched 90 session scans for the three probes. They matched the full ordered seeded history and tree entries, counts and catalog hashes. They did not compare unsolicited frames or execute model requests. The 20 initial macOS pairs also matched across the seeded entries and catalog. The initial raw reports differed on `tree.extra` because the runtime-generated memory summaries named different fixture directories. Replacing only those directory prefixes for analysis gave 20 of 20 identical extra summaries. This is not a product difference. No production code change is proposed as proven wire-compatible by this benchmark alone.

## Shared model catalogs and detached history

The before build for this follow-up was `1c71fe30`. The macOS profile of one 100 KiB transcript went from 22.6 to 27.9 MiB of live malloc allocations and from 39.0 to 49.9 MiB of physical footprint. Its largest session-owned stack was a new local `ModelRegistry`, 2,683 KiB. The process already had its own registry and the shared built-in catalog. The extension stack total grew by about 1,238 KiB. The largest stacks were RTK optimizer at 305 KiB, subagents at 283 KiB and memory at 216 KiB, which includes the context rebuilt for the startup custom entry. Registration and runner functions had 37 KiB of identifiable stack allocations. Codemode had no distinct stack. Tool declarations, UI state and buffers also appear under their generic registration and projection callers, so this profile does not give separate totals for them. The 100 KiB run without stack logging grew RSS by 17.8 MiB but added 5.0 MiB of live malloc bytes. These counters do not assign the other 12.8 MiB to objects. They include allocator pages left resident by temporary work and other resident mappings.

The local model provider now shares an immutable registry when the configuration file and parsed discovery cache match. It still reads the inputs at each open. Session-local llama catalogs and loads that import legacy Radius records do not share. The discovery publication path can still replace the host catalog without changing a session's snapshot. Extension registrations and tool executors still belong to their sessions.

On the last detach, the registry drops the projection's history cache without resetting message IDs, revisions or the pending frame queue. The next history request builds pages again. A detached run can still refresh the projection on an event. No transcript or engine state changes.

All memory values below are MiB. Each row or before/after pair comes from one run per build. The TypeScript columns use Node 22.23.4. The V8 delta uses post-GC samples. The native delta uses the allocator counter before the collection asked for at that checkpoint. Do not add these columns. RSS uses the sample before the probe at that checkpoint. Some builds and Docker work ran on the same host.

| Transcript | macOS original RSS listed to loaded | Original V8 / native live delta | macOS Rust RSS before / after, listed to loaded | Rust live delta before / after | Rust live drop on detach, before / after |
| --- | ---: | ---: | ---: | ---: | ---: |
| 100 KiB | 199.4 to 203.5 | 3.3 / 0.9 | 56.6 to 74.4 / 56.3 to 70.7 | 5.0 / 2.4 | 0.0 / 0.1 |
| 1 MiB | 200.8 to 216.2 | 4.4 / 6.2 | 56.7 to 82.0 / 56.1 to 77.3 | 8.4 / 5.8 | 0.0 / 1.2 |
| 10 MiB | 199.1 to 247.0 | 14.1 / 28.2 | 56.7 to 145.1 / 56.1 to 139.4 | 39.0 / 36.3 | 0.0 / 9.8 |

The 100 KiB intermediate build with only model catalog sharing added 2.4 MiB live and 13.5 MiB RSS, against 5.0 and 17.8 MiB before. This confirms that the catalog accounts for about half the marginal live allocations in this fixture. The combined build still added 14.4 MiB RSS, above the 6.7 MiB target. At 10 MiB, dropping 9.8 MiB live on detach did not change the sampled macOS RSS.

Each sweep round opened 200 completed children of one root and took 99.6 seconds on macOS. The original, the Rust baseline and the combined build all evicted all 200 children in both rounds. The sweep sampled RSS after each history and tree walk, rather than taking an operating system high-water mark. The two Rust captures matched the original in all 800 scan comparisons. These compare ordered seeded history and tree data and catalogs, not unsolicited frames.

| macOS sweep, one run per daemon | RSS peak after walks, round 1 / 2 | RSS after eviction, round 1 / 2 | Native live at end of sweep, round 1 / 2 | Native live after eviction, round 1 / 2 |
| --- | ---: | ---: | ---: | ---: |
| Original | 355.1 / 325.0 | 321.6 / 313.6 | 14.0 / 12.2 | 12.6 / 12.1 |
| Rust before | 442.5 / 414.9 | 327.5 / 278.1 | 538.6 / 549.3 | 30.2 / 30.3 |
| Rust after | 189.4 / 203.9 | 200.1 / 202.7 | 154.5 / 157.0 | 30.2 / 30.3 |

The original's V8 heap went from 185.3 to 79.7 MiB live in round one and 186.2 to 80.6 MiB in round two, measured after forced collection at the checkpoints. The Rust after build stayed below the original's sampled peak in both rounds. In the Rust after build, the allocator still reserved 202.4 MiB at both eviction checkpoints. Darwin pressure relief returned zero bytes and did not move RSS at any of the four Rust sweep eviction checkpoints. Compression and process residency can make RSS lower than malloc's live bytes, as in the before sweep.

The follow-up did not share the transcript's message content with the agent. The model request path would need separate storage for branch edits and mutable request hooks, plus a byte-for-byte proof for compaction. The changes here do not enter that path. No allocator call was added to the daemon. The workspace forbids new unsafe code, and neither of its existing system crates provides a safe `malloc_trim` wrapper. The probe can call it in a fixture and measure the call itself, but that does not measure a concurrent turn's delay.

## Temporary work during session open

The before build was `a23903ec`, with PF5 already applied. The after build added only the changes below. Both were release builds from the same archived source. The packaged-host fixtures used isolated synthetic stores and a loopback provider that accepted no requests.

On macOS, the `--high-water` probe recorded malloc allocation and free stacks through the 100 KiB history and tree walk. All profile numbers come from one run per build. The heap peaks at readiness were 19.9 MiB in both. The peak through the walk fell from 23.0 to 22.7 MiB. Cumulative allocations through the walk fell from 79.8 to 71.0 MiB, or from 29.3 to 20.5 MiB after subtracting the 50.5 MiB allocated through readiness in each build. Cumulative allocations count a byte again if a later allocation reuses it. They do not predict RSS.

The before peak occurred during extension registration. The second model registry accounted for 2.57 MiB on the DiscreteStack registration stack, in addition to the host's registry. The transcript open stack accounted for about 123 KiB, including the parsed entries. The after peak occurred later. It included 121 KiB under the agent context rebuild and 141 KiB of history projection. In the loaded samples the agent context still accounted for 124 KiB and the cached history for 145 KiB on both builds. The system prompt did not have a separately attributable stack at the before peak. The fixture supplied no project context files. These are inclusive stack sizes, not separate peaks for every stage.

DiscreteStack no longer builds the full registry when `models.json` is unreadable or is ordinary JSON with no DiscreteStack overlay. It still uses the original Rust loader for overlays and for inputs that might be JSON with comments or trailing commas. The history page now moves the projected entries into the result, and a snapshot within the list limits bypasses the list trim that copied the whole snapshot. The projection only hashes an assistant message to match a completed message when it has completed IDs to check. Transcript parsing already reuses a line buffer and did not need a change.

Each RSS and live-allocation value below is from a single run per build and size, without stack logging. The columns are in MiB. The RSS delta is `loaded1` minus `listed`. The TypeScript reference used Node 22.23.4.

| Transcript | TypeScript RSS delta | Rust RSS delta before / after | Rust live delta before / after |
| --- | ---: | ---: | ---: |
| 100 KiB | 6.53 | 13.62 / 12.19 | 2.44 / 2.43 |
| 1 MiB | 18.17 | 21.45 / 19.59 | 5.79 / 5.78 |
| 10 MiB | 48.08 | 86.94 / 85.12 | 36.33 / 36.31 |

The 100 KiB session still adds 9.76 MiB more RSS than live allocations in the after run. The profile finds temporary work but does not explain that entire gap. All three size scans matched the original for ordered history and tree entries and the catalog.

The large-history check ran the maintained 300-turn `attach.long`, `fork.large`, and `resume.large` workloads. It warmed each daemon with one create and empty attach. The check used ten trials per Rust build and host after one discarded warm-up, alternating build order. The checked outcomes matched one TypeScript reference run per host. Times below are medians in milliseconds.

| Host | Attach before / after | Fork before / after | Reload before / after | Attach after reload before / after |
| --- | ---: | ---: | ---: | ---: |
| `m1` | 30.41 / 29.23 | 28.54 / 27.78 | 28.57 / 28.31 | 6.12 / 5.48 |
| `packaged` | 55.98 / 52.04 | 56.37 / 55.07 | 49.19 / 51.61 | 6.23 / 5.89 |

Packaged reload was 2.42 ms slower at the median. Its maximum fell from 288.78 to 72.64 ms. This set did not isolate the cause of the reload variance.

The release build matched 166 existing session cases, including all seven native compaction cases, both restored Powerline cases, both restored read cases and both Codemode order cases. The `agent-environment` case was not run on `m1` or `k4` because it requires reading a `.env` file. No recording or comparison rule changed.

ADR-018 requires a new exception for direct allocator calls. No safe `malloc_trim` or `mallopt` wrapper is available in the existing dependencies, so the daemon does not call either. The earlier macOS pressure relief returned zero. There is no new trim timing or concurrent-turn result. The private networkless Linux build stopped because the offline registry cache lacked `openssl-probe v0.2.2`. This run did not mount the store-check build cache. There are no new glibc size, sweep or two-round eviction numbers. The 419.0 to 86.6 MiB glibc drop above remains the earlier single-run PF4 diagnostic, not a result of these changes. Transcript and agent message sharing was left alone.

## A fast sweep of many sessions

This test uses the packaged host with Powerline off and no model requests. The driver registers 400 cold version 3 root sessions in a private control database. There are 280 transcripts of 300 KiB, 100 of 2 MiB and 20 of 10 MiB. Their mean is 1,234 KiB. Unique activity times put the fixed shuffled mix in the same listing order for each daemon. No real store or credentials enter the test.

For each listed session the driver attaches, walks every history and tree page, detaches and samples daemon RSS. It does not pause between sessions. It samples again after 90 seconds, then replays the first 50. The median and p90 measure one attach through detach, before sampling RSS. Sweep time includes the samples. Peak RSS means the largest post-detach sample across both passes, not the allocator's live bytes or the kernel's high-water mark. The eviction counts come from `sessions.list` at the end of each pass. They count previously opened sessions that are cold at that point, whether the 60-second timeout or the bound evicted them.

Each Rust build uses a separate copy of `79ed55bd`. The [patches](session-memory/README.md) do not change product source in the worktree. The original uses the built TypeScript workspace and Node 22.23.4. The Linux configuration uses the arm64 `linux-check` image with glibc 2.36, networking disabled apart from loopback and a 3,400 MiB container limit without swap. The limit covers the Node driver and file cache too. This is a fixed synthetic workload. It does not reproduce the mix of state, content and tools in the 3,167-session store that prompted the test.

The bound runs on the last explicit detach or socket disconnect and on the 15-second idle pass. It picks the oldest detach among candidates that meet the existing eviction checks. Sessions that become eligible later without a detach still wait for the idle pass. Trim calls glibc after an eviction pass that closed a session, once the pass has dropped its resident references. The allocator patches change the Rust global allocator in `felan-daemon`, not every allocation in a native dependency. The zero-decay jemalloc variant sets both dirty and muzzy decay to 0 ms and leaves the other defaults alone.

### Results

RSS is in MiB. The last RSS is the last sample of the first pass. An incomplete pass reports its last successful sample.

| Variant | Opened first + replay | Peak sampled RSS | Last RSS | RSS after 90 s | Replay RSS | First sweep s | Median / p90 ms | Evictions first / replay |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| macOS TypeScript original | 400 + 50 | 1209.7 | 1203.5 | 1107.6 | 1140.1 | 39.5 | 63.5 / 143.3 | 0 / 0 |
| macOS HEAD | 400 + 50 | 1603.0 | 1603.0 | 836.7 | 906.1 | 68.5 | 146.9 / 253.1 | 0 / 0 |
| macOS HEAD repeat | 400 + 50 | 1644.3 | 1641.4 | 1499.6 | 1033.5 | 57.4 | 130.8 / 224.4 | 0 / 0 |
| macOS Bound 8 | 400 + 50 | 321.3 | 321.3 | 262.3 | 281.5 | 26.1 | 51.0 / 81.0 | 392 / 42 |
| macOS Bound 8 repeat | 400 + 50 | 307.4 | 307.4 | 246.4 | 265.6 | 26.3 | 51.2 / 81.9 | 392 / 42 |
| macOS Bound 32 | 400 + 50 | 386.5 | 386.5 | 321.1 | 345.4 | 30.4 | 63.2 / 94.8 | 368 / 18 |
| macOS, the shipped build (`ef4c21f9`, bound 8) | 400 + 50 | 292.7 | 292.7 | 235.9 | 246.5 | 28.1 | 55.6 / 87.7 | 392 / 42 |
| Linux HEAD | 400 + 50 | 2611.7 | 2611.7 | 2606.1 | 2606.1 | 76.4 | 185.2 / 266.9 | 123 / 0 |
| Linux HEAD repeat | 400 + 50 | 2615.3 | 2614.2 | 2615.3 | 2614.9 | 73.5 | 174.7 / 257.9 | 0 / 0 |
| Linux Bound 8 | 400 + 50 | 246.0 | 245.8 | 245.9 | 246.0 | 53.2 | 127.0 / 156.4 | 392 / 42 |
| Linux Bound 8 repeat | 400 + 50 | 245.7 | 245.5 | 245.7 | 245.7 | 53.1 | 126.7 / 156.2 | 392 / 42 |
| Linux Bound 32 | 400 + 50 | 418.6 | 418.4 | 418.5 | 418.6 | 51.2 | 117.8 / 149.8 | 368 / 18 |
| Linux Trim | 400 + 50 | 2619.4 | 2619.4 | 358.6 | 581.4 | 70.6 | 163.7 / 251.1 | 0 / 0 |
| Linux Bound 8 + trim | 400 + 50 | 220.0 | 198.2 | 166.7 | 198.6 | 53.8 | 127.7 / 159.6 | 392 / 42 |
| macOS mimalloc | Not run | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| macOS jemalloc | Not run | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| macOS jemalloc, 0 ms decay | Not run | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| macOS Bound 8 + mimalloc | Not run | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| Linux mimalloc | Not run | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| Linux jemalloc | Not run | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| Linux jemalloc, 0 ms decay | Not run | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| Linux Bound 8 + mimalloc | Not run | n/a | n/a | n/a | n/a | n/a | n/a | n/a |
| Linux TypeScript original | No Linux Koffi binary | n/a | n/a | n/a | n/a | n/a | n/a | n/a |

Two runs of the same build differ by 41 MiB of peak for HEAD and 14 MiB for the bound of 8 on macOS, and by 4 MiB and 0.3 MiB on Linux. The sweep time differs by 11 s and 0.2 s on macOS and by 3 s and 0.1 s on Linux. The 90-second sample of macOS HEAD differs by 663 MiB between its two runs, so it says nothing. No run was killed: the synthetic roots did not reproduce the kill of the real store, where a session also has extensions with state and a root has hundreds of children.

The bounded builds of 8 and of 32 each matched all 41 eligible `m1` cases. The runner used the existing `provider-digest` and `streaming-usage` rules. The `agent-environment` case was not run because it needs a `.env` file.

### What a client can see of the bound

`sessions.list` reports such a session as `evicted`, with the revision of the eviction, before the 60 s are over. The next `attach` restores the session from its file instead of reusing it. The sweep compares history and tree after each attachment and found them equal to the original's in all 900 scans. It does not compare every request between a detach and the next attachment.

### Recommendation and what was shipped

The bound of 8 lowers the sampled peak by about 80 percent on macOS and 91 percent on Linux and makes the sweep faster, with no dependency and no `unsafe` call. `malloc_trim` alone leaves the peak where it was, because the peak is reached while the sessions are loaded. On top of the bound it lowers the peak by 26 MiB and the size after 90 s by 79 MiB on Linux, for an `unsafe` call. The allocator crates were fetched (`mimalloc` 0.1.52 with `libmimalloc-sys` 0.1.49, `tikv-jemallocator` 0.6.1 with `tikv-jemalloc-sys` 0.6.1) and their patches apply, but no run of them finished, so they are not ranked. The original did not start in the Linux container because the prepared dependencies hold no Koffi binary for it.

The bound of 8 was shipped as `ef4c21f9` (ADR-043, I-037), with two changes to the scratch patch: a detach does not wait for a session that is being opened when nothing can be over the limit, and a failed eviction does not fail the detach. The row "the shipped build" is that commit, measured while two other builds ran on the machine.

## Memory after thousands of different attachments

The earlier Linux store sweep reported Rust at 803, 993, 1,098 and 1,673 MiB at 1, 100, 1,000 and 3,167 opens. The last two points differ by 0.265 MiB per open. The original grew by 0.393 MiB per open between those same points, from 1,951 to 2,803 MiB. The Linux figures are RSS, not live allocations. The store already held 2,590 session rows and about 35,000 message rows. About 550 files lacked session rows. The macOS run below does not use that store.

The 4,000-session synthetic store uses 1,300 registered roots, 2,000 completed children and 700 transcript-only roots. It starts with 3,300 session rows and no projection rows. It has 76,795 transcript messages and 4,952,780,800 transcript bytes, or 1.18 MiB per session. The median is 100 KiB and the first file is 50 MiB. All transcripts use version 3 and plain text with a target payload of 65,536 bytes per message. The fixture does not attempt to reproduce the real transcript versions, turns, branch shapes, project paths, or extension storage. The allocator is Darwin malloc rather than glibc. A cold `sessions.list` checks the inventory before the sweep and can populate caches before the first attach. Every timed attach uses the packaged host with Powerline off. The provider has no allowed calls.

The TypeScript reconnaissance run used Node 22.23.4. It completed 711 scans and stopped at `memory-0711` with `session.history: rejected` and `resync_required`. The driver had thrown away the newest history page from attach and requested it again with the attachment revision. A newer revision invalidates that cursorless request by design in `apps/daemon/src/daemon/commands.ts:130`. The driver now consumes the snapshot page and starts network history requests at its older cursor. It still checks that every seeded history and tree entry appears once. These measurements precede that driver fix. V8 reports heap bytes in use without a forced collection. Neither its heap size nor its native malloc counter is a measure of how much V8 could free.

| Original reconnaissance checkpoint | RSS MiB | Native live MiB | V8 used MiB | Session rows | Projection rows |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ready | 246.13 | 12.67 | 114.79 | 3,300 | 0 |
| Listed | 580.16 | 91.91 | 287.89 | 3,300 | 0 |
| 1 | 1,653.34 | 19.97 | 1,342.15 | 3,300 | 256 |
| 100 | 1,981.33 | 18.73 | 741.08 | 3,314 | 2,104 |
| 500 | 2,779.45 | 24.03 | 1,882.05 | 3,384 | 7,144 |

The unmodified Rust release from `7b9fe2e4` opened 2,542 sessions before the combined run hit its 1,180-second deadline. Its own sweep took 814 seconds before cancellation. It did not reach the 4,000 or final idle checkpoints. From 1,000 to 2,000 opens, RSS fell by 59.18 MiB while live malloc bytes rose by 65.68 MiB. The RSS in that interval did not follow the Linux store slope. The 2,000 point includes any payload still held by the eight recently detached sessions. SQLite heap stayed near 5.17 MiB after listing. Serialized control row data rose by 2.15 MiB in that interval. That number does not include parsed rows, keys or other allocations.

| Rust baseline checkpoint | RSS MiB | Live MiB | Reserved MiB | SQLite live MiB | Session rows | Projection rows |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ready | 115.20 | 74.15 | 114.42 | 5.16 | 3,300 | 0 |
| Listed | 138.34 | 54.48 | 146.42 | 5.16 | 3,300 | 0 |
| 1 | 459.41 | 172.27 | 346.42 | 5.17 | 3,300 | 256 |
| 100 | 617.80 | 92.20 | 366.42 | 5.17 | 3,314 | 2,104 |
| 500 | 445.42 | 77.10 | 370.42 | 5.17 | 3,384 | 7,144 |
| 1,000 | 430.56 | 92.83 | 410.42 | 5.17 | 3,475 | 15,054 |
| 2,000 | 371.38 | 158.51 | 450.42 | 5.17 | 3,650 | 31,144 |

The scratch counts build used the corrected driver and the same 4,000-session plan. It completed 3,795 scans before its 1,800-second deadline, so neither large run has a 4,000-session or all-evicted point. RSS rose 47.94 MiB from 1,000 to 2,000 opens in the counts run and fell 59.18 MiB in the unmodified run. Both slopes are below 0.265 MiB per open over that interval. The paired live counts agree much more closely. The two runs do not establish that RSS has reached a limit. At 2,000 the eight warm projections covered 290 transcript entries, compared with 40 entries at 1,000. The post-detach samples alone cannot assign the whole 65.71 MiB live increase to retained cold state.

| Scratch counts checkpoint | RSS MiB | Live MiB | Reserved MiB | Residents | Early eviction entries | Dead memory attachments | Child summaries / task snapshots |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Ready | 109.41 | 74.18 | 106.42 | 0 | 0 | 0 | 0 / 0 |
| Listed | 134.97 | 54.53 | 134.42 | 0 | 0 | 0 | 0 / 0 |
| 1 | 439.55 | 172.28 | 342.42 | 1 | 0 | 0 | 20 / 1 |
| 100 | 571.75 | 92.21 | 362.42 | 9 | 91 | 91 | 60 / 41 |
| 500 | 481.09 | 77.13 | 374.42 | 9 | 358 | 491 | 260 / 241 |
| 1,000 | 307.84 | 92.87 | 406.42 | 8 | 249 | 992 | 500 / 500 |
| 2,000 | 355.78 | 158.58 | 462.47 | 8 | 173 | 1,992 | 1,000 / 1,000 |

At both samples with nine residents, one parent stayed warm with a warm child. The bound applies to eligible sessions and excludes such a parent. At every measured detach checkpoint the client and the broker had no session attachments, and the projections had no cached pages or queued frames. Ownership watches stayed at two after launch. The scratch store counts agreed with the baseline row counts at each shared point. It also kept one revision ceiling per opened session and 700 legacy summaries after listing. The request, orphan-projection, process, and broker wait queues did not grow in this sweep.

### Where retained objects come from

The scratch counters do not alter the attach, paging or teardown code unless a variant is selected. `registry.rs` counts resident entries and early evictions. `eviction.rs:101` prunes the early-eviction index at the 60-second horizon on the idle pass. `server.rs:504` discards the connection's attachment, `broker.rs:110` removes the broker attachment, and `projection/live.rs:155` unsubscribes its engine listener when the projection drops. After 40 opens the scratch control had eight residents and eight live projections, no client attachments, zero cached history pages and zero pending admission lanes. After idle, the residents, live projections, and early-eviction index were empty. One broker console belonged to the driver connection.

`commands.rs:737` retains previews for registered sessions. Listing warmed that cache before the first attach, so its growth in this run reflects listing and adoption rather than an attachment left in the registry. `legacy_summary_cache.rs:15` bounds the legacy summaries to 2,048 entries. The execution summary cache at `executions/records.rs:204` filled with 20 child summaries when the parent opened and still held them after idle. The summaries can be reused on the next child query. `process_runtime.rs:481` also kept 20 root task snapshots. `remote.rs:268` reads them when it constructs publication resources. The original keeps a corresponding `taskGraphs` map in `apps/daemon/src/daemon/registry.ts:176`. This fixture did not publish to a platform or exercise pending work. Those reusable maps should not be counted as leaked session engines.

The scratch control exposed a smaller leak in the local memory coordinator. At `crates/felan-ext-memory/src/local/coordinator.rs:286`, each attachment pushes a `Weak<Attachment>` into the coordinator's vector. `detach` at line 990 drops the change sender and removes the project's weak reference but leaves the coordinator's reference until some other operation calls `changed`. At the 40-session idle checkpoint, 41 vector slots held just one live attachment. The other 40 kept their Arc allocations alive even though their fields had dropped. `Attachment` is 432 bytes in this build. The 1,992 dead entries at 2,000 opens account for at least 0.82 MiB, before Arc headers, allocator rounding and the vector. The original removes the attachment immediately at `packages/ext-memory/src/local/coordinator.ts:452`. Removing the matching coordinator entry in Rust `detach` is the proposed fix. Do not clear the whole vector, since other sessions and the scheduler still subscribe. Fixed in `72ebd815`: the detach removes the reference, as the original does.

`felan-store/src/store.rs:482` clones a vector of `Arc<Value>` in `snapshot()` rather than retaining a new deep copy per attachment. The live owners are `ControlStore.state`, the serialized `Rows` tables and indexes, and the per-session revision ceilings. `database.rs:298` caps prepared statements at 48 on the connection. In the 40-session scratch control, clearing prepared statements freed 0.07 MiB of native live allocation and releasing the SQLite page cache freed another 0.42 MiB. Dropping the parsed and serialized in-memory rows freed a further 2.17 MiB. None of those probes moved sampled RSS, and SQLite still held all 40 session rows and 1,014 projection rows on disk. The statement and page figures come from the same process, after the last eviction. They do not include SQLite in the driver.
