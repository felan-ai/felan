const msg = (role, props) => ({ role, ...props });
const text = (text) => ({ type: "text", text });
const tool = (id, name, args) => ({
  type: "toolCall",
  id,
  name,
  arguments: args,
});
const entry = (type, props, messages) => ({
  sourceEntry: { type, ...props },
  messages,
});
const message = (m) => entry("message", { message: m }, [m]);
const tools = [
  ["read", "<inline:@felan-ai/agent-core/runtime-tools>"],
  ["ls", "<builtin:ls>"],
  ["alpha", "<inline:@felan-ai/ext-thing>"],
  ["beta", "<inline:@felan-ai/ext-thing>"],
  ["delta", "C:\\work\\packages\\local-ext\\src\\index.ts"],
  ["gamma", "/project/extensions/gamma.mjs"],
  ["text", "/project/beta/src/index.ts"],
].map(([name, path]) => ({
  name,
  description: "Use " + name,
  parameters: { type: "object", properties: { p: { type: "string" } } },
  sourceInfo: { path, source: "local" },
}));
const entries = [
  message(msg("system", { content: "Unused" })),
  message(msg("user", { content: [text("Hello 🙂"), text("!")] })),
  message(msg("assistant", {
    content: [
      text("Hi"),
      { type: "thinking", thinking: "Consider" },
      tool("a", "read", { path: "@.memory/page.md" }),
      tool("b", "exec_command", {
        cmd: "cd /x && rg hello .memory/pages | head",
      }),
      tool("c", "bash", { command: "rm .memory/no" }),
      tool("d", "read_file", {
        file_path: `/x/memory/v1/projects/${"a".repeat(64)}/current/q`,
      }),
      tool("e", "bash", { command: "cat .memory/$HOME" }),
      { type: "image", data: "AA==", mimeType: "image/png" },
    ],
  })),
  ...["a", "b", "c", "d", "e"].map((id) =>
    message(msg("toolResult", { toolCallId: id, content: [text("output")] }))
  ),
  message(msg("bashExecution", { command: "pwd", output: "working" })),
  message(
    msg("bashExecution", {
      command: "ignored",
      output: "x",
      excludeFromContext: true,
    }),
  ),
  message(msg("otherRole", { extra: "🙂" })),
  entry("custom_message", { customType: "felan-memory-context" }, [
    msg("custom", {
      customType: "felan-memory-context",
      content: [
        text("Summary:\nS.\n\nIndex:\nDetails here\n\nSchema:\nSchema text"),
      ],
    }),
  ]),
  entry("custom_message", { customType: "sample" }, [
    msg("custom", { customType: "sample", content: "custom" }),
  ]),
  entry("compaction", { summary: "Summary here" }, []),
  entry("branch_summary", { summary: "Change." }, []),
];
const skill = {
  name: "skill<&",
  description: 'Where " & when',
  filePath: "/example/my<skill>",
  disableModelInvocation: false,
};
export const cases = [{
  name: "empty",
  prompt: "",
  options: { contextFiles: [], skills: [] },
  tools: [],
  entries: [],
}, {
  name: "rich",
  prompt:
    'Base\n<project_context>\n<project_instructions src="f">txt</project_instructions>\n</project_context>\n<available_skills>\n...</available_skills>',
  options: {
    contextFiles: [{ path: "f", content: "txt" }],
    skills: [skill, { ...skill, name: "hidden", disableModelInvocation: true }],
  },
  tools,
  entries,
  project: "Scoped 🙂 instructions",
  usage: { contextWindow: 32000, tokens: 17000 },
  model: { name: "Example", id: "example", contextWindow: 100000 },
}, {
  name: "headings",
  prompt:
    "# Project Context\n## One\n## Two\nCurrent date: now\n<available_skills>abc",
  options: {},
  tools: [],
  entries: [],
  commands: [{ source: "skill", name: "skill:hello", description: "Hi" }, {
    source: "extension",
    name: "run",
  }],
  model: { name: "", id: "fallback", contextWindow: 0 },
}, {
  name: "hidden",
  prompt: "Base\n<project_context>unfinished",
  options: { skills: [skill], contextFiles: [] },
  tools: [tools[1]],
  entries: [],
  project: "",
  model: { name: "", id: "fallback", contextWindow: 2000000 },
}];
