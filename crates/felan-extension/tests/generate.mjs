import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { offlineEnvironment } from "../../../migration/tools/offline-environment.mjs";
const root = new URL("../../../original/packages/agent-core/", import.meta.url);
const pi = new URL(
  "node_modules/@earendil-works/pi-coding-agent/dist/core/",
  root,
);
const fixture = new URL("./pi.json", import.meta.url);
const temp = await mkdtemp("/tmp/felan-extension-oracle-");
try {
  Object.assign(process.env, offlineEnvironment(temp));
  for (
    const [k, v] of Object.entries({
      HOME: "home",
      TMPDIR: "tmp",
      FELAN_AGENT_DIR: "agent",
      PI_CODING_AGENT_DIR: "pi",
    })
  ) {
    process.env[k] = `${temp}/${v}`;
    await mkdir(process.env[k]);
  }
  globalThis.fetch = () => { throw new Error("Unexpected network request from extension recorder"); };
  const { bindFelanExtension } = await import(
    new URL("dist/extensions.js", root)
  );
  const { createExtensionRuntime, loadExtensionFromFactory } = await import(
    new URL("extensions/loader.js", pi)
  );
  const { ExtensionRunner, emitProjectTrustEvent } = await import(
    new URL("extensions/runner.js", pi)
  );
  const { createEventBus } = await import(new URL("event-bus.js", pi));
  const cases = [];
  const add = (name, event, handlers, other = {}) =>
    cases.push({ name, event, handlers, ...other });
  const probe = (group, out, more = {}) => ({
    group,
    ...(out === undefined ? {} : { out }),
    ...more,
  });
  add("snapshot", { type: "session_start", reason: "reload" }, [
    probe("a", undefined, { off: 2 }),
    probe("a", undefined, { fail: "probe error" }),
    probe("b"),
  ], { repeat: 2 });
  add("cancel", { type: "session_before_fork", entryId: "e", position: "at" }, [
    probe("a", { skipConversationRestore: true }),
    probe("a", { cancel: true }),
    probe("b", { cancel: false }),
  ]);
  add("replace entire result", {
    type: "session_before_fork",
    entryId: "e",
    position: "at",
  }, [
    probe("a", { skipConversationRestore: true }),
    probe("b", { cancel: false }),
  ]);
  add("trust", { type: "project_trust", cwd: "/probe" }, [
    probe("a", undefined, { fail: "trust failure" }),
    probe("a", { trusted: "undecided" }),
    probe("b", { trusted: "no", remember: false }),
    probe("b", { trusted: "yes" }),
  ]);
  add("resources", {
    type: "resources_discover",
    cwd: "/probe",
    reason: "startup",
  }, [
    probe("a", { skillPaths: ["s"], promptPaths: ["p"] }),
    probe("b", { skillPaths: ["s"], themePaths: ["t"] }),
  ]);
  const input = {
    type: "input",
    text: "a",
    images: [],
    source: "rpc",
    streamingBehavior: "steer",
  };
  add("input transforms", input, [
    probe("a", { action: "transform", text: "b" }),
    probe("a", { action: "continue" }),
    probe("b", { action: "transform", text: "c", images: [] }),
  ]);
  add("input handled", input, [
    probe("a", { action: "handled" }),
    probe("b", { action: "transform", text: "lost" }),
  ]);
  add("original text", input, [
    probe("a", { action: "transform", text: "b" }),
    probe("b", { action: "transform", text: "a" }),
  ]);
  add("cache action", {
    type: "cache_warming_decision",
    action: "warm",
    warmCost: 1,
    missCost: 2,
    continuationProbability: 0.2,
  }, [probe("a", { action: "stop" }), probe("b", {})]);
  add("request replacement", {
    type: "before_provider_request",
    payload: { a: 1 },
  }, [probe("a", { a: 2 }), probe("b", null), probe("b", { after: "null" })]);
  add("headers", { type: "before_provider_headers", headers: { a: "x" } }, [
    probe("a", undefined, { patch: { a: null } }),
    probe("b", undefined, { patch: { b: "y" } }),
  ]);
  const tool = {
    toolName: "custom",
    toolCallId: "id",
    parentToolCallId: "parent",
    input: { a: 1 },
  };
  add("tool call", { type: "tool_call", ...tool }, [
    probe("a", { reason: "first" }, { patch: { a: 4 } }),
    probe("b", { block: true, reason: "denied", terminate: true }),
    probe("b", { block: false }),
  ]);
  add("tool call failure", { type: "tool_call", ...tool }, [
    probe("a", undefined, { fail: "fatal" }),
    probe("b", { block: true }),
  ]);
  const tr = {
    type: "tool_result",
    ...tool,
    content: [{ type: "text", text: "old" }],
    details: { details: 1 },
    structuredContent: { stale: true },
    isError: false,
  };
  add("result patch", tr, [
    probe("a", { content: [] }),
    probe("b", { details: null, structuredContent: null, isError: true }),
  ]);
  add("result unchanged", tr, [probe("a", {}), probe("b")]);
  const user = { role: "user", content: "x", timestamp: 0 };
  add("role replacement", { type: "message_end", message: user }, [
    probe("a", { message: { role: "assistant" } }),
    probe("b", { message: { ...user, content: "changed" } }),
    probe("b"),
  ]);
  const bash = {
    type: "user_bash",
    command: "probe",
    excludeFromContext: true,
    cwd: "/probe",
  };
  add("bash result", bash, [
    probe("a"),
    probe("b", {
      result: {
        output: "done",
        exitCode: 0,
        cancelled: false,
        truncated: false,
      },
    }),
    probe("b", undefined, { fail: "late" }),
  ]);
  add("bash error", bash, [
    probe("a", undefined, { fail: "bash failure" }),
    probe("b"),
  ]);
  const prompt = {
    type: "before_agent_start",
    messageType: "user",
    prompt: "x",
  };
  add("prompt mutation", prompt, [
    probe("a", {
      message: { customType: "n", content: "first", display: true },
      systemPrompt: "one",
    }, { patch: { session_tasks: "pending" } }),
    probe("b", {
      message: { customType: "n", content: "second", display: false },
      systemPrompt: "",
    }),
  ]);
  const messages = [
    {
      role: "system",
      content: "first",
      timestamp: 0,
      sections: { a: "old", b: "delete" },
    },
    user,
    {
      role: "system",
      content: "second",
      timestamp: 1,
      sections: { a: "new", b: null },
    },
    { ...user, content: "y" },
  ];
  add("context edit", { type: "context", messages }, [
    probe("a", undefined, { edit: "changed" }),
    probe("b", undefined, { type: "context_with_system" }),
  ]);
  add("context retain", { type: "context", messages }, [
    probe("a", undefined, { same: true }),
    probe("b", undefined, { type: "context_with_system" }),
  ]);
  add("context prune", { type: "context", messages }, [
    probe("a", undefined, { splice: true }),
    probe("b", undefined, { type: "context_with_system", splice: true }),
  ]);
  const draft = { type: "custom", customType: "x", data: 42 };
  const bad = { type: "custom", customType: "bad" };
  for (
    const [name, ops] of [["recover", [
      probe("a", { entries: [bad], continue: true }),
      probe("b", { entries: [draft] }),
      probe("b", { continue: false }),
    ]], ["invalid", [
      probe("a", { entries: [draft] }),
      probe("b", { entries: [bad], continue: true }),
    ]]]
  ) {
    add(`boundary ${name}`, {
      type: "agent_before_settle",
      outcome: "completed",
    }, ops);
  }
  for (const c of cases) {
    const e = structuredClone(c.event),
      trace = [],
      errors = [],
      results = [],
      runtime = createExtensionRuntime(),
      subs = [];
    const record = ({ event, extensionPath, error }) =>
      errors.push({ event, extensionPath, error });
    const select = (ev) => {
      switch (ev.type) {
        case "input":
          return [ev.text, ev.images];
        case "cache_warming_decision":
          return ev.action;
        case "tool_call":
          return ev.input;
        case "tool_result":
          return [
            ev.content,
            ev.details,
            ev.structuredContent ?? null,
            Object.hasOwn(ev, "structuredContent"),
            ev.isError,
          ];
        case "before_provider_request":
          return ev.payload;
        case "before_provider_headers":
          return ev.headers;
        case "message_end":
          return ev.message;
        case "before_agent_start":
          return [ev.systemPrompt, ev.systemPromptOptions.sections];
        case "context":
        case "context_with_system":
          return ev.messages;
        case "agent_before_settle":
          return [ev.entries, ev.continue, ev.context.canContinue];
        default:
          return null;
      }
    };
    const extensions = [];
    for (const group of ["a", "b"]) {
      const bound = bindFelanExtension(
        group,
        (api) => {
          c.handlers.forEach((op, i) => {
            if (op.group !== group) return;
            subs[i] = api.on(op.type ?? e.type, async (ev) => {
              trace.push([group, i, structuredClone(select(ev))]);
              await Promise.resolve();
              if (op.off !== undefined) {
                subs[op.off]();
                subs[op.off]();
              }
              if (op.fail) throw new Error(op.fail);
              if (op.patch) {
                Object.assign(
                  ev.input ?? ev.headers ?? ev.systemPromptOptions.sections,
                  op.patch,
                );
              }
              if (op.edit) ev.messages[0].content = op.edit;
              if (op.splice) ev.messages.splice(0, 1);
              if (op.same) return { messages: [...ev.messages] };
              return structuredClone(op.out);
            });
          });
        },
        { cwd: "/probe" },
        "/agent",
      );
      extensions.push(
        await loadExtensionFromFactory(
          bound.factory,
          "/probe",
          createEventBus(),
          runtime,
          group,
        ),
      );
    }
    const runner = new ExtensionRunner(extensions, runtime, "/probe", {}, {});
    runner.onError(record);
    for (let i = 0; i < (c.repeat ?? 1); i++) {
      try {
        let r;
        switch (e.type) {
          case "project_trust": {
            const v = await emitProjectTrustEvent({ extensions }, e, {});
            v.errors.forEach(record);
            r = v.result;
            break;
          }
          case "resources_discover":
            r = await runner.emitResourcesDiscover(e.cwd, e.reason);
            break;
          case "input":
            r = await runner.emitInput(
              e.text,
              e.images,
              e.source,
              e.streamingBehavior,
            );
            break;
          case "cache_warming_decision":
            r = await runner.emitCacheWarmingDecision(e);
            break;
          case "tool_call":
            r = await runner.emitToolCall(e);
            break;
          case "tool_result":
            r = await runner.emitToolResult(e);
            break;
          case "user_bash":
            r = await runner.emitUserBash(e);
            break;
          case "message_end":
            r = await runner.emitMessageEnd(e);
            break;
          case "before_provider_request":
            r = await runner.emitBeforeProviderRequest(e.payload);
            break;
          case "before_provider_headers":
            r = await runner.emitBeforeProviderHeaders(e.headers);
            break;
          case "before_agent_start": {
            const v = await runner.emitBeforeAgentStart(e, {
              cwd: "/probe",
              forceSystemPrompt: "original",
            });
            r = [
              v.messages,
              v.systemPromptOptions.forceSystemPrompt,
              v.systemPromptOptions.sections,
            ];
            break;
          }
          case "context":
            r = await runner.emitContext(e.messages);
            break;
          case "agent_before_settle": {
            const v = await runner.emitBoundary(e, (entries) => {
              if (entries.some((d) => d.customType === "bad")) {
                throw new Error("bad draft");
              }
              return { canContinue: entries.length === 0 };
            });
            r = [v.entries, v.continue, v.context.canContinue, v.valid];
            break;
          }
          default:
            r = await runner.emit(e);
        }
        results.push(r ?? null);
      } catch (err) {
        results.push({ threw: err.message });
      }
    }
    c.expected = { trace, errors, results };
  }
  const { namespaces } = await import("./namespaces.mjs");
  const { bindings } = await import("./bindings.mjs");
  const types = await readFile(new URL("extensions/types.d.ts", pi), "utf8");
  const hookNames = [...types.matchAll(/^    on\(event: "(\w+)"/gm)].map((m) =>
    m[1]
  );
  for (
    const [file, value] of [[fixture, cases], [
      new URL("./bindings.json", import.meta.url),
      await bindings(root, pi),
    ], [new URL("./hooks.json", import.meta.url), hookNames], [
      new URL("./namespaces.json", import.meta.url), await namespaces(temp),
    ]]
  ) {
    const data = JSON.stringify(value, null, 2) + "\n";
    if (process.argv.includes("--write")) await writeFile(file, data);
    else if (await readFile(file, "utf8") !== data) {
      throw new Error(`${file.pathname} differs from the original`);
    }
  }
  console.log(`${cases.length} extension runner cases and the binding probe`);
} catch (err) {
  if (
    err.code === "ERR_MODULE_NOT_FOUND" && !process.argv.includes("--write")
  ) console.log("SKIP: built Pi or agent-core dist unavailable");
  else throw err;
} finally {
  await rm(temp, { recursive: true, force: true });
}
