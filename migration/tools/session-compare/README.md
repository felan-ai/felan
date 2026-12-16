# Session comparison runner

Run these commands from the worktree root with Node 22.23.4 and the existing TypeScript build. Without `FELAN_COMPARE_SLOT`, check `ps` for `session-compare/run.mjs` and host recorders before each run. Wait if one is active. The runner creates a private fixture directory exclusively and never adopts another run's directory.

Set `FELAN_COMPARE_SLOT` to a digit between 1 and 9 to use `realpath('/tmp')/felan-session-compare-s<n>`. Each slot has one owner at a time. Different slots can run side by side, and slotted recorders skip their global comparison wait. An unset or empty variable keeps `felan-session-compare-m1` and the existing waits. Slot names have the same length as the default name because some recorded token counts depend on path length.

The loopback platform still uses port 39179 for `k9` and any `k18` platform case. The llama fixture still uses port 39180 for `k16`. Serialize runners that use the same fixed port, even on different slots. Other provider and service fixtures allocate ports dynamically.

Every launch denies managed dependency installs. With a `tools` map, those executables precede the `claude` and `agy` stand-ins, followed by the system path. Without a `tools` map the stand-ins precede the caller's `PATH`. Only the comparison slot passes through as an additional caller environment variable.

```sh
ps -Ao pid,comm,args | grep -E '[s]ession-compare/run\.mjs|[s]ession-cases/[^ ]*/record\.mjs'
FELAN_COMPARE_HOST=k7 FELAN_COMPARE_ONLY=codex-responses-sse \
  node migration/tools/session-compare/run.mjs record --daemon ts --refresh
```

Use `--refresh` only after a scenario changes. The recorder writes the first TypeScript capture only if a second TypeScript run matches it. Never edit a recording by hand.

Use `startAfter` on a scripted provider reply to hold the HTTP headers or the first WebSocket event until a scenario's `release` step. A part's `after` holds only that part. To put the reply after a projection flush, wait for the preceding user message or the specific tool result's `message.completed` frame before releasing the reply. A fixed `startDelay` does not guarantee that order. Before sending the next client request or ending the case, wait for any final assistant branch update the recording needs. Save the assistant message's entry ID and match that ID in `branch.updated`.

For a child without an attached client, `waitForMessages` can wait for the child's projected message count. For a memory worker, `waitForMemoryJournal` waits for the named tool result in its retained journal. Release the next reply after those steps.

A scenario with `webStartAfter` uses the same named release to hold the web fixture response. `mcpDiscoveryAfter` holds the OAuth server metadata response until the scenario releases it. A scenario can use `releaseWorkspaceFile` to create a named marker in its isolated working directory after it observes a foreground process or tool frame. A scripted shell command can wait for that marker before exiting.

Use `retrySetupWhile` on a `host.setup.read` step to wait for its expected state. Setup reports no state-change notification. The driver retries while the response is in the named pending state and records the first other response. The expected state and the rest of that response still have to match.

```sh
node migration/tools/session-compare/run.mjs compare --daemon ts
node migration/tools/session-compare/run.mjs compare --daemon-cmd /absolute/path/to/release/felan-daemon
node --test migration/tools/session-compare/*.test.mjs
```

Omit `FELAN_COMPARE_ONLY` for a full host run. Use the host recorders for [`k19`](../../session-cases/k19/README.md) and [`k20`](../../session-cases/k20/README.md). See the [scenario catalog](../../session-cases/README.md) for hosts, artifact formats and the previously declared differences. The [Linux check](../linux-check/README.md) runs thirteen hosts in a separate container.

`fixture.json` records the runner's canonical temporary root, UID, platform and checkout independently of the daemon output. The checkout is the directory of the original. Its usual place, `original` in the checkout that `normalization.json` names as `legacyCheckout`, is written as the one word `original`, and any other place as an absolute path. A recording without a checkout was made when the original was that legacy checkout itself. Recordings without that file predate it and use the macOS root and UID listed in `normalization.json`. The comparator derives the namespace from the fixture's `rt` path and checks each capture against its own fixture values. A foreign path, principal or derived key still counts as a difference.

The comparator checks the Chrome ownership warning against the capture platform before replacing it with a token. macOS reports that the fixture cannot verify Chrome; Linux reports that ownership verification requires macOS. Recordings without a platform field came from macOS. The comparator also checks the exact serialized unavailable authorization result in completed `browser_authorize` tools, their messages and transcript entries, and chat completions requests linked to that tool call. It replaces only the platform-specific text. A Linux daemon that emits the macOS text still differs. The browser authorization scenario records no request-size diagnostics. If a chat completions body is compressed, the comparator verifies its original zstd bytes before it replaces the reason. It does not change usage or headers.

The comparator replaces the exact fixture path prefix in frames, transcripts, store rows, platform requests, provider bodies and tool output. It keeps the rest of the path, except for the encoded legacy session directory name and the memory project hash derived from the fixture cwd. It replaces that hash only in `projectKey` and the matching fixture project directory. Compressed provider requests must contain the exact default zstd encoding of their original body before the corresponding fixture path can be normalized. The rest of the provider body, all headers and frame order remain subject to the same checks.

Composition digests cover absolute provider module URLs. The runner computes the expected digests from the fixture's host config and installed module URLs. If a reported digest matches, the comparator uses the digest computed with only the checkout prefix replaced. It reconstructs the legacy digest with the recording checkout path from `normalization.json`. Neither configuration changes nor unexpected digests get a token.

The comparator checks request digest and byte length against the canonical request before comparing the byte length with fixture paths replaced. For the Codex fallback diagnostic it checks the byte length against the captured fallback POST. It also checks native compaction's `tokensBefore` against the original transcript branch and recalculates the number with fixture paths replaced. Provider usage and every unverified count stay unchanged.

A Pi Messages request sends system tool additions, user messages, assistant messages and tool results in `context.messages`. The comparator replaces their timestamps only if the entire message matches the transcript named by the request's `options.sessionId`. The timestamp must fall between that session's first captured prompt and the transcript entry's write time. An assistant or tool result duration must also fit within that interval before it can be replaced. Unmatched messages, older history and other fields keep their bytes.

A stored Pi Messages response failure can contain the URL of the fixture's HTTP server. The comparator replaces just the port of `http://127.0.0.1:<port>/v1/messages` when it matches the server's `providerPort` from `fixture.json`. The detail clock `timestampMs` gets a token only if it falls between the first captured prompt and the assistant error. The diagnostic must follow the assistant error and precede the transcript entry's write time.

Run `FELAN_COMPARE_HOST=k12 node migration/tools/session-compare/run.mjs record --daemon ts` without `--refresh` to verify all seven `k12` references. If creating or refreshing a Pi Messages failure reference, use `portablePiMessagesStacks(files)` on the captured artifacts before writing them. It replaces only the capture checkout prefix in stack frame URLs with `file:///fixture-checkout/`. The command-line recorder writes raw captures and does not call this helper yet. The comparator checks stack presence as it does for other stored diagnostic stacks.
