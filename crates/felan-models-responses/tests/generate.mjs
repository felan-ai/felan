import { createServer } from "node:http";
import { once } from "node:events";
import { access, readFile, writeFile } from "node:fs/promises";
import assert from "node:assert/strict";

const pi = new URL(
  "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/",
  import.meta.url,
);
try {
  await access(new URL("api/openai-responses.js", pi));
} catch {
  console.error(
    "Skipping regeneration: Pi 1.10.0 is not installed. Rust replay uses matrix.json.",
  );
  process.exit(0);
}
const { PI_AI_VERSION } = await import(new URL("utils/version.js", pi));
assert.equal(PI_AI_VERSION, "1.10.0");
const check = process.argv.includes("--check");
async function save(name, contents) {
  const file = new URL(name, import.meta.url);
  if (check) assert.equal(await readFile(file, "utf8"), contents, name);
  else await writeFile(file, contents);
}
const ids = [
  "openai-responses",
  "azure-openai-responses",
  "openai-codex-responses",
];
const adapters = await Promise.all(
  ids.map((id) => import(new URL(`api/${id}.js`, pi))),
);
const { normalizeContext } = await import(new URL("utils/transcript.js", pi));
const { EventStream } = await import(new URL("utils/event-stream.js", pi));
for (const k of Object.keys(process.env)) {
  if (/^(OPENAI_|AZURE_OPENAI_|PI_CACHE_RETENTION$)/.test(k)) {
    delete process.env[k];
  }
}
const usage = {
  input: 0,
  output: 0,
  cacheRead: 0,
  cacheWrite: 0,
  totalTokens: 0,
  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
};
const jwt = "fixture." +
  Buffer.from(
    JSON.stringify({
      "https://api.openai.com/auth": { chatgpt_account_id: "fixture-account" },
    }),
  ).toString("base64") + ".fixture";
