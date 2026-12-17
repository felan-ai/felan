# Incompatibilities with the TypeScript original

Every known difference in behavior between the Rust build and the TypeScript original. ADR-021 sets the rule: a difference is allowed when it fixes a bug, makes the Rust build faster, or removes dependence on JavaScript runtime behavior. Anything else is a defect.

The coordinating session maintains this file. A task reports a difference in its result and does not edit this file.

Each entry says what differs, who notices, why, and whether it is permanent.

## Permanent

### I-001 Usage on streaming events is the usage at that event
- **What differs.** A `message_update` for a text, thinking or tool call delta reports the usage known when the delta was produced. The TypeScript daemon can report later values on the same event, depending on which provider chunks arrived in one network read.
- **Who notices.** A consumer of JSON mode output or presentation events that reads `usage` before the end event. The end event and the final message carry the same totals in both.
- **Why.** The original value depends on network timing. Reproducing it needed scheduler-dependent batching (ADR-022).
- **Tolerated by.** `streaming-usage` in `session-cases/declared-differences.json`.

### I-002 User and project Pi extensions are not loaded
- **What differs.** `piExtensions.user` and `piExtensions.project` have no effect. The TypeScript daemon asks at startup whether to trust a project's Pi extensions before it loads them. The Rust daemon has nothing to load and never asks.
- **Who notices.** A user who wrote a JavaScript Pi extension.
- **Why.** The Rust engine does not run JavaScript (ADR-004). The user said on 2026-12-09 that they stay out for now and may come back later as separate processes.

## Until the Rust client replaces the TypeScript client

### I-003 A TypeScript client treats a Rust daemon as a different build
- **What differs.** The Rust daemon computes its provider and config digests from compiled-in provider identities, not from module file URLs, and reads nothing from a TypeScript installation. A TypeScript client that sees those digests shows a build warning, sends `host.status` after every hello, and offers a restart that starts the TypeScript daemon. A missing-provider message names the compiled provider, not a JavaScript file.
- **Who notices.** Anyone who attaches a TypeScript client to a Rust daemon that was started without the launcher arguments of ADR-023.
- **Why.** A native binary has no module URLs.
- **Tolerated by.** `provider-digest` in the session comparison. Both comparison tools pass `--provider-digest` and `--config-digest`, so the warning and the extra request do not occur there.

## Until the port is complete

### I-004 Resolved: the Rust daemon advertised fewer operations
Until K9 the hello result lacked `session.remote`, `remote.status` and `remote.configure`. The Rust daemon now advertises the same 53 operations in the same order, and the `advertised-operations` declared difference is gone.

