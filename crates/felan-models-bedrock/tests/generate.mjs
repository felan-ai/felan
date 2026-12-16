import assert from "node:assert/strict";
import crypto from "node:crypto";
import { once } from "node:events";
import { realpathSync } from "node:fs";
import { mkdtemp, mkdir, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createRequire, syncBuiltinESMExports } from "node:module";
import { join } from "node:path";

const pi = new URL("../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/", import.meta.url);
const root = await mkdtemp("/tmp/felan-bedrock-record-");
const port = 39597;
const epoch = 1735787045000;
const invocation = "6d951b63-4280-425e-8377-6a8e50172008";
const utc = globalThis.Date;
const randomUUID = crypto.randomUUID;
const webRandomUUID = globalThis.crypto.randomUUID;
for (const k of Object.keys(process.env)) {
  if (/^(AWS|BUN|PI_|.*PROXY|NODE_USE_ENV_PROXY|HTTP_PROXY|HTTPS_PROXY|NO_PROXY)/i.test(k)) delete process.env[k];
}
Object.assign(process.env, {
  HOME: root, USERPROFILE: root, TMPDIR: root, FELAN_AGENT_DIR: root,
  AWS_EC2_METADATA_DISABLED: "true", AWS_MAX_ATTEMPTS: "3",
  AWS_CONFIG_FILE: join(root, "config"), AWS_SHARED_CREDENTIALS_FILE: join(root, "credentials"),
});
crypto.randomUUID = () => invocation;
globalThis.crypto.randomUUID = () => invocation;
syncBuiltinESMExports();
globalThis.Date = class extends utc {
  constructor(...args) { super(...(args.length ? args : [epoch])); }
  static now() { return epoch; }
};

let server, restoreHandler;
try {
  const [{ stream, streamSimple }, { normalizeContext }, { EventStream }, { PI_AI_VERSION }] = await Promise.all(
    ["api/bedrock-converse-stream.js", "utils/transcript.js", "utils/event-stream.js", "utils/version.js"].map((p) => import(new URL(p, pi))),
  ).catch((error) => {
    if (error.code !== "ERR_MODULE_NOT_FOUND") throw error;
    console.log("Skipping regeneration: Pi 1.10.0 or a runtime dependency is missing.");
    return [];
  });
  if (stream) await record(stream, streamSimple, normalizeContext, EventStream, PI_AI_VERSION);
} finally {
  restoreHandler?.();
  if (server?.listening) {
    server.closeAllConnections();
    await new Promise((resolve) => server.close(resolve));
  }
  globalThis.Date = utc;
  crypto.randomUUID = randomUUID;
  globalThis.crypto.randomUUID = webRandomUUID;
  syncBuiltinESMExports();
  await rm(root, { force: true, recursive: true });
}

