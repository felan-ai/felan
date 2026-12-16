import assert from "node:assert/strict";
import { createServer } from "node:http";
import { writeFile } from "node:fs/promises";
import { once } from "node:events";
import {
  stream as streamFull,
  streamSimple,
} from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/api/openai-completions.js";
import { normalizeContext } from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/utils/transcript.js";
import { EventStream } from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/utils/event-stream.js";
import { PI_AI_VERSION } from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/utils/version.js";

import {
  parsePiUsage,
  postJsonRequest,
} from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/api/json-request.js";
assert.equal(PI_AI_VERSION, "1.10.0");
for (
  const key of [
    "OPENAI_API_KEY",
    "OPENAI_ORG_ID",
    "OPENAI_PROJECT_ID",
    "OPENAI_WEBHOOK_SECRET",
    "PI_CACHE_RETENTION",
  ]
) delete process.env[key];
const model = {
  id: "chat/test",
  name: "Test",
  api: "openai-completions",
  provider: "local",
  input: ["text"],
  reasoning: false,
  contextWindow: 128000,
  maxTokens: 16384,
  cost: { input: 1.75, output: 4.5, cacheRead: .25, cacheWrite: 2 },
  baseUrl: "http://localhost/v1",
};
const tool = {
  name: "lookup",
  description: "資料",
  parameters: {
    type: "object",
    properties: {
      filter: {
        type: "object",
        properties: {
          tags: { type: "array", items: { type: "string" } },
          flag: { type: "boolean" },
        },
        required: ["tags"],
      },
    },
    required: ["filter"],
  },
};
const text = (text) => ({ type: "text", text });
const user = (content) => ({ role: "user", content, timestamp: 12 });
const system = (content, extra) => ({
  role: "system",
  content,
  ...extra,
  timestamp: 14,
});
const usage = {
  input: 0,
  output: 0,
  cacheRead: 0,
  cacheWrite: 0,
  totalTokens: 0,
  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
};
const assistant = (content, extra) => ({
  role: "assistant",
  content,
  api: model.api,
  provider: model.provider,
  model: model.id,
  usage,
  stopReason: "stop",
  timestamp: 13,
  ...extra,
});
const result = (toolCallId, content) => ({
  role: "toolResult",
  toolCallId,
  toolName: "lookup",
  isError: false,
  content,
  timestamp: 14,
});
const call = (id, args) => ({
  type: "toolCall",
  id,
  name: "lookup",
  arguments: args,
});
const image = { type: "image", mimeType: "image/png", data: "AA==" };
const choice = (delta, reason, extra) => ({
  id: "resp-1",
  choices: [{ delta, ...(reason && { finish_reason: reason }), ...extra }],
});
const del = (i, id, name, args) => ({
  tool_calls: [{
    index: i,
    ...(id && { id }),
    function: { ...(name && { name }), arguments: args },
  }],
});
const sse = (...rows) => ({
  status: 200,
  body:
    rows.map((row) =>
      `data: ${typeof row === "string" ? row : JSON.stringify(row)}\r\n\r\n`
    ).join("") + "data: [DONE]\r\n\r\n",
});
const ok = sse(choice({ content: "yes" }, "stop"));
const options = { apiKey: "fixture-only", maxRetries: 0 };
const fixtures = [];
function add(
  name,
  context,
  responses = [ok],
  settings = {},
  overrides = {},
  abort,
) {
  fixtures.push({
    name,
    model: { ...model, ...overrides },
    context,
    options: { ...options, ...settings },
    responses,
    abort,
  });
}
add("unicode-text-usage", {
  systemPrompt: "Be concise.\n☀️",
  messages: [user("Hi 😀\u0001")],
}, [
  sse(choice({ content: "Grü" }), {
    ...choice({ content: "ße 🪶" }, "stop"),
    model: "upstream-v2",
  }, {
    choices: [],
    usage: {
      prompt_tokens: 120,
      completion_tokens: 10,
      prompt_tokens_details: { cached_tokens: 30, cache_write_tokens: 5 },
      completion_tokens_details: { reasoning_tokens: 3 },
    },
  }),
]);
add("model-metadata-in-hooks", { messages: [user("Metadata fixture")] },
  [ok], {}, { rank: -1.5, label: "fixture label" });