### I-005 Features not ported yet
`MAP.md` lists the units that are open. The "Not ported" sections of the crate READMEs list gaps inside finished units. The ones a user can meet today:
- The Rust `felan` binary has the command line, the headless client, the TUI and ACP. With it as the client all three tmux catalogs, the command-line cases and the ACP exchanges match on both daemons, also when the client starts the daemon from its own executable (gate M7 in `MAP.md`). `felan update` cannot check for or install a release yet (`packaging/update.md`).
- The comparisons run scripted sessions with default settings. An audit of every switch of the original (unit A2) found these that the Rust build accepts and does not act on. The first two groups are confirmed against the code, the others are the audit's reading until their unit has verified them:
  - Fixed: the daemon loads the agent directory's `.env` and applies `httpProxy`, `websocketConnectTimeoutMs` and the idle limit between chunks of a reply (unit K17). Left from it: plain HTTP goes through the proxy without a CONNECT tunnel, which the original tunnels (unit K20). The platform connector now uses the configured proxy (unit K18).
  - Fixed: the Prewalk plan review panel and tool result images are mounted, `/remote login` works, a keybinding edit applies at once, and an invalid ask-user shortcut is rejected (unit V6). Left from it: a tool result image that is not a PNG is not converted for Kitty, and the announcement of an available update is not shown.
  - Fixed: the shortcuts for the thinking cycle (Shift+Tab), the model picker (Ctrl+L), the model cycle (Ctrl+P) and for new, tree, fork and resume (unit V7).
  - Fixed: dynamic thinking. When no thinking level is requested and a classifier is available, the daemon chooses a level for each turn, as the original does (unit K19). Not covered by a recording: classification in a child session, the savings record and resumed sessions. Still missing: the llama.cpp fallback classifier `llama-cpp-classify` (unit P12), so a llama.cpp chat model cannot serve as the classifier. Open: when a root closes while a child's question is pending, the Rust daemon reports `This operation was aborted` where the original reports `Request aborted`, and the aborted entry has no `providerThinkingLevel` (unit K20).
  - Fixed: Alt+Up restores the queued messages into the editor, where it used to clear them on the daemon and lose them. Also fixed from the audit of the TUI (unit A4): Esc restores the queue before it cancels, the follow-up shortcut records history and puts a rejected draft back, the terminal title, late terminal colors, the warning about a daemon from another build with the restart confirmation, and the Herdr status with executions (unit V8). The restart of an incompatible daemon and the delivery to a Herdr socket have unit tests only.
  - While a tool waits for input, the footer's token count can show the estimate from the start of the turn in one build and the usage the provider reported in the other. Both builds can show either, depending on whether the git probe or the savings query ends after the reply: neither redraws the footer for the reply itself (unit X11, `packages/ext-powerline/src/runtime.ts:87-93,129-137`). With a real provider the two numbers are close. The tmux scenarios wait for the estimate before the tool call.
  - Fixed: Cloudflare account and gateway values are applied to chat endpoints too, with a recording each for Workers AI and AI Gateway (unit K20). Gateway adapters other than the completions one have no recording.
  - The clients need `--daemon-runtime` with an absolute path. That the default store is not opened is deliberate until unit F1. A relative path is not accepted.
  - Fixed: Anthropic workload federation (unit P11). Its cache is per adapter and it reads only the environment the host passes, where Pi also reads the process environment.
  - `models.json` overlays for DiscreteStack are applied by the daemon on load, reload and session registration (units P11, K20). No recording runs a turn on DiscreteStack. Overlay credentials, headers and another API at request time are not ported.
  - Fixed: MCP Streamable HTTP resumes a broken stream and reads the stream a server opens (unit X10). Kept differences: a local timeout sends no `notifications/cancelled`, reading stops when the request is complete, and at most 32 replies to server requests run at once on one connection.
  - Fixed: `cacheWarming`, `images.autoResize` for prompt attachments, subagent concurrency and depth, the nested legacy Powerline settings, the readback of a session-only `codex.priority` and `policy.interactionHoldSeconds` (unit K18). The default host of the shipped binary, `remote.share` and `remote.projects` were already equal. Left from it: a queued image is normalized when it is queued and not when it is delivered, the cache warmer compares transcript ancestry where the original compares message identity, and one concurrency scenario writes two control-store rows in another order than TypeScript (unit K20).
  - The llama.cpp command reports the source `<inline:@felan-ai/felan/providers/llama>`, where the original reports the path of its installed module (ADR-037, declared difference `llama-command-source`).
  - Fixed: queued images are normalized when delivered, and the model list has the original's order of providers (unit K21). When a root closes while a child's question is pending, the order of the frames to the two connections depends on timing in the original too, and is not compared.
- llama.cpp models run with `piExtensions.llamaCpp`, as in the original, with two limits: the fallback classifier API `llama-cpp-classify` has no adapter, so a router model can classify only through the native classifier path, and a classifier model keeps the catalog its session started with after a refresh. No real `llama-server` was used.
- Models of Google Generative AI, Vertex, Bedrock and Mistral run, with these limits: no OAuth login for Gemini or Mistral, Vertex takes a Google Cloud key or file-based application default credentials but no metadata or federated credentials, and Bedrock takes a bearer token, static keys or a static profile but no SSO, web identity, `credential_process` or instance credentials and no HTTP/2-only endpoint. None was run against a real account.
- Radius chat models, the `classify` tool and the built-in OpenRouter image models work, with these limits: the classifier takes text and questions but no image attachments, and none was run against a real account. The Radius classifier and image APIs are not ported.
- The Rust daemon has no cloud providers, so it cannot run as the cloud host (units D0 and D1).
- Model catalogs are refreshed from the providers after a login or a logout, as in the original. Two differences remain: a cache write that is already waiting for the file lock cannot be cancelled, and a Radius model with an incomplete definition, such as an empty `cost` object, is rejected where the original lists it.
- A model scope pattern whose brace range expands to more than 1,024 alternatives is rejected. `minimatch` expands it. 151 of 26,123 recorded pattern and model pairs differ for that reason and no other.
- Existing-browser authorization has not been run against a real Chrome.
- Windows does not work. 58 of 62 crates compile for it, and the four that do not are the daemon, the memory provider, the daemon binary and the `felan` binary: there is no Windows host runtime, no named pipe transport and no console driver. Nothing has run on Windows itself. Under Wine 179 unit tests pass and four differ in a path separator. `tools/windows-check/WORKLIST.md` has the work list (unit W1).
- Linux builds and runs in a container. At gate M7 797 tests passed there and one failed, a login test that needed the public catalog host and runs offline since. The Linux binary needs libssl3 at run time. The session comparison runs across platforms: in the container the two daemons agree with each other on all 168 scenarios, and each matches 166 of the macOS recordings. The other two hold a context token count that depends on the length of the temporary path (`tools/linux-check/RESULTS.md`).