const user = (content) => ({ role: "user", content, timestamp: 12 });
const plain = {
  systemPrompt: "Respond briefly.",
  messages: [user("Hi 😀\u0001")],
};
const tool = {
  name: "lookup",
  description: "資料",
  parameters: {
    type: "object",
    properties: { term: { type: "string" } },
    required: ["term"],
  },
};
const asst = (content, extra = {}) => ({
  role: "assistant",
  content,
  api: ids[0],
  provider: "openai",
  model: "test",
  usage,
  stopReason: "stop",
  timestamp: 13,
  ...extra,
});
const image = { type: "image", mimeType: "image/png", data: "AA==" };
const item = (op, output_index, item) => ({
  type: `response.output_item.${op}`,
  output_index,
  item,
});
const message = (content = [], extra = {}) => ({
  type: "message",
  id: "msg-7",
  role: "assistant",
  content,
  ...extra,
});
const msg = (
  txt = "hello 😀",
) => [
  item("added", 0, message()),
  { type: "response.output_text.delta", output_index: 0, delta: txt },
  item(
    "done",
    0,
    message([{ type: "output_text", text: txt }], { phase: "final_answer" }),
  ),
];
const done = (extra = {}) => ({
  type: "response.completed",
  response: { id: "r-7", status: "completed", ...extra },
});
const sse = (...rows) => ({
  status: 200,
  body:
    rows.map((r) =>
      `data: ${typeof r === "string" ? r : JSON.stringify(r)}\r\n\r\n`
    ).join("") + "data: [DONE]\r\n\r\n",
});
const success = [sse(...msg(), done())];
const fixtures = [];
function add(
  api,
  name,
  {
    context = plain,
    model = {},
    options = {},
    responses = success,
    full = false,
    abort,
    payloadOverride,
  } = {},
) {
  fixtures.push({
    name: `${ids[api]}:${name}`,
    model: {
      id: "test",
      name: "Test",
      api: ids[api],
      provider: ["openai", "azure", "openai-codex"][api],
      baseUrl: "http://127.0.0.1/v1",
      input: ["text", "image"],
      reasoning: true,
      contextWindow: 128000,
      maxTokens: 16384,
      cost: { input: 1.75, output: 4.5, cacheRead: 0.25, cacheWrite: 2 },
      ...model,
    },
    context,
    options: {
      apiKey: api === 2 ? jwt : "fixture-only",
      maxRetries: 0,
      ...(api === 2 ? { transport: "sse" } : {}),
      ...options,
    },
    responses,
    full,
    abort,
    payloadOverride,
  });
}
const reasoning = {
  type: "reasoning",
  id: "rs-7",
  summary: [{ type: "summary_text", text: "analysis" }],
  encrypted_content: "opaque+/==",
};
const sampled = {
  input_tokens: 40,
  input_tokens_details: { cached_tokens: 7, cache_write_tokens: 4 },
  output_tokens: 12,
  output_tokens_details: { reasoning_tokens: 6 },
  total_tokens: 52,
};
for (const api of [0, 1, 2]) {
  for (
    const reasoning of [
      "off",
      "minimal",
      "low",
      "medium",
      "high",
      "xhigh",
      "max",
    ]
  ) {
    add(api, `effort-${reasoning}`, {
      options: { reasoning },
      model: { thinkingLevelMap: { max: "max", xhigh: "xhigh" } },
    });
  }
  for (const cacheRetention of ["short", "long", "none"]) {
    add(api, `cache-${cacheRetention}`, {
      options: { cacheRetention, sessionId: "fixture-long-id-".repeat(6) },
    });
  }
  add(api, "text-and-usage", {
    responses: [
      sse(
        { type: "response.created", response: { id: "draft" } },
        ...msg(),
        done({ usage: sampled, service_tier: "priority", end_turn: true }),
      ),
    ],
  });
  add(api, "reasoning-signature", {
    responses: [
      sse(
        item("added", 0, { type: "reasoning", id: "rs-7" }),
        {
          type: "response.reasoning_summary_text.delta",
          output_index: 0,
          delta: "analysis",
        },
        { type: "response.reasoning_summary_part.done", output_index: 0 },
        item("done", 0, { ...reasoning, encrypted_content: undefined }),
        done({ output: [reasoning] }),
      ),
    ],
  });
  add(api, "image", {
    context: { messages: [user([image, { type: "text", text: "what?" }])] },
  });
  add(api, "tools", {
    context: { tools: [tool], messages: [user("Search")] },
    options: { toolChoice: "required" },
  });
  add(api, "http-401", {
    responses: [{
      status: 401,
      body: JSON.stringify({
        error: { code: "unauthorized", message: "bad fixture key" },
      }),
    }],
  });
  add(api, "retry-then-success", {
    responses: [{
      status: 429,
      body: "rate limited",
      headers: { "retry-after-ms": "0" },
    }, ...success],
    options: { maxRetries: 1 },
  });
  add(api, "before-send", { abort: "before", responses: [] });
  add(api, "no-key", { options: { apiKey: "" }, responses: [] });
  add(api, "full", {
    full: true,
    options: {
      maxTokens: 2,
      temperature: 0,
      reasoningEffort: "high",
      reasoningSummary: "detailed",
      serviceTier: "flex",
      textVerbosity: "high",
    },
  });
}
for (
  const [status, reason] of [
    ["completed"],
    ["incomplete", "max_output_tokens"],
    ["incomplete", "content_filter"],
    ["incomplete"],
    ["queued"],
    ["in_progress"],
    ["cancelled"],
    ["failed"],
    ["unknown"],
    [undefined],
  ]
) {
  add(0, `stop-${status}-${reason}`, {
    responses: [
      sse(done({ status, ...(reason && { incomplete_details: { reason } }) })),
    ],
  });
}
const tcall = (n, args = "") => ({
  type: "function_call",
  name: "lookup",
  id: `fc_${n}`,
  call_id: `call_${n}`,
  arguments: args,
});
const arg = (n, delta) => ({
  type: "response.function_call_arguments.delta",
  output_index: n,
  delta,
});
add(0, "parallel-partial-arguments", {
  responses: [
    sse(
      item("added", 0, tcall(0)),
      item("added", 1, tcall(1)),
      arg(0, '{"term":"hel'),
      arg(1, '{"term":"two"}'),
      arg(0, 'lo"}'),
      item("done", 1, tcall(1, '{"term":"two"}')),
      item("done", 0, tcall(0, '{"term":"hello"}')),
      done(),
    ),
  ],
});
add(0, "unfinished-tool", {
  responses: [sse(item("added", 0, tcall(0)), arg(0, '{"term":'), done())],
});
for (
  const [name, provider, api] of [["native", "openai", ids[0]], [
    "foreign",
    "anthropic",
    "anthropic-messages",
  ]]
) {
  add(0, `replay-${name}`, {
    context: {
      messages: [
        user("go"),
        asst([{
          type: "thinking",
          thinking: "analysis",
          thinkingSignature: JSON.stringify(reasoning),
        }, {
          type: "text",
          text: "hello",
          textSignature: JSON.stringify({
            v: 1,
            id: "msg-7",
            phase: "commentary",
          }),
        }, {
          type: "toolCall",
          id: "call A|fc_7",
          name: "lookup",
          arguments: { term: "here" },
        }], { provider, api }),
        {
          role: "toolResult",
          toolCallId: "call A|fc_7",
          toolName: "lookup",
          content: [image],
          isError: false,
          timestamp: 14,
        },
        user("next"),
      ],
    },
  });
}
for (const format of ["openrouter", "openai", "none"]) {
  add(0, `affinity-${format}`, {
    model: { compat: { sessionAffinityFormat: format } },
    options: { sessionId: "session-a" },
  });
}
for (const mode of [true, false]) {
  add(0, `explicit-cache-${mode}`, {
    model: { compat: { supportsExplicitPromptCacheMode: mode } },
    options: { sessionId: "cache", cacheRetention: "long" },
  });
}
add(0, "http-400", { responses: [{ status: 400, body: "invalid input" }] });
add(0, "http-500", {
  responses: [{
    status: 500,
    body: JSON.stringify({ error: { message: "unavailable" } }),
  }],
});
add(2, "overload", {
  responses: [{
    status: 503,
    body: JSON.stringify({ error: { message: "overloaded" } }),
  }],
});
add(2, "usage-limit", {
  responses: [{
    status: 429,
    body: JSON.stringify({
      error: { code: "insufficient_quota", plan_type: "PRO" },
    }),
  }],
});
for (const api of [0, 2]) {
  add(api, "mid-stream-error", {
    responses: [
      sse(...msg(), { type: "error", code: "upstream", message: "overload" }),
    ],
  });
}
add(0, "response-failed", {
  responses: [
    sse({
      type: "response.failed",
      response: {
        status: "failed",
        error: { code: "server_error", message: "overload" },
      },
    }),
  ],
});
add(0, "malformed-sse", { responses: [sse("{invalid")] });
add(0, "no-terminal", { responses: [sse(...msg())] });
add(0, "abort-delta", {
  abort: "text_delta",
  responses: [{
    ...sse(...msg().slice(0, 2)),
    body: msg().slice(0, 2).map((r) => `data: ${JSON.stringify(r)}\n\n`).join(
      "",
    ),
    hold: true,
  }],
});
add(1, "deployment", {
  full: true,
  options: { azureDeploymentName: "demo", azureApiVersion: "preview" },
});
add(1, "deployment-env", {
  options: {
    env: {
      AZURE_OPENAI_DEPLOYMENT_NAME_MAP: "another=a,test=target",
      AZURE_OPENAI_API_VERSION: "2026",
    },
  },
});
add(2, "bad-account", { options: { apiKey: "fixture" }, responses: [] });
add(0, "headers", {
  model: { headers: { "x-model": "sample" } },
  options: {
    identity: { userAgent: "short" },
    headers: { "X-Model": "override", "x-extra": "value" },
  },
});
add(0, "identity-version-override", {
  options: { identity: { version: "fixture-version" } },
});
add(0, "hook-payload", {
  payloadOverride: { model: "override", stream: true, input: "different" },
});
const grammarTool = {
  ...tool,
  constrainedSampling: {
    type: "grammar",
    variants: { openai_regex: "^[a-z]+$" },
  },
};
const custom = (input) => ({
  type: "custom_tool_call",
  id: "ctc_9",
  call_id: "call9",
  name: "lookup",
  input,
});
add(0, "grammar-stream", {
  context: { tools: [grammarTool], messages: [user("go")] },
  model: { compat: { supportsOpenAIGrammarTools: true } },
  responses: [
    sse(
      item("added", 1, custom("st")),
      {
        type: "response.custom_tool_call_input.delta",
        output_index: 1,
        delta: "art",
      },
      {
        type: "response.custom_tool_call_input.done",
        output_index: 1,
        input: "started",
      },
      item("done", 1, custom("started")),
      done(),
    ),
  ],
});
for (const api of [0, 1, 2]) {
  const context = {
    tools: [{
      ...tool,
      constrainedSampling: { type: "json_schema", strict: "require" },
    }],
    messages: [user("strict")],
  };
  add(api, "strict-schema", {
    context,
    model: { compat: { supportsStrictMode: true } },
  });
  add(api, "unsupported-strict-schema", {
    context,
    model: { compat: { supportsStrictMode: false } },
    responses: [],
  });
}
const section = (added = [], removed = [], extra = {}) => ({
  role: "system",
  toolsAdded: added,
  toolsRemoved: removed.map((name) => ({ name })),
  content: "update",
  timestamp: 14,
  ...extra,
});
for (const mode of ["additions", "changes", "none"]) {
  add(0, `tool-declaration-${mode}`, {
    model: {
      compat: {
        supportsMidConvoSystemMessages: true,
        supportsAdditionalTools: mode === "changes",
        supportsToolSearch: mode === "additions",
      },
    },
    context: {
      tools: [tool],
      messages: [
        user("one"),
        section([], [tool.name]),
        user("two"),
        section([{ ...tool, name: "another" }], [], {
          sections: { instructions: "refer to manual" },
        }),
        user("next"),
      ],
    },
  });
}
for (const api of [0, 2]) {
  add(api, "configuration-update", {
    model: { compat: { supportsMidConvoEffort: true } },
    options: { reasoning: "low" },
    context: {
      messages: [
        user("hi"),
        asst([{ type: "text", text: "Hi" }], {
          provider: api === 2 ? "openai-codex" : "openai",
          api: ids[api],
          providerThinkingLevel: "high",
        }),
        user("next"),
      ],
    },
  });
  add(api, "eof-flush", {
    responses: [{ status: 200, body: `data: ${JSON.stringify(done())}` }],
  });
  add(api, "retry-limit", {
    options: { maxRetries: 1, maxRetryDelayMs: 100 },
    responses: [{
      status: 503,
      body: "overloaded",
      headers: { "retry-after-ms": "5000" },
    }],
  });
}
add(0, "auth-header", {
  options: { apiKey: "", headers: { authorization: "Bearer fixture-header" } },
});
add(0, "copilot-dynamic-headers", {
  model: { provider: "github-copilot" },
  context: { messages: [user([image]), asst([{ type: "text", text: "ok" }])] },
});
add(0, "openrouter-attribution", {
  model: { provider: "openrouter" },
  options: {
    identity: {
      attribution: {
        name: "pi",
        url: "https://pi.dev",
        categories: ["cli-agent"],
      },
    },
  },
});
add(0, "sampling-overrides", {
  model: {
    samplingParams: { top_p: .9, temperature: 0.1 },
    samplingParamsByThinkingLevel: { high: { top_p: .7 } },
  },
  options: { reasoning: "xhigh", samplingParams: { temperature: .4 } },
});
add(1, "azure-api-key-override", {
  options: { headers: { "api-key": "overridden", "x-trace-id": "trace" } },
});
add(2, "malformed-sse", { responses: [sse("{invalid")] });
add(2, "failed-event", {
  responses: [
    sse({
      type: "response.failed",
      response: {
        status: "failed",
        error: { code: "overloaded", message: "temporarily unavailable" },
      },
    }),
  ],
});
add(0, "image-downgrade", {
  context: { messages: [user([image, image])] },
  model: { input: ["text"] },
});
add(0, "tiered-priority-cost", {
  responses: [sse(done({ usage: sampled, service_tier: "priority" }))],
  model: {
    id: "gpt-5.5",
    cost: {
      input: 1.75,
      output: 4.5,
      cacheRead: .25,
      cacheWrite: 2,
      tiers: [{
        inputTokensAbove: 38,
        input: 8,
        output: 16,
        cacheRead: 2,
        cacheWrite: 4,
      }],
    },
  },
});
add(2, "default-tier-fallback", {
  full: true,
  options: { serviceTier: "flex" },
  responses: [sse(done({ usage: sampled, service_tier: "default" }))],
});
add(0, "refusal-deltas", {
  responses: [
    sse(
      item("added", 0, message()),
      { type: "response.refusal.delta", output_index: 0, delta: "No" },
      item("done", 0, message([{ type: "refusal", refusal: "No" }])),
      done(),
    ),
  ],
});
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
  const script = active.responses[active.requests.length];
  assert.ok(script, active.name);
  assert.equal(
    req.headers.host,
    server.address().address + ":" + server.address().port,
  );
  active.requests.push({
    method: req.method,
    path: req.url,
    headers: { ...req.headers, host: "127.0.0.1:<port>" },
    body: Buffer.concat(chunks).toString("base64"),
  });
  res.writeHead(script.status, {
    "content-type": script.status === 200 ? "text/event-stream" : "text/plain",
    ...script.headers,
  });
  res.flushHeaders();
  if (script.hold) res.write(script.body);
  else res.end(script.body);
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
try {
  const origin = `http://127.0.0.1:${server.address().port}`;
  for (const c of fixtures) {
    active = c;
    c.requests = [];
    c.events = [];
    c.statuses = [];
    c.chunks = [];
    c.controller = new AbortController();
    if (c.abort === "before") c.controller.abort();
    const o = {
      ...c.options,
      signal: c.controller.signal,
      fetch: (url, init) => {
        assert.equal(new URL(url).origin, origin);
        return fetch(url, init);
      },
      onResponse: (r) => {
        c.statuses.push(r.status);
      },
      onProviderStreamEvent: (e) => {
        c.chunks.push(structuredClone(e));
      },
      onPayload: () => c.payloadOverride,
    };
    const a = adapters[ids.indexOf(c.model.api)];
    try {
      c.final = await (c.full ? a.stream : a.streamSimple)(
        { ...c.model, baseUrl: origin + "/v1" },
        normalizeContext(c.context),
        o,
      ).result();
    } catch (e) {
      c.thrown = e.message;
    }
    delete c.controller;
    for (
      const m of [
        c.final,
        ...c.events.map((e) => e.partial ?? e.message ?? e.error),
      ]
    ) {
      if (m) {
        m.timestamp = 0;
        if (m.durationMs !== undefined) m.durationMs = 0;
      }
    }
    assert.equal(c.requests.length, c.responses.length, c.name);
  }
  await save(
    "platform.json",
    JSON.stringify({ platform: process.platform, arch: process.arch }) + "\n",
  );
  await save(
    "matrix.json",
    JSON.stringify(fixtures, null, 2) + "\n",
  );
  console.log(`${check ? "Checked" : "Recorded"} ${fixtures.length} Pi cases.`);
} finally {
  server.closeAllConnections();
  server.close();
}