add("interleaved-tool-deltas", { tools: [tool], messages: [user("find")] }, [
  sse(
    choice(del(1, "b", "lookup", '{"filter":{"tags":["α')),
    choice(del(0, "a", "lookup", '{"v":')),
    choice(del(1, null, null, 'β"]}}')),
    choice(del(0, null, null, "42}"), "tool_calls"),
  ),
], { toolChoice: "auto", temperature: 0 });
add(
  "history-images-orphan",
  {
    messages: [
      user([text(""), image]),
      assistant([call("id|one", { q: 'a"b' }), call("id|two", {})], {
        provider: "other",
      }),
      result("id|one", [image, text("row"), text("2")]),
      user("next"),
    ],
  },
  [ok],
  {},
  {
    input: ["text", "image"],
    compat: {
      requiresAssistantAfterToolResult: true,
      requiresToolResultName: true,
      requiresToolsWithToolHistory: true,
    },
  },
);
add("empty-and-system-updates", {
  messages: [
    system("head", {
      sections: { a: "first", b: "other" },
      toolsAdded: [tool],
    }),
    user([]),
    assistant([text(" ")]),
    system("patch", {
      sections: { a: null, b: "changed" },
      toolsRemoved: [{ name: "lookup" }],
    }),
    user(""),
    user([image, image]),
  ],
});
add("reasoning-budget-cache", {
  systemPrompt: "reason",
  messages: [
    user("think"),
    assistant([{
      type: "thinking",
      thinking: "old",
      thinkingSignature: "reasoning_content",
    }, text("prev")]),
    user("next"),
  ],
}, [
  sse(
    choice({ reasoning_content: "one", reasoning: "ignored", content: "two" }),
    choice({ reasoning_opaque: "xyz" }, "length"),
  ),
], {
  reasoning: "xhigh",
  thinkingBudgets: { high: 3000 },
  sessionId: "session-a",
  cacheRetention: "long",
  maxTokens: 4000,
  headers: { "X-Mode": "request" },
}, {
  reasoning: true,
  thinkingLevelMap: { high: "heavy" },
  headers: { "x-model": "yes", "X-Mode": "model" },
  compat: {
    supportsDeveloperRole: true,
    thinkingFormat: "chat-template",
    chatTemplateKwargs: {
      enabled: { $var: "thinking.enabled" },
      budget: { $var: "thinking.budget" },
      level: { $var: "thinking.effort" },
    },
    sendSessionAffinityHeaders: true,
    supportsThinkingTokenBudget: true,
  },
});
add(
  "strict-and-sampling",
  {
    tools: [{
      ...tool,
      constrainedSampling: { type: "json_schema", strict: "require" },
    }],
    messages: [user("nested")],
  },
  [ok],
  { reasoning: "low", samplingParams: { top_p: .7 } },
  {
    reasoning: true,
    samplingParams: { temperature: .2 },
    compat: {
      supportsStrictMode: true,
      thinkingFormat: "qwen",
      maxTokensField: "max_tokens",
    },
  },
);
for (
  const finish of [
    "end",
    "function_call",
    "network_error",
    "content_filter",
    "unknown",
  ]
) add("finish-" + finish, { messages: [] }, [sse(choice({}, finish))]);
add("missing-finish", { messages: [] }, [sse(choice({ content: "partial" }))]);
add(
  "no-finish-required",
  { messages: [] },
  [sse(choice(del(0, "id", "lookup", "{}")))],
  {},
  { compat: { supportsFinishReason: false } },
);
add("malformed-sse", { messages: [] }, [
  sse(choice({ content: "before" }), "not-json"),
]);
for (
  const [status, body] of [
    [400, '{"error":{"message":"Bad input","type":"invalid"}}'],
    [403, "denied"],
    [500, ""],
  ]
) add(`http-${status}`, { messages: [] }, [{ status, body }]);
add("retry-after", { messages: [user("retry")] }, [{
  status: 429,
  headers: { "retry-after-ms": "1" },
  body: '{"error":{"message":"busy"}}',
}, ok], { maxRetries: 1 });
add(
  "abort-before-request",
  { messages: [user("never sent")] },
  [],
  {},
  {},
  "before",
);
add(
  "abort-after-start",
  { messages: [] },
  [{ status: 200, body: "", hold: true }],
  {},
  {},
  "start",
);