## Deliberate differences in finished crates

Each crate README has the full list. These are the ones that change what a user or an integrator can observe.

### I-006 Strings are valid Unicode
A Rust string cannot hold an unpaired UTF-16 surrogate. Where the original cuts text at a UTF-16 length and can split a surrogate pair, the Rust build stops before that character or writes U+FFFD. Affects text caps in prewalk, session compaction and recall. Limits are still measured in the unit the original uses.

### I-007 Errors are values, not JavaScript exceptions
An abort or a provider failure carries the original message. It does not carry a JavaScript error class, a nested cause chain or an `AbortError` object. Invalid configuration and invalid JSON use the Rust parser's wording with the same error code.

### I-008 Credential storage is stricter (`felan-auth`)
- The credential file store returns a storage error where Pi serves its last cached snapshot.
- Login callbacks listen on loopback addresses only.
- The HTTP client rejects redirects and plain HTTP to a host that is not loopback, and caps response size.
- A key defined as a shell command (`!command`) needs a resolver from the host.
- **Why.** Each one removes a way to leak or silently use a stale credential.

### I-009 Provider adapters keep state per adapter instance
Session caches, thread continuation state and Codex WebSocket connections belong to an adapter instance and its clones, not to a process-wide module. WebSocket connections are separate per endpoint and credential. The HTTP client follows only same-origin redirects. A retry-after header must be an HTTP date or a number of seconds.

### I-010 Background work is scheduled by Tokio
Work an extension starts without waiting for it, such as the output-style savings report, an automatic session title or a prompt-history write, can start after the hook that triggered it has returned. Result order and stored data are the same.

### I-011 Smaller extension differences
- Context: headless output goes through the runtime logger, a session cwd must be absolute, and on Unix a backslash is a file name character.
- Session title: equal-cost candidates are ordered by ICU default collation.
- Prompt history: relative paths resolve against the host runtime directory, and dates must be RFC 3339 or an ISO date.
- Felan API: a resolved API URL that contains credentials is rejected, and an omitted query is not distinguished from an empty one.
- Session compaction: prepared messages are matched to earlier entries by fingerprint and order, not object identity. Timestamps must be RFC 3339.

### I-012 Web pages are extracted with different libraries (`felan-ext-web-access`)
The TypeScript package uses LinkeDOM, Mozilla Readability and Turndown. The Rust crate uses `html5ever`, `dom_smoothie` and `htmd`. Every recorded page matches, including tables, nested lists, code blocks and malformed markup. Other markup can yield a different article selection, title or Markdown.

### I-013 The memory worker does not follow symlinks (`felan-ext-memory`)
- **What differs.** The Rust worker rejects any path that goes through a symlink. The TypeScript worker checks the lexical path, and in a test it followed a link from `.memory` to a file outside the staging directory.
- **Why.** Following the link lets the worker read outside its allowed directories. This is a defect in the original that the port does not reproduce.

### I-014 A session title update waits for the reply to end
The Rust daemon publishes title metadata while a reply streams and defers the title-only branch update until the reply ends, so the TypeScript TUI keeps the live reply text.

### I-015 An extension's first status can be part of the attach snapshot
Powerline publishes its first status from background work at session start. The TypeScript daemon sends it as a frame after `attach`. The Rust daemon is often done before `attach`, so the status is already in the snapshot. The client shows the same state either way. This is why powerline has no frame-level scenarios. The two also redraw at different moments during a run. TypeScript redraws inside each hook and again when its git, savings and subscription refreshes finish. Rust hands the redraw to a worker task, which merges requests that arrive close together. With the packaged host and a scripted reply TypeScript published eight footer states in one turn and Rust six. The state after each event settles is the same, and the tmux catalogs compare it. A session scenario on a host with powerline switches the footer off through `builtinExtensions`.

### I-016 The tool catalog keeps a package's place for late tools
Both daemons list tools grouped by the package that registered them. This entry records a defect that was fixed in the port, not a difference: an earlier Rust build listed tools in activation order.

