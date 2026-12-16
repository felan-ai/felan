import assert from "node:assert/strict";
import { once } from "node:events";
import { access, readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:http";

const pi = new URL("../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/", import.meta.url);
const load = (path) => import(new URL(path, pi));
try {
  await access(new URL("api/pi-messages.js", pi));
} catch {
  console.error("Skipping regeneration: Pi 1.10.0 is not installed. Rust replay uses matrix.jsonl.");
  process.exit(0);
}
const [{ radiusProvider }, { normalizeContext }, { EventStream }, { resolveProviderAuth }, { PI_AI_VERSION }] = await Promise.all([
  "providers/radius.js", "utils/transcript.js", "utils/event-stream.js", "auth/resolve.js", "utils/version.js",
].map(load));
assert.equal(PI_AI_VERSION, "1.10.0");
assert.equal(process.version, "v22.23.4");

const base = {
  id: "fixture-chat", name: "Fixture chat", api: "pi-messages", provider: "radius",
  baseUrl: "http://127.0.0.1/v1///", reasoning: false, input: ["text", "image"],
  cost: { input: 5, output: 10, cacheRead: 1, cacheWrite: 2 }, contextWindow: 16, maxTokens: 7,
};
const text = (text, signature) => ({ type: "text", text, textSignature: signature });
const think = (thinking, signature) => ({ type: "thinking", thinking, thinkingSignature: signature });
const image = { type: "image", data: "AAE=", mimeType: "image/png" };
const call = (id, name = "lookup", args = {}) => ({ type: "toolCall", id, name, arguments: args });
const user = (content) => ({ role: "user", content, timestamp: 2 });
const tool = {
  name: "lookup", description: "Find a thing",
  parameters: { type: "object", properties: { query: { type: "string" } }, required: ["query"] },
  constrainedSampling: { type: "json_schema", strict: "require" },
};
const usage = {
  input: 14, output: 8, cacheRead: 7, cacheWrite: 3, reasoning: 6, imageOutput: 0, totalTokens: 32,
  cost: { input: 0.00007, output: 0.00008, cacheRead: 0.000007, cacheWrite: 0.000006, total: 0.42, totalFromProvider: true },
  cacheWrite1h: 2,
};
const rewrite = { policyId: "fixture-policy", policyVersion: 2, changed: true, tokenCountChange: -2, messageCountChange: -1, systemPromptChanged: false };
const start = { type: "start" };
const done = (reason = "stop", extra = {}) => ({ type: "done", reason, usage, ...extra });
const frame = (type, contentIndex, extra = {}) => ({ type, contentIndex, ...extra });
const sse = (...items) => items.map((item) => `data: ${JSON.stringify(item)}\n\n`).join("");
const ok = (...items) => [{ status: 200, body: sse(...items) }];
const success = ok(start, frame("text_start", 0), frame("text_delta", 0, { delta: "Hi 😀" }), frame("text_end", 0, { content: "Hi 😀" }), done());
const plain = { systemPrompt: "Reply briefly.\n\t", messages: [user("Hi 😀\u0001")] };
const cases = [];
function add(name, patch = {}) {
  cases.push({ ...patch, name, model: { ...base, ...patch.model }, context: patch.context ?? plain,
    options: { apiKey: "fixture-key", env: { PI_CACHE_RETENTION: "short" }, ...patch.options }, responses: patch.responses ?? success });
}

add("basic");
add("empty context", { context: { systemPrompt: "", messages: [], tools: [] } });
add("tools without a system prompt", { context: { messages: [], tools: [tool] } });
const systemPatch = "session system patch with tool changes";
if (process.argv.includes("--system-patch")) {
  add(systemPatch, { context: { messages: [
    { role: "system", content: "", sections: { cwd: "/work" }, timestamp: 1,
      toolsAdded: [tool], toolsRemoved: [{ name: "old_tool" }] },
    user("Continue"),
    { role: "assistant", content: [call("call_lookup")], api: base.api, provider: base.provider,
      model: base.id, usage, stopReason: "toolUse", timestamp: 3, durationMs: 42, thinkingLevel: "off" },
    { role: "toolResult", toolCallId: "call_lookup", toolName: "lookup", content: [text("found")],
      isError: false, durationMs: 2, timestamp: 4 },
  ] } });
}
add("root URL and debug", { model: { baseUrl: "http://127.0.0.1" }, options: { debug: true }, full: true });
add("debug replaces duplicate options", { model: { baseUrl: "http://127.0.0.1/a?x=3&debug=0&debug=2&y=4#ignored" }, options: { debug: true } });
add("query and fragment preserve concatenation", { model: { baseUrl: "http://127.0.0.1/a%2Fb?debug=0&x=hi%20there#first" }, options: { debug: true } });
add("invalid model URL", { model: { baseUrl: "not a URL" }, responses: [] });
add("image and foreign history remain unchanged", { model: { input: ["text"], compat: { supportsMidConvoSystemMessages: false, supportsStrictMode: false } }, context: {
  systemPrompt: "Initial", messages: [
    user([text("Look"), image]),
    { role: "assistant", content: [think("Foreign thought", "foreign-signature"), text("Answer", "signed"), call("foreign|tool:😀", "lookup", { query: "町", "4": 4, "2": 2 })],
      api: "openai-responses", provider: "openai", model: "other", usage, stopReason: "toolUse", timestamp: 3, responseId: "prior", providerThinkingLevel: "foreign", durationMs: 42 },
    { role: "system", content: [text("Late")], sections: { old: null, newer: "New" }, toolsAdded: [{ ...tool, name: "new" }], toolsRemoved: [{ name: "lookup" }], timestamp: 4 },
    { role: "toolResult", toolCallId: "foreign|tool:😀", toolName: "lookup", content: [text("found"), image], details: null, isError: false, timestamp: 5 },
    user("Continue"),
  ], tools: [tool],
} });
for (const toolChoice of ["auto", "none", "required", { type: "function", function: { name: "lookup" } }]) {
  add(`tool choice ${typeof toolChoice === "object" ? "function" : toolChoice}`, { context: { ...plain, tools: [tool] }, options: { toolChoice } });
}
for (const reasoning of ["off", "minimal", "low", "medium", "high", "xhigh", "max"]) {
  add(`reasoning ${reasoning} without normalization`, { options: { reasoning, maxTokens: 9000, temperature: 0, reasoningEffort: "ignored", thinkingBudgets: { high: 81 }, samplingParams: { topP: 0.8 }, metadata: { tag: "ignored" } } });
}
for (const cacheRetention of ["none", "short", "long", ""]) {
  add(`cache ${cacheRetention || "empty"}`, { options: { cacheRetention, env: { PI_CACHE_RETENTION: "long" }, sessionId: "σ-session" } });
}
add("cache env long", { options: { env: { PI_CACHE_RETENTION: "long" }, sessionId: "" } });
add("cache env short is ignored", { options: { env: { PI_CACHE_RETENTION: "short" }, maxTokens: 0 } });
add("debug full and payload override", { options: { debug: true }, full: true, payloadOverride: { model: "replacement", value: { "900": 1e-7, "1": 1e21, unicode: "町\u0000" } } });
add("payload hook replaces with null", { payloadOverride: null });
for (const hookError of ["payload", "response", "chunk"]) {
  add(`${hookError} hook failure`, { hookError, ...(hookError === "payload" ? { responses: [] } : {}) });
}
add("model headers ignored and request headers win", { model: { headers: { "x-model": "ignored", Authorization: "Bearer ignored" } }, options: {
  identity: { userAgent: { custom: "fixture/1" } }, headers: { "aUtHoRiZaTiOn": "Bearer override-fixture", "x-latin": "\t café \t", "X-Replace": "first", "x-replace": "last" },
} });
add("removed provider headers use fetch defaults", { options: { headers: { "user-agent": null, Authorization: null, Accept: null, "Content-Type": null } } });
add("header non-Latin-1", { options: { headers: { "x-fixture": "ok𝄞" } }, responses: [] });
add("invalid header name", { options: { headers: { "bad name": "value" } }, responses: [] });
add("invalid header value", { options: { headers: { "x-fixture": "invalid\nvalue" } }, responses: [] });
for (const provider of ["openrouter", "nvidia", "opencode", "opencode-go", "radius"]) {
  add(`identity for ${provider}`, { model: { provider }, options: { identity: { userAgent: "short", attribution: { name: "fixture", url: "https://attribution.invalid", categories: ["cli-agent", "synthetic"] } } } });
}
add("custom identity version", { options: { identity: { version: "fixture-version" } } });
for (const [label, auth] of Object.entries({
  explicit: { explicit: "explicit-fixture", stored: { type: "api_key", key: "stored-ignored" } },
  stored: { stored: { type: "api_key", key: "stored-fixture" }, ambient: "ambient-ignored" },
  ambient: { ambient: "ambient-fixture" },
  emptyStored: { stored: { type: "api_key", key: "" }, ambient: "stored-empty-env-fixture" },
  scoped: { env: { RADIUS_API_KEY: "scoped-fixture" }, ambient: "ambient-ignored" },
  oauth: { stored: { type: "oauth", access: "access-fixture", refresh: "refresh-unused", expires: 9e12 }, ambient: "ambient-ignored" },
})) add(`auth ${label}`, { auth });
add("missing key even with authorization header", { options: { apiKey: undefined, headers: { Authorization: "Bearer insufficient" } }, responses: [] });
add("empty key full stream", { options: { apiKey: "" }, responses: [], full: true });

add("text and signatures", { responses: ok(start, frame("text_start", 0), frame("text_delta", 0, { delta: "A" }), frame("text_delta", 0, { delta: "😀" }),
  frame("text_end", 0, { content: "A😀!", contentSignature: "signed" }), done("length", { responseId: "res-1", responseModel: "backing-model", providerThinkingLevel: "custom", rewrite })) });
add("thinking and redaction", { responses: ok(start, frame("thinking_start", 0), frame("thinking_delta", 0, { delta: "abc" }),
  frame("thinking_end", 0, { content: "full", contentSignature: "encrypted", redacted: true }), frame("text_start", 1), frame("text_end", 1, { content: "visible" }), done()) });
add("interleaved tools and authoritative arguments", { responses: ok(start,
  frame("toolcall_start", 0, { id: "call-a", toolName: "lookup" }), frame("toolcall_start", 1, { id: "call-b", toolName: "lookup" }),
  frame("toolcall_delta", 0, { delta: '{"query":"split' }), frame("toolcall_delta", 1, { delta: '{"nested":[3, {"ok": tr' }),
  frame("toolcall_delta", 0, { delta: ' 😀"}' }), frame("toolcall_delta", 1, { delta: 'ue}]}' }),
  frame("toolcall_end", 1, { toolCall: { ...call("call-b", "revised", { nested: [3, { ok: true }] }), thoughtSignature: "tool-signature", namespace: "server" } }),
  frame("toolcall_end", 0, { toolCall: { ...call("call-a"), argumentsError: "backend rejected arguments" } }), done("toolUse")) });
add("terminal error keeps partial output", { responses: ok(start, frame("text_start", 0), frame("text_delta", 0, { delta: "last partial" }),
  { type: "error", reason: "error", usage, responseId: "res-err", responseModel: "failed-model", providerThinkingLevel: "high", errorMessage: "synthetic provider failure", rewrite }, done()) });
add("terminal aborted keeps usage", { responses: ok({ type: "error", reason: "aborted", usage, responseId: "res-abort" }) });
add("terminal ignores malformed following frames", { responses: [{ status: 200, body: sse(done()) + "data: {bad}\n\n" }] });
add("BOM comments multiline and no final newline", { responses: [{ status: 200, body: `\ufeff: fluff\r\nevent: meta\r\rdata:  \r\ndata: [DONE]\r\rdata: false\r\rdata: {\r\ndata: "type":"start"}\r\rdata: ${JSON.stringify(done())}` }] });
add("known index can restart a block", { responses: ok(frame("text_start", 0), frame("text_delta", 0, { delta: "lost" }), frame("thinking_start", 0), frame("thinking_end", 0, { content: "new block" }), done()) });
for (const contentIndex of [-1, 0.25, 4_294_967_294, "__proto__", null]) {
  add(`start invalid index ${contentIndex}`, { responses: ok(start, frame("text_start", contentIndex), done()) });
}
add("delta without corresponding block", { responses: ok(start, frame("text_delta", 0, { delta: "lost" }), done()) });
add("unknown provider event is not representable", { responses: ok(start, { type: "future_event", data: "future" }, done()) });
add("malformed JSON after output", { responses: [{ status: 200, body: sse(start, frame("text_start", 0), frame("text_delta", 0, { delta: "discarded" })) + "data: {bad}\n\n" }] });
add("unterminated malformed JSON", { responses: [{ status: 200, body: 'data: {"type":' }] });
add("EOF without terminal discards partial", { responses: ok(start, frame("text_start", 0), frame("text_delta", 0, { delta: "discarded" })) });
add("socket interrupted after a parsed event", { responses: [{ status: 200, body: sse(start), interrupt: true }] });
for (const [label, raw] of [
  ["invalid literal", "not-json"], ["undefined", "undefined"], ["trailing array comma", "[1,]"],
  ["trailing object comma with UTF-16 position", '{"x":"😀",}'], ["unterminated string", '{"type":"broken'],
  ["bad JSON escape", '{"type":"a\\q"}'], ["unescaped control character", '{"type":"a\u0000q"}'],
  ["trailing content", "{} more"],
]) add(`malformed ${label}`, { responses: [{ status: 200, body: `data: ${raw}\n\n` }] });
add("truthy primitive is an invalid SSE event", { responses: ok(true) });
add("abort before network", { abort: "before", responses: [] });
add("abort after provider delta", { abort: "delta", responses: [{ ...success[0], body: sse(start, frame("text_start", 0), frame("text_delta", 0, { delta: "last" })), hold: true }] });
add("no response body", { responses: [{ status: 204, body: "" }] });
add("zero bytes with a stream body", { responses: [{ status: 200, body: "" }] });
add("http JSON error and code", { responses: [{ status: 401, reason: "Custom reason", body: '{"error":{"message":"Synthetic denial","code":"denied","request":"r-42"}}' }] });
add("http parsed error without message", { responses: [{ status: 400, body: '{"error":{"code":"oops","message":8}}' }] });
add("http plain body truncated only in diagnostics", { responses: [{ status: 500, body: "😀".repeat(4096) + "rest" }] });
add("same-origin 307 resends the original request", { redirect: true, responses: [
  { status: 307, body: "", headers: { location: "/rerouted" } }, ...success,
] });
add("rate limit is not retried", { options: { maxRetries: 4, maxRetryDelayMs: 2000, timeoutMs: 1 }, responses: [{ status: 429, body: " slow down ", headers: { "retry-after": "0", "x-should-retry": "true" } }] });
add("HTTP 503 is not retried", { options: { maxRetries: 3 }, responses: [{ status: 503, body: '{"error":[]}' }] });

const catalog = JSON.parse(await readFile(new URL("../../felan-catalog/data/catalog.json", import.meta.url), "utf8"));
const models = catalog.providers.flatMap((p) => p.models).filter((m) => m.api === "pi-messages");
assert.ok(models.length > 0);
for (const model of models) {
  for (const reasoning of [undefined, ...Object.keys(model.thinkingLevelMap ?? {})]) {
    add(`catalog ${model.provider}/${model.id} ${reasoning ?? "default"}`, {
      model: { ...model, baseUrl: "http://127.0.0.1" + new URL(model.baseUrl).pathname },
      options: { reasoning }, responses: ok(done()),
    });
  }
}

const transport = new Set(["connection", "accept-language", "sec-fetch-mode"]);
const server = createServer(async (req, res) => {
  const chunks = [];
  for await (const chunk of req) chunks.push(chunk);
  const fixture = active.responses[active.requests.length];
  assert.ok(fixture, `Unexpected request in ${active.name}`);
  const body = Buffer.concat(chunks).toString("utf8");
  assert.equal(req.headers.host, `127.0.0.1:${server.address().port}`);
  const headers = Object.fromEntries(Object.entries(req.headers).filter(([k]) => !transport.has(k)).sort());
  headers.host = "127.0.0.1:<port>";
  active.requests.push({ method: req.method, path: req.url, headers, body });
  peer = res;
  res.sendDate = false;
  const headersOut = {
    connection: "close", "content-type": fixture.status < 300 ? "text/event-stream" : "text/plain",
    "x-fixture": "response", ...fixture.headers,
  };
  if (fixture.hold) headersOut["transfer-encoding"] = "chunked";
  else headersOut["content-length"] = String(Buffer.byteLength(fixture.body) + (fixture.interrupt ? 3 : 0));
  if (fixture.headers?.location !== undefined) {
    assert.equal(new URL(fixture.headers.location, loopback).origin, loopback);
  }
  res.writeHead(fixture.status, fixture.reason ?? "Fixture", headersOut);
  if (fixture.hold || fixture.interrupt) res.write(fixture.body);
  else res.end(fixture.body);
});
let active;
let peer;
let outer;
const push = EventStream.prototype.push;
EventStream.prototype.push = function (event) {
  // The Radius wrapper forwards the same mutable events. Capture the inner push once.
  if (this !== outer) active.events.push(structuredClone(event));
  return push.call(this, event);
};
server.listen(0, "127.0.0.1");
await once(server, "listening");
const loopback = `http://127.0.0.1:${server.address().port}`;
const provider = radiusProvider({ gateway: loopback });
function normalize(message) {
  assert.ok(message.timestamp > 0);
  message.timestamp = 0;
  if (message.durationMs !== undefined) message.durationMs = 0;
  for (const diag of message.diagnostics ?? []) {
    assert.ok(diag.timestamp > 0);
    diag.timestamp = 0;
    if (diag.type === "pi_messages_response_failure") {
      assert.ok(diag.error.stack.startsWith("PiMessagesResponseError: "));
      delete diag.error.stack;
      assert.equal(new URL(diag.details.url).origin, loopback);
      diag.details.url = diag.details.url.replace(loopback, "http://127.0.0.1:<port>");
      assert.ok(diag.details.timestampMs > 0);
      diag.details.timestampMs = 0;
    }
  }
}
try {
  for (const c of cases) {
    active = c;
    peer = undefined;
    const control = new AbortController();
    if (c.abort === "before") control.abort();
    if (c.auth) {
      const { explicit, stored, env, ambient } = c.auth;
      const r = await resolveProviderAuth(provider, { read: async () => stored }, {
        env: async (name) => name === "RADIUS_API_KEY" ? ambient : undefined,
        fileExists: async () => false,
      }, { apiKey: explicit, env });
      assert.ok(r?.auth.apiKey, c.name);
      c.options.apiKey = r.auth.apiKey;
    }
    Object.assign(c, { requests: [], events: [], payloads: [], responsesSeen: [], chunks: [] });
    const received = (hook) => { if (c.hookError === hook) throw new Error(`fixture ${hook} error`); };
    const options = {
      ...c.options, signal: control.signal,
      fetch: (url, init) => {
        assert.equal(url.origin, loopback);
        return fetch(url, { ...init, redirect: c.redirect ? "follow" : "error" });
      },
      onPayload: (p) => { c.payloads.push(structuredClone(p)); received("payload"); return c.payloadOverride; },
      onResponse: (r) => { c.responsesSeen.push(r); received("response"); },
      onProviderStreamEvent: (e) => {
        c.chunks.push(structuredClone(e));
        received("chunk");
        if (c.abort === "delta" && e.type === "text_delta") control.abort();
        if (c.responses[0]?.interrupt) peer.destroy();
      },
    };
    const model = { ...c.model, baseUrl: c.model.baseUrl.replace("http://127.0.0.1", loopback) };
    outer = (c.full ? provider.stream : provider.streamSimple)(model, normalizeContext(c.context), options);
    c.final = await outer.result();
    assert.equal(c.requests.length, c.responses.length, `${c.name}: ${c.final.errorMessage}`);
    normalize(c.final);
    for (const e of c.events) normalize(e.partial ?? e.message ?? e.error);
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