add("explicit-header-key", { messages: [user("headers")] }, [ok], {
  apiKey: undefined,
  headers: { "Authorization": "Token fixture-only", "X-Remove": null },
  timeoutMs: 12345,
  identity: { userAgent: { custom: "fixture-client" } },
}, { headers: { "X-Remove": "old" } });
add("identity-version-override", { messages: [] }, [ok], {
  identity: { version: "fixture-version" },
});
add("missing-key-simple", { messages: [] }, [], { apiKey: undefined });
add("missing-key-full", { messages: [] }, [], { apiKey: undefined });
fixtures.at(-1).full = true;
add("full-request", { messages: [user("raw")] }, [ok], {
  reasoningEffort: "low",
}, { reasoning: true });
fixtures.at(-1).full = true;
add(
  "mid-conversation-tools",
  {
    messages: [
      system("head", { toolsAdded: [tool] }),
      user("add"),
      system("patch", {
        sections: { a: null, b: "new" },
        toolsAdded: [{ ...tool, name: "another" }],
      }),
      user("next"),
    ],
  },
  [ok],
  {},
  {
    compat: {
      supportsMidConvoSystemMessages: true,
      supportsMidConvoToolAdditions: true,
    },
  },
);
add(
  "grammar-tool",
  {
    tools: [{
      name: "query",
      description: "code",
      parameters: {
        type: "object",
        properties: { expr: { type: "string" } },
        required: ["expr"],
      },
      constrainedSampling: {
        type: "grammar",
        variants: { openai_regex: "[a-z]+" },
      },
    }],
    messages: [
      assistant([{
        type: "toolCall",
        id: "q",
        name: "query",
        arguments: { expr: "sql" },
      }]),
      result("q", []),
    ],
  },
  [sse(
    choice({
      tool_calls: [{
        index: 0,
        id: "g",
        type: "custom",
        custom: { name: "query", input: 'select "' },
      }],
    }),
    choice(
      { tool_calls: [{ index: 0, custom: { input: 'a"' } }] },
      "tool_calls",
    ),
  )],
  {},
  { compat: { supportsOpenAIGrammarTools: true } },
);
add("malformed-tool-args", { messages: [] }, [
  sse(choice(del(0, "n", "lookup", '{"tags":[1,'), "tool_calls")),
]);
add("tool-args-repair", { messages: [] }, [
  sse(choice(del(0, "n", "lookup", '{"path":"a\\d\nx"}'), "tool_calls")),
]);
add("tool-args-nonobject", { messages: [] }, [
  sse(choice(del(0, "n", "lookup", "[1]"), "tool_calls")),
]);
add("retry-suppressed", { messages: [] }, [{
  status: 503,
  headers: { "x-should-retry": "false" },
  body: "busy",
}], { maxRetries: 2 });
add("retry-too-long", { messages: [] }, [{
  status: 429,
  headers: { "retry-after": "90" },
  body: "busy",
}], { maxRetries: 2, maxRetryDelayMs: 1000 });
add(
  "openrouter-native-error",
  { messages: [] },
  [sse(
    choice({ reasoning: "only" }, "stop", {
      native_finish_reason: "MALFORMED_RESPONSE",
    }),
  )],
  {},
  { provider: "openrouter" },
);
for (const [name, reason, delta] of [
  ["openrouter-native-other", "OTHER", { reasoning: "only" }],
  ["openrouter-native-malformed-visible", "malformed_response", { content: "Visible" }],
  ["openrouter-native-malformed-whitespace", "MALFORMED_RESPONSE", { content: "\ufeff" }],
]) {
  add(name, { messages: [] }, [sse(choice(delta, "stop", {
    native_finish_reason: reason,
  }))], {}, { provider: "openrouter" });
}
const reasoningModel = { provider: "openrouter", id: "anthropic/mock", reasoning: true };
add("openrouter-reasoning-deltas", { messages: [user("first")] }, [sse(
  choice({ reasoning_details: [
    { type: "reasoning.text", text: "one", index: 0 },
    { type: "reasoning.text", signature: "first", index: 0 },
    { type: "reasoning.text", text: "two", index: 1 },
    { type: "reasoning.text", text: " + more", signature: "" },
  ] }),
  choice({ reasoning_details: [
    { type: "reasoning.text", text: null, signature: "third", index: 2 },
    { type: "reasoning.summary", summary: "a", index: 0 },
    { type: "reasoning.summary", summary: "b", index: 1, format: "" },
    { type: "reasoning.summary", summary: " + c" },
    { type: "reasoning.summary", summary: " + d", id: "last", format: "fixture" },
    { type: "reasoning.summary", summary: "e", index: 2, id: null, format: "" },
    { type: "reasoning.summary", summary: " + f" },
  ], content: "Visible" }, "stop"),
)], {}, reasoningModel);
const streamedReasoning = fixtures.at(-1);
add("openrouter-reasoning-deltas-replay", { messages: [] }, [ok], {}, reasoningModel);
add("openrouter-stored-signature-only-ignored", { messages: [
  assistant([{
    type: "thinking",
    thinking: "old",
    thinkingSignature: JSON.stringify([{ type: "reasoning.text", signature: "old" }]),
  }, text("old")], { provider: "openrouter", model: "anthropic/mock" }),
  user("next"),
] }, [ok], {}, reasoningModel);
add("openrouter-billing-and-replay", {
  systemPrompt: "a",
  tools: [tool],
  messages: [
    assistant([{
      type: "thinking",
      thinking: "old",
      thinkingSignature: JSON.stringify([{
        type: "reasoning.text",
        text: "old",
        index: 0,
      }]),
    }, text("old")], { provider: "openrouter", model: "anthropic/mock" }),
    user("next"),
  ],
}, [
  sse(
    choice(
      {
        reasoning_details: [{ type: "reasoning.text", text: "one", index: 0 }, {
          type: "reasoning.text",
          text: "two",
          signature: "sig",
        }],
        content: "here",
      },
      "stop",
      {
        usage: {
          prompt_tokens: 2.5,
          cached_tokens: 1,
          completion_tokens: 2,
          cost: .1,
          is_byok: true,
          cost_details: { upstream_inference_cost: .2 },
        },
      },
    ),
  ),
], {
  sessionId: "affinity",
  cacheRetention: "long",
  reasoning: "medium",
  identity: {
    attribution: {
      name: "Fixture",
      url: "https://example.invalid/",
      categories: ["test"],
    },
  },
}, {
  provider: "openrouter",
  id: "anthropic/mock",
  reasoning: true,
  compat: { openRouterRouting: { only: ["one"] } },
});
add(
  "context-window-margin",
  { systemPrompt: "💻".repeat(16), messages: [user("prompt")] },
  [ok],
  {},
  { contextWindow: 4110 },
);
for (
  const format of [
    "deepseek",
    "zai",
    "together",
    "baseten",
    "string-thinking",
    "qwen-chat-template",
  ]
) {
  add("thinking-" + format, { messages: [user("plan")] }, [ok], {
    reasoning: "high",
    cacheRetention: "none",
  }, {
    reasoning: true,
    compat: {
      thinkingFormat: format,
      chatTemplateArgs: { effort: { $var: "thinking.effort" } },
      thinkingTokenBudgetField: "budget",
      supportsUsageInStreaming: false,
      vllmPriority: -1,
    },
  });
}
add("sse-error", { messages: [] }, [
  sse({ error: { message: "script error" } }),
]);
add("long-cross-model-id", {
  messages: [
    assistant([call("long_id" + "ab/".repeat(28) + "|item", {})], {
      provider: "else",
    }),
    result("long_id" + "ab/".repeat(28) + "|item", []),
  ],
});
add("numeric-keys", {
  messages: [
    assistant([
      call("id", Object.fromEntries([["10", 1], ["2", 2], ["a", 1e-7]])),
    ]),
  ],
});
add("json-post", { messages: [] }, [{
  status: 409,
  headers: { "retry-after-ms": "1" },
  body: "retry",
}, { status: 200, body: '{"ok":true}' }], { maxRetries: 1 });
fixtures.at(-1).jsonBody = { pi: "json", value: 1e-7 };
add("case-insensitive-headers", { messages: [user("headers")] }, [ok], {
  headers: { "x-model": "override", "x-stripped": null },
}, { headers: { "X-model": "first", "X-Stripped": "old" } });
add(
  "abort-during-text",
  { messages: [] },
  [{
    status: 200,
    body: "data: " + JSON.stringify(choice({ content: "partial" })) + "\n\n",
    hold: true,
  }],
  {},
  {},
  "text_delta",
);
add("required-strict-unsupported", {
  tools: [{
    ...tool,
    constrainedSampling: { type: "json_schema", strict: "require" },
  }],
  messages: [],
}, []);
add(
  "copilot-image-headers",
  { messages: [user([image]), assistant([text("done")])] },
  [ok],
  {},
  { provider: "github-copilot", input: ["text", "image"] },
);
add("payload-hook", { messages: [user("ignored")] }, [ok]);
fixtures.at(-1).payloadOverride = {
  model: model.id,
  messages: [{ role: "user", content: "override" }],
  stream: true,
};
let active;
const push = EventStream.prototype.push;
EventStream.prototype.push = function (event) {
  active.events.push(structuredClone(event));
  if (active.abort === event.type) active.controller.abort();
  return push.call(this, event);
};
const server = createServer(async (req, res) => {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const response = active.responses[active.requests.length];
  active.requests.push({
    method: req.method,
    path: req.url,
    headers: req.headers,
    body: Buffer.concat(chunks).toString("utf8"),
  });
  res.writeHead(response.status, {
    "content-type": response.status === 200
      ? "text/event-stream"
      : "text/plain",
    ...response.headers,
  });
  res.flushHeaders();
  if (response.hold) res.write(response.body);
  else res.end(response.body);
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
try {
  for (const c of fixtures) {
    active = c;
    if (c.name === "openrouter-reasoning-deltas-replay") {
      assert.equal(streamedReasoning.final.stopReason, "stop");
      c.context.messages = [user("first"), streamedReasoning.final, user("next")];
    }
    c.requests = [];
    c.events = [];
    c.controller = new AbortController();
    if (c.abort === "before") c.controller.abort();
    const target = {
      ...c.model,
      baseUrl: `http://127.0.0.1:${server.address().port}/v1`,
    };
    c.statuses = [];
    c.chunks = [];
    const hookModels = c.model.rank === undefined ? undefined : [];
    if (hookModels) c.hookModels = hookModels;
    const hookModel = hookModels && structuredClone(target);
    const recordModel = (hook, model) => {
      if (!hookModels) return;
      assert.deepEqual(model, hookModel);
      hookModels.push({ hook, rank: model.rank, label: model.label });
    };
    const opts = {
      ...c.options,
      signal: c.controller.signal,
      onResponse: ({ status }, model) => {
        recordModel("response", model);
        c.statuses.push(status);
      },
      onProviderStreamEvent: (chunk, model) => {
        recordModel("chunk", model);
        c.chunks.push(chunk);
      },
      onPayload: (_, model) => {
        recordModel("payload", model);
        return c.payloadOverride;
      },
    };
    if (c.jsonBody) {
      c.jsonResult = await postJsonRequest(
        "fixture",
        target.baseUrl + "/json",
        target,
        c.jsonBody,
        opts,
      );
    } else {try {
        const stream = (c.full ? streamFull : streamSimple)(
          target,
          normalizeContext(c.context),
          opts,
        );
        c.final = await stream.result();
      } catch (e) {
        c.thrown = e.message;
      }}
    delete c.controller;
    if (c.name === "openrouter-reasoning-deltas-replay") {
      const replay = JSON.parse(c.requests[0].body).messages.find((m) => m.role === "assistant");
      assert.deepEqual(replay.reasoning_details, JSON.parse(streamedReasoning.final.content[0].thinkingSignature));
    }
    for (const req of c.requests) {
      req.headers.host = req.headers.host.replace(/:\d+$/, ":<port>");
    }
    const normalize = (m) => {
      if (!m) return;
      m.timestamp = 0;
      if (m.durationMs !== undefined) m.durationMs = 0;
    };
    normalize(c.final);
    for (const e of c.events) normalize(e.partial ?? e.message ?? e.error);
  }
  const usageRows = [{}, { input: 4.5, output: 2, cacheRead: 1 }, {
    input: 1,
    cost: { total: .8, totalFromProvider: true },
  }, { output: 4, imageOutput: 1, cacheWrite: 2, reasoning: -1 }].map(
    (raw) => ({ raw, result: parsePiUsage(raw, model) ?? null }),
  );
  await writeFile(
    new URL("platform.json", import.meta.url),
    JSON.stringify({ platform: process.platform, arch: process.arch }) + "\n",
  );
  await writeFile(
    new URL("pi-usage.json", import.meta.url),
    JSON.stringify(usageRows, null, 2) + "\n",
  );
  await writeFile(
    new URL("matrix.json", import.meta.url),
    JSON.stringify(fixtures, null, 2) + "\n",
  );
} finally {
  server.closeAllConnections();
  server.close();
}