### I-017 Smaller differences in the later extension crates
- RTK optimizer: search result sorting, and edge cases of JSON detection and UTF-16 truncation.
- Claude Code: a late result from a discarded query cannot enter the replacement stream. Debug logs omit the full prompt.
- Claude Code: the provider talks to the Agent SDK through a Node helper process. TypeScript runs the SDK in-process. The helper is started with `unlisted`, so it does not appear in the session's process list, the same as in TypeScript.
- RTK optimizer: the engine publishes a streamed tool update after hooks change it, as Pi does. No comparison shows this end to end, because the foreground `bash` tool emits no partial results in either daemon. An engine test covers it.
- Browser: existing-browser authorization is ported: the consent, setup and ready forms, Chrome discovery, the one-use connection lease and saving always-allow. Nothing has run it against a real Chrome or a real `agent-browser`. Discovery and the lease are tested with injected command output, temporary directories and a loopback endpoint the test holds. With `FELAN_DAEMON_FIXTURE_HOST_IO=1` both daemons report that this host cannot verify Chrome (ADR-027), which is how the comparison covers "once" and "always". Rust opens Chrome's `Local State` and `DevToolsActivePort` with `O_NONBLOCK` as well as `O_NOFOLLOW`, so a FIFO at that path is rejected at once, where TypeScript waits for a writer. The lease rejects an upgrade request whose `Host` value is not UTF-8, where Node accepts it as Latin-1.
- MCP: secrets are stored in the macOS keychain under the same service and account names as TypeScript. On other systems secret storage reports unavailable, where TypeScript uses the system keyring. No test runs the keychain code (ADR-027). `mcp_servers_change` is not handled, as in the Felan TypeScript extension. When the authorization server returns an error other than `access_denied` in the callback, TypeScript reports the diagnostic category `oauth` with the error code. Rust reports `unknown`, because the sign-in path carries errors as text.
- Memory: dates must be RFC 3339 or an ISO date. Three changes close faults in the store's locking and reading and leave the files and the lock protocol between processes as they are: tasks of one process take turns on a lock directory, a lock heartbeat writes the next whole millisecond, and state and control reads are taken again when the file is replaced during the read. The first fault exists in the TypeScript lock as well (`packages/ext-memory/src/local/lock.ts`): two tasks that take a released lock over at the same moment can leave a fresh lock directory without an owner, and memory processing then pauses. `crates/felan-ext-memory/README.md` ("Differences") describes each.
- Savings dashboard: token totals that exceed the safe integer range saturate in Rust. TypeScript rejects such a value. No recorded case reaches the limit.

### I-018 Sign-in runs inside the daemon process
The TypeScript daemon runs each login in a worker process and stops the worker when the daemon exits. The Rust daemon runs a login as a task in its own process. Frames, prompts and the saved credential are the same. The Rust login code uses only asynchronous I/O, so a login that waits for the browser does not stop other sessions. One state differs: after a login is cancelled the TypeScript daemon reports `cancelling` until its worker has exited and then `cancelled`. The Rust daemon has no worker to wait for and reports `cancelled` at once, so a client that polls reads the job one time fewer. The ACP comparison compares a run of polls as one request (ADR-036).

### I-019 A transport failure diagnostic differs in a stored message
- **What differs.** After a Codex WebSocket connection fails and the adapter falls back to SSE, the assistant message in the transcript holds a `provider_transport_failure` diagnostic. TypeScript stores a JavaScript stack trace and the text "WebSocket error", with the `diagnostics` key before `responseId`. Rust stores no stack, its HTTP client's text, and the key after `rawStopReason`.
- **Who notices.** Someone who compares transcript bytes or reads the diagnostic. Both daemons read each other's line, and the type and details are equal.
- **Tolerated by.** `transport-failure-diagnostic` in `session-cases/declared-differences.json` (ADR-026).
- **The same for Bedrock.** After Bedrock rejects a request the stored message holds a `bedrock_response_failure` diagnostic. TypeScript writes the `diagnostics` key after `errorMessage`, Rust before it. The diagnostic and the error text are equal. Tolerated by `response-failure-diagnostic-position` (ADR-035).
- **The same for a Radius error.** The original writes `errorMessage` right after `timestamp`, Rust after `diagnostics`. Values are equal. No session scenario records it, because a Radius request holds a fresh timestamp that the comparison does not replace. The adapter's own replay lists the 38 cases.

### I-020 A host configuration that names an unknown extension fails with a different message
Both daemons refuse to start, with exit code 1 and no socket. TypeScript reports the module loader's error: `Cannot find package '@felan-ai/ext-fixture-not-installed' imported from <path>/apps/felan/dist/providers/extensions.js`. Rust has no module loader. Its extensions are compiled in, and it reports `Extension @felan-ai/ext-fixture-not-installed is not compiled into this host.` A missing service, a wrong service major and an extension disabled through `builtinExtensions` give the same result on both, and scenarios on the packaged host compare them.

### I-021 A session's changes reach the platform in different requests
- **What differs.** The remote connector publishes the same events with the same sequence numbers, revisions and content, in a different number of `publish_session_events` requests. The TypeScript connector cuts them by a 0 ms timer and by what arrives while a request is in flight. The Rust connector takes every queued change and then publishes. In the recorded remote prompt TypeScript sends three requests and Rust two.
- **Who notices.** Nobody who reads the published session. The platform applies events by sequence number.
- **Tolerated by.** `publication-batches` in the session comparison (ADR-030).

