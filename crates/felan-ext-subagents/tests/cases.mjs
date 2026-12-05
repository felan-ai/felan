const markdown = (description, body = "Work", fields = "") =>
  `---\ndescription: ${description}\n${fields}---\n${body}`;
export const files = {
  "home/.agents/agents/user.md": markdown("User agent"),
  "home/.agents/agents/shared.md": markdown("User"),
  "agent/agents/shared.md": markdown("Personal override"),
  "agent/agents/reviewer.md": markdown("Personal reviewer"),
  ".agents/agents/reviewer.md": markdown("Shared reviewer"),
  ".felan/agents/reviewer.md": markdown("Project reviewer", "Review only"),
  ".felan/agents/extra.md": markdown(
    "Analysis  and\t review",
    "  Custom\nprompt  ",
    "id: worker\nmodel: provider/model\nthinking: max\nmax_turns: 0x9\ntimeout_seconds: 1.2e2\nallow_nesting: true\nunsupported: dropped\n",
  ),
  ".pi/agents/ambient.md": markdown("Not loaded"),
};
export const catalogCases = [
  {},
  { files },
  ...[
    "missing header",
    "---\ndescription: X\n--",
    markdown(""),
    markdown("Empty body", " "),
    markdown("Bad id", "Task", "id: ../path\n"),
    markdown("Invalid thinking", "Task", "thinking: minimal\n"),
    markdown("Bad turns", "Task", "max_turns: 0\n"),
    markdown("Bad time", "Task", "timeout_seconds: 1.5\n"),
    "\ufeff" + markdown("BOM", " trimmed\ufeff"),
  ].map((source) => ({ files: { ".felan/agents/test.md": source } })),
];
const agent = {
  prompt: "Investigate",
  description: "Status",
  subagent_type: "general",
};
const call = (tool, args, rest = {}) => ({ tool, args, ...rest });
const spawn = (fields, rest = {}) =>
  call("Agent", { ...agent, ...fields }, rest);
export const toolCases = [
  ...[{}, { noParent: true }, { error: "unavailable" }].map((opts) =>
    spawn({ subagent_type: "explore" }, { savings: true, pages: [[]], ...opts })
  ),
  spawn({}, { savings: true, pages: [[]] }),
  spawn({}),
  spawn({}, { parentThinking: "minimal" }),
  spawn({ thinking: "max" }),
  spawn({ subagent_type: "unknown" }),
  spawn({}, { empty: true }),
  spawn({ subagent_type: "worker", thinking: "low", model: "ignored" }, {
    files,
  }),
  spawn({ subagent_type: "worker", max_turns: 1, timeout_seconds: 2 }, {
    files,
  }),
  spawn({ subagent_type: "reviewer", model: "inherit" }),
  spawn({ subagent_type: "explore", model: "invalid", thinking: "max" }),
  ...[
    "auto",
    "preferred-model",
    "/model",
    "provider/",
    "inherit",
    "provider/other/model",
    "high",
    "xhigh",
    "medium",
    "low",
  ].map((model) => spawn({ model })),
  spawn({ model: "inherit" }, { noParent: true }),
  spawn({}, { noParent: true }),
  ...[
    "unavailable",
    "invalid",
    "stale",
    "inaccessible",
    "oversize",
    "unsupported",
  ].map((error) => call("cancel_subagent", { agent_id: "child" }, { error })),
  ...[["Agent", agent], ["list_subagents", {}], ["get_subagent_result", {
    agent_id: "child",
  }], ["steer_subagent", { agent_id: "child", message: "Focus" }]].map((
    [tool, args],
  ) => call(tool, args, { error: "unavailable" })),
  call("get_subagent_result", { agent_id: "child" }),
  call("get_subagent_result", {
    agent_id: "child",
    acknowledge_completion: true,
  }),
  call("steer_subagent", { agent_id: "child", message: "Focus" }),
  call("cancel_subagent", { agent_id: "child", reason: "Stop" }),
  ...["timed_out: deadline", "model_request_failed: transport", ""].map(
    (error) =>
      call("get_subagent_result", { agent_id: "child" }, {
        row: {
          id: "child",
          state: "failed",
          result: { text: "", error, truncated: false },
        },
      }),
  ),
  call("list_subagents", {}, { pages: [[]] }),
  call("list_subagents", {}),
  call("list_subagents", { include_descendants: true, limit: 2 }),
  ...["high", "urgent", "throw"].map((classified) => spawn({}, { classified })),
  spawn({}, { classified: "high", noModels: true }),
  ...["inherit", "low", "provider/exact"].map((model) =>
    spawn({ model }, { classified: "throw" })
  ),
  spawn({ model: "high" }, { classified: "high", noModels: true }),
  spawn({ subagent_type: "reviewer" }, { classified: "throw" }),
];
export const routingCases = [
  {},
  { empty: true },
  { static: true, classified: "throw" },
  { fork: true },
  { custom: true },
  { mode: "print" },
  { mode: "json" },
  { child: true },
  { fileCount: 19 },
  { fileCount: 20 },
  { fileError: true },
  { error: "unavailable" },
  ...["before", "files", "children"].map((abort) => ({ abort })),
  { result: "missing" },
  { result: "error" },
  { answer: null },
  { answer: { type: "choice", choice: "yes" } },
  ...[-1, 0, 0.64, 0.65, 1, 2].map((probability) => ({
    answer: { type: "bool", probability },
  })),
  { imageCount: 2 },
];
export const models = [
  { provider: "openai-codex", id: "gpt-5.6-luna" },
  { provider: "anthropic", id: "claude-haiku-4-5" },
  { provider: "anthropic", id: "claude-opus-4-6" },
  { provider: "anthropic", id: "claude-fable-5" },
];
export const execution = {
  id: "child",
  state: "running",
  description: "Inspect",
  label: "explore",
  parent: "parent",
  session: { id: "child-session", root: "root" },
  createdAt: "2026-01-02",
  startedAt: "2026-01-03",
};
export const pages = [[{
  id: "done",
  state: "completed",
  result: { text: "long reply", truncated: false },
}, { id: "queued", state: "queued" }], [execution, {
  id: "err",
  state: "failed",
  result: { text: "partial", error: "timed_out: limit", truncated: true },
}, { id: "older", state: "running", createdAt: "2026-01-01" }]];
