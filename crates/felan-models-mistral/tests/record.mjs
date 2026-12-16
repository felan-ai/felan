import assert from "node:assert/strict";
import { once } from "node:events";
import { access, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";

const pi = new URL("../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/", import.meta.url);
const load = (path) => import(new URL(path, pi));
try {
  await access(new URL("api/mistral-conversations.js", pi));
} catch {
  console.log("Skipping regeneration: Pi 1.10.0 is not installed. Rust replay uses matrix.jsonl.");
  process.exit(0);
}
const [{ stream, streamSimple }, { normalizeContext }, { EventStream }, { PI_AI_VERSION },
  { resolveProviderAuth }, { mistralProvider }] = await Promise.all([
  "api/mistral-conversations.js", "utils/transcript.js", "utils/event-stream.js", "utils/version.js",
  "auth/resolve.js", "providers/mistral.js",
].map(load));
assert.equal(PI_AI_VERSION, "1.10.0");
assert.equal(process.version, "v22.23.4");

const base = {
  id: "fixture-chat", name: "Fixture chat", api: "mistral-conversations", provider: "mistral",
  baseUrl: "http://127.0.0.1/proxy///?not-forwarded=1#fragment", input: ["text", "image"],
  reasoning: false, maxTokens: 32768, contextWindow: 128000,
  cost: { input: 1.75, output: 4.5, cacheRead: 0.25, cacheWrite: 2 },
};
const user = (content) => ({ role: "user", timestamp: 2, content });
const system = (content, extra = {}) => ({ role: "system", timestamp: 5, content, ...extra });
const text = (text) => ({ type: "text", text });
const image = { type: "image", mimeType: "image/png", data: "AAE=" };
const think = (thinking) => ({ type: "thinking", thinking, thinkingSignature: "fixture" });
const chunk = (delta, finish_reason, extra = {}) => ({ id: "first", choices: [{ delta, finish_reason }], ...extra });
const tool = {
  name: "lookup", description: "Find a thing",
  parameters: { type: "object", properties: { query: { type: "string" }, limit: { type: "number" } }, required: ["query"] },
};
const call = (id, name = "lookup") => ({ type: "toolCall", id, name, arguments: { query: "町" } });
const assistant = (content, extra = {}) => ({
  role: "assistant", api: base.api, provider: base.provider, model: base.id, content,
  stopReason: "toolUse", timestamp: 4,
  usage: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } },
  ...extra,
});
const result = (toolCallId, content, isError = false) => ({ role: "toolResult", toolName: "lookup", toolCallId, content, isError, timestamp: 6 });
const tc = (index, id, name, args) => ({ index, id, function: { name, arguments: args } });
const sse = (...items) => items.map((item) => `data: ${JSON.stringify(item)}\n\n`).join("");
const success = { status: 200, body: sse(chunk({ content: "Hi 😀" }, "stop")) + "data: [DONE]\n\n" };
const plain = { systemPrompt: "Respond briefly.", messages: [user("Hi 😀\u0001")] };
const cases = [];
function add(name, patch = {}) {
  cases.push({ ...patch, name, model: { ...base, ...patch.model }, context: patch.context ?? plain,
    options: { apiKey: "fixture-key", ...patch.options }, responses: patch.responses ?? [success] });
}
const reply = (...items) => [{ status: 200, body: sse(...items) }];