### I-022 Frames after the reply to a stop request depend on how long shutdown takes
Both daemons publish a session's last changes (run idle, a removed status, eviction) while they shut down, and close the client's connection soon after. Whether those frames reach a client that is still attached depends on how much the daemon has to dispose. The TypeScript recordings contain them on the k4 host and not on the three-extension host, and the Rust daemon matches both. A client must read the state from its next attach snapshot. A Rust connector that never had a credential, a recorded session or a request is not waited for at shutdown, so that it does not change this timing.

### I-023 Word boundaries in dictionary-segmented scripts (`felan-tui-core`)
Moving or deleting by word in the editor asks a word segmenter where words end. Node uses ICU 78.3. The Rust build uses ICU4X, whose dictionaries for Thai, Lao, Burmese, Khmer, Chinese and Japanese cut some words elsewhere. Of 20,207 recorded word movements 813 differ, all but two in text of those scripts or Hangul. The two others are emoji joined with a zero-width joiner next to an escape sequence. Latin text never differs. Text width, grapheme boundaries, wrapping and slicing match the original in every recorded case, and all 1,112,064 Unicode scalar widths match.

### I-024 Last digits of Oklab color values (`felan-tui-core`)
`rgbToOklab`, `rgbToOkhsl` and the functions built on them differ from V8 in the last digits of 26 recorded results. Rounded RGB channels and the ANSI color codes written to the terminal match.

### I-025 Lone surrogates and control bytes in terminal text (`felan-tui-core`, `felan-tui-input`)
A Rust string cannot hold a lone UTF-16 surrogate, so the input parser emits one event per Unicode scalar where JavaScript emits one per UTF-16 unit, and a printable key that decodes to a lone surrogate is dropped. An OSC 8 link whose URL contains BEL is rejected instead of ending the sequence early.

### I-026 The TUI runtime without the native helper (`felan-tui-screen`)
pi-tui loads a compiled helper to read the state of the modifier keys. With it, Shift+Enter inserts a line break in Apple Terminal, which does not report that key combination. The Rust runtime has no such helper, because it needs foreign function calls and `unsafe` is denied. Shift+Enter in Apple Terminal therefore acts as Enter. Terminals that report modifiers (Kitty protocol, modifyOtherKeys) are not affected. The runtime installs no handler for suspend or process exit and leaves both to the application, and unread input is discarded when the terminal mode is restored.

### I-027 A headless prompt that resumes a session with a session option runs (`felan-cli`)
`felan --mode text --session <id> --<extension-option>=<value> "<prompt>"` in the TypeScript client sends `config.set`, then exits with code 13 and Node's "unsettled top-level await" warning. It never sends the prompt. The Rust client sets the option and runs the prompt. The command-line comparison skips the recorded case `config-resumed-session` for a client executable and says so.

### I-028 Smaller differences in the terminal application crates (`felan-tui-view`, `felan-tui-forms`, `felan-tui-agents`, `felan-tui-dialogs`, `felan-tui-panels`)
- The original keys a reply's component by timestamp, provider and model. A streamed reply with the key of a completed one overwrites it on screen. Rust shows both. Real replies have distinct millisecond timestamps, so this needs a synthetic collision, and matching it would cost a lookup on every streamed delta. The recorded script `scroll-and-follow-shared-timestamp` of `felan-tui-agents` shows it.
- The agent navigator polls for changes and reads the clock itself in the original. The Rust navigator takes explicit updates and the caller's clock.
- Dates in agent rows are parsed as RFC 3339. JavaScript's looser date formats are not accepted.
- Terminal control characters in labels and status text of agent rows are removed before display.
- A form request built with no question or more than four is rejected. The original relies on the request having been normalized.
- The generic form driver rejects a number that is not finite.
- The command help shows a binding to the `+` key. The original throws on it.
- The tree navigator stops walking ancestors after as many steps as there are entries, so a cycle of parents cannot hang it.
- A cut inside a surrogate pair shows U+FFFD (I-006): one wrap position in the single-select layout, one search step in the tree navigator, and the text limits of powerline segments.
- The reset time of a subscription in the powerline is parsed as an RFC 3339 or ISO date. Other inputs that JavaScript's `Date` accepts are not.
- The insights panel formats dates in UTC unless the application passes a formatter, and the prompt history picker takes its date formatter from the application. The original reads the host locale and time zone in both places.
- The prompt history picker returns the delay before a search to the application, which runs the timer. The original runs its own timer.
- Copying from `/tree` starts with the platform's clipboard command (`pbcopy` on macOS). The original first tries a native pasteboard module of Pi on macOS and Windows and uses the command when the module is missing. The copied text is the same. The clipboard programs run in their own process group, where the original gives them a session of their own. `/fusion-models` does not keep its highlighted row after a change; the user deferred fusion on 2026-12-09.

