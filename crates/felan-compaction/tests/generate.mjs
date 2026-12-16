import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import crypto from "node:crypto";
import { mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from "node:fs";
import { syncBuiltinESMExports } from "node:module";
import { dirname, join } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { offlineEnvironment } from "../../../migration/tools/offline-environment.mjs";

const script = fileURLToPath(import.meta.url);
const args = process.argv.slice(2);
const timestamp = 1_767_225_600_000;
const model = {
  id: "compaction-oracle",
  name: "Compaction oracle",
  api: "openai-completions",
  provider: "openai",
  baseUrl: "https://api.openai.com/v1",
  reasoning: true,
  input: ["text", "image"],
  cost: { input: 2, output: 4, cacheRead: 1, cacheWrite: 3 },
  contextWindow: 8192,
  maxTokens: 2048,
};
const retrySettings = { enabled: false, maxRetries: 0, baseDelayMs: 0, maxAgentDelayMs: 0 };
const ready = { text: "A recorded summary." };
const transient = { drop: true };
const retryMessages = [
  ["throttling-error", "Throttling error: Capacity temporarily depleted"],
  ["upstream-sse-stream-failed", "upstream_error: upstream SSE stream failed"],
  ["malformed-response", "Provider stopped with: MALFORMED_RESPONSE"],
  ["per-minute-rate-limit", "429 rate limit exceeded: too many requests per minute"],
];
const badRequest = { status: 400, message: "Invalid request for this fixture" };
const length = { text: "An unfinished summary", finish: "length" };
const toolReply = { tool: true };
const usage = (input = 0, output = 0, cacheRead = 0, cacheWrite = 0) => ({
  input, output, cacheRead, cacheWrite, totalTokens: input + output + cacheRead + cacheWrite,
  cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
});

function main() {
  const targets = args.filter((arg) => arg !== "--stdout");
  assert(targets.length <= 1 && targets.every((arg) => ["--decisions", "--settings"].includes(arg)) && new Set(args).size === args.length,
    "Usage: node generate.mjs [--decisions | --settings] [--stdout]");
  const file = targets[0]?.slice(2) ?? "matrix";
  const tmp = mkdtempSync("/tmp/felan-compaction-oracle-");
  try {
    for (const dir of ["home", "agent", "tmp"]) mkdirSync(join(tmp, dir));
    const child = spawnSync(process.execPath, [script, "--record", tmp, file], {
      cwd: tmp,
      env: {
        ...offlineEnvironment(tmp),
        HOME: join(tmp, "home"),
        FELAN_AGENT_DIR: join(tmp, "agent"),
        PI_CODING_AGENT_DIR: join(tmp, "agent"),
        TMPDIR: join(tmp, "tmp"),
        TZ: "UTC",
      },
      encoding: "utf8",
      timeout: 60_000,
      maxBuffer: 8 * 1024 * 1024,
      stdio: ["ignore", "pipe", "inherit"],
    });
    if (child.error) throw child.error;
    assert.equal(child.status, 0, "The isolated Pi recorder failed");
    if (args.includes("--stdout")) process.stdout.write(child.stdout);
    else writeFileSync(new URL(`./${file}.jsonl`, import.meta.url), child.stdout);
  } finally {
    rmSync(tmp, { recursive: true, force: true });
  }
}

async function loadPi() {
  const coding = realpathSync(new URL("../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent", import.meta.url));
  const installed = dirname(coding);
  const core = (name) => import(pathToFileURL(join(coding, "dist/core", name)));
  const piModule = (pkg, name) => import(pathToFileURL(join(installed, pkg, "dist", name)));
  const [session, manager, settings, compaction, openai, agent, loader, bus] = await Promise.all([
    core("agent-session.js"),
    core("session-manager.js"),
    core("settings-manager.js"),
    core("compaction/index.js"),
    piModule("pi-ai", "api/openai-completions.js"),
    piModule("pi-agent-core", "index.js"),
    core("extensions/loader.js"),
    core("event-bus.js"),
  ]);
  return { ...session, ...manager, ...settings, ...compaction, ...openai, ...agent, ...loader, ...bus };
}

function sse(reply) {
  const finishReason = reply.finish ?? (reply.tool ? "tool_calls" : "stop");
  const delta = reply.tool
    ? { tool_calls: [{ index: 0, id: "call_summary", type: "function", function: { name: "read", arguments: '{"path":"README.md"}' } }] }
    : { content: reply.text };
  const [input, output, cached = 0] = reply.tokens ?? [23, 7];
  const chunks = [
    { choices: [{ index: 0, delta: { role: "assistant", ...delta }, finish_reason: null }] },
    { choices: [{ index: 0, delta: {}, finish_reason: finishReason }] },
    { choices: [], usage: {
      prompt_tokens: input, completion_tokens: output, total_tokens: input + output,
      prompt_tokens_details: { cached_tokens: cached },
    } },
  ];
  return new Response(chunks.map((chunk) => `data: ${JSON.stringify(chunk)}\n\n`).join("") + "data: [DONE]\n\n", {
    headers: { "content-type": "text/event-stream" },
  });
}

function interceptFetch(requests, scriptReplies, abort) {
  return (url, init) => {
    assert.equal(String(url), `${model.baseUrl}/chat/completions`);
    assert.equal(init.method, "POST");
    const reply = scriptReplies[requests.length];
    requests.push(init.body);
    if (!reply) throw new Error("Unscripted summarization request");
    if (reply.abort) abort();
    if (reply.drop || reply.abort) {
      const bodyStream = new ReadableStream({ start(controller) { controller.error(new Error(reply.message ?? "terminated")); } });
      return new Response(bodyStream, { headers: { "content-type": "text/event-stream" } });
    }
    if (reply.status) {
      return Response.json({ error: { message: reply.message, type: "invalid_request_error" } }, { status: reply.status });
    }
    return sse(reply);
  };
}

const text = (value) => ({ type: "text", text: value });
const thinking = (value) => ({ type: "thinking", thinking: value });
const image = {
  type: "image", mimeType: "image/png",
  data: "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGMwTpsJAAICATNWh+JUAAAAAElFTkSuQmCC",
};
const tool = (id, name, args) => ({ type: "toolCall", id, name, arguments: args });
const user = (s, content) => s.appendMessage({ role: "user", content, timestamp });
const assistantMessage = (content, options = {}) => ({
  role: "assistant",
  content: typeof content === "string" ? [text(content)] : content,
  api: model.api,
  provider: model.provider,
  model: model.id,
  usage: usage(),
  stopReason: "stop",
  timestamp,
  ...options,
});
const assistant = (s, content, options) => s.appendMessage(assistantMessage(content, options));
const toolResult = (s, id, name, content, options = {}) => s.appendMessage({
  role: "toolResult", toolCallId: id, toolName: name,
  content: typeof content === "string" ? [text(content)] : content,
  isError: false, timestamp, ...options,
});
const turn = (s, prompt = "Inspect the build", reply = "The build passed") => {
  const promptId = user(s, prompt);
  const replyId = assistant(s, reply);
  return [promptId, replyId];
};
const recent = (s) => user(s, "Keep this recent question in context without asking the summarizer to repeat it.");
const twoTurns = (s) => { turn(s); recent(s); };
const prior = (s, firstKept, fromHook = false, summary = "Earlier progress") => s.appendCompaction(
  summary, firstKept, 100, { readFiles: ["src/old.rs", "docs/only-read.md"], modifiedFiles: ["src/revised.rs"] }, fromHook,
);
const split = (s) => {
  user(s, "Continue the migration and inspect the failing test before making fixes.");
  assistant(s, [thinking("Do not include this reasoning in the summary"), tool("call_1", "read", { path: "test/parity.rs" })], { stopReason: "toolUse" });
  toolResult(s, "call_1", "read", "failure detail\n".repeat(15));
  assistant(s, "The failure comes from stale context retained across turns.");
};
const branching = (s, writeOld) => {
  const [, targetId] = turn(s, "Initialize the worktree", "The worktree is ready");
  writeOld(s);
  return { targetId, summarize: true };
};

function cases() {
  const rows = [];
  const compact = (id, history, config = {}) => rows.push({ id, kind: "compact", history, ...config });
  const branch = (id, history, config = {}) => rows.push({ id, kind: "branch", history, ...config });

  compact("compact-empty", () => {});
  compact("compact-one-user", (s) => user(s, "Short question"));
  compact("compact-recent-budget-covers-history", twoTurns, { keepRecentTokens: 4096 });
  compact("compact-already-compacted", (s) => { const [id] = turn(s); prior(s, id); });
  compact("compact-initial", twoTurns);
  compact("compact-keep-tail-turn", (s) => { turn(s); turn(s, "Check tests", "Tests passed"); recent(s); }, { keepRecentTokens: 26 });
  compact("compact-exact-budget-boundary", (s) => { turn(s); user(s, "12345678"); }, { keepRecentTokens: 2 });
  compact("compact-one-past-budget-boundary", (s) => { turn(s); user(s, "12345678"); }, { keepRecentTokens: 3 });
  compact("compact-custom-instructions", twoTurns, { options: { customInstructions: "Preserve \"quoted\" paths, CRLF\r\nand <tags>." } });
  compact("compact-reasoning", twoTurns, { options: { thinkingLevel: "high" } });
  compact("compact-provider-usage-and-tail", (s) => {
    user(s, "Track actual usage");
    assistant(s, "Initial response", { usage: usage(99, 14, 12, 8) });
    recent(s);
  }, { scriptReplies: [{ text: "Usage from the provider", tokens: [41, 5, 11] }] });
  compact("compact-system-snapshot", (s) => {
    s.appendMessage({ role: "system", content: "Keep the runtime contract", timestamp });
    twoTurns(s);
  });
  compact("compact-update", (s) => {
    const [id] = turn(s, "Old prompt", "Old answer");
    prior(s, id);
    twoTurns(s);
  });
  compact("compact-update-hook-details", (s) => {
    const [id] = turn(s, "Old prompt", "Old answer");
    prior(s, id, true, "Summary from an extension");
    twoTurns(s);
  });
  compact("compact-split-prefix-only", split);
  compact("compact-split-history-and-prefix", (s) => { turn(s); split(s); }, {
    scriptReplies: [{ text: "Prior turns", tokens: [32, 8, 3] }, { text: "Turn prefix", tokens: [55, 11, 6] }],
  });
  compact("compact-split-with-previous-summary", (s) => {
    const [id] = turn(s, "Old prompt", "Old answer");
    prior(s, id);
    split(s);
  }, { options: { customInstructions: "Keep identifiers from the split turn." } });
  compact("compact-unicode-and-controls", (s) => {
    turn(s, "🧑🏽‍💻 e\u0301 漢字 \u2028\u2029\u0000\u000b \"\\\r\n", "Άλφα Grüße 👨‍👩‍👧‍👦 اَلْعَرَبِيَّةُ");
    recent(s);
  }, { scriptReplies: [{ text: "Résumé 🗒️\n\n行" }] });
  compact("compact-long-history", (s) => {
    turn(s, "Record the original behavior.\n".repeat(150), "The recorded behavior is unchanged.\n".repeat(150));
    recent(s);
  });
  compact("compact-tool-result-truncation", (s) => {
    user(s, "Read long output");
    assistant(s, [tool("call_r", "read", { offset: 2, path: "logs/long.log" })], { stopReason: "toolUse" });
    toolResult(s, "call_r", "read", "x".repeat(1999) + "😀" + "z".repeat(350));
    recent(s);
  });
  compact("compact-tool-file-operations", (s) => {
    user(s, "Work on several files");
    const actions = [
      ["read", "z.txt"], ["write", "z.txt"], ["read", "a.txt"], ["edit", "src/lib.rs"],
      ["read", "😀.md"], ["read", "\uE000.md"], ["bash", "ignored.txt"],
    ];
    assistant(s, actions.map(([name, path], i) => tool(`file_${i}`, name, { path, extra: { 10: "ten", 2: "two" } })), { stopReason: "toolUse" });
    actions.forEach(([name], i) => toolResult(s, `file_${i}`, name, "ok"));
    recent(s);
  });
  compact("compact-nested-tool-calls", (s) => {
    user(s, "Review the changes");
    assistant(s, [tool("outer", "codemode", { script: "read and edit" })], { stopReason: "toolUse" });
    toolResult(s, "outer", "codemode", "The script ran", { nestedCalls: { calls: [
      { name: "read", arguments: { path: "notes.md" } }, { name: "edit", arguments: { path: "src/lib.rs" } },
    ] } });
    recent(s);
  });
  compact("compact-user-and-tool-images", (s) => {
    user(s, [image, text("Explain the screenshot")]);
    assistant(s, [tool("preview", "read", { path: "screen.png" })], { stopReason: "toolUse" });
    toolResult(s, "preview", "read", [text("Screenshot caption"), image]);
    recent(s);
  });
  compact("compact-image-in-retained-tail", (s) => { twoTurns(s); user(s, [image]); }, { keepRecentTokens: 512 });
  compact("compact-custom-and-branch-summary", (s) => {
    const [targetId] = turn(s);
    s.branchWithSummary(targetId, "Abandoned investigation", { readFiles: ["branch.txt"], modifiedFiles: [] }, false);
    s.appendCustomMessageEntry("checkpoint", [text("Custom data"), image], false);
    recent(s);
  });
  compact("compact-metadata-at-cut", (s) => {
    turn(s);
    s.appendThinkingLevelChange("low");
    s.appendModelChange(model.provider, model.id);
    s.appendCustomEntry("checkpoint", { note: "not model context" });
    s.appendSessionInfo("Metadata test");
    recent(s);
  });
  compact("compact-replace-user-and-omit-assistant", (s) => {
    const [prompt, reply] = turn(s, "Omit original user content", "Omit original assistant content");
    s.appendContextEdit(prompt, { content: [text("Replacement user text")] });
    s.appendContextEdit(reply, null);
    recent(s);
  });
  compact("compact-edit-last-wins", (s) => {
    const [prompt, reply] = turn(s);
    s.appendContextEdit(prompt, null);
    s.appendContextEdit(prompt, { content: "Restored prompt" });
    s.appendContextEdit(reply, { content: "Corrected assistant response" });
    recent(s);
  });
  compact("compact-edit-tool-result", (s) => {
    user(s, "Run the check");
    assistant(s, [tool("check", "read", { path: "original.txt" })], { stopReason: "toolUse" });
    const id = toolResult(s, "check", "read", "Original tool output");
    s.appendContextEdit(id, { content: "Replacement tool output" });
    recent(s);
  });
  compact("compact-omit-recovery-suffix", (s) => {
    turn(s);
    recent(s);
    const id = assistant(s, "Unusable attempt", { stopReason: "error", errorMessage: "context window exceeded" });
    s.appendContextEdit(id, null);
  });
  compact("compact-retain-context-edit-suffix", (s) => {
    const [prompt] = turn(s);
    recent(s);
    const id = assistant(s, "Unusable attempt", { stopReason: "error", errorMessage: "context window exceeded" });
    s.appendContextEdit(id, null);
    s.appendContextEdit(prompt, { content: "Rewrite the earlier request" });
  });
  compact("compact-threshold", twoTurns, { options: { reason: "threshold" } });
  compact("compact-threshold-no-op", (s) => user(s, "One question"), { options: { reason: "threshold" } });
  compact("compact-overflow-retry-turn", twoTurns, { options: { reason: "overflow", willRetry: true } });
  compact("compact-overflow-failed", twoTurns, { options: { reason: "overflow", willRetry: true }, scriptReplies: [badRequest] });
  compact("compact-retry-then-success", twoTurns, { retries: 2, scriptReplies: [transient, ready] });
  compact("compact-retry-exhaustion", twoTurns, { retries: 2, scriptReplies: [transient, transient, transient] });
  compact("compact-transient-retry-disabled", twoTurns, { scriptReplies: [transient] });
  compact("compact-terminal-provider-error", twoTurns, { retries: 2, scriptReplies: [badRequest] });
  compact("compact-truncated-summary", twoTurns, { scriptReplies: [length] });
  compact("compact-tool-instead-of-summary", twoTurns, { scriptReplies: [toolReply] });
  compact("compact-turn-prefix-failure", (s) => { turn(s); split(s); }, { scriptReplies: [ready, length] });
  compact("compact-aborted", twoTurns, { options: { abortAt: 0 }, scriptReplies: [{ abort: true }] });

  branch("branch-same-leaf", (s) => ({ targetId: turn(s)[1], summarize: true }));
  branch("branch-missing-target", (s) => { turn(s); return { targetId: "missing", summarize: true }; });
  branch("branch-descendant-no-entries-to-summarize", (s) => {
    const [prompt, reply] = turn(s);
    s.branch(prompt);
    return { targetId: reply, summarize: true };
  });
  branch("branch-no-summary-with-label", (s) => ({ ...branching(s, twoTurns), summarize: false, label: "Without summary" }));
  branch("branch-to-sibling", (s) => {
    const [root] = turn(s, "Shared work", "Leave this branch");
    const old = s.getLeafId();
    s.branch(root);
    const targetId = assistant(s, "Sibling branch");
    s.branch(old);
    return { targetId, summarize: true };
  });
  branch("branch-to-user-editor", (s) => {
    const targetId = user(s, [text("Revise this prompt"), image]);
    assistant(s, "Previous attempt");
    twoTurns(s);
    return { targetId, summarize: true, label: "Revision" };
  });
  branch("branch-to-custom-editor", (s) => {
    turn(s);
    const targetId = s.appendCustomMessageEntry("checkpoint", [text("Return to this custom entry"), image], false);
    twoTurns(s);
    return { targetId, summarize: true };
  });
  branch("branch-current-leaf-user", (s) => {
    turn(s);
    return { targetId: user(s, "Rewrite this leaf prompt"), summarize: true };
  });
  branch("branch-current-leaf-custom", (s) => {
    turn(s);
    return { targetId: s.appendCustomMessageEntry("checkpoint", "Rewrite this leaf checkpoint", false), summarize: true };
  });
  branch("branch-current-leaf-root-user", (s) => ({ targetId: user(s, "Rewrite the only prompt"), summarize: true }));
  branch("branch-reset-to-root-without-summary", (s) => ({ targetId: turn(s)[0], summarize: false }));
  branch("branch-metadata-only", (s) => branching(s, (old) => old.appendCustomEntry("log", { value: 1 })));
  branch("branch-no-common-ancestor", (s) => {
    const old = turn(s, "Old root", "Old root answer")[1];
    s.resetLeaf();
    const targetId = turn(s, "Separate root", "Separate answer")[1];
    s.branch(old);
    return { targetId, summarize: true };
  });
  branch("branch-extra-instructions", (s) => ({ ...branching(s, twoTurns), customInstructions: "Keep Unicode: 🥝 and 雪" }));
  branch("branch-replace-instructions", (s) => ({ ...branching(s, twoTurns), customInstructions: "One line only. Use `src/lib.rs`.", replaceInstructions: true }));
  branch("branch-empty-replacement-instructions", (s) => ({ ...branching(s, twoTurns), customInstructions: "", replaceInstructions: true }));
  branch("branch-budget-crops-old-text", (s) => branching(s, (old) => {
    turn(old, "Older text ".repeat(140), "Not included in the prompt if too big");
    turn(old, "Recent question", "Recent answer");
  }), { branchBudget: 25 });
  branch("branch-budget-no-message-fits", (s) => branching(s, twoTurns), { branchBudget: 1 });
  branch("branch-budget-keeps-important-summary", (s) => branching(s, (old) => {
    const [id] = turn(old);
    prior(old, id, false, "Earlier summary ".repeat(16));
    user(old, "New short question");
  }), { branchBudget: 20 });
  branch("branch-unlimited-budget-with-images", (s) => branching(s, (old) => {
    user(old, [image]);
    assistant(old, "An image without a caption");
    user(old, [image, text("A second image with a caption")]);
  }), { branchBudget: 0 });
  branch("branch-summary-file-details", (s) => branching(s, (old) => {
    const [id] = turn(old);
    old.branchWithSummary(id, "Earlier branch", { readFiles: ["keep.md", "write.md"], modifiedFiles: ["old.md"] }, false);
    assistant(old, [tool("edited", "write", { path: "write.md" })], { stopReason: "toolUse" });
    toolResult(old, "edited", "write", "Branch summaries omit tool output.");
  }));
  branch("branch-ignore-hook-file-details", (s) => branching(s, (old) => {
    const [id] = turn(old);
    old.branchWithSummary(id, "Extension branch summary", { readFiles: ["ignored.md"], modifiedFiles: ["ignored-too.md"] }, true);
  }));
  branch("branch-context-edits", (s) => branching(s, (old) => {
    const [id, reply] = turn(old, "Raw branch prompt", "Raw branch response");
    old.appendContextEdit(id, { content: [text("Visible branch prompt"), image] });
    old.appendContextEdit(reply, null);
  }), { branchBudget: 2000 });
  branch("branch-context-edit-hides-all-messages", (s) => branching(s, (old) => {
    const [id, reply] = turn(old);
    old.appendContextEdit(id, null);
    old.appendContextEdit(reply, null);
  }));
  branch("branch-retry-then-success", (s) => branching(s, twoTurns), { retries: 2, scriptReplies: [transient, ready] });
  branch("branch-retry-exhaustion", (s) => branching(s, twoTurns), { retries: 1, scriptReplies: [transient, transient] });
  branch("branch-terminal-provider-error", (s) => branching(s, twoTurns), { retries: 1, scriptReplies: [badRequest] });
  branch("branch-truncated-summary", (s) => branching(s, twoTurns), { scriptReplies: [length] });
  branch("branch-tool-instead-of-summary", (s) => branching(s, twoTurns), { scriptReplies: [toolReply] });
  branch("branch-aborted", (s) => branching(s, twoTurns), { options: { abortAt: 0 }, scriptReplies: [{ abort: true }] });
  for (const [name, message] of retryMessages) {
    const config = { retries: 2, scriptReplies: [{ drop: true, message }, ready] };
    compact(`compact-retry-${name}`, twoTurns, config);
    branch(`branch-retry-${name}`, (s) => branching(s, twoTurns), config);
  }
  for (const [name, message] of [
    ["monthly-shared-allowance", "429 rate limit: you reached your monthly shared allowance"],
    ["daily-shared-limit", "429 rate limit: you reached today's shared limit"],
    ["ultra-allowance", "429 rate limit exceeded. Monthly Google AI Ultra allowance reached"],
    ["ultra-plan", "429 rate limit: model is not available on the Google AI Ultra plan"],
  ]) {
    const config = { retries: 2, scriptReplies: [{ drop: true, message }] };
    compact(`compact-no-retry-${name}`, twoTurns, config);
    branch(`branch-no-retry-${name}`, (s) => branching(s, twoTurns), config);
  }
  compact("compact-no-retry-embedded-throttling-error", twoTurns, {
    retries: 2, scriptReplies: [{ drop: true, message: `Proxy says ${retryMessages[0][1]}` }],
  });
  branch("branch-aborted-on-retry", (s) => branching(s, twoTurns), {
    retries: 2, options: { abortAt: 1 }, scriptReplies: [{ drop: true, message: retryMessages[2][1] }, { abort: true }],
  });

  return rows;
}

function decisionCases() {
  const rows = [];
  const add = (id, message, config = {}) => rows.push({ id, message, ...config });
  const success = (...tokens) => ({ usage: usage(...tokens) });
  const failed = (errorMessage) => ({ stopReason: "error", errorMessage });
  const aborted = { stopReason: "aborted", usage: usage(83, 4) };
  const overflow = failed("Your input exceeds the context window of this model");
  const silent = success(98, 1, 3);
  const lengthStop = (output, input = 10, cacheRead = 0) => ({ stopReason: "length", usage: usage(input, output, cacheRead) });
  const omit = (s, id) => s.appendContextEdit(id, null);
  const replace = (s, id) => s.appendContextEdit(id, { content: "Replacement assistant message" });
  const compactBefore = (s, promptId) => prior(s, promptId);

  add("disabled", overflow, { settings: { enabled: false } });
  add("aborted-skipped", aborted);
  add("aborted-included", aborted, { skipAborted: false });
  add("threshold-below", success(75, 4));
  add("threshold-equal", success(76, 4));
  add("threshold-above", success(77, 4));
  add("threshold-prefers-total-tokens", { usage: { ...usage(3, 5), totalTokens: 81 } });
  add("threshold-zero-total-falls-back-to-usage-components", { usage: { ...usage(40, 4, 17, 20), totalTokens: 0 } });
  add("threshold-model-override", success(76, 4), { modelReserveTokens: 25 });
  add("silent-input-overflow", success(101, 2));
  add("silent-cache-read-overflow", silent);
  add("silent-cache-write-is-not-input-overflow", success(98, 1, 0, 3));
  add("silent-input-exactly-context-window", success(98, 1, 2));
  add("silent-overflow-after-recovery", silent, { recoveryAttempted: true });
  add("silent-overflow-after-model-switch", { ...silent, model: "previous-model" });
  add("explicit-overflow", overflow);
  add("explicit-overflow-after-model-switch", { ...overflow, provider: "anthropic" });
  add("explicit-overflow-without-persisted-assistant", overflow, { persist: false });
  add("decoded-body-byte-limit-http-400", failed('400: {"message":"Upstream request failed: [invalid_request_error] decoded body exceeds 50331648 bytes"}'));
  add("decoded-body-byte-limit-other-count", failed("Decoded Body Exceeds 7 Bytes"));
  add("decoded-body-byte-limit-non-ascii-count", failed("decoded body exceeds ٧ bytes"));
  add("decoded-body-byte-limit-throttle-excluded", failed("Throttling error: decoded body exceeds 50331648 bytes"));
  add("rate-limit-matches-overflow-wording", failed("429 rate limit: too many tokens, please retry"));
  add("rate-limit-uses-trailing-context", failed("Too many requests: prompt is too long"), {
    before: (s) => assistant(s, "The prior response succeeded", { usage: usage(75, 4) }),
  });
  add("cerebras-bodyless-400", failed("400 status code (no body)"), { provider: "cerebras" });
  add("other-provider-bodyless-400", failed("400 status code (no body)"));
  add("cerebras-bodyless-413", failed("413 status code (no body)"), { provider: "cerebras" });
  add("proxy-413", failed('openrouter API error (413): {"message":"failed to parse request"}'));
  add("proxy-413-position-in-error-body", failed('502 proxy error: {"upstream":"413 Payload Too Large"}'));
  add("short-length-stop", lengthStop(23));
  add("cap-length-stop", lengthStop(24));
  add("cap-length-stop-still-over-threshold", lengthStop(24, 58));
  add("short-length-stop-after-model-switch", { ...lengthStop(4), model: "previous-model" });
  add("length-zero-output-filled-window", lengthStop(0, 97, 2));
  add("length-zero-output-below-filled-window-without-output-limit", lengthStop(0, 98), { maxTokens: 0 });
  add("length-zero-output-filled-window-without-output-limit", lengthStop(0, 99), { maxTokens: 0 });
  add("length-nonzero-output-at-cap-is-not-filled-window-overflow", lengthStop(24, 99));
  add("short-length-without-output-limit", lengthStop(4), { maxTokens: 0 });
  add("explicit-overflow-after-recovery", overflow, { recoveryAttempted: true });
  add("short-length-after-recovery", lengthStop(4), { recoveryAttempted: true });
  add("length-overflow-after-recovery", lengthStop(0, 100), { recoveryAttempted: true });
  add("stale-assistant-before-compaction", { ...overflow, timestamp: timestamp - 1 }, { before: compactBefore });
  add("assistant-timestamp-equals-compaction", { ...silent, timestamp }, { before: compactBefore });
  add("assistant-after-compaction", overflow, { before: compactBefore });
  add("threshold-stale-fallback-usage", failed("provider unavailable"), {
    before: (s, promptId) => {
      assistant(s, "Already compacted response", { usage: usage(85, 5) });
      prior(s, promptId);
    },
  });
  add("explicit-overflow-retained-by-later-compaction", overflow, {
    after: (s, _id, promptId) => prior(s, promptId),
  });
  add("explicit-overflow-compacted-out-even-with-newer-timestamp", overflow, {
    after: (s) => prior(s, user(s, "Keep only this later prompt")),
  });
  add("explicit-overflow-omitted", overflow, { after: omit });
  add("explicit-overflow-replaced", overflow, { after: replace });
  add("explicit-overflow-omission-reversed", overflow, { after: (s, id) => { omit(s, id); replace(s, id); } });
  add("explicit-overflow-replacement-omitted", overflow, { after: (s, id) => { replace(s, id); omit(s, id); } });
  add("short-length-stop-omitted", lengthStop(4), { after: omit });
  add("silent-overflow-invalidated-by-later-edit", silent, {
    after: (s, _id, promptId) => s.appendContextEdit(promptId, { content: "Shorter user prompt" }),
  });
  add("silent-overflow-after-earlier-edit", silent, {
    before: (s, promptId) => s.appendContextEdit(promptId, { content: "Edited user prompt" }),
  });
  add("threshold-uses-fresh-assistant-usage-after-earlier-edit", success(77, 4), {
    before: (s, promptId) => s.appendContextEdit(promptId, { content: "Edited user prompt" }),
  });
  add("edited-context-crosses-threshold-by-estimate", success(2, 1), {
    after: (s, _id, promptId) => s.appendContextEdit(promptId, { content: "🪶".repeat(200) }),
  });
  add("threshold-estimates-from-agent-messages", failed("provider unavailable"), {
    messages: (projected) => [...projected, { role: "user", content: "x".repeat(330), timestamp }],
  });
  add("threshold-with-edit-ignores-different-agent-messages", failed("provider unavailable"), {
    after: (s, _id, promptId) => s.appendContextEdit(promptId, { content: "Short edit" }),
    messages: (projected) => [...projected, { role: "user", content: "x".repeat(330), timestamp }],
  });
  return rows;
}

async function runDecision(pi, fixture) {
  const { id, skipAborted = true, recoveryAttempted = false } = fixture;
  const selectedModel = { ...model, provider: fixture.provider ?? model.provider, contextWindow: 100, maxTokens: fixture.maxTokens ?? 24 };
  const compaction = { enabled: true, reserveTokens: 20, keepRecentTokens: 12, ...fixture.settings };
  if (fixture.modelReserveTokens !== undefined) {
    compaction.modelOverrides = { [`${selectedModel.provider}/${selectedModel.id}`]: { reserveTokens: fixture.modelReserveTokens } };
  }
  const settingsManager = pi.SettingsManager.inMemory({ compaction });
  const sessionManager = pi.SessionManager.inMemory(process.cwd());
  const promptId = user(sessionManager, "Check compaction");
  fixture.before?.(sessionManager, promptId);
  const assistant = assistantMessage("Provider reply", { provider: selectedModel.provider, timestamp: timestamp + 1, ...fixture.message });
  if (fixture.persist !== false) {
    const entryId = sessionManager.appendMessage(assistant);
    fixture.after?.(sessionManager, entryId, promptId);
  }
  const entries = sessionManager.getBranch();
  const projected = sessionManager.buildSessionProjection().messages;
  const messages = fixture.messages?.(projected) ?? projected;
  const agent = new pi.Agent({
    initialState: { model: selectedModel, messages },
    streamFn: () => { throw new Error("A decision must not call the model"); },
  });
  const session = createSession(pi, sessionManager, settingsManager, agent, [], pi.createExtensionRuntime());
  session._overflowRecoveryAttempted = recoveryAttempted;

  const assistantEntryId = session._findPersistedMessageEntryId(assistant) ?? null;
  const messageModel = session._modelForMessage(assistant);
  const { maxTokens, contextWindow } = messageModel ?? selectedModel;
  const settings = settingsManager.getCompactionSettings(selectedModel);
  const agentMessages = agent.state.messages;
  const differentMessages = JSON.stringify(agentMessages) !== JSON.stringify(projected);
  const outcomes = [];
  session.subscribe((event) => {
    if (event.type === "compaction_end") outcomes.push({ kind: "recoveryFailed", event });
  });
  session._runAutoCompaction = async (reason, willRetry) => {
    outcomes.push({ kind: "compact", reason, willRetry });
    return willRetry;
  };
  await pi.AgentSession.prototype._checkCompaction.call(session, assistant, skipAborted);
  assert(outcomes.length <= 1, "A decision cannot compact and fail recovery");
  return {
    id, entries, assistant, assistantEntryId, sameModel: messageModel !== undefined,
    maxTokens, contextWindow, skipAborted, recoveryAttempted, settings,
    ...(differentMessages ? { messages: agentMessages } : {}),
    expected: outcomes[0] ?? { kind: "none" },
  };
}

function settingsCases() {
  const ref = { provider: "openai", id: "compaction-oracle" };
  const other = { provider: "cerebras", id: ref.id };
  const key = `${ref.provider}/${ref.id}`;
  const override = (entry, ordinary) => ({ ...ordinary, modelOverrides: { [key]: entry } });
  return [
    ["defaults", {}],
    ["null-compaction-settings", { compaction: null }],
    ["ordinary-values", { compaction: { enabled: false, reserveTokens: 321, keepRecentTokens: 987 } }],
    ["ordinary-zero", { compaction: { reserveTokens: 0, keepRecentTokens: 0 } }],
    ["largest-safe-reserve", { compaction: { reserveTokens: Number.MAX_SAFE_INTEGER } }],
    ["complete-model-override", { compaction: override({ reserveTokens: 80, keepRecentTokens: 90 }, { reserveTokens: 30, keepRecentTokens: 40 }) }],
    ["one-field-inherits-ordinary", { compaction: override({ reserveTokens: 80 }, { reserveTokens: 30, keepRecentTokens: 40 }) }],
    ["one-field-inherits-default", { compaction: override({ keepRecentTokens: 90 }) }],
    ["zero-model-override", { compaction: override({ keepRecentTokens: 0 }, { keepRecentTokens: 40 }) }],
    ["different-provider-same-model", { compaction: override({ reserveTokens: 80 }, { reserveTokens: 30 }) }, other],
    ["no-model", { compaction: override({ reserveTokens: 80 }, { reserveTokens: 30 }) }, null],
    ["invalid-unselected-override", { compaction: override(false, { reserveTokens: 30 }) }, other],
    ["ordinary-negative", { compaction: { reserveTokens: -1 } }],
    ["ordinary-fraction", { compaction: { keepRecentTokens: 0.5 } }],
    ["ordinary-unsafe-integer", { compaction: { reserveTokens: Number.MAX_SAFE_INTEGER + 1 } }],
    ["ordinary-string", { compaction: { keepRecentTokens: "12" } }],
    ["ordinary-null", { compaction: { keepRecentTokens: null } }],
    ["invalid-ordinary-even-with-valid-override", { compaction: override({ reserveTokens: 80 }, { reserveTokens: -1 }) }],
    ["array-model-override", { compaction: override([]) }],
    ["null-model-override", { compaction: override(null) }],
    ["negative-override-token-count", { compaction: override({ reserveTokens: -1 }) }],
    ["invalid-override-keep-recent", { compaction: override({ reserveTokens: 0, keepRecentTokens: "12" }) }],
  ].map(([id, settings, model = ref]) => ({ id, settings, model }));
}

function runSettings(pi, fixture) {
  let result = null;
  let error = null;
  const manager = pi.SettingsManager.inMemory(fixture.settings);
  try {
    result = manager.getCompactionSettings(fixture.model ?? undefined);
  } catch (failure) {
    error = { name: failure.name, message: failure.message };
  }
  return { ...fixture, result, error };
}

async function record() {
  const sandbox = args[1];
  assert(sandbox?.startsWith("/tmp/felan-compaction-oracle-"));
  assert.equal(process.cwd(), realpathSync(sandbox));
  assert.equal(process.env.HOME, join(sandbox, "home"));
  assert.equal(process.env.FELAN_AGENT_DIR, join(sandbox, "agent"));
  assert.equal(process.env.PI_CODING_AGENT_DIR, join(sandbox, "agent"));
  assert.equal(process.env.TMPDIR, join(sandbox, "tmp"));
  const NativeDate = Date;
  globalThis.Date = class extends NativeDate {
    constructor(...params) { super(...(params.length ? params : [timestamp])); }
    static now() { return timestamp; }
  };
  Object.defineProperty(performance, "now", { value: () => 0 });
  let nextId = 0;
  crypto.randomUUID = () => `${(++nextId).toString(16).padStart(8, "0")}-0000-4000-8000-000000000000`;
  syncBuiltinESMExports();
  globalThis.fetch = () => { throw new Error("The oracle transport did not intercept this request"); };
  const pi = await loadPi();
  const file = args[2];
  const [fixtures, run] = {
    matrix: [cases, runCase],
    decisions: [decisionCases, runDecision],
    settings: [settingsCases, runSettings],
  }[file];
  const rows = [];
  for (const fixture of fixtures()) {
    nextId = 0;
    try { rows.push(await run(pi, fixture)); }
    catch (error) { throw new Error(fixture.id, { cause: error }); }
  }
  if (file === "matrix") assert(rows.length >= 40);
  assert.equal(new Set(rows.map(({ id }) => id)).size, rows.length);
  assert.equal(new Set(rows.map(({ id, expected, result, error, ...row }) => JSON.stringify(row))).size, rows.length);
  process.stdout.write(rows.map((row) => JSON.stringify(row)).join("\n") + "\n");
}

function createSession(pi, sessionManager, settingsManager, agent, extensions, runtime) {
  return new pi.AgentSession({
    agent,
    sessionManager,
    settingsManager,
    cwd: process.cwd(),
    resourceLoader: {
      getExtensions: () => ({ extensions, runtime }),
      getSystemPrompt: () => undefined,
      getAppendSystemPrompt: () => [],
      getSkills: () => ({ skills: [] }),
      getAgentsFiles: () => ({ agentsFiles: [] }),
    },
    modelRuntime: { getAuth: async () => ({ auth: { apiKey: "fixture" } }) },
    baseToolsOverride: {},
  });
}

async function runCase(pi, fixture) {
  const { id, kind, history } = fixture;
  const cwd = process.cwd();
  const sessionManager = pi.SessionManager.inMemory(cwd);
  const historyOptions = history(sessionManager);
  const options = {
    thinkingLevel: "off",
    cacheRetention: "none",
    ...(kind === "compact" ? { reason: "manual", willRetry: false } : historyOptions),
    ...fixture.options,
  };
  const settings = {
    compaction: { enabled: true, reserveTokens: 1024, keepRecentTokens: fixture.keepRecentTokens ?? 12 },
    branchSummary: { reserveTokens: model.contextWindow - (fixture.branchBudget ?? 1000), skipPrompt: false },
    retry: { ...retrySettings, ...(fixture.retries ? { enabled: true, maxRetries: fixture.retries } : {}) },
  };
  const entries = sessionManager.getEntries();
  const leafId = sessionManager.getLeafId();
  const settingsManager = pi.SettingsManager.inMemory(settings);
  let cut = null;
  if (kind === "compact") {
    const preparation = pi.prepareCompaction(sessionManager.getBranch(), settingsManager.getCompactionSettings(model));
    if (preparation) {
      const { firstKeptEntryId, isSplitTurn, tokensBefore, previousSummary } = preparation;
      cut = { firstKeptEntryId, isSplitTurn, tokensBefore, previousSummary };
    }
  }

  const events = [];
  const replies = [];
  const requests = [];
  const scriptReplies = fixture.scriptReplies ?? [ready, { text: "A recorded turn prefix." }];
  const runtime = pi.createExtensionRuntime();
  let treePreparation;
  const observe = (event) => { events.push(structuredClone(event)); };
  const extension = await pi.loadExtensionFromFactory((api) => {
    for (const name of ["session_compact", "session_compact_failed", "session_tree"]) api.on(name, observe);
    api.on("session_before_tree", ({ preparation }) => { treePreparation = structuredClone(preparation); });
  }, cwd, pi.createEventBus(), runtime);

  let session;
  const fetch = interceptFetch(requests, scriptReplies, () => {
    assert.equal(requests.length - 1, options.abortAt);
    if (kind === "compact") session.abortCompaction();
    else session.abortBranchSummary();
  });
  const agent = new pi.Agent({
    initialState: { model, thinkingLevel: options.thinkingLevel, messages: sessionManager.buildSessionProjection().messages },
    streamFn: (selected, context, providerOptions) => {
      assert.equal(providerOptions.cacheRetention, options.cacheRetention);
      const stream = pi.streamSimple(selected, context, { ...providerOptions, fetch, maxRetries: 0 });
      return { result: async () => {
        const reply = await stream.result();
        replies.push(reply);
        return reply;
      } };
    },
  });
  session = createSession(pi, sessionManager, settingsManager, agent, [extension], runtime);
  session.subscribe(observe);
  let result = null;
  let error = null;
  try {
    if (kind === "branch") result = await session.navigateTree(options.targetId, options);
    else if (options.reason === "manual") result = await session.compact(options.customInstructions);
    else result = await session._runAutoCompaction(options.reason, options.willRetry);
  } catch (failure) {
    error = { name: failure.name, message: failure.message };
  }
  if (treePreparation) {
    const { commonAncestorId, entriesToSummarize, ...selection } = treePreparation;
    assert.deepEqual(selection, {
      targetId: options.targetId, oldLeafId: leafId, userWantsSummary: options.summarize ?? false,
      customInstructions: options.customInstructions, replaceInstructions: options.replaceInstructions, label: options.label,
    });
    cut = { commonAncestorId, entryIds: entriesToSummarize.map((entry) => entry.id) };
  }
  assert.equal(replies.length, requests.length);
  assert(requests.length <= scriptReplies.length, "Unscripted summarization request");
  if (fixture.scriptReplies) assert.equal(requests.length, scriptReplies.length, "Unused scripted reply");
  for (const [i, request] of requests.entries()) {
    const scripted = scriptReplies[i];
    if (scripted.drop && scripted.message) assert.equal(replies[i].errorMessage, scripted.message);
    const body = JSON.parse(request);
    assert.equal(request, JSON.stringify(body));
    assert.equal(body.prompt_cache_key, undefined);
    assert.equal(body.prompt_cache_retention, undefined);
  }
  return {
    id, kind, model, entries, leafId, settings, options, replies,
    cut, requests, result, error, outputEntries: sessionManager.getEntries().slice(entries.length),
    outputLeafId: sessionManager.getLeafId(), events,
  };
}

if (args[0] === "--record" && args.length === 3 && ["matrix", "decisions", "settings"].includes(args[2])) await record();
else main();
