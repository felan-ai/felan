import { writeFile } from "node:fs/promises";
import { Agent } from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-agent-core/dist/agent.js";
import {
  agentLoop,
  agentLoopContinue,
} from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-agent-core/dist/agent-loop.js";
import { setDefaultStreamFn } from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-agent-core/dist/stream-fn.js";
import { EventStream } from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/utils/event-stream.js";
const prompt = { role: "user", content: "x", timestamp: 4 };
const response = {
  role: "assistant",
  content: [],
  api: "unknown",
  provider: "unknown",
  model: "unknown",
  usage: {
    input: 0,
    output: 0,
    cacheRead: 0,
    cacheWrite: 0,
    totalTokens: 0,
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
  },
  stopReason: "stop",
  timestamp: 5,
};
const terminal = { type: "done", reason: "stop", message: response };
setDefaultStreamFn(() => {
  const s = new EventStream((e) => e.type === "done", (e) => e.message);
  s.push(structuredClone(terminal));
  return s;
});
const a = new Agent();
const actions = [];
let hold, atEnd;
const gate = new Promise((r) => hold = r),
  arrived = new Promise((r) => atEnd = r);
const first = async (e, signal) => {
  if (e.type === "agent_end") {
    actions.push(["first", a.state.isStreaming, signal.aborted]);
    atEnd();
    await gate;
    actions.push(["release", a.state.isStreaming, signal.aborted]);
  }
};
a.subscribe(first);
a.subscribe(first);
a.subscribe((e) => {
  if (e.type === "agent_end") actions.push(["second", a.state.isStreaming]);
});
const run = a.prompt(prompt);
await arrived;
let idle = false;
const wait = a.waitForIdle().then(() => {
  idle = true;
});
for (
  const op of [() => a.prompt("next"), () => a.continue(), () => a.reset()]
) {
  try {
    await op();
  } catch (e) {
    actions.push(e.message);
  }
}
a.abort();
await Promise.resolve();
actions.push(["waiting", idle, a.state.isStreaming, a.signal.aborted]);
hold();
await run;
await wait;
actions.push(["idle", idle, a.state.isStreaming, !!a.signal]);
const config = { model: a.state.model, convertToLlm: (m) => m };
const low = [];
for (
  const [op, messages] of [["prompt", []], ["continue", [prompt]], [
    "continue",
    [],
  ], ["continue", [response]]]
) {
  const initial = structuredClone(messages);
  try {
    const stream = op === "prompt"
      ? agentLoop([prompt], { messages }, config)
      : agentLoopContinue({ messages }, config);
    const events = [];
    for await (const event of stream) events.push(structuredClone(event));
    low.push({ op, initial, messages, events, result: await stream.result() });
  } catch (e) {
    low.push({ op, initial, messages, error: e.message });
  }
}
await writeFile(
  new URL("lifecycle.json", import.meta.url),
  JSON.stringify({ terminal, prompt, actions, low }, null, 2) + "\n",
);