### I-029 The trial installation (`felan-cli`, `felan-client`, `felan-daemon`, `felan-daemon-bin`)
With `FELAN_RUST_TRIAL_HOME` set and no `--daemon-runtime`, the Rust build runs as a second installation in that directory (ADR-039). The original has no such target. In that mode the Powerline version segment reads `Felan RS <version>` and the startup header reads `◉  Felan Code RS v<version>`, so that the user can tell the two builds apart (asked on 2026-12-09); `--version` is unchanged. In that mode `felan login` is an alias of the ACP login, session stores outside the trial home are refused, and a session whose working directory would make project lookup reach a production `.felan` directory is refused. Nobody notices without the variable. It goes away when the production target opens (F1).

### I-030 The codemode sandbox (`felan-ext-codemode`)
The original runs QuickJS-NG compiled to WebAssembly. The Rust build compiles the same engine into the binary (ADR-038 names the layout, `MAP.md` K15 the choice). The tool is off unless `codemode.mode` is `on` or `only`, as in the original.
- A script that exceeds the memory limit and catches the error continues in the original. In Rust the script fails with `InternalError: out of memory`. The recorded case is `memory-limit`.
- A malformed `// @options` line reports the JSON error of the Rust parser, not of `JSON.parse`. The text before the colon is the same. The recorded case is `options-bad-json`.
- The last sentence of the tool's description tells the model where the documentation of the sandbox is. The original names the file `docs/codemode.md` inside its installed Pi package. The Rust build has no such directory and names the same file of the pinned Pi version at `https://cdn.jsdelivr.net/npm/@earendil-works/pi-coding-agent@<version>/docs/codemode.md`. A model reads the first with the `read` tool and needs a tool that fetches a page for the second. The recordings hold `<codemode-docs>` in that place, and the store check counts a view that differs only there as explained.
- The original needs about 90 ms to start its engine for a script, and the Rust engine starts within one 25 ms batch of tool frames. A nested call's first `running` frame can therefore be published before the branch update of the assistant entry, and the parent's progress frame can merge into the parent's first `running` frame, so one frame fewer is sent. Seen in three of three runs of an ungated scenario on 2026-12-05. The transcript, the tool result and the final state of every tool are the same. The recorded scenarios of host `k15` hold the script's start on an event so that both daemons give one order.

### I-031 Page keys in the text of a form without its own renderer (`felan-tui-forms`)
A presentation that no extension draws itself, and a form without a renderer that has fields, markdown, or more text than one dialog holds (1,000 characters or 16 lines), is shown as a page of text first, then as a list of its actions. A short form with actions only is one dialog in both clients since 2026-12-09; the browser consent form (`Authorize existing Chrome?`) is such a form unless its reason is long. The hint under the text reads `↑/↓ scroll · PgUp/PgDn page · Enter continue · Esc dismiss`. On the alternate screen the original sends Page Up and Page Down to the transcript behind the text, so the text does not page and a long text cannot be read to its end with those keys. The Rust client pages the text, as the hint says. Arrow keys, Enter and Escape are equal. The tmux scenario `v10-browser-scroll` compares the page keys only when `FELAN_TUI_BROWSER_PAGE_KEYS=1` is set, and then two checkpoints differ. In the original the component at `apps/felan/src/tui/generic-ui.ts:82` would have to set `capturesViewportInput`.

### I-032 The `@` file search does not use `fd` (`felan-tui-editor`, `felan-tui`)
The original runs `fd` for an `@` search and shows nothing when no `fd` is in `<agent directory>/bin` or on `PATH`. The Rust client walks the tree itself (ADR-042) and lists files on every machine. It applies the same filters as the original's `fd` arguments and the same ranking, so with `fd` 10.4.2 present the two list the same paths, as the test `lists_what_fd_lists` checks on request. Two things differ. The Rust client does not read `fd`'s global ignore file, `~/.config/fd/ignore`. And when a search matches more than 100 entries, which 100 are ranked depends on the order of a parallel walk in both clients, so the two can show different suggestions for a short query in a large tree.

### I-033 A daemon whose runtime directory is removed exits (`felan-daemon`)
The original keeps running after its runtime directory is removed and refuses SIGTERM from then on (T-015 in `BUGS.md`). The Rust daemon of an isolated or a trial target that was ready drains, closes its sessions and providers without writing to the fenced store, releases its claims and exits with code 1, and writes "Daemon runtime directory was removed. Local work settled; the daemon is stopping." to standard error. When that cleanup fails it keeps its claims and stays, as the original does. A replaced directory, a missing socket and every other loss of ownership block the daemon as in the original. A production target, which only the store check builds, keeps the original's behavior. The recorded cases are in `crates/felan-daemon-bin/tests/shutdown`. Not covered by a test: a daemon with a running turn when the directory disappears, and the path where cleanup fails.

