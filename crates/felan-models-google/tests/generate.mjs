import assert from "node:assert/strict";
import { generateKeyPairSync, verify } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, realpath, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { createRequire } from "node:module";
import { tmpdir } from "node:os";
import { join } from "node:path";

for (const name of Object.keys(process.env)) {
  if (/^(GOOGLE|GEMINI|GCLOUD|GCE|CLOUDSDK|GCP|PI_CACHE|.*PROXY)/i.test(name)) delete process.env[name];
}
const pi = new URL("../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/", import.meta.url);
const apis = ["google-generative-ai", "google-vertex"];
const modules = await Promise.all([
  ...apis.map((api) => `api/${api}.js`), "utils/transcript.js", "utils/event-stream.js", "utils/version.js",
].map((path) => import(new URL(path, pi)))).catch((error) => {
  if (error.code !== "ERR_MODULE_NOT_FOUND") throw error;
  console.error("Skipping regeneration: Pi 1.10.0 or a runtime dependency is missing.");
  process.exit(0);
});
const [gemini, vertex, { normalizeContext }, { EventStream }, { PI_AI_VERSION }] = modules;
assert.equal(process.version, "v22.23.4");
assert.equal(PI_AI_VERSION, "1.10.0");
const requirePi = createRequire(await realpath(new URL("api/google-vertex.js", pi)));
const requireSdk = createRequire(requirePi.resolve("@google/genai"));
const requireAuth = createRequire(requireSdk.resolve("google-auth-library"));
const { Gaxios } = requireAuth("gaxios");
const originalRequest = Gaxios.prototype.request;
const originalPush = EventStream.prototype.push;
let events;
EventStream.prototype.push = function (event) {
  events.push(JSON.parse(JSON.stringify(event)));
  return originalPush.call(this, event);
};

