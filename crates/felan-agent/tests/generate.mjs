import { writeFile } from "node:fs/promises";
import { Agent } from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-agent-core/dist/agent.js";
import { EventStream } from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/utils/event-stream.js";

const stamp = 1735551234567;
Date.now = () => stamp;
let monotonic = 0;
Object.defineProperty(performance, "now", { value: () => monotonic });
const model = {
  id: "test",
  name: "Test",
  api: "openai-completions",
  provider: "script",
  baseUrl: "",
  reasoning: true,
  input: ["text"],
  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
  contextWindow: 4096,
  maxTokens: 1024,
};
const usage = {
  input: 0,
  output: 0,
  cacheRead: 0,
  cacheWrite: 0,
  totalTokens: 0,
  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
};
const parameters = {
  type: "object",
  properties: {
    op: { type: "string" },
    count: { type: "integer" },
    note: { type: "string" },
  },
  required: ["op"],
  additionalProperties: false,
};
const tool = (name) => ({ name, description: `Run ${name}`, parameters });
const text = (s) => ({ type: "text", text: s });
const user = (s) => ({ role: "user", content: s, timestamp: 11 });
const call = (id, op, args = {}, name = "work") => ({
  type: "toolCall",
  id,
  name,
  arguments: { ...(op === undefined ? {} : { op }), ...args },
});
const assistant = (content, stopReason) => ({
  role: "assistant",
  content,
  api: model.api,
  provider: model.provider,
  model: model.id,
  usage,
  stopReason,
  timestamp: 22,
});
function turn(blocks, reason = "stop", options = {}) {
  const events = [];
  const partial = assistant([], "pending");
  const push = (e) => events.push(structuredClone(e));
  if (options.orphan) {
    push({ type: "text_delta", contentIndex: 0, delta: "discard", partial });
  }
  if (!options.noStart) push({ type: "start", partial });
  for (const [contentIndex, block] of blocks.entries()) {
    const kind = block.type === "toolCall" ? "toolcall" : block.type;
    const prop = kind === "toolcall" ? "arguments" : kind;
    partial.content.push({ ...block, [prop]: kind === "toolcall" ? {} : "" });
    const emit = (suffix, fields = {}) =>
      push({ type: `${kind}_${suffix}`, contentIndex, ...fields, partial });
    emit("start");
    partial.content[contentIndex] = block;
    emit("delta", {
      delta: kind === "toolcall"
        ? JSON.stringify(block.arguments)
        : block[prop],
    });
    emit(
      "end",
      kind === "toolcall" ? { toolCall: block } : { content: block[prop] },
    );
  }
  const final = assistant(blocks, reason);
  if (reason === "aborted" || reason === "error") {
    final.errorMessage = options.error ?? "Scripted failure";
    push({ type: "error", reason, error: final });
  } else push({ type: "done", reason, message: final });
  return events;
}
const end = () => turn([text("done")]);
const tools = (...calls) => turn(calls, "toolUse");
const spec = [
  {
    name: "text, reasoning and image input",
    image: true,
    turns: [
      turn([{ type: "thinking", thinking: "plan" }, text("Hello 🌲")], "stop", {
        orphan: true,
      }),
    ],
  },
  {
    name: "no start before final",
    turns: [turn([text("only final")], "stop", { noStart: true })],
  },
  {
    name: "parallel slow, missing, success",
    tools: ["work"],
    turns: [
      tools(
        call("a", "hold"),
        call("x", "ok", {}, "absent"),
        call("b", "progress", { count: "3.8", note: null }),
      ),
      end(),
    ],
  },
  {
    name: "one sequential tool serializes the batch",
    tools: ["work", "serial"],
    turns: [
      tools(
        call("a", "progress"),
        call("b", "throw", {}, "serial"),
        call("c", "reportError"),
      ),
      end(),
    ],
  },
  {
    name: "global sequential; prepare, validate, block, after error",
    tools: ["work"],
    execution: "sequential",
    turns: [
      tools(
        call("a", "alias"),
        call("b", undefined, { extra: 2 }),
        call("c", "blocked"),
        call("d", "afterThrows"),
        { ...call("e", "ok"), argumentsError: "unterminated object" },
      ),
      end(),
    ],
  },
  {
    name: "output length fails the entire batch",
    tools: ["work"],
    turns: [turn([call("a", "ok"), call("b", "ok")], "length"), end()],
  },
  {
    name: "unanimous termination and result replacement",
    tools: ["work"],
    turns: [tools(call("a", "rewrite"), call("b", "blockStop"))],
  },
  {
    name: "partial termination does not stop the batch",
    tools: ["work"],
    turns: [tools(call("a", "rewrite"), call("b", "ok")), end()],
  },
  {
    name: "steering during tool and follow-up after tools",
    tools: ["work"],
    queueOnUpdate: true,
    turns: [tools(call("a", "progress")), end(), end(), end()],
  },
  {
    name: "all-mode queues",
    all: true,
    steer: ["s1", "s2"],
    follow: ["f1", "f2"],
    turns: [end(), end()],
  },
  {
    name: "abort during tool with unstarted sequential sibling",
    tools: ["work"],
    execution: "sequential",
    abortOnUpdate: true,
    turns: [
      tools(call("a", "waitAbort"), call("b", "ok")),
      turn([], "aborted", { noStart: true, error: "Request was aborted" }),
    ],
  },
  {
    name: "abort during parallel preparation",
    tools: ["work"],
    abortBefore: "b",
    turns: [
      tools(call("a", "ok"), call("b", "ok"), call("c", "ok")),
      turn([], "aborted", { error: "Cancelled" }),
    ],
  },
  {
    name: "errored response skips calls and follow-up",
    tools: ["work"],
    follow: ["keep"],
    turns: [turn([call("x", "ok")], "error")],
  },
  {
    name: "continue without replay",
    continue: true,
    history: [user("history")],
    turns: [end()],
  },
  {
    name: "continue from assistant drains steering once",
    continue: true,
    history: [user("history"), assistant([text("past")], "stop")],
    steer: ["s1", "s2"],
    follow: ["f1"],
    turns: [end(), end(), end()],
  },
  {
    name: "continue from assistant with follow-up",
    continue: true,
    history: [assistant([], "stop")],
    follow: ["f1"],
    turns: [end()],
  },
  {
    name: "continue rejects system-only history",
    continue: true,
    history: [{ role: "system", content: "policy", timestamp: 0 }],
    turns: [],
  },
  {
    name: "continue rejects assistant with empty queues",
    continue: true,
    history: [assistant([], "stop")],
    turns: [],
  },
  {
    name: "replacement context, model and provider-only transform",
    replace: true,
    decision: "continue",
    turns: [end(), end()],
  },
  {
    name: "missing tool content and null details",
    tools: ["work"],
    turns: [tools(call("a", "sparse")), end()],
  },
  {
    name: "explicit continuation and next-turn preparation",
    next: true,
    decision: "continue",
    turns: [end(), end()],
  },
  {
    name: "end decision leaves queues untouched",
    decision: "end",
    follow: ["keep"],
    tools: ["work"],
    turns: [tools(call("a", "ok"))],
  },
  {
    name: "system delta replaces caller intent",
    tools: ["work"],
    history: [{
      role: "system",
      content: "base",
      sections: { a: "old", b: "keep" },
      toolsAdded: [tool("old")],
      timestamp: 4,
    }],
    prompts: [user("first"), {
      role: "system",
      content: "more",
      sections: { a: null, c: "new" },
      toolsAdded: [tool("wrong")],
      timestamp: 8,
    }],
    turns: [end()],
  },
  {
    name: "redeclare changed tool before first non-system input",
    tools: ["work"],
    history: [{
      role: "system",
      content: "base",
      toolsAdded: [{ ...tool("work"), description: "old" }],
      timestamp: 9,
    }],
    turns: [end()],
  },
  { name: "stream throws; synthetic failure", turns: ["stream failed"] },
  { name: "listener rejects mid-run", listenerError: true, turns: [end()] },
];
const cases = [];
for (const c of spec) {
  monotonic = 0;
  const events = [], states = [], requests = [];
  let release;
  const gate = new Promise((r) => release = r);
  let queued = false;
  let runError;
  const definitions = (c.tools ?? []).map((name) => ({
    ...tool(name),
    label: name,
    executionMode: name === "serial" ? "sequential" : undefined,
    prepareArguments(args) {
      return args.op === "alias" ? { ...args, op: "ok", count: 2 } : args;
    },
    async execute(id, args, signal, update) {
      if (["progress", "hold", "waitAbort"].includes(args.op)) {
        update({ content: [text("working")], details: { id } });
      }
      if (args.op === "hold") {
        await gate;
        monotonic += 8.75;
      }
      if (args.op === "waitAbort") {
        if (!signal.aborted) {
          await new Promise((r) =>
            signal.addEventListener("abort", r, { once: true })
          );
        }
        monotonic += 2.6;
        throw new Error("tool interrupted");
      }
      if (args.op === "throw") throw new Error("tool threw");
      if (args.op === "sparse") return { details: null };
      const result = {
        content: [text(id)],
        details: args,
        structuredContent: { id },
      };
      if (args.op === "reportError") result.isError = true;
      return result;
    },
  }));
  const agent = new Agent({
    initialState: {
      model,
      tools: definitions,
      messages: c.history ?? [],
      thinkingLevel: "low",
    },
    steeringMode: c.all ? "all" : "one-at-a-time",
    followUpMode: c.all ? "all" : "one-at-a-time",
    toolExecution: c.execution,
    getApiKey: (provider) => `test-${provider}`,
    identity: { userAgent: "short" },
    transformContext: (messages) =>
      c.replace ? [...messages, user("provider only")] : messages,
    prepareRequest: ({ context }) =>
      c.replace && requests.length === 0
        ? {
          context: {
            ...context,
            messages: [...context.messages, user("replaced request")],
          },
          model: { ...model, id: "swapped" },
          thinkingLevel: "off",
        }
        : c.next
        ? { thinkingLevel: "high" }
        : undefined,
    prepareNextTurn: () =>
      c.replace
        ? {
          context: { tools: [], messages: [user("new base")] },
          messages: [{ role: "notice", content: "private", timestamp: 18 }],
        }
        : c.next
        ? { messages: [user("prepared")] }
        : undefined,
    beforeToolCall({ args, toolCall }) {
      if (c.abortBefore === toolCall.id) agent.abort();
      if (["blocked", "blockStop"].includes(args.op)) {
        return {
          block: true,
          reason: "denied",
          terminate: args.op === "blockStop",
        };
      }
    },
    afterToolCall({ args }) {
      if (args.op === "afterThrows") throw new Error("hook failed");
      if (args.op === "rewrite") {
        return {
          content: [text("replaced")],
          details: { changed: true },
          terminate: true,
          isError: true,
        };
      }
    },
    finishTurn() {
      if (requests.length === 1 && c.decision) return { action: c.decision };
    },
    streamFn(model, context, options) {
      requests.push(
        structuredClone({
          model: model.id,
          messages: context.messages,
          reasoning: options.reasoning,
          identity: options.identity,
          key: options.apiKey,
          aborted: options.signal.aborted,
        }),
      );
      const input = c.turns[requests.length - 1];
      if (!input) throw new Error("script exhausted");
      if (typeof input === "string") throw new Error(input);
      const stream = new EventStream(
        (e) => ["done", "error"].includes(e.type),
        (e) => e.message ?? e.error,
      );
      for (const e of input) stream.push(structuredClone(e));
      return stream;
    },
  });
  function state() {
    const s = agent.state;
    return {
      count: s.messages.length,
      pending: [...s.pendingToolCalls],
      streaming: s.isStreaming,
      partial: s.streamingMessage?.role,
      error: s.errorMessage,
      aborted: agent.signal?.aborted,
    };
  }
  agent.subscribe(async (e) => {
    events.push(structuredClone(e));
    states.push(state());
    if (e.type === "tool_execution_end" && e.toolCallId === "b") release();
    if (e.type === "tool_execution_update") {
      if (c.abortOnUpdate) agent.abort();
      if (c.queueOnUpdate && !queued) {
        queued = true;
        agent.steer(user("steer one"));
        agent.steer(user("steer two"));
        agent.followUp(user("follow"));
      }
    }
    if (c.listenerError && e.type === "message_update") {
      throw new Error("listener failed");
    }
  });
  for (const s of c.steer ?? []) agent.steer(user(s));
  for (const s of c.follow ?? []) agent.followUp(user(s));
  try {
    if (c.continue) await agent.continue();
    else if (c.prompts) await agent.prompt(c.prompts);
    else {await agent.prompt(
        "go",
        c.image ? [{ type: "image", data: "AA==", mimeType: "image/png" }] : [],
      );}
  } catch (e) {
    runError = e.message;
  }
  if (requests.length !== c.turns.length) {
    throw new Error(
      `wrong request count for ${c.name}`,
    );
  }
  const settled = state();
  const peek = agent.peekQueuedMessages();
  agent.reset();
  cases.push({
    input: c,
    events,
    states,
    requests,
    settled,
    peek,
    reset: agent.state.messages,
    systemPrompt: agent.state.systemPrompt,
    runError,
  });
}
await writeFile(
  new URL("cases.json", import.meta.url),
  JSON.stringify({ model, parameters, stamp, cases }, null, 2) + "\n",
);
console.log(
  `Recorded ${cases.length} cases and ${
    cases.reduce((n, c) => n + c.events.length, 0)
  } events`,
);
