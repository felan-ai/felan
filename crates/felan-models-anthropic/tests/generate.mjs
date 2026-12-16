import { createServer } from "node:http";
import { once } from "node:events";
import { writeFile } from "node:fs/promises";
import assert from "node:assert/strict";

assert.equal(process.version, "v22.23.4");
assert.equal(process.env.FELAN_DEPENDENCY_INSTALLS, "deny", "Run regenerate.sh to isolate the recorder.");
const pi = new URL(
  "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/",
  import.meta.url,
);
const load = (path) => import(new URL(path, pi));
const modules = await Promise.all(
  [
    "api/anthropic-messages.js",
    "providers/anthropic.js",
    "utils/transcript.js",
    "utils/event-stream.js",
    "utils/version.js",
  ].map(load),
).catch((error) => {
  if (error.code !== "ERR_MODULE_NOT_FOUND") throw error;
  console.log(
    "Skipping regeneration: built Pi 1.10.0 or a runtime dependency is missing.",
  );
  process.exit(0);
});
const [
  { stream, streamSimple },
  { anthropicProvider },
  { normalizeContext },
  { EventStream },
  { PI_AI_VERSION },
] = modules;
assert.equal(PI_AI_VERSION, "1.10.0");
const model = {
  id: "claude-fixture",
  name: "Claude fixture",
  api: "anthropic-messages",
  provider: "local",
  baseUrl: "http://localhost/proxy",
  reasoning: false,
  input: ["text", "image"],
  maxTokens: 32768,
  contextWindow: 128000,
  cost: { input: 1.75, output: 4.5, cacheRead: .25, cacheWrite: 2 },
};
const initialUsage = {
  input_tokens: 7,
  output_tokens: 1,
  cache_read_input_tokens: 20,
  cache_creation_input_tokens: 8,
  cache_creation: { ephemeral_1h_input_tokens: 2 },
};
const begin = (patch = {}) => ({
  type: "message_start",
  message: {
    id: "msg_fixture",
    model: model.id,
    usage: initialUsage,
    ...patch,
  },
});
const block = (index, content_block) => ({
  type: "content_block_start",
  index,
  content_block,
});
const delta = (index, delta) => ({ type: "content_block_delta", index, delta });
const end = (index) => ({ type: "content_block_stop", index });
const finish = (
  reason = "end_turn",
  usage = { output_tokens: 13 },
  extra = {},
) => ({
  type: "message_delta",
  delta: { stop_reason: reason, ...extra },
  usage,
});
const stop = { type: "message_stop" };
const event = (obj) => `event: ${obj.type}\ndata: ${JSON.stringify(obj)}\n\n`;
const wire = (...events) => ({ status: 200, body: events.map(event).join("") });
const text = (text) => ({ type: "text", text });
const image = { type: "image", mimeType: "image/png", data: "AAE=" };
const user = (content) => ({ role: "user", timestamp: 4, content });
const system = (content, extra = {}) => ({
  role: "system",
  content,
  timestamp: 2,
  ...extra,
});
const zero = {
  input: 0,
  output: 0,
  cacheRead: 0,
  cacheWrite: 0,
  totalTokens: 0,
  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
};
const assistant = (content, opts = {}) => ({
  role: "assistant",
  content,
  timestamp: 5,
  model: model.id,
  api: model.api,
  provider: model.provider,
  usage: zero,
  stopReason: "stop",
  ...opts,
});
const result = (toolCallId, content, isError = false) => ({
  role: "toolResult",
  toolCallId,
  toolName: "read",
  content,
  isError,
  timestamp: 6,
});
const tool = {
  name: "read",
  description: "Read a file",
  parameters: {
    type: "object",
    properties: { file: { type: "string" }, count: { type: "integer" } },
    required: ["file"],
  },
};
const preferred = {
  ...tool,
  constrainedSampling: { type: "json_schema", strict: "prefer" },
};
const call = (id, name = "read") => ({
  type: "toolCall",
  id,
  name,
  arguments: { file: "hello.txt" },
});
const trace = [
  block(0, text("")),
  delta(0, { type: "text_delta", text: "Hi 🦉" }),
  end(0),
];
const ok = wire(begin(), ...trace, finish(), stop);
const base = { messages: [user("hi")] };
const cases = [];
function add(
  name,
  { context = base, responses = [ok], options = {}, override = {}, ...extra } =
    {},
) {
  cases.push({
    name,
    model: { ...model, ...override },
    context,
    options: {
      apiKey: "fixture-api-key",
      env: { PI_CACHE_RETENTION: "short" },
      ...options,
    },
    responses,
    ...extra,
  });
}
add("plain UTF-8 text", {
  context: {
    systemPrompt: "First\r\nline",
    messages: [user("Hello \u0000 世界")],
  },
});
add("empty transcript", { context: { messages: [] } });
add("multi-turn", {
  context: { messages: [user("uno"), assistant([text("dos")]), user("tres")] },
});
for (const level of ["minimal", "low", "medium", "high", "xhigh", "max"]) {
  add(`budget ${level}`, {
    override: { reasoning: true },
    options: { reasoning: level },
  });
  add(`adaptive ${level}`, {
    override: {
      reasoning: true,
      thinkingLevelMap: { max: "max", xhigh: "xhigh" },
      compat: { forceAdaptiveThinking: true },
    },
    options: { reasoning: level },
  });
}
add("context-limited budget", {
  override: { reasoning: true, contextWindow: 2900 },
  options: {
    maxTokens: 3500,
    reasoning: "low",
    thinkingBudgets: { low: 2560 },
  },
});
add("adaptive without explicit thinking", {
  override: { reasoning: true, compat: { forceAdaptiveThinking: true } },
  full: true,
});
add("disable thinking", { override: { reasoning: true } });
add("omit thinking display", {
  override: { reasoning: true },
  options: {
    thinkingEnabled: true,
    thinkingDisplay: "omitted",
    thinkingBudgetTokens: 2048,
    interleavedThinking: false,
  },
  full: true,
});
add("temperature zero", { options: { temperature: 0 } });
add("temperature unsupported", {
  options: { temperature: .4 },
  override: { compat: { supportsTemperature: false } },
});
const thought = {
  type: "thinking",
  thinking: "plan",
  thinkingSignature: "sign",
};
const redacted = {
  type: "thinking",
  thinking: "[Reasoning redacted]",
  thinkingSignature: "opaque",
  redacted: true,
};
add("thinking signature deltas", {
  responses: [
    wire(
      begin(),
      block(1, { type: "thinking", thinking: "", signature: "" }),
      delta(1, { type: "thinking_delta", thinking: "consider" }),
      delta(1, { type: "signature_delta", signature: "sig1" }),
      delta(1, { type: "signature_delta", signature: "-2" }),
      end(1),
      ...trace,
      finish(),
      stop,
    ),
  ],
});
add("redacted thinking", {
  responses: [
    wire(
      begin(),
      block(2, { type: "redacted_thinking", data: "secret-ciphertext" }),
      end(2),
      finish(),
      stop,
    ),
  ],
});
add("replay signed and redacted", {
  context: {
    messages: [user("a"), assistant([thought, redacted, text("c")]), user("d")],
  },
});
add("replay unsigned", {
  context: {
    messages: [
      assistant([{ type: "thinking", thinking: "memo" }]),
      user("more"),
    ],
  },
});
add("empty signature allowed", {
  override: { compat: { allowEmptySignature: true } },
  context: {
    messages: [
      assistant([{
        type: "thinking",
        thinking: "memo",
        thinkingSignature: "",
      }]),
      user("more"),
    ],
  },
});
const prior = [
  user("go"),
  assistant([thought, redacted, call("x/y|bad id𐀀")], { provider: "other" }),
  result("x/y|bad id𐀀", [text("ok")]),
  user("continue"),
];
add("other provider replay", { context: { messages: prior } });
add("orphan tool calls", {
  context: {
    messages: [
      assistant([call("one"), call("two")]),
      result("two", [text("two")]),
      user("go"),
    ],
  },
});
for (
  const [name, context, override] of [
    ["user image", { messages: [user([text("look"), image])] }],
    ["nonvisual input", { messages: [user([image, image])] }, {
      input: ["text"],
    }],
    ["tool image", {
      messages: [assistant([call("1")]), result("1", [image])],
    }],
    ["error with image", {
      messages: [
        assistant([call("1")]),
        result("1", [text("err"), image], true),
      ],
    }],
    ["several results", {
      messages: [
        assistant([call("1"), call("2")]),
        result("1", [text("a")]),
        result("2", [text("b")]),
      ],
    }],
    ["updated system prompts", {
      messages: [
        system("first", { sections: { a: "initial" } }),
        user("ok"),
        system("second", { sections: { a: null, b: "new" } }),
        user("end"),
      ],
    }],
    ["native tool changes", {
      messages: [
        system("hi", { toolsAdded: [tool] }),
        user("go"),
        system("changed", {
          toolsRemoved: [{ name: "read" }],
          toolsAdded: [{ ...tool, name: "grep" }],
        }),
        user("ok"),
      ],
    }, {
      compat: {
        supportsMidConvoSystemMessages: true,
        supportsMidConvoToolChanges: true,
      },
    }],
  ]
) add(name, { context, override });
for (const retention of ["none", "short", "long"]) {
  add(`cache ${retention}`, {
    options: { cacheRetention: retention, sessionId: "fixture" },
    context: { tools: [tool], systemPrompt: "policy", messages: [user("hey")] },
  });
}
add("long cache not supported", {
  override: { compat: { supportsLongCacheRetention: false } },
  options: { cacheRetention: "long" },
});
add("long cache via environment", {
  options: { env: { PI_CACHE_RETENTION: "long" } },
});
add("no tool cache", {
  override: { compat: { supportsCacheControlOnTools: false } },
  context: { tools: [tool], messages: [] },
});
add("session affinity", {
  options: { sessionId: "opaque-session" },
  override: { compat: { sendSessionAffinityHeaders: true } },
});
add("OpenRouter session identity", {
  options: {
    sessionId: "session",
    identity: {
      attribution: {
        name: "Pi",
        url: "https://example.test",
        categories: ["cli-agent"],
      },
    },
  },
  override: { provider: "openrouter" },
});
add("no affinity uncached", {
  options: { sessionId: "session", cacheRetention: "none" },
  override: { provider: "openrouter" },
});
add("identity version override", {
  options: { identity: { userAgent: "detailed", version: "fixture-version" } },
});
add("Copilot vision headers", {
  options: { identity: { userAgent: "short" } },
  override: { provider: "github-copilot" },
  context: { messages: [user([image]), assistant([text("ok")])] },
});
add("header-owned auth", {
  options: {
    apiKey: null,
    headers: { "X-aPI-kEy": "header-fixture", "x-cancel": null },
  },
  override: { headers: { "X-Cancel": "unset" } },
});
add("beta header override", {
  options: { headers: { "ANTHROPIC-BETA": "one, two,one" } },
  context: { tools: [tool], messages: [] },
});
add("no beta header", {
  options: {
    apiKey: "sk-ant-oat-fixture",
    headers: { "anthropic-beta": null },
  },
});
add("missing credentials", { options: { apiKey: null }, responses: [] });
const useTool = (i, id, name) =>
  block(i, { type: "tool_use", id, name, input: {} });