### I-034 The source of the `/llama` command (`felan-daemon`)
The command catalog of a session names where each command comes from. For `llama` the original gives the path of the JavaScript file of its provider extension inside the installation (`<installation>/apps/felan/dist/providers/llama/extension.js`), and the Rust daemon gives `<inline:@felan-ai/felan/providers/llama>`, because the provider is part of the binary. A client that shows the source of a command shows another text. Seen in 897 of 3,167 sessions of the store check on 2026-12-10; the recorded hosts do not enable the provider.

### I-035 The tree is read again after a label is saved, also across the reconnect (`felan-tui`)
Saving a label makes the daemon close the attached connections after its reply. The original terminal client starts to read the tree again at once, and a request made while it is disconnected is refused. The Rust client waits for its own reattachment when the read meets the closed connection, and repeats the read, so the tree stays open with the same entry, filter, search and folds. The label is sent once in both.

### I-036 The title of a `read` result in the tree when the offset or limit is no integer (`felan-daemon`)
The tree gives a `read` call the title `read: <file>:<first>-<last>`. The original computes it from the arguments as the model sent them, so a null limit gives `:14-13` and an offset sent as a string gives `:200-200559` (T-017). The Rust daemon takes an offset or limit that is no integer as absent: `:14` and `:1`. Titles with integer arguments are equal. Seen in 33 entries of 14 sessions of the user's store.

### I-037 A session without a client is evicted before 60 s when more than eight are loaded (`felan-daemon`)
The original keeps a session that no client is attached to loaded for 60 s. The Rust daemon does the same for up to eight such sessions. When there are more, it evicts the one detached longest ago at once (ADR-043). `sessions.list` then shows that session as `evicted` with the revision of the eviction, and the next attachment restores it from its file. Sessions with a client, a run, pending work, a waiting question or a blocking process are not affected. No recorded scenario differs.

### I-038 Which certificate authorities are trusted (`felan-tls`)
The original trusts the list of authorities that Node carries, Mozilla's, and the certificates of `NODE_EXTRA_CA_CERTS`. It does not read the system's store. The Rust build trusts the system's store, which is the Keychain on macOS and the distribution's bundle on Linux, and the certificates of `NODE_EXTRA_CA_CERTS`; on Linux `SSL_CERT_FILE` and `SSL_CERT_DIR` replace the system's locations (ADR-044). Two consequences. An authority that an administrator installed in the system's store is trusted without the variable. And on a Linux system without a certificate bundle, such as the images `debian:bookworm-slim` and `node:22-slim`, every HTTPS request and every `wss` connection fails on the certificate where the original works; the daemon and the clients start, and plain HTTP to a local provider works. Installing the package `ca-certificates` or setting `SSL_CERT_FILE` ends it.

### I-039 Extensions with several session threads (`felan-ext-tasks`, `felan-ext-codebase-memory`, `felan-ext-background-bash`)
With more than one session thread (ADR-045), which the original has no counterpart of. Four are the default since ADR-053, and `FELAN_DAEMON_THREADS=1` removes the differences of this entry. A task list that two root sessions share notifies a subscriber on another thread through a queue on the subscriber's thread, so that notice arrives after the update returns and not during it. A call to Codebase Memory that is interrupted because the thread that drove the frontend stopped fails with `Codebase Memory frontend runtime stopped`. And on every build: when two launches of a background job collide on one job path, the path stays pending until both have ended, where the original follows the later one only.

## Small differences in diagnostics

- Invalid model configuration and invalid JSON report the Rust parser's wording, not the TypeBox or V8 text. Error codes are equal.
- Network error details and randomized retry delays come from the Rust HTTP client.
- The Rust HTTP client follows only same-origin redirects and does not read ambient OpenAI organization or project variables.

### I-040 A fuzzy penalty that is not a number sorts last (`felan-tui-core`)
`fuzzy_filter_with_penalty` adds a caller's penalty to an item's score. When the total is not a number, the Rust build puts the item after every item with a number. In the original the place of such an item follows from how V8's sort treats a comparator that returns NaN, which depends on the order of the input. No caller in Felan passes a penalty that can be NaN. Case `fuzzy-nan-then-finite`.

### I-041 Google AI Ultra is not offered (`felan-catalog`)
Pi 1.10.0 ships a provider `google-ai-ultra` with four chat models on a new API (`google-interactions`). Pi's own registered catalog leaves it out, and Pi's coding agent registers it inside the runtime call that Felan's TypeScript client makes, so the original lists the provider. The Rust build does not register it, has no adapter for the API and no sign-in for it; the default map keeps Pi's default model for the provider, as a named exception in the catalog's test. Whether Felan offers Ultra is the user's decision; the units for it are named at the end of `migration/research/main-sync2-pi.md`. The session comparison declares it as `ultra-setup-provider` (ADR-049): the entry is dropped from a list of setup providers, in eight recorded cases, and nothing else of the list.