const catalog = JSON.parse(await readFile(new URL("../../felan-catalog/data/catalog.json", import.meta.url), "utf8"));
const cases = [];
const image = { type: "image", mimeType: "image/png", data: "AAE=" };
const text = (text, textSignature) => ({ type: "text", text, textSignature });
const thought = (thinking, thinkingSignature) => ({ type: "thinking", thinking, thinkingSignature });
const tool = {
  name: "lookup", description: "Find a term 😀",
  parameters: { type: "object", properties: {
    term: { type: "string", const: "tea" },
    const: { type: "number", const: 1 },
    samples: { type: "array", items: { anyOf: [{ type: "string", const: "x" }, { type: "boolean", const: true }] } },
    flags: { type: "object", properties: { flag: { type: "boolean" } } },
  }, required: ["term"] },
};
const strict = { ...tool, constrainedSampling: { type: "json_schema", strict: "prefer" } };
const old = { ...tool, name: "old" };
const user = (content) => ({ role: "user", timestamp: 5, content });
const call = (id, name = "lookup", thoughtSignature = "AAE=") => ({ type: "toolCall", id, name, arguments: { term: "tea" }, thoughtSignature });
const result = (toolCallId, content, isError = false, toolName = "lookup") => ({ role: "toolResult", toolCallId, content, isError, toolName, timestamp: 7 });
const usage = { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, totalTokens: 0, cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 } };
const assistant = (model, content, extra) => ({
  role: "assistant", timestamp: 6, api: model.api, provider: model.provider,
  model: model.id, stopReason: "stop", usage, content, ...extra,
});
const i = (part) => ({ inlineData: { mimeType: part.mimeType, data: part.data } });
const candidate = (parts, finishReason, extra) => ({ candidates: [{ content: { role: "model", parts }, finishReason }], ...extra });
const frame = (value) => `data: ${JSON.stringify(value)}\r\n\r\n`;
const wire = (...frames) => ({ status: 200, body: frames.map(frame).join("") });
const ok = wire(candidate([{ text: "Hi 😀" }], "STOP", { responseId: "first" }));
const complex = wire(
  candidate([{ thought: true, text: "th", thoughtSignature: "AAE=" }], undefined, { responseId: "first" }),
  candidate([{ thought: true, text: "ink" }, { text: "hello", thoughtSignature: "AAAA" }, { text: "!" }, i(image)], undefined, { responseId: "second" }),
  candidate([{ functionCall: { id: "fixed", name: "lookup", args: { "10": true, "2": false, term: "tea" } }, thoughtSignature: "AAE=" },
    { functionCall: { id: "fixed", name: "lookup" } }, { functionCall: { name: "other" } }], "STOP", {
    usageMetadata: { promptTokenCount: 40, cachedContentTokenCount: 8, candidatesTokenCount: 15, thoughtsTokenCount: 3, totalTokenCount: 58 },
  }),
);
const httpError = (status) => ({ status, body: JSON.stringify({ error: { code: status, message: "fixture failure", status: "UNAVAILABLE" } }) });
const plain = { systemPrompt: "Answer 😀\u0001", messages: [user("Hello")] };
function add(api, name, { model = {}, context = plain, options = {}, responses = [ok], ...extra } = {}) {
  const resolved = {
    id: "gemini-3-flash-fixture", name: "fixture", provider: api === apis[0] ? "google" : "google-vertex",
    api, baseUrl: api === apis[0] ? "http://127.0.0.1/proxy/v1beta" : "http://127.0.0.1/proxy",
    reasoning: true, input: ["text", "image"], contextWindow: 100000, maxTokens: 32768,
    cost: { input: 1.75, output: 4.5, cacheRead: .25, cacheWrite: 2 }, ...model,
  };
  cases.push({ name: `${resolved.provider}:${name}`, model: resolved,
    context: typeof context === "function" ? context(resolved) : context,
    options: { apiKey: "fixture-key", maxRetries: 0, ...options }, responses, ...extra });
}
const foreignId = `abc|:/😀${"z".repeat(70)}`;
const history = (model) => ({ systemPrompt: "Root", tools: [old, strict], messages: [
  user([text("Describe it"), image, image]),
  assistant(model, [thought("same", "AAE="), text("  ", "AAAA"), text("answer", "invalid"), call("good"), call("missing", "orphan")]),
  { role: "system", content: "Later", sections: { fresh: "Section" }, toolsRemoved: [{ name: "old" }], timestamp: 6 },
  result("good", [image]),
  assistant(model, [text("drop"), call("skip")], { stopReason: "error" }),
  assistant(model, [thought("do not leak", "AAE="), text("foreign answer", "AAE="), call(foreignId)], { provider: "openai", model: "other", api: "openai-responses" }),
  result(foreignId, [text("Bad"), image, text("Error")], true), user("Continue"),
] });
for (const api of apis) {
  add(api, "basic");
  add(api, "no-content", { context: { messages: [] } });
  add(api, "default-endpoint", { model: { baseUrl: "" } });
  add(api, "model-name-prefix", { model: { id: "models/test" } });
  add(api, "provider-name-prefix", { model: { id: "partner/model/ignored" } });
  add(api, "invalid-model-name", { model: { id: "model?value" } });
  add(api, "config-only", { full: true, context: { messages: [user("hi")] } });
  add(api, "foreign-thinking-with-same-model", { context: (model) => ({ messages: [
    user("First"), assistant(model, [thought("ignore me", "AAE="), text("visible", "AAE=")], { api: "openai-responses" }), user("Second"),
  ] }) });
  add(api, "signature-only", { responses: [wire(candidate([{ text: "", thoughtSignature: "AAE=" }], "STOP"))] });
  add(api, "url-safe-signature-replay", { context: (model) => ({ messages: [
    user("First"),
    assistant(model, [thought("thought", "AB-_"), text("Answer", "A-8="), call("lookup-1", "lookup", "____")]),
    result("lookup-1", [text("tea")]), user("Continue"),
  ] }) });
  add(api, "identity-version-override", { options: { identity: { version: "fixture-version" } } });
  add(api, "compound-stream", { responses: [complex] });
  add(api, "image-only-response", { responses: [wire(candidate([i(image)], "STOP"))] });
  add(api, "history", { context: history });
  add(api, "legacy-history", { context: history, model: { id: "gemini-2.5-flash" } });
  add(api, "text-only-history", { context: history, model: { input: ["text"] } });
  add(api, "strict-override-disabled", { context: history, model: { compat: { supportsStrictMode: false } } });
  add(api, "strict-override-enabled", { context: history, model: { id: "fixture", compat: { supportsStrictMode: true } } });
  add(api, "strict-unsupported-required", { context: { ...plain, tools: [{ ...strict, constrainedSampling: { type: "json_schema", strict: "require" } }] }, model: { id: "fixture" } });
  add(api, "strict-invalid-required", { context: { ...plain, tools: [{ ...strict, constrainedSampling: { type: "json_schema", strict: "require" }, parameters: { type: "object", allOf: [] } }] } });
  add(api, "strict-invalid-preferred", { context: { ...plain, tools: [{ ...strict, parameters: { type: "object", allOf: [] } }] } });
  for (const toolChoice of ["auto", "none", "any", { type: "function", name: "lookup" }]) {
    add(api, `tool-choice-${typeof toolChoice === "object" ? "object" : toolChoice}`, { context: { ...plain, tools: [strict] }, options: { toolChoice } });
  }
  for (const retention of ["none", "short", "long"]) {
    add(api, `cache-${retention}`, { options: { sessionId: "fixture", cacheRetention: retention, env: { PI_CACHE_RETENTION: retention }, samplingParams: { topP: .2, temperature: .8 }, temperature: .3 } });
  }
  add(api, "ordered-sections", { context: { tools: [old], messages: [
    { role: "system", content: [{ type: "text", text: "first" }, { type: "text", text: "second" }], sections: { "20": "twenty", "10": "ten", removed: "will go" }, timestamp: 1 },
    { role: "system", content: "later", sections: { "5": "five", removed: null }, toolsRemoved: [{ name: "old" }], timestamp: 2 }, user("Hi"),
  ] } });
  add(api, "context-cap-usage", { model: { contextWindow: 16384 }, context: (model) => ({ systemPrompt: "a", messages: [
    user("a"), assistant(model, [text("Answer")], { usage: { ...usage, totalTokens: 7100 } }), user([text("Text"), image]),
  ] }) });
  add(api, "context-cap", { model: { contextWindow: 1300 }, options: { maxTokens: 5000 } });
  add(api, "custom-budget", { model: { id: "gemini-2.5-pro" }, options: { reasoning: "high", thinkingBudgets: { high: 42 } } });
  add(api, "headers", { model: { headers: { "x-model": "model", "x-remove": "yes", "X-Goog-Api-Key": "model-key" } }, options: {
    headers: { "x-remove": null, "x-request": "yes", "x-goog-api-key": "overridden" }, identity: { product: { name: "test", version: "1" } },
  } });
  add(api, "full", { full: true, options: { thinking: { enabled: true, level: "THINKING_LEVEL_UNSPECIFIED" }, temperature: .5 } });
  add(api, "full-payload-override", { full: true, payloadConfig: { cachedContent: "cachedContents/fixture", topP: .5, topK: 5 } });
  for (const reason of ["MAX_TOKENS", "CONTINUATION", "MALFORMED_FUNCTION_CALL", "IMAGE_SAFETY", "SAFETY", "UNKNOWN_FUTURE_REASON"]) {
    add(api, `finish-${reason}`, { responses: [wire(candidate([{ text: "x" }], reason))] });
  }
  add(api, "prompt-block", { responses: [wire({ promptFeedback: { blockReason: "SAFETY", blockReasonMessage: "blocked", safetyRatings: [
    { category: "HARM_CATEGORY_HARASSMENT", probability: "HIGH" }, { category: "HARM_CATEGORY_HATE_SPEECH" }, {},
  ] } })] });
  add(api, "malformed-json", { responses: [{ status: 200, body: "data: {bad}\n\n" }] });
  add(api, "done-sentinel", { responses: [{ status: 200, body: "data: [DONE]\n\n" }] });
  add(api, "interrupted-event", { responses: [{ status: 200, body: frame(candidate([{ text: "partial" }])) + "data: {" }] });
  add(api, "interrupted-socket", { responses: [{ status: 200, body: frame(candidate([{ text: "partial" }])), interrupt: true }] });
  add(api, "clean-eof", { responses: [wire(candidate([{ text: "partial" }]))] });
  add(api, "comment", { responses: [{ status: 200, body: ": comment\n\n" + ok.body }] });
  add(api, "stream-error", { responses: [wire({ error: { code: 429, message: "stream failure", status: "RESOURCE_EXHAUSTED" } })] });
  add(api, "http-error", { responses: [httpError(401)] });
  add(api, "retry", { options: { maxRetries: 1 }, responses: [httpError(429), ok] });
  add(api, "retry-conflict", { options: { maxRetries: 1, maxRetryDelayMs: 1 }, responses: [{ ...httpError(409), headers: { "retry-after": "60", "x-should-retry": "false" } }, ok] });
  add(api, "not-retried", { options: { maxRetries: 1 }, responses: [{ ...httpError(400), headers: { "x-should-retry": "true" } }] });
  add(api, "plain-http-error", { responses: [{ status: 403, body: "fixture plain failure", headers: { "content-type": "text/plain" } }] });
  add(api, "no-body", { responses: [{ status: 204, body: "" }] });
  add(api, "finish-no-candidate", { responses: [wire({ usageMetadata: { promptTokenCount: 2, cachedContentTokenCount: 8 } })] });
  add(api, "abort-before-send", { abort: "before" });
  add(api, "abort-after-chunk", { abort: "chunk", responses: [wire(candidate([{ text: "partial" }]))] });
  add(api, "ephemeral-key", { options: { apiKey: "auth_tokens/fixture" } });
}
add(apis[0], "missing-key", { options: { apiKey: null, env: { GEMINI_API_KEY: "ignored-by-adapter" } } });
add(apis[0], "missing-key-full", { options: { apiKey: null }, full: true });
add(apis[1], "key-trimming", { options: { apiKey: "  fixture-key \t" }, model: { baseUrl: "http://127.0.0.1/proxy/v1beta1/" } });
add(apis[1], "missing-project", { options: { apiKey: "<vertex>" } });
add(apis[1], "missing-location", { options: { apiKey: "gcp-vertex-credentials", env: { GCLOUD_PROJECT: "fixture-project" } } });
const adc = { GOOGLE_CLOUD_PROJECT: "fixture-project", GOOGLE_CLOUD_LOCATION: "us-central1" };
add(apis[1], "adc-service-account", { credential: "service_account", options: { apiKey: null, env: adc } });
add(apis[1], "adc-user", { credential: "authorized_user", options: { apiKey: "gcp-vertex-credentials", env: adc } });
add(apis[1], "adc-project-location-full", { credential: "authorized_user", full: true, options: { apiKey: null, project: "fixture-project", location: "europe-west1" }, model: { baseUrl: "" } });
add(apis[1], "adc-project-location-simple-ignored", { options: { apiKey: null, project: "fixture-project", location: "europe-west1" } });
add(apis[1], "adc-user-cloudsdk", { credential: "cloudsdk", options: { apiKey: null, env: { GOOGLE_CLOUD_PROJECT: "fixture-project", GOOGLE_CLOUD_LOCATION: "us" } }, model: { baseUrl: "" }, full: true });
add(apis[1], "adc-user-lowercase", { credential: "lowercase", options: { apiKey: null, env: adc } });
add(apis[1], "adc-user-well-known", { credential: "well-known", options: { apiKey: "<adc>", env: { GCLOUD_PROJECT: "fixture-project", GOOGLE_CLOUD_LOCATION: "global" } }, model: { baseUrl: "https://{location}-aiplatform.googleapis.com" } });
for (const { models } of catalog.providers) for (const model of models) {
  if (!apis.includes(model.api)) continue;
  for (const reasoning of [undefined, "off", "minimal", "low", "medium", "high", "xhigh", "max"]) {
    add(model.api, `catalog-${model.id}-${reasoning ?? "default"}`, { model: { ...model, baseUrl: model.baseUrl }, context: { ...plain, tools: [strict] }, options: { reasoning, identity: { attribution: { name: "Fixture", url: "https://example.invalid" } } } });
  }
}