const args = (i, partial_json) =>
  delta(i, { type: "input_json_delta", partial_json });
add("parallel partial arguments", {
  responses: [
    wire(
      begin(),
      useTool(1, "tool-1", "read"),
      useTool(3, "tool-2", "grep"),
      args(3, '{"q":"he'),
      args(1, '{"a":[1,'),
      args(3, 'llo"}'),
      end(3),
      args(1, "2]}"),
      end(1),
      finish("tool_use"),
      stop,
    ),
  ],
});
add("incomplete final arguments", {
  responses: [
    wire(
      begin(),
      useTool(0, "tool", "read"),
      args(0, '{"x":42'),
      end(0),
      finish("tool_use"),
      stop,
    ),
  ],
});
add("non-object final arguments", {
  responses: [
    wire(
      begin(),
      useTool(0, "tool", "read"),
      args(0, "[1,2]"),
      end(0),
      finish("tool_use"),
      stop,
    ),
  ],
});
add("repaired JSON escape", {
  responses: [
    wire(
      begin(),
      useTool(0, "tool", "read"),
      args(0, '{"x":"C:\\p"}'),
      end(0),
      finish("tool_use"),
      stop,
    ),
  ],
});
const oauthToolCase = {
  options: { apiKey: "sk-ant-oat-fixture" },
  context: {
    systemPrompt: "policy",
    tools: [tool, { ...tool, name: "toolXYZ" }],
    messages: [assistant([call("id")]), result("id", [text("ok")])],
  },
  responses: [
    wire(
      begin(),
      useTool(0, "new", "Read"),
      args(0, '{"file":"a"}'),
      end(0),
      finish("tool_use"),
      stop,
    ),
  ],
};
add("OAuth tool naming", oauthToolCase);
const preserveToolNames = { claudeCodeToolNames: false };
add("OAuth tool naming opt-out", {
  ...oauthToolCase,
  full: true,
  options: { ...oauthToolCase.options, ...preserveToolNames },
});
const nativeToolCase = cases.find((c) => c.name === "native tool changes");
add("OAuth native tool changes opt-out", {
  ...oauthToolCase,
  override: { compat: nativeToolCase.model.compat },
  context: nativeToolCase.context,
  full: true,
  options: { ...oauthToolCase.options, ...preserveToolNames },
});
for (const full of [true, false]) {
  add(`OAuth provider default for ${full ? "full" : "simple"} stream`, {
    ...oauthToolCase,
    full,
    providerSettings: preserveToolNames,
  });
  add(`OAuth ${full ? "full stream overrides provider default" : "simple stream ignores request override"}`, {
    ...oauthToolCase,
    full,
    providerSettings: preserveToolNames,
    options: { ...oauthToolCase.options, claudeCodeToolNames: true },
  });
}
add("API key does not enable Claude Code tool naming", {
  ...oauthToolCase,
  full: true,
  options: { claudeCodeToolNames: true },
});
for (const choice of ["any", "auto", "none", { type: "tool", name: "read" }]) {
  add(`tool choice ${choice.type ?? choice}`, {
    options: { toolChoice: choice },
    context: { messages: [], tools: [tool] },
  });
}
add("fine grained beta", {
  override: { compat: { supportsEagerToolInputStreaming: false } },
  context: { tools: [tool], messages: [] },
});
add("preferred strict schema", {
  override: { compat: { supportsStrictTools: true } },
  context: { tools: [preferred], messages: [] },
});
add("required strict unsupported", {
  context: {
    tools: [{
      ...preferred,
      constrainedSampling: { type: "json_schema", strict: "require" },
    }],
    messages: [],
  },
  responses: [],
});
add("tiered pricing and null usage", {
  override: {
    cost: {
      ...model.cost,
      tiers: [{
        inputTokensAbove: 30,
        input: 3,
        output: 8,
        cacheRead: .2,
        cacheWrite: 4,
      }],
    },
  },
  responses: [
    wire(
      begin(),
      finish("end_turn", {
        input_tokens: null,
        cache_creation_input_tokens: 10,
        cache_creation: { ephemeral_1h_input_tokens: 4 },
        output_tokens: 22,
        output_tokens_details: { thinking_tokens: 8 },
      }),
      stop,
    ),
  ],
});
add("OpenRouter reported cost", {
  override: { provider: "openrouter" },
  responses: [
    wire(begin(), finish("end_turn", { output_tokens: 8, cost: .003 }), stop),
  ],
});
add("fallback model pricing", {
  override: {
    compat: {
      allowedFallbackModels: [{
        provider: "local",
        model: "fallback",
        cost: { ...model.cost, output: 11 },
      }],
    },
  },
  responses: [wire(begin({ model: "fallback" }), finish(), stop)],
});
add("mid-output fallback", {
  responses: [
    wire(begin(), ...trace, block(1, { type: "fallback" }), finish(), stop),
  ],
});
add("diagnostic transformations", {
  responses: [
    wire(
      {
        ...begin(),
        message: {
          ...begin().message,
          input_transformations: [{
            type: "a",
            path: "/messages",
            reason: "b",
          }],
        },
      },
      finish(),
      stop,
    ),
  ],
});
for (
  const reason of [
    "max_tokens",
    "end_turn",
    "pause_turn",
    "tool_use",
    "refusal",
    "sensitive",
    "unknown",
    "stop_sequence",
  ]
) add(`stop ${reason}`, { responses: [wire(begin(), finish(reason), stop)] });
add("refusal detail", {
  responses: [
    wire(
      begin(),
      finish("refusal", {}, { stop_details: { explanation: "reason" } }),
      stop,
    ),
  ],
});
const fail = (status, type, message, headers = {}) => ({
  status,
  headers,
  body: JSON.stringify({ type: "error", error: { type, message } }),
});
for (
  const [status, type] of [
    [400, "invalid_request_error"],
    [401, "authentication_error"],
    [429, "rate_limit_error"],
    [500, "api_error"],
    [529, "overloaded_error"],
  ]
) add(`HTTP ${status}`, { responses: [fail(status, type, "fixture failure")] });
add("retry then success", {
  responses: [
    fail(429, "rate_limit_error", "busy", { "retry-after-ms": "1" }),
    ok,
  ],
  options: { maxRetries: 1 },
});
add("excessive retry delay", {
  responses: [fail(500, "api_error", "busy", { "retry-after": "60" })],
  options: { maxRetries: 1, maxRetryDelayMs: 2000 },
});
const strictCase = {
  options: { sessionId: "strict-memory" },
  override: { compat: { supportsStrictTools: true } },
  context: { tools: [preferred], messages: [] },
};
add("strict fallback", {
  ...strictCase,
  responses: [
    fail(400, "invalid_request_error", "Too many strict tools (21)"),
    ok,
  ],
});
add("strict downgrade persists", strictCase);
const threadCase = {
  options: { sessionId: "thread-test" },
  override: { compat: { supportsMessageThreads: true } },
};
add("thread create", threadCase);
add("thread continue", { ...threadCase, follows: "thread create" });
const oauthThreadCase = {
  ...threadCase,
  context: oauthToolCase.context,
  providerSettings: preserveToolNames,
  options: { ...oauthToolCase.options, sessionId: "thread-oauth-tool-names" },
};
add("OAuth thread keeps tool names", {
  ...oauthThreadCase,
  responses: [wire(
    begin({ id: "msg_first" }),
    useTool(0, "new", "read"),
    args(0, '{"file":"a"}'),
    end(0),
    finish("tool_use"),
    stop,
  )],
});
add("OAuth thread continues with original tool names", {
  ...oauthThreadCase,
  follows: "OAuth thread keeps tool names",
});
add("thread unsupported", {
  ...threadCase,
  options: { sessionId: "unsupported" },
  responses: [
    fail(
      400,
      "invalid_request_error",
      "thread: Extra inputs are not permitted",
    ),
    ok,
  ],
});
add("mid-stream error", {
  responses: [
    wire(begin(), ...trace, {
      type: "error",
      error: { type: "overloaded_error", message: "overloaded" },
    }),
  ],
});
add("malformed SSE JSON", {
  responses: [{
    status: 200,
    body: event(begin()) + "event: message_delta\r\ndata: {broken\r\n\r\n",
  }],
});
add("repairable SSE JSON", {
  responses: [{
    status: 200,
    body: event(begin()) +
      'event: content_block_start\ndata: {"type":"content_block_start","index":0,"content_block":{"type":"text","text":"bad\\q"}}\n\n' +
      [end(0), finish(), stop].map(event).join(""),
  }],
});
add("SSE final event no newline", {
  responses: [{ status: 200, body: ok.body.trimEnd().replaceAll("\n", "\r") }],
});
add("missing message_stop", { responses: [wire(begin(), finish())] });
add("missing stop reason", { responses: [wire(begin(), stop)] });
add("abort before send", { abort: "before", responses: [] });
add("abort during delta", {
  abort: "text_delta",
  responses: [{ ...wire(begin(), ...trace.slice(0, 2)), hold: true }],
});
add("payload replacement", {
  payloadOverride: {
    messages: [{ role: "user", content: "override" }],
    model: "replacement",
    betas: ["hook-beta"],
    stream: false,
  },
});
add("full metadata", {
  full: true,
  options: { metadata: { user_id: "fixture-user", ignored: "unused" } },
});
const managedModel = {
  reasoning: true,
  compat: {
    forceAdaptiveThinking: true,
    supportsMidConvoEffort: true,
    supportsMidConvoSystemMessages: true,
  },
};
add("managed historical efforts", {
  override: managedModel,
  options: { reasoning: "low" },
  context: {
    messages: [
      user("first"),
      assistant([thought, text("answer")], { providerThinkingLevel: "max" }),
      user("next"),
    ],
  },
});
add("managed effort disabled", { override: managedModel });
add("managed mandatory thinking", {
  override: { ...managedModel, thinkingLevelMap: { off: null } },
});
add("OpenRouter billed cost", {
  override: { provider: "openrouter" },
  responses: [
    wire(begin(), finish("end_turn", { cost: .43, is_byok: false }), stop),
  ],
});
add("OpenRouter BYOK cost", {
  override: { provider: "openrouter" },
  responses: [
    wire(
      begin(),
      finish("end_turn", {
        cost: .02,
        is_byok: true,
        cost_details: {
          upstream_inference_cost: null,
          upstream_inference_prompt_cost: .09,
          upstream_inference_completions_cost: .13,
        },
      }),
      stop,
    ),
  ],
});
add("required strict invalid format", {
  responses: [],
  override: { compat: { supportsStrictTools: true } },
  context: {
    messages: [],
    tools: [{
      ...tool,
      constrainedSampling: { type: "json_schema", strict: "require" },
      parameters: {
        type: "object",
        properties: { p: { type: "string", format: "password" } },
      },
    }],
  },
});
add("thread disabled by caller", {
  ...threadCase,
  full: true,
  options: { sessionId: "disabled", disableContinuation: true },
});
add("thread downgrade persists", {
  ...threadCase,
  options: { sessionId: "unsupported" },
});
add("expired thread retries create", {
  ...threadCase,
  follows: "thread continue",
  responses: [{
    status: 400,
    body: JSON.stringify({
      error: {
        type: "invalid_request_error",
        details: { error_code: "thread_not_found" },
      },
    }),
  }, ok],
});
add("SDK payload headers", {
  payloadOverride: {
    model: model.id,
    messages: [],
    user_profile_id: "user-fixture",
    workspace_id: "test-workspace",
    output_format: { type: "json_schema", schema: { type: "object" } },
  },
});
add("ignored SSE and multiline data", {
  responses: [{
    status: 200,
    body: "event: ping\ndata: not JSON\n\n: comment\n\n" + event(begin()) +
      'event: message_delta\ndata: {"type":"message_delta",\ndata: "delta":{"stop_reason":"end_turn"}}\n\n' +
      event(stop),
  }],
});
add("malformed SSE token", {
  responses: [{
    status: 200,
    body: "event: message_start\ndata: not json\n\n",
  }],
});
add("unterminated SSE string", {
  responses: [{ status: 200, body: 'event: message_delta\ndata: {"a":"b\n\n' }],
});
add("retry opt-out", {
  options: { maxRetries: 2 },
  responses: [fail(503, "api_error", "stop", { "x-should-retry": "false" })],
});
add("server requests retry", {
  options: { maxRetries: 1 },
  responses: [
    fail(400, "api_error", "retry", {
      "x-should-retry": "true",
      "retry-after": "0s",
    }),
    ok,
  ],
});
add("abort before stream start", {
  responses: [],
  abort: "before",
  full: true,
});
let active;
let controller;
let forwarded;
const push = EventStream.prototype.push;
EventStream.prototype.push = function (e) {
  if (this !== forwarded) {
    active.events.push(structuredClone(e));
    if (active.abort === e.type) controller.abort();
  }
  return push.call(this, e);
};
const server = createServer(async (req, res) => {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const body = Buffer.concat(chunks);
  const script = active.responses[active.requests.length];
  assert.ok(script, `unexpected request in ${active.name}`);
  assert.equal(req.headers.host, `127.0.0.1:${server.address().port}`);
  assert.deepEqual(Buffer.from(body.toString("utf8")), body);
  active.requests.push({
    method: req.method,
    path: req.url,
    headers: { ...req.headers, host: "127.0.0.1:<port>" },
    body: body.toString("utf8"),
  });
  res.writeHead(script.status, {
    "content-type": script.status === 200
      ? "text/event-stream"
      : "application/json",
    ...script.headers,
  });
  if (script.hold) res.write(script.body);
  else res.end(script.body);
});
function normalize(msg) {
  if (!msg) return;
  assert.ok(msg.timestamp > 0);
  msg.timestamp = 0;
  if (msg.durationMs !== undefined) msg.durationMs = 0;
  for (const d of msg.diagnostics ?? []) {
    assert.ok(d.timestamp > 0);
    d.timestamp = 0;
  }
}
server.listen(0, "127.0.0.1");
await once(server, "listening");
const origin = `http://127.0.0.1:${server.address().port}`;
const fetch = globalThis.fetch;
globalThis.fetch = (input, init) => {
  assert.equal(new URL(typeof input === "string" || input instanceof URL ? input : input.url).origin, origin);
  return fetch(input, { ...init, redirect: "error" });
};
try {
  for (const c of cases) {
    active = c;
    if (c.follows) {
      const prior = cases.find((v) => v.name === c.follows);
      const results = prior.final.content
        .filter((block) => block.type === "toolCall")
        .map((block) => ({ ...result(block.id, [text("ok")]), toolName: block.name }));
      c.context = {
        ...c.context,
        messages: [...prior.context.messages, prior.final, ...results, user("next")],
      };
    }
    Object.assign(c, {
      requests: [],
      statuses: [],
      chunks: [],
      events: [],
      payloads: [],
    });
    controller = new AbortController();
    if (c.abort === "before") controller.abort();
    const opts = {
      ...c.options,
      signal: controller.signal,
      onPayload: (payload) => {
        c.payloads.push(structuredClone(payload));
        return c.payloadOverride;
      },
      onProviderStreamEvent: (e) => c.chunks.push(structuredClone(e)),
      onResponse: ({ status }) => c.statuses.push(status),
    };
    try {
      const model = { ...c.model, baseUrl: `${origin}/proxy` };
      const context = normalizeContext(c.context);
      if (c.providerSettings) {
        const provider = anthropicProvider(c.providerSettings);
        // The lazy provider forwards the inner events. Record them only at the source.
        forwarded = c.full
          ? provider.stream(model, context, opts)
          : provider.streamSimple(model, context, opts);
        c.final = await forwarded.result();
      } else {
        c.final = await (c.full ? stream : streamSimple)(model, context, opts).result();
      }
    } catch (e) {
      c.thrown = e.message;
    } finally {
      forwarded = undefined;
    }
    assert.equal(
      c.requests.length,
      c.responses.length,
      c.name + ": " + (c.final?.errorMessage ?? c.thrown),
    );
    normalize(c.final);
    for (const e of c.events) normalize(e.partial ?? e.message ?? e.error);
  }
  await writeFile(
    new URL("platform.json", import.meta.url),
    JSON.stringify({ platform: process.platform, arch: process.arch }) + "\n",
  );
  await writeFile(
    new URL("matrix.json", import.meta.url),
    "[\n" + cases.map((c) => JSON.stringify(c)).join(",\n") + "\n]\n",
  );
  console.log(
    `Recorded ${cases.length} cases, ${
      cases.reduce((n, c) => n + c.requests.length, 0)
    } requests and ${cases.reduce((n, c) => n + c.events.length, 0)} events.`,
  );
} finally {
  EventStream.prototype.push = push;
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
}