async function record(stream, streamSimple, normalizeContext, EventStream, PI_AI_VERSION) {
  assert.equal(PI_AI_VERSION, "1.10.0");
  assert.equal(process.version, "v22.23.4");
  const awsFiles = {
    config: "[default]\nregion=eu-west-1\n[profile fixture]\nregion=ap-south-1\naws_access_key_id=CONFIGKEY\naws_secret_access_key=config-secret\n[profile configonly]\nregion=ca-central-1\naws_access_key_id=CONFIGONLY\naws_secret_access_key=config-only-secret\n",
    credentials: "[default]\naws_access_key_id=DEFAULTKEY\naws_secret_access_key=default-secret\n[fixture]\naws_access_key_id=PROFILEKEY\naws_secret_access_key=profile-secret\naws_session_token=profile-session\n",
  };
  const requirePi = createRequire(realpathSync(new URL("api/bedrock-converse-stream.js", pi)));
  const { NodeHttpHandler } = requirePi("@smithy/node-http-handler");
  const handle = NodeHttpHandler.prototype.handle;
  // The SDK resolves and signs the original target. Only the socket address changes.
  NodeHttpHandler.prototype.handle = function (request, options) {
    assert.ok(request.hostname === "127.0.0.1" || /^bedrock-runtime(?:-fips)?\.[a-z0-9-]+\.(?:amazonaws\.com|api\.aws)$/.test(request.hostname));
    const loopback = Object.assign(Object.create(Object.getPrototypeOf(request)), request,
      { hostname: "127.0.0.1", protocol: "http:", port });
    return handle.call(this, loopback, options);
  };
  restoreHandler = () => { NodeHttpHandler.prototype.handle = handle; };

  await mkdir(join(root, ".aws"));
  for (const [file, text] of Object.entries(awsFiles)) {
    await writeFile(join(root, file), text);
    await writeFile(join(root, ".aws", file), text);
  }
  const auth = { AWS_ACCESS_KEY_ID: "FIXTUREKEY", AWS_SECRET_ACCESS_KEY: "fixture-secret", AWS_SESSION_TOKEN: "fixture-session" };
  const model = {
    id: "anthropic.claude-sonnet-4-6", name: "Claude Sonnet 4.6", api: "bedrock-converse-stream",
    provider: "amazon-bedrock", reasoning: true, input: ["text", "image"], contextWindow: 200000,
    maxTokens: 32768, cost: { input: 2, output: 4, cacheRead: 0.25, cacheWrite: 2.5 },
    compat: { supportsStrictMode: true },
  };
  const user = (content) => ({ role: "user", content, timestamp: 12 });
  const text = (value) => ({ type: "text", text: value });
  const image = (mimeType) => ({ type: "image", mimeType, data: "AQI\nD" });
  const thinking = { type: "thinking", thinking: "A thought", thinkingSignature: "signature" };
  const redacted = { type: "thinking", thinking: "[Reasoning redacted]", thinkingSignature: "AQID", redacted: true };
  const usage = { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } };
  const assistant = (content, patch = {}) => ({ role: "assistant", content, api: model.api,
    provider: model.provider, model: model.id, usage, stopReason: "stop", timestamp: 13, ...patch });
  const tool = { name: "lookup", description: "Find 資料", parameters: { type: "object",
    properties: { x: { type: "string" }, n: { type: "integer" } }, required: ["x"] },
    constrainedSampling: { type: "json_schema", strict: "prefer" } };
  const call = (id) => ({ type: "toolCall", id, name: tool.name, arguments: { "": "omit", x: "x", nested: [{ "": 1, keep: 3 }] } });
  const result = (toolCallId, content, isError = false) => ({ role: "toolResult", toolCallId, toolName: tool.name, content, isError, timestamp: 14 });
  const system = (content, patch = {}) => ({ role: "system", content, timestamp: 15, ...patch });
  const basic = { systemPrompt: "Answer briefly.", messages: [user("hi 😀\u0001")] };
  const id = "foreign|😀/" + "a".repeat(65);
  const history = { ...basic, tools: [tool], messages: [
    ...basic.messages, system("Update", { sections: { a: "remove", b: "replace" } }),
    assistant([thinking, call(id), call("orphan"), call("answered"), text("   "), text("foreign answer")], { provider: "openai" }),
    result(id, [text("  "), image("image/png"), image("image/gif")], true),
    result("answered", [image("image/webp"), text("result")]),
    assistant([text("ignored")], { stopReason: "aborted" }),
    assistant([thinking, redacted, { type: "thinking", thinking: "unsigned" }, text("answer")]),
    system("", { sections: { a: null, b: "new" }, toolsAdded: [{ ...tool, name: "extra" }] }),
    user([text("  "), image("image/jpg"), text("next")]),
  ] };
  const start = ["messageStart", { role: "assistant" }];
  const stop = (stopReason) => ["messageStop", { stopReason }];
  const delta = (contentBlockIndex, delta) => ["contentBlockDelta", { contentBlockIndex, delta }];
  const close = (contentBlockIndex) => ["contentBlockStop", { contentBlockIndex }];
  const ok = { frames: [start, delta(4, { text: "hi 😀" }), close(4), stop("end_turn")] };
  const fail = (status, error, message) => ({ status, headers: { "x-amzn-errortype": error }, body: JSON.stringify({ message }) });
  const cases = [];
  const add = (name, c = {}) => cases.push({ name, model: { ...model, ...c.model }, context: c.context ?? basic,
    options: { apiKey: "fixture-bearer", ...c.options, env: { AWS_BEDROCK_FORCE_HTTP1: "1", ...c.options?.env } },
    responses: c.responses ?? [ok], ...(c.full && { full: true }), ...(c.ambient && { ambient: c.ambient }),
    ...(c.abort && { abort: c.abort }), ...(c.replace && { replace: c.replace }), ...(c.catalog && { catalog: true }),
  });
  add("basic");
  const eu = "https://bedrock-runtime.eu-central-1.amazonaws.com";
  add("signed query endpoint", { model: { baseUrl: `http://127.0.0.1:${port}/proxy?z=last&x=two%20words&x=one` }, options: { apiKey: null, env: auth } });
  add("signed standard Europe endpoint", { model: { baseUrl: eu }, options: { apiKey: null, env: auth } });
  add("override standard region", { model: { baseUrl: eu }, options: { apiKey: null, env: { ...auth, AWS_DEFAULT_REGION: "us-west-2" } } });
  add("profile regional endpoint", { model: { baseUrl: eu }, options: { apiKey: null }, ambient: { AWS_PROFILE: "fixture" } });
  add("dualstack FIPS endpoint", { model: { baseUrl: eu }, options: { apiKey: null, env: { ...auth, AWS_REGION: "us-west-2" } },
    ambient: { AWS_USE_DUALSTACK_ENDPOINT: "true", AWS_USE_FIPS_ENDPOINT: "true" } });
  add("identity version override", { options: { identity: { userAgent: "detailed", version: "fixture-version" }, apiKey: null, env: auth } });
  add("short identity", { options: { identity: { userAgent: "short" }, apiKey: null, env: auth } });
  add("custom identity", { options: { identity: { userAgent: { custom: [["app/team name", "1.5+rev"], ["api/Foo Bar"], ["my client", "a/b#c"]] } }, apiKey: null, env: auth } });
  add("signed", { options: { apiKey: null, env: auth, headers: { "x-fixture": "alpha   beta", "Host": "ignored", Authorization: "ignored", "x-amz-date": "ignored", "x-remove": null } } });
  add("signed ARN path", { full: true, model: { id: "arn:aws-us-gov:bedrock:us-gov-west-1:123456789012:application-inference-profile/sample" },
    options: { apiKey: null, reasoning: "xhigh", region: "us-east-2", env: auth } });
  add("skip auth signs dummy", { options: { env: { AWS_BEDROCK_SKIP_AUTH: "1", ...auth } } });
  add("ambient bearer", { options: { apiKey: null }, ambient: { AWS_BEARER_TOKEN_BEDROCK: "from-ambient" } });
  add("bearer precedence", { full: true, options: { bearerToken: "explicit-bearer", env: { AWS_BEARER_TOKEN_BEDROCK: "ignored", ...auth } } });
  add("profile over keys", { full: true, options: { apiKey: null, profile: "fixture", env: auth } });
  add("scoped profile", { options: { apiKey: null, env: { ...auth, AWS_PROFILE: "fixture" } } });
  add("ambient profile region", { options: { apiKey: null }, ambient: { AWS_PROFILE: "fixture" } });
  add("ambient keys over ambient profile", { options: { apiKey: null }, ambient: { AWS_PROFILE: "fixture", ...auth } });
  add("config-only keys", { options: { apiKey: null, env: { AWS_PROFILE: "configonly" } } });
  add("default profile", { options: { apiKey: null } });
  add("home default profile files", { options: { apiKey: null } });
  add("missing credentials", { options: { apiKey: null }, ambient: { AWS_PROFILE: "missing" }, responses: [] });
  add("missing credentials with region", { options: { apiKey: null, env: { AWS_REGION: "us-east-1" } }, ambient: { AWS_PROFILE: "missing" }, responses: [] });
  add("history short cache", { context: history });
  add("history long cache", { context: history, options: { env: { PI_CACHE_RETENTION: "long" }, toolChoice: "any" } });
  add("history no cache no replay", { context: history, model: { compat: { supportsStrictMode: true, supportsReasoningReplay: false } }, options: { cacheRetention: "none", toolChoice: { type: "tool", name: "lookup" } } });
  add("non-vision history", { context: history, model: { input: ["text"] }, options: { toolChoice: "none" } });
  add("non-Claude error images", { context: history, model: { name: "Nova", id: "amazon.nova-lite-v1:0" }, full: true });
  add("forced cache", { model: { id: "custom", name: "Custom profile" }, options: { env: { AWS_BEDROCK_FORCE_CACHE: "1" }, cacheRetention: "long" } });
  add("empty context", { context: { messages: [] }, full: true, model: { id: "custom", name: "Custom profile" } });
  add("blank user", { context: { messages: [user(" \uFEFF\u00A0 "), user([text(" ")])] } });
  add("unknown image", { context: { messages: [user([image("image/tiff")])] }, responses: [] });
  add("bad base64 image", { context: { messages: [user([{ ...image("image/jpeg"), data: "!" }])] }, responses: [] });
  for (const reasoning of ["minimal", "low", "medium", "high", "xhigh", "max"]) {
    add(`budget ${reasoning}`, { model: { id: "anthropic.claude-sonnet-4-5", name: "Claude Sonnet 4.5", maxTokens: 14000 },
      options: { reasoning, maxTokens: 1200, thinkingBudgets: { high: 4096 }, temperature: 0.25 } });
    add(`adaptive ${reasoning}`, { model: { id: "anthropic.claude-opus-4-7", name: "Claude Opus 4.7", thinkingLevelMap: { max: "max" } }, options: { reasoning } });
  }
  add("tight context", { model: { contextWindow: 5000, id: "anthropic.claude-sonnet-4-5", name: "Claude Sonnet 4.5" }, options: { reasoning: "high" } });
  add("full controls", { full: true, model: { id: "anthropic.claude-3-7-sonnet", name: "Claude 3.7 Sonnet" },
    options: { reasoning: "high", thinkingDisplay: "omitted", interleavedThinking: false, maxTokens: 500, requestMetadata: { z: "one", a: "two" }, toolChoice: "auto" }, context: history });
  add("payload replacement", { full: true, replace: { messages: [{ role: "user", content: [{ text: "replacement" }] }], modelId: "replacement:0", inferenceConfig: { stopSequences: ["bye"], topP: .2, maxTokens: 8, unknown: "drop" }, serviceTier: { type: "priority" }, unknown: true } });
  add("required strict wrong root", { context: { ...basic, tools: [{ ...tool, parameters: { type: "string" }, constrainedSampling: { type: "json_schema", strict: "require" } }] }, responses: [] });
  add("required strict unsupported", { model: { compat: {} }, context: { ...basic, tools: [{ ...tool, constrainedSampling: { type: "json_schema", strict: "require" } }] }, responses: [] });
  add("prefer strict fallback", { context: history, options: { sessionId: "strict-fallback" }, responses: [fail(400, "ValidationException", "Too many strict tools (21)"), ok] });
  add("session stays downgraded", { context: history, options: { sessionId: "strict-fallback" } });
  add("thinking and parallel tools", { responses: [{ frames: [start, delta(9, { reasoningContent: { text: "plan", signature: "S" } }),
    delta(9, { reasoningContent: { signature: "IG" } }), close(9),
    ["contentBlockStart", { contentBlockIndex: 5, start: { toolUse: { toolUseId: "call_5", name: "lookup" } } }],
    ["contentBlockStart", { contentBlockIndex: 6, start: { toolUse: { toolUseId: "call_6", name: "extra" } } }],
    delta(5, { toolUse: { input: '{"x":"🍎' } }), delta(6, { toolUse: { input: "not-json" } }),
    delta(5, { toolUse: { input: '","n":3}' } }), close(6), close(5),
    stop("tool_use"), ["metadata", { usage: { inputTokens: 12, outputTokens: 5, cacheReadInputTokens: 3, cacheWriteInputTokens: 4, totalTokens: 24,
      cacheDetails: [{ ttl: "1h", inputTokens: 2 }, { ttl: "5m", inputTokens: 2 }] }, metrics: { latencyMs: 42 } }],
  ] }] });
  add("streamed images stay in provider hook", { responses: [{ frames: [start,
    ["contentBlockStart", { contentBlockIndex: 5, start: { image: { format: "png" } } }],
    delta(5, { image: { source: { bytes: "AQID" } } }), close(5), stop("end_turn")] }] });
  add("unfinished tool call", { responses: [{ frames: [start,
    ["contentBlockStart", { contentBlockIndex: 5, start: { toolUse: { toolUseId: "unfinished", name: "lookup" } } }],
    delta(5, { toolUse: { input: '{"x":"incompl' } }), stop("tool_use")] }] });
  add("redacted chunks and open block", { responses: [{ frames: [start,
    delta(3, { reasoningContent: { text: "lead", signature: "discarded" } }), delta(3, { reasoningContent: { redactedContent: "AQI=" } }),
    delta(3, { reasoningContent: { redactedContent: "AwQ=" } }), stop("end_turn")] }] });
  for (const reason of ["max_tokens", "model_context_window_exceeded", "stop_sequence", "content_filtered", "guardrail_intervened", "future_reason"]) {
    add(`stop ${reason}`, { responses: [{ frames: [start, delta(0, { text: "" }), close(0), stop(reason)] }] });
  }
  add("no stop", { responses: [{ frames: [start, delta(0, { text: "partial" })] }] });
  add("wrong role", { responses: [{ frames: [["messageStart", { role: "user" }]] }] });
  add("modeled stream error", { responses: [{ frames: [start, delta(0, { text: "partial" }), ["modelStreamErrorException", { message: "stream failed", originalStatusCode: 503 }, "exception", "ModelStreamErrorException"]] }] });
  add("unmodeled stream error", { responses: [{ frames: [start, ["BoomException", { message: "stream failed" }, "exception"]] }] });
  add("unknown event", { responses: [{ frames: [start, ["futureEvent", { val: 9 }], stop("end_turn")] }] });
  add("bad event JSON", { responses: [{ frames: [start, ["contentBlockDelta", "{bad", "event", undefined, "raw"]] }] });
  add("bad prelude CRC", { responses: [{ frames: [start, delta(0, { text: "bad" })], corrupt: "prelude" }] });
  add("bad CRC", { responses: [{ frames: [start, delta(0, { text: "bad" })], corrupt: "crc" }] });
  add("cut frame", { responses: [{ frames: [start, delta(0, { text: "cut" })], corrupt: "cut" }] });
  add("socket closes mid-stream", { responses: [{ frames: [start, delta(0, { text: "partial" })], disconnect: true }] });
  add("interrupted response", { responses: [{ frames: [start, delta(0, { text: "cut" })], interrupt: true }] });
  add("HTTP validation", { responses: [fail(400, "ValidationException", "data retention mode unavailable")] });
  add("HTTP forbidden with raw body", { responses: [{ status: 403, body: "gateway forbidden", headers: { "content-type": "text/plain" } }] });
  add("HTTP retry", { responses: [fail(429, "ThrottlingException", "slow down"), fail(503, "ServiceUnavailableException", "retry once more"), ok] });
  add("signed retry", { options: { apiKey: null, env: auth }, ambient: { AWS_MAX_ATTEMPTS: "2" }, responses: [fail(503, "ServiceUnavailableException", "retry"), ok] });
  add("HTTP retry exhausted", { responses: Array(3).fill(fail(500, "InternalServerException", "failed")) });
  add("abort before send", { abort: "before", responses: [] });
  add("abort after delta", { abort: "text_delta", responses: [{ frames: [start, delta(0, { text: "partial" })], hold: true }] });

  const catalog = JSON.parse(await readFile(new URL("../../felan-catalog/data/catalog.json", import.meta.url)));
  function* bedrock(value) {
    if (!value || typeof value !== "object") return;
    if (value.api === model.api && value.id) yield value;
    else for (const entry of Object.values(value)) yield* bedrock(entry);
  }
  const entries = [...bedrock(catalog)];
  for (const id of ["global.moonshotai.kimi-k3", "global.moonshotai.kimi-k3.1", "global.zai.glm-5.3", "openai.gpt-5.6-sol", "openai.gpt-oss-120b"]) {
    const entry = entries.find((model) => model.id === id);
    for (const level of [undefined, "minimal", "low", "medium", "high", "xhigh", "max"]) {
      add(`${id} thinking ${level ?? "off"}`, { model: { ...entry, compat: entry.compat ?? {} }, options: { reasoning: level },
        responses: [{ frames: [start, stop("end_turn")] }],
      });
    }
  }
  for (const entry of entries) {
    const level = typeof entry.thinkingLevelMap?.off === "string" ? undefined :
      entry.thinkingLevelMap?.max ? "max" : entry.thinkingLevelMap?.xhigh ? "xhigh" : "high";
    add(`catalog ${entry.id}`, { catalog: true, model: { ...entry, compat: entry.compat ?? {} }, options: { reasoning: level },
      context: { ...basic, tools: [tool], messages: [...basic.messages, assistant([thinking, redacted, text("answer")], { model: entry.id }), user([image("image/jpeg")])] },
      responses: [{ frames: [start, stop("end_turn")] }],
    });
  }

  function crc32(bytes) {
    let state = -1;
    for (const byte of bytes) {
      state ^= byte;
      for (let n = 0; n < 8; n++) state = (state >>> 1) ^ ((state & 1) ? 0xedb88320 : 0);
    }
    return (state ^ -1) >>> 0;
  }
  function frame([name, payload, kind = "event", code = name, raw]) {
    const headers = Buffer.concat(Object.entries({ ":message-type": kind, ":content-type": "application/json",
      [kind === "event" ? ":event-type" : ":exception-type"]: code }).map(([key, value]) => {
      const val = Buffer.from(value);
      return Buffer.concat([Buffer.from([key.length]), Buffer.from(key), Buffer.from([7, val.length >> 8, val.length & 255]), val]);
    }));
    const body = Buffer.from(raw ? payload : JSON.stringify(payload));
    const all = Buffer.alloc(16 + headers.length + body.length);
    all.writeUInt32BE(all.length); all.writeUInt32BE(headers.length, 4);
    all.writeUInt32BE(crc32(all.subarray(0, 8)), 8);
    headers.copy(all, 12); body.copy(all, 12 + headers.length);
    all.writeUInt32BE(crc32(all.subarray(0, -4)), all.length - 4);
    return all;
  }
  for (const c of cases) for (const script of c.responses) {
    if (!script.frames) continue;
    const frames = script.frames.map((parts) => frame(parts));
    if (script.corrupt === "prelude") frames.at(-1)[8] ^= 0xff;
    if (script.corrupt === "crc") frames.at(-1)[frames.at(-1).length - 1] ^= 0xff;
    if (script.corrupt === "cut") frames[frames.length - 1] = frames.at(-1).subarray(0, -5);
    script.bytes = frames.map((f) => f.toString("base64"));
    delete script.frames;
  }

  const wireValue = (value) => JSON.parse(JSON.stringify(value, (_, v) => v instanceof Uint8Array ? Buffer.from(v).toString("base64") : v));
  let active, controller;
  const push = EventStream.prototype.push;
  EventStream.prototype.push = function (e) {
    const copy = structuredClone(e);
    delete (copy.partial ?? copy.message ?? copy.error).durationMs;
    active.events.push(copy);
    if (active.abort === e.type) controller.abort();
    return push.call(this, e);
  };
  server = createServer(async (req, res) => {
    const chunks = [];
    for await (const chunk of req) chunks.push(chunk);
    const script = active.responses[active.requests.length];
    assert.ok(script, `Unexpected request in ${active.name}`);
    assert.equal(req.socket.localAddress, "127.0.0.1");
    active.requests.push({ method: req.method, path: req.url, headers: { ...req.headers }, body: Buffer.concat(chunks).toString("utf8") });
    res.sendDate = false;
    res.writeHead(script.status ?? 200, { "content-type": script.bytes ? "application/vnd.amazon.eventstream" : "application/json",
      "x-amzn-requestid": "fixture-request", "x-gateway": "loopback", ...script.headers });
    for (const [i, bytes] of (script.bytes ?? []).entries()) {
      const disconnect = script.disconnect && i === script.bytes.length - 1;
      res.write(Buffer.from(bytes, "base64"), disconnect ? () => setImmediate(() => res.destroy()) : undefined);
    }
    if (script.interrupt) res.write("\0\0\0\0", () => setImmediate(() => res.destroy()));
    else if (!script.hold && !script.disconnect) res.end(script.body);
  });
  server.listen(port, "127.0.0.1");
  await once(server, "listening");
  active = { events: [], requests: [], responses: [] };
  const customFetch = await stream({ ...model, baseUrl: `http://127.0.0.1:${port}/proxy` }, { messages: [] }, {
    apiKey: "fixture-key", fetch: () => assert.fail("Bedrock called the custom fetch"),
  }).result();
  assert.equal(customFetch.stopReason, "error");
  console.log(`Original custom fetch error: ${customFetch.errorMessage}`);
  assert.equal(active.requests.length, 0);
  for (const c of cases) {
    active = c;
    const ambient = c.ambient ?? {};
    Object.assign(process.env, ambient);
    if (c.name.startsWith("missing credentials")) process.env.AWS_SHARED_CREDENTIALS_FILE = join(root, "missing");
    if (c.name === "home default profile files") {
      delete process.env.AWS_CONFIG_FILE;
      delete process.env.AWS_SHARED_CREDENTIALS_FILE;
    }
    Object.assign(c, { requests: [], statuses: [], chunks: [], events: [], payloads: [] });
    controller = new AbortController();
    if (c.abort === "before") controller.abort();
    const opts = { ...c.options, signal: controller.signal,
      onPayload: (p) => { c.payloads.push(wireValue(p)); return c.replace; },
      onResponse: ({ status, headers }) => c.statuses.push({ status, headers }),
      onProviderStreamEvent: (e) => c.chunks.push(wireValue(e)),
    };
    c.final = await (c.full ? stream : streamSimple)({ ...c.model, baseUrl: c.model.baseUrl ?? `http://127.0.0.1:${port}/proxy` }, normalizeContext(c.context), opts).result();
    assert.equal(c.requests.length, c.responses.length, c.name + ": " + c.final.errorMessage);
    for (const r of c.requests) assert.equal(r.headers["amz-sdk-invocation-id"], invocation);
    delete c.final.durationMs;
    for (const k of Object.keys(ambient)) delete process.env[k];
    process.env.AWS_CONFIG_FILE = join(root, "config");
    process.env.AWS_SHARED_CREDENTIALS_FILE = join(root, "credentials");
  }
  const matrix = [{ port, epoch, invocation, awsFiles, platform: process.platform, arch: process.arch }, ...cases];
  await writeFile(new URL("matrix.jsonl", import.meta.url), matrix.map((c) => JSON.stringify(c)).join("\n") + "\n");
  console.log(`Recorded ${cases.length} cases, ${cases.filter((c) => c.catalog).length} catalog models, ${cases.reduce((n, c) => n + c.requests.length, 0)} requests and ${cases.reduce((n, c) => n + c.events.length, 0)} events.`);
}
