import { createServer } from "node:http";
import { once } from "node:events";
import { access, readFile, realpath, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import assert from "node:assert/strict";

const pi = new URL(
  "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/",
  import.meta.url,
);
try {
  await access(new URL("dist/api/openai-codex-responses.js", pi));
} catch {
  console.error(
    "Skipping WebSocket regeneration: Pi 1.10.0 is not installed. Rust replay uses websocket.json.",
  );
  process.exit(0);
}
const { PI_AI_VERSION } = await import(new URL("dist/utils/version.js", pi));
assert.equal(PI_AI_VERSION, "1.10.0");
assert.equal(process.versions.node, "22.23.4");
const worker = process.argv.includes("--worker");
let workerTransport;
if (worker) {
  const { SettingsManager } = await import(new URL(
    "../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/settings-manager.js",
    import.meta.url,
  ));
  workerTransport = SettingsManager.inMemory().getTransport();
}
const { WebSocketServer } = createRequire(
  await realpath(new URL("package.json", pi)),
)("ws");
const { streamSimple, closeOpenAICodexWebSocketSessions } = await import(
  new URL("dist/api/openai-codex-responses.js", pi)
);
const { EventStream } = await import(new URL("dist/utils/event-stream.js", pi));
const { normalizeContext } = await import(
  new URL("dist/utils/transcript.js", pi)
);
const model = {
  id: "codex-test",
  name: "Test",
  api: "openai-codex-responses",
  provider: "openai-codex",
  input: ["text"],
  reasoning: false,
  contextWindow: 128000,
  maxTokens: 16384,
  cost: { input: 1.75, output: 4.5, cacheRead: .25, cacheWrite: 2 },
  baseUrl: "http://127.0.0.1/v1",
};
const apiKey = "fixture." +
  Buffer.from(
    JSON.stringify({
      "https://api.openai.com/auth": { chatgpt_account_id: "fixture-account" },
    }),
  ).toString("base64") + ".fixture";
const user = (content) => ({ role: "user", content, timestamp: 12 });
const success = (
  n,
) => [{ type: "response.created", response: { id: `r-${n}` } }, {
  type: "response.output_item.done",
  output_index: 0,
  item: {
    type: "message",
    id: `msg-${n}`,
    phase: "final_answer",
    content: [{ type: "output_text", text: "Hi" }],
  },
}, {
  type: "response.done",
  response: { status: "completed", id: `r-${n}`, end_turn: true },
}];
const toolCall = {
  type: "function_call",
  id: "fc_1",
  call_id: "call_read",
  name: "read",
  arguments: '{"path":"manifest.json"}',
};
const toolReply = [
  { type: "response.created", response: { id: "r-1" } },
  { type: "response.output_item.added", output_index: 0, item: { ...toolCall, arguments: "" } },
  { type: "response.output_item.done", output_index: 0, item: toolCall },
  { type: "response.done", response: { status: "completed", id: "r-1", end_turn: false } },
];
let active;
const NativeWebSocket = globalThis.WebSocket;
globalThis.WebSocket = class extends NativeWebSocket {
  constructor(url, options) {
    assert.equal(new URL(url).hostname, "127.0.0.1");
    active.adapterHeaders.push(structuredClone(options.headers));
    super(url, options);
  }
};
const push = EventStream.prototype.push;
EventStream.prototype.push = function (event) {
  active.events.push(structuredClone(event));
  return push.call(this, event);
};
const ws = new WebSocketServer({ noServer: true });
const http = createServer((_req, res) => {
  res.writeHead(500);
  res.end("Unexpected SSE fallback");
});
http.on(
  "upgrade",
  (req, socket, head) =>
    ws.handleUpgrade(req, socket, head, (connection) => {
      const headers = { ...req.headers };
      assert.equal(headers.host, `127.0.0.1:${http.address().port}`);
      assert.equal(
        Buffer.from(headers["sec-websocket-key"], "base64").length,
        16,
      );
      headers.host = "127.0.0.1:<port>";
      headers["sec-websocket-key"] = "<nonce>";
      active.upgrades.push({ method: req.method, path: req.url, headers });
      connection.on("message", (buffer) => {
        const frame = buffer.toString();
        const responses = active.script[active.frames.length];
        assert.ok(responses, active.name);
        active.frames.push(frame);
        for (const data of responses) connection.send(JSON.stringify(data));
      });
    }),
);
http.listen(0, "127.0.0.1");
await once(http, "listening");
const rows = [];
try {
  for (const transport of worker ? [workerTransport] : ["websocket", "websocket-cached", "auto"]) {
    const sessionId = worker ? "case-worker" : `case-${transport}`;
    const context = { messages: [user("first")] };
    for (const n of worker ? [1, 2] : transport === "websocket-cached" ? [1, 2, 3, 4] : [1, 2, 3]) {
      const options = {
        apiKey,
        transport,
        sessionId,
        identity: { userAgent: "short" },
        ...(n === 4 ? { maxTokens: 704 } : {}),
      };
      const retry = !worker && transport === "auto" && n === 2
        ? "previous_response_not_found"
        : transport === "websocket" && n === 1
        ? "websocket_connection_limit_reached"
        : undefined;
      active = {
        name: `${worker ? "worker" : transport}-${n}`,
        model,
        options,
        context: structuredClone(context),
        script: [
          ...(retry
            ? [[{
              type: "error",
              code: retry,
              message: "retry on a new socket",
            }]]
            : []),
          worker && n === 1 ? toolReply : success(n),
        ],
        adapterHeaders: [],
        upgrades: [],
        frames: [],
        events: [],
      };
      const target = {
        ...model,
        baseUrl: `http://127.0.0.1:${http.address().port}/v1`,
      };
      active.final = await streamSimple(
        target,
        normalizeContext(context),
        options,
      ).result();
      assert.equal(active.final.stopReason, worker && n === 1 ? "toolUse" : "stop", active.final.errorMessage);
      assert.equal(active.script.length, active.frames.length);
      if (n === 4) {
        const request = JSON.parse(active.frames[0]);
        assert.equal(request.max_output_tokens, options.maxTokens);
        assert.equal(request.previous_response_id, rows.at(-1).final.responseId);
        assert.equal(request.input.length, 1);
        assert.equal(request.input[0].content[0].text, context.messages.at(-1).content);
      }
      if (worker && n === 2) {
        const request = JSON.parse(active.frames[0]);
        assert.equal(active.upgrades.length, 0);
        assert.equal(request.previous_response_id, rows.at(-1).final.responseId);
        assert.deepEqual(request.input.map(item => item.type), ["function_call_output"]);
      }
      context.messages.push(structuredClone(active.final), worker && n === 1
        ? { role: "toolResult", toolCallId: active.final.content[0].id,
            toolName: "read", content: [{ type: "text", text: "{}" }], isError: false, timestamp: 13 }
        : user(`next-${n}`));
      for (
        const m of [
          ...active.context.messages,
          active.final,
          ...active.events.map((e) => e.partial ?? e.message ?? e.error),
        ]
      ) {
        if (m?.role === "assistant") {
          m.timestamp = 0;
          if (m.durationMs !== undefined) m.durationMs = 0;
        }
      }
      rows.push(active);
    }
    closeOpenAICodexWebSocketSessions(sessionId);
  }
  const file = new URL(worker ? "websocket-worker.json" : "websocket.json", import.meta.url);
  const contents = JSON.stringify(rows, null, 2) + "\n";
  const check = process.argv.includes("--check");
  if (check) assert.equal(await readFile(file, "utf8"), contents);
  else await writeFile(file, contents, worker ? { flag: "wx" } : undefined);
  console.log(`${check ? "Checked" : "Recorded"} ${rows.length} Pi WebSocket turns.`);
} finally {
  closeOpenAICodexWebSocketSessions();
  for (const socket of ws.clients) socket.terminate();
  ws.close();
  http.closeAllConnections();
  http.close();
}