add("basic");
add("root URL", { model: { baseUrl: "http://127.0.0.1" } });
add("empty context", { context: { messages: [] } });
add("small context limit", { model: { contextWindow: 4160 }, options: { maxTokens: 100 }, context: { messages: [user("😀".repeat(60))] } });
add("zero context window", { model: { contextWindow: 0 }, options: { maxTokens: 0 } });
add("positive window keeps requested zero", { options: { maxTokens: 0, temperature: 0 } });
add("prior usage bounds max tokens", { model: { contextWindow: 4500 }, context: { ...plain, messages: [user("q"), assistant([text("hey")], { usage: { ...assistant([]).usage, totalTokens: 350 } }), user("ok")] } });
add("same and foreign history with tools and images", { context: {
  systemPrompt: "main", tools: [tool], messages: [
    user([text("look"), image]),
    assistant([think("local thought"), text(" "), call("sameID001"), call("missing01")]),
    result("sameID001", [text("  first  "), image, text("last \n")], true),
    assistant([think("foreign thought"), text("foreign answer"), call("call|a b:c?defghiJK"), call("ABC-123def"), call("ABC_123def"), call("😀!!")], { provider: "openai", model: "other", api: "openai-responses" }),
    result("call|a b:c?defghiJK", [image]), result("ABC-123def", [], true),
    result("ABC_123def", [text(" second ")]), result("😀!!", [image], true),
    assistant([text("discard me")], { stopReason: "aborted" }), user("next"),
  ],
} });
add("text-only image downgrade", { model: { input: ["text"] }, context: { messages: [user([image, image]), user([text("a"), image, text("b")]), assistant([call("image0001")]), result("image0001", [image, image], true), user([])] } });
add("other model on same API loses thinking", { context: { messages: [assistant([think("drop"), call("needs-normalizing")], { model: "different" }), user("breaks tool flow")] } });
const mid = { systemPrompt: "initial", tools: [tool], messages: [
  system([text("first section")], { sections: { one: "one", two: "two" } }),
  user("first turn"), assistant([call("local0001"), call("local0002")]),
  system("hold", { sections: { one: null, two: "second" }, toolsRemoved: [{ name: tool.name }], toolsAdded: [{ ...tool, name: "new" }] }),
  result("local0001", []), user("second turn"),
] };
add("collapse system updates", { context: mid });
add("keep mid-conversation system updates", { model: { compat: { supportsMidConvoSystemMessages: true } }, context: mid });
const strict = (strict, parameters = tool.parameters) => ({ ...tool, parameters, constrainedSampling: { type: "json_schema", strict } });
for (const [name, supported, declaration, sends] of [
  ["strict off by default", undefined, strict("prefer"), true],
  ["required strict unavailable", false, strict("require"), false],
  ["preferred strict supported", true, strict("prefer"), true],
  ["required strict supported", true, strict("require"), true],
  ["strict preferred unsupported schema", true, strict("prefer", { oneOf: [{}] }), true],
  ["strict required unsupported schema", true, strict("require", { oneOf: [{}] }), false],
  ["strict required non-object root", true, strict("require", { type: "string" }), false],
  ["grammar stays non-strict", true, { ...tool, constrainedSampling: { type: "grammar", strict: "require" } }, true],
]) {
  add(name, { model: { compat: { supportsStrictMode: supported } }, context: { ...plain, tools: [declaration] }, responses: sends ? [success] : [] });
}
for (const toolChoice of ["auto", "none", "any", "required", { type: "function", function: { name: "lookup" } }]) {
  add(`tool choice ${typeof toolChoice === "object" ? "function" : toolChoice}`, { context: { ...plain, tools: [tool] }, options: { toolChoice } });
}
for (const cacheRetention of [undefined, "none", "short", "long"]) {
  add(`cache ${cacheRetention ?? "default"}`, { options: { cacheRetention, sessionId: "fixture-session" } });
}
add("cache without session", { options: { cacheRetention: "long", sessionId: "" } });
add("explicit headers and affinity override", { model: { headers: { "X-Affinity": "model", "x-model": "present", "x-delete": "remove" } }, options: {
  headers: { "x-affinity": "request", "X-Delete": null, "Authorization": "Bearer override-fixture" }, sessionId: "fixture-session",
} });
add("explicit affinity removal", { options: { headers: { "X-Affinity": null }, sessionId: "session" } });
add("model affinity retained", { model: { headers: { "X-Affinity": "model" } }, options: { sessionId: "session" } });
add("header values are trimmed Latin-1 bytes", { options: { headers: { "x-fixture-name": "\t café \t" } } });
add("header values cannot use characters outside Latin-1", { options: { headers: { "x-fixture-name": "one 😀" } }, responses: [] });
add("identity short", { options: { identity: { userAgent: "short" } } });
add("identity custom and attribution", { model: { provider: "openrouter" }, options: { identity: { userAgent: { custom: "Fixture/1" }, attribution: { name: "app", url: "https://example.invalid/", categories: ["one", "two"] } } } });
add("identity NVIDIA", { model: { provider: "nvidia" }, options: { identity: { version: "fixture", attribution: { name: "sample" } } } });
add("identity OpenCode", { model: { provider: "opencode-go" }, options: { identity: { userAgent: "short", attribution: { name: "sample" } }, sessionId: "routing" } });
add("reasoning without map uses prompt mode", { model: { reasoning: true }, options: { reasoning: "medium", samplingParams: { topP: .2 } } });
add("full options bypass cap", { full: true, model: { contextWindow: 10 }, options: { maxTokens: 65536, reasoning: "off", promptMode: "reasoning", reasoningEffort: "max" } });
add("full defaults omit max tokens", { full: true });
add("payload hook replaces and remaps", { payloadOverride: {
  model: "changed", stream: true, temperature: .125, topP: .9, maxTokens: 1, randomSeed: 42, safePrompt: false,
  messages: [{ role: "tool", toolCallId: "foo", content: [{ type: "document_url", documentUrl: "fixture", documentName: "example", fileId: "F", referenceIds: [1], inputAudio: "fixture" }] }],
  responseFormat: { type: "json_schema", jsonSchema: { name: "reply", schemaDefinition: { type: "object" } } },
  toolChoice: "any", presencePenalty: 1, frequencyPenalty: 0, parallelToolCalls: false,
  reasoningEffort: "low", promptMode: "reasoning", promptCacheKey: "fixture",
} });
add("bad payload replacement", { payloadOverride: {}, responses: [] });
add("payload callback error", { hookError: "payload", responses: [] });
add("response callback error", { hookError: "response" });
add("chunk callback error", { hookError: "chunk" });
add("missing simple credential", { options: { apiKey: undefined, env: { MISTRAL_API_KEY: "fixture-env" } }, responses: [] });
add("missing full credential", { full: true, options: { apiKey: "", headers: { authorization: "Bearer fixture-header-only" } }, responses: [] });
for (const [name, auth] of [
  ["explicit key wins", { explicit: "fixture-explicit", stored: "fixture-stored", ambient: "fixture-ambient" }],
  ["stored key wins", { stored: "fixture-stored", ambient: "fixture-ambient" }],
  ["request environment wins", { env: { MISTRAL_API_KEY: "fixture-request-env" }, ambient: "fixture-ambient" }],
  ["ambient key", { ambient: "fixture-ambient" }],
]) {
  add(`resolved credential: ${name}`, { auth });
}
add("thinking and text content switching", { responses: reply(
  chunk({ content: "" }, null, { id: "" }),
  chunk({ content: [{ type: "thinking", thinking: [{ text: "think " }, {}, { text: "😀" }] }, "", { type: "text" }, { type: "image_url", image_url: "fixture" }] }),
  chunk({ content: [{ type: "thinking", thinking: [{ text: " more" }] }, " answer", { type: "text", text: "." }] }, "stop", { id: "different" }),
) });
add("interleaved and missing tool IDs", { responses: reply(
  chunk({ content: "Calling", tool_calls: [tc(0, "first0001", "lookup", '{"query":"a'), tc(1, "null", "other", { n: 1 })] }),
  chunk({ tool_calls: [tc(0, undefined, "ignore-later", '😀"}'), tc(undefined, undefined, "no-index", ""), tc(undefined, "explicit1", "standalone", '{"broken":')] }, "tool_calls"),
) });
add("malformed and repaired tool arguments", { responses: reply(chunk({ tool_calls: [
  tc(0, "repair001", "lookup", '{"q":"one\\q\nline"}'), tc(1, "array0001", "lookup", "[1,2]"),
  tc(2, "badjson01", "lookup", '{"q":,}'), tc(3, "nullargs1", "lookup", null),
] }, "tool_calls")) });
for (const reason of ["stop", "length", "model_length", "tool_calls", "content_filter", "error", null]) {
  add(`finish ${reason}`, { responses: reply(chunk({ content: "partial" }, reason)) });
}
for (const [label, raw] of [
  ["plural snake", { prompt_tokens_details: { cached_tokens: 4 } }],
  ["plural camel", { promptTokensDetails: { cachedTokens: 5 }, prompt_tokens_details: { cached_tokens: 2 } }],
  ["singular snake", { prompt_token_details: { cached_tokens: 6 } }],
  ["singular camel", { promptTokenDetails: { cachedTokens: 7 } }],
  ["flat snake clipped", { num_cached_tokens: 250 }],
  ["flat camel negative", { numCachedTokens: -2 }],
  ["invalid value suppresses fallback", { numCachedTokens: "5", num_cached_tokens: 6 }],
]) {
  add(`usage ${label}`, { responses: reply(chunk({ content: "cached" }), { id: "later", choices: [], usage: { prompt_tokens: 11, completion_tokens: 9, ...raw } }, chunk({}, "stop")) });
}
add("pricing tier and explicit totals", { model: { cost: { ...base.cost, imageOutput: 14, tiers: [{ inputTokensAbove: 10, input: 4, output: 8, cacheRead: .75, cacheWrite: 4 }] } }, responses: reply(chunk({}, "stop", { usage: { prompt_tokens: 20, completion_tokens: 10, num_cached_tokens: 4, total_tokens: 40 } })) });
add("BOM, CR, CRLF, comments, multiple data lines and EOF", { responses: [{ status: 200, body: '\ufeff: comment\r\nevent: unused\r\ndata: {"id":"chunks",\rdata: "choices":[{"delta":{"content":"😀"},"finish_reason":"stop"}]}\r\ndata:\r' }] });
add("DONE stops parsing later garbage", { responses: [{ status: 200, body: success.body + "data: not json\n\n" }] });
add("DONE without a finish", { responses: [{ status: 200, body: "data: [DONE]\n\n" }] });
add("malformed SSE token", { responses: [{ status: 200, body: "data: not json\n\n" }] });
add("malformed SSE truncated JSON", { responses: [{ status: 200, body: 'data: {"choices":[\n\n' }] });
add("malformed SSE missing choices", { responses: reply({ error: "bad" }) });
add("malformed SSE missing delta", { responses: reply({ choices: [{}] }) });
add("malformed SSE non-iterable content", { responses: reply(chunk({ content: {} })) });
add("malformed SSE after start does not end open blocks", { responses: [{ status: 200, body: sse(chunk({ content: "before" })) + "data: nope\n\n" }] });
add("empty HTTP body", { responses: [{ status: 204, body: "" }] });
add("HTTP 400 with body", { responses: [{ status: 400, body: '  {"error":"fixture"}\n' }] });
add("HTTP 401 with empty body and custom status text", { responses: [{ status: 401, reason: "Synthetic denial", body: "\n" }] });
add("HTTP 500 with truncated Unicode body", { responses: [{ status: 500, body: "😀".repeat(2200) }] });
add("HTTP 429 does not retry", { options: { maxRetries: 2, maxRetryDelayMs: 1 }, responses: [{ status: 429, headers: { "retry-after": "0", "x-should-retry": "true" }, body: "rate limited" }] });
add("HTTP 503 does not retry by default", { responses: [{ status: 503, body: "come back" }] });
add("header timeout", { options: { timeoutMs: 1000 }, responses: [{ wait: true }] });
add("abort before send", { abort: "before", responses: [] });
add("abort while streaming", { abort: "chunk", responses: [{ status: 200, hold: true, body: sse(chunk({ content: "partial" })) }] });
add("interrupted transport after a complete event", { responses: [{ status: 200, interrupt: true, body: sse(chunk({ content: "partial" })) }] });