const directory = await mkdtemp(join(tmpdir(), "felan-p5-record-"));
process.env.HOME = directory;
process.env.APPDATA = directory;
process.env.FELAN_AGENT_DIR = join(directory, "agent");
const { privateKey, publicKey } = generateKeyPairSync("rsa", { modulusLength: 2048 });
const tokenUrl = "https://oauth2.googleapis.com/token";
const keys = {
  service_account: { type: "service_account", client_email: "fixture@example.invalid", private_key: privateKey.export({ type: "pkcs8", format: "pem" }), project_id: "fixture-project" },
  authorized_user: { type: "authorized_user", client_id: "fixture-client", client_secret: "fixture-secret", refresh_token: "fixture-refresh", quota_project_id: "fixture-quota" },
};
const allHeaders = ["authorization", "content-type", "user-agent", "x-goog-api-client", "x-goog-api-key", "x-goog-user-project", "x-vertex-ai-llm-request-type", "x-model", "x-request", "x-remove", "x-opencode-client", "x-billing-invoke-origin", "http-referer", "x-openrouter-title", "x-openrouter-categories"];
let current;
let requests;
let responses;
let chunks;
let tokenRequests;
let responseHooks;
let target;
let socketResponse;
let serverFailure;
const server = createServer(async (req, res) => {
  try {
    const parts = [];
    for await (const part of req) parts.push(part);
    const body = Buffer.concat(parts).toString();
    if (req.url === "/token") {
      assert.equal(req.method, "POST");
      const form = Object.fromEntries(new URLSearchParams(body));
      if (form.assertion) {
        const [header, claims, signature] = form.assertion.split(".");
        assert(verify("RSA-SHA256", Buffer.from(`${header}.${claims}`), publicKey, Buffer.from(signature, "base64url")));
        const claim = JSON.parse(Buffer.from(claims, "base64url"));
        const { iat, exp, ...rest } = claim;
        form.assertion = { header: JSON.parse(Buffer.from(header, "base64url")), claims: rest, ttl: exp - iat };
      }
      tokenRequests.push(form);
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ access_token: "fixture-access", token_type: "Bearer", expires_in: 3600 }));
      return;
    }
    assert.equal(req.url, new URL(target).pathname + new URL(target).search);
    requests.push({ method: req.method, url: target.replace(origin, "http://127.0.0.1"), headers: Object.fromEntries(allHeaders.filter((key) => key in req.headers).map((key) => [key, req.headers[key]])), body });
    const response = responses.shift();
    assert(response, `Unexpected request for ${current.name}`);
    res.writeHead(response.status, { "content-type": response.status === 200 ? "text/event-stream" : "application/json", ...(response.interrupt ? { "content-length": Buffer.byteLength(response.body) + 99 } : {}), ...response.headers });
    if (response.interrupt) {
      socketResponse = res;
      res.write(response.body);
    } else res.end(response.body);
  } catch (error) {
    serverFailure = error;
    res.destroy();
  }
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
const origin = `http://127.0.0.1:${server.address().port}`;
const fetchLocal = async (input, init) => {
  const url = new URL(input);
  if (url.origin !== origin && !(url.protocol === "https:" && /^(opencode\.ai|(generativelanguage|aiplatform|[a-z0-9-]+-aiplatform|aiplatform\.(eu|us)\.rep)\.googleapis\.com)$/.test(url.hostname))) {
    serverFailure = new Error(`Unexpected request target: ${url.origin}`);
    throw serverFailure;
  }
  target = url.href;
  return fetch(origin + url.pathname + url.search, { ...init, redirect: "error" });
};
Gaxios.prototype.request = function (options) {
  assert.equal(String(options.url), tokenUrl);
  return originalRequest.call(this, { ...options, url: origin + "/token" });
};
const generated = /_\d{13}_\d+$/;
function clean(value, ids = new Map()) {
  if (Array.isArray(value)) return value.map((v) => clean(v, ids));
  if (value === null || typeof value !== "object") return value;
  for (const key of Object.keys(value)) {
    if (key === "timestamp") value[key] = 0;
    else if (key === "durationMs") delete value[key];
    else if (key === "id" && typeof value[key] === "string" && generated.test(value[key])) {
      const id = value[key];
      if (!ids.has(id)) ids.set(id, id.replace(generated, `_generated_${ids.size + 1}`));
      value[key] = ids.get(id);
    } else value[key] = clean(value[key], ids);
  }
  return value;
}
try {
  const { mkdir } = await import("node:fs/promises");
  const wellKnown = process.platform === "win32" ? join(directory, "gcloud") : join(directory, ".config", "gcloud");
  const sdkConfig = join(directory, "cloud-sdk");
  for (const dir of [wellKnown, sdkConfig]) await mkdir(dir, { recursive: true });
  Date.now = () => 1800000000000;
  for (current of cases) {
    requests = []; events = []; chunks = []; tokenRequests = []; responseHooks = [];
    socketResponse = undefined;
    responses = [...current.responses];
    const model = { ...current.model, baseUrl: current.model.baseUrl.replace(/^http:\/\/127\.0\.0\.1(?=\/|$)/, origin) };
    const controller = new AbortController();
    if (current.abort === "before") controller.abort();
    const options = { ...current.options, env: { ...current.options.env }, signal: controller.signal, fetch: fetchLocal,
      onResponse: (event) => responseHooks.push(event),
      onProviderStreamEvent: (chunk) => {
        const value = JSON.parse(JSON.stringify(chunk));
        for (const header of ["date", "connection", "keep-alive", "transfer-encoding", "content-length"]) delete value.sdkHttpResponse.headers[header];
        chunks.push(value);
        if (current.abort === "chunk") controller.abort();
        socketResponse?.destroy();
      },
    };
    delete process.env.CLOUDSDK_CONFIG;
    delete process.env.google_application_credentials;
    if (current.credential) {
      const path = current.credential === "well-known" ? join(wellKnown, "application_default_credentials.json")
        : current.credential === "cloudsdk" ? join(sdkConfig, "application_default_credentials.json") : join(directory, "credentials.json");
      await writeFile(path, JSON.stringify({ ...keys[current.credential === "service_account" ? "service_account" : "authorized_user"], token_uri: origin + "/token" }), { mode: 0o600 });
      if (current.credential === "cloudsdk") process.env.CLOUDSDK_CONFIG = sdkConfig;
      else if (current.credential === "lowercase") process.env.google_application_credentials = path;
      else if (current.credential !== "well-known") options.env.GOOGLE_APPLICATION_CREDENTIALS = path;
    }
    if (current.payloadConfig) options.onPayload = (p) => ({ ...p, config: { ...p.config, ...current.payloadConfig } });
    let final, thrown;
    const adapter = current.model.api === apis[0] ? gemini : vertex;
    try {
      const stream = (current.full ? adapter.stream : adapter.streamSimple)(model, normalizeContext(current.context), options);
      for await (const _ of stream) { /* EventStream.push captures the partial before Pi mutates it. */ }
      final = JSON.parse(JSON.stringify(await stream.result()));
    } catch (error) {
      thrown = error.message;
    }
    if (serverFailure) throw serverFailure;
    const ids = new Map();
    if (current.name.includes(":catalog-")) assert.equal(requests.length, 1, current.name);
    current.expected = { requests, tokenRequests, responseHooks, chunks, events: clean(events, ids), final: clean(final, ids), thrown };
  }
  await writeFile(new URL("matrix.jsonl", import.meta.url), cases.map((entry) => JSON.stringify(entry)).join("\n") + "\n");
  const count = (key) => cases.reduce((n, c) => n + c.expected[key].length, 0);
  console.log(`${cases.length} cases, ${count("requests")} model requests, ${count("tokenRequests")} token requests, ${count("events")} assistant events`);
} finally {
  server.closeAllConnections();
  await new Promise((resolve) => server.close(resolve));
  await rm(directory, { recursive: true, force: true });
}