### I-042 A host configuration that others can write is refused outside the agent directory (`felan-daemon`)
The original loads any regular `host.json` since `dab45794`. The Rust daemon does the same for a file in its private agent directory and refuses one elsewhere that the group or others can write, also through a link (ADR-047). Cases `writable-regular-file` and `private-symlink-to-writable-external-file` of `migration/cli-cases/host-config-file`: exit 0 in the original, exit 1 with `unsafe_host_config` in the Rust build.

### I-043 The version of Claude Code is asked once for an unchanged executable (`felan-ext-claude-code`)
The original runs `claude --version` at the start of every session. The Rust daemon keeps the last answer, also an answer that the program is unusable, for the executable it selected, and asks again when the path or the file changes (size, time of change, and on Unix the device, the inode and the time of the status change), after a timeout, a failure to start or a kill by a signal, and at every explicit setup probe. Measured on 2026-12-13 with Claude Code 2.1.332: the first call takes 99 ms and a later one 18 ms, which every further session of a daemon saves. Who notices: a user whose `claude` is a wrapper that starts another program which changes while the wrapper's file does not. New sessions keep the old provider state until the wrapper changes or the daemon restarts. The test `activation_reuses_completed_probes_until_the_executable_changes` holds the rule.

### I-044 `felan update` does not report a linked installation (`felan-cli`)
The original, started from a source checkout that npm links, answers `felan update` with `Felan Code is running from a linked installation at <directory>` and asks to update and rebuild that checkout. A Rust binary is not an npm package linked from a checkout, and answers what it answers everywhere: `Update this Felan binary with the package manager that installed it.` Until 2026-12-16 a binary built inside the port's checkout looked for the TypeScript package beside the crates and printed the original's sentence with that path, which only the comparison saw; the branch no longer holds that package (ADR-050). Who notices: nobody who installed a release. The case `update-linked-install` of the command-line comparison is skipped for a client executable, with this reason printed.

### I-045 Three JSON texts that a voice control frame may hold are refused (`felan-voice-protocol`)
The local control protocol of Felan Voice sends one JSON value on a line. The original parses a line with `JSON.parse` and accepts a string with a lone surrogate (`"\ud800"`), a number beyond the range of a double (`1e400`, which becomes infinity) and arrays nested 130 deep. The Rust codec parses with `felan_json::parse`, which refuses all three, so the frame is a protocol error. Who notices: nobody in practice, because both ends of the socket are the same build and no command or status holds such a value. The three inputs are recorded in `crates/felan-voice-protocol/tests/json-gaps.json`, and a test holds that they stay refusals and are not counted as matches.

### I-046 A build for Linux or Windows has no native voice helper (`felan-voice-media`)
The original ships its native audio helper as a separate executable for six platforms. The Rust build runs the helper inside the one `felan` executable, and compiles the native audio and key code on macOS only (ADR-051 and its amendment): on Linux the audio library would make the daemon need `libasound` to start. Who notices: a user of Felan Voice on Linux or Windows, where the Rust build reports that it has no helper unless `FELAN_VOICE_HELPER` names one, for instance the original's. It ends when the port takes up Voice on those platforms.

### I-047 Half a surrogate pair in a voice caption or transcript becomes U+FFFD (`felan-voice-engine`)
The original cuts captions and transcript text by UTF-16 units, so a cut can leave half of a surrogate pair, which a JavaScript string holds and JSON writes as an escape. A Rust string cannot hold it, and the engine writes U+FFFD in its place. Who notices: a control client that shows a caption cut in the middle of an emoji sees the replacement character where the original's client sees whatever its terminal makes of half a pair. The recorded cases `provider-transcript` and `caption-append` hold the difference, and the test `recorded_split_surrogates_report_string_incompatibility` asserts it.

### I-048 After a steer the agent navigator keeps the child's transcript (`felan-tui-agents`)
In the original the navigator shows `Session unavailable (running).` in place of a subagent's transcript after a steer was accepted, until the child's next update (T-020 in `BUGS.md`): the client replaces its record of the child by the daemon's reply, which lacks the client's own view of the child. The Rust client keeps its record and shows `Message sent to general.` above the transcript it had. Who notices: a user who steers a subagent that is quiet or still starting sees the transcript, or `Waiting for the first message…`, where the original shows the line. Seen once as a difference of the tmux scenario `k6-subagent-steer` under load (C-070), and read from both sources. No scenario holds it, because the comparison cannot hold a child before its first request. It ends when main fixes the line, which the user decides.