const catalog = JSON.parse(await readFile(new URL("../../felan-catalog/data/catalog.json", import.meta.url), "utf8"));
const models = catalog.providers.flatMap((provider) => provider.models).filter(({ api }) => api === base.api);
assert.ok(models.length > 0);
const glm = models.find(({ id }) => id === "zai-glm-5-4");
assert.ok(glm?.input.includes("image"));
add("catalog zai-glm-5-4 image input", {
  model: { ...glm, baseUrl: base.baseUrl },
  context: { messages: [user([text("Describe the image."), image])] },
  responses: reply(chunk({ content: "An image." }, "stop", { usage: { prompt_tokens: 120, completion_tokens: 8 } })),
});
for (const model of models) {
  for (const reasoning of model.reasoning ? [undefined, "off", "minimal", "low", "medium", "high", "xhigh", "max"] : [undefined, "high"]) {
    add(`catalog ${model.id} ${reasoning ?? "default"}`, { model: { ...model, baseUrl: base.baseUrl }, options: { reasoning }, context: { ...plain, messages: [...plain.messages, user([image])], tools: [tool] } });
  }
}

const transportHeaders = new Set(["connection", "accept-language", "sec-fetch-mode"]);
const time = (message) => {
  assert.ok(message.timestamp > 0);
  message.timestamp = 0;
  if (message.durationMs !== undefined) message.durationMs = 0;
};
let active;
let control;
let peer;
const push = EventStream.prototype.push;
EventStream.prototype.push = function (event) {
  active.events.push(structuredClone(event));
  return push.call(this, event);
};
const server = createServer(async (req, res) => {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const fixture = active.responses[active.requests.length];
  assert.ok(fixture, `Unexpected request in ${active.name}`);
  const body = Buffer.concat(chunks);
  assert.equal(req.headers.host, `127.0.0.1:${server.address().port}`);
  assert.deepEqual(Buffer.from(body.toString("utf8")), body);
  const headers = Object.fromEntries(Object.entries(req.headers).filter(([k]) => !transportHeaders.has(k)));
  headers.host = "127.0.0.1:<port>";
  active.requests.push({ method: req.method, path: req.url, headers, body: body.toString("utf8") });
  peer = res;
  if (fixture.wait) return;
  res.sendDate = false;
  const headersOut = {
    connection: "close", "content-type": fixture.status < 300 ? "text/event-stream" : "text/plain",
    "x-fixture": "response", ...fixture.headers,
  };
  if (fixture.hold) headersOut["transfer-encoding"] = "chunked";
  else headersOut["content-length"] = Buffer.byteLength(fixture.body) + (fixture.interrupt ? 3 : 0);
  res.writeHead(fixture.status, fixture.reason ?? "Fixture", headersOut);
  if (fixture.hold || fixture.interrupt) res.write(fixture.body);
  else res.end(fixture.body);
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
try {
  for (const c of cases) {
    active = c;
    peer = undefined;
    control = new AbortController();
    if (c.abort === "before") control.abort();
    if (c.auth) {
      const { explicit, stored, env, ambient } = c.auth;
      const resolution = await resolveProviderAuth(mistralProvider(), {
        read: async () => stored ? { type: "api_key", key: stored } : undefined,
      }, {
        env: async (name) => name === "MISTRAL_API_KEY" ? ambient : undefined,
        fileExists: async () => false,
      }, { apiKey: explicit, env });
      assert.ok(resolution?.auth.apiKey, c.name);
      c.options.apiKey = resolution.auth.apiKey;
    }
    Object.assign(c, { requests: [], events: [], payloads: [], responsesSeen: [], chunks: [] });
    const received = (hook) => { if (c.hookError === hook) throw new Error(`fixture ${hook} error`); };
    const loopback = `http://127.0.0.1:${server.address().port}`;
    const options = {
      ...c.options, signal: control.signal,
      fetch: (url, init) => {
        assert.equal(url.origin, loopback);
        return fetch(url, { ...init, redirect: "error" });
      },
      onPayload: (p) => { c.payloads.push(structuredClone(p)); received("payload"); return c.payloadOverride; },
      onResponse: (r) => { c.responsesSeen.push(r); received("response"); },
      onProviderStreamEvent: (e) => {
        c.chunks.push(structuredClone(e));
        received("chunk");
        if (c.abort === "chunk") control.abort();
        if (c.responses[0]?.interrupt) peer.destroy();
      },
    };
    try {
      const model = { ...c.model, baseUrl: c.model.baseUrl.replace("http://127.0.0.1", loopback) };
      c.final = await (c.full ? stream : streamSimple)(model, normalizeContext(c.context), options).result();
    } catch (e) {
      c.thrown = e.message;
    }
    assert.equal(c.requests.length, c.responses.length, `${c.name}: ${c.final?.errorMessage ?? c.thrown}`);
    if (c.final) time(c.final);
    for (const e of c.events) time(e.partial ?? e.message ?? e.error);
    peer?.destroy();
  }
} finally {
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
}
const matrix = cases.map((c) => JSON.stringify(c)).join("\n") + "\n";
if (process.argv.includes("--stdout")) {
  process.stdout.write(matrix);
} else {
  await writeFile(new URL("matrix.jsonl", import.meta.url), matrix);
  await writeFile(new URL("platform.json", import.meta.url), JSON.stringify({ platform: process.platform, arch: process.arch }) + "\n");
  console.log(`Recorded ${cases.length} cases, ${cases.reduce((n, c) => n + c.requests.length, 0)} requests and ${cases.reduce((n, c) => n + c.events.length, 0)} events for ${models.length} catalog models.`);
}
