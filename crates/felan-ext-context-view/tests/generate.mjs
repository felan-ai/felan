import {
  access,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import { cases } from "./cases.mjs";
const root = new URL(
  "../../../original/packages/ext-context-view/dist/",
  import.meta.url,
);
const temp = await mkdtemp("/tmp/felan-context-view-oracle-");
async function record(path, data) {
  const url = new URL(path, import.meta.url),
    body = JSON.stringify(data, null, 2) + "\n";
  if (process.argv.includes("--write")) await writeFile(url, body);
  else if (await readFile(url, "utf8") !== body) {
    throw Error(`Oracle differs: ${path}`);
  }
}
try {
  for (
    const [key, name] of Object.entries({
      HOME: "home",
      FELAN_AGENT_DIR: "agent",
      PI_CODING_AGENT_DIR: "pi",
      TMPDIR: "tmp",
    })
  ) {
    process.env[key] = `${temp}/${name}`;
    await mkdir(process.env[key]);
  }
  const available = await Promise.all(
    [
      new URL("extension.js", root),
      new URL("../../agent-core/dist/index.js", root),
    ].map((url) => access(url).then(() => true, () => false)),
  );
  if (!available.every(Boolean)) {
    console.warn("SKIP: ext-context-view or agent-core dist is missing.");
  } else {
    const { default: extension, createContextViewExtension } = await import(
      new URL("extension.js", root)
    );
    const registrations = [], hooks = {}, commands = {};
    await extension({
      ui: {},
      on(name, fn) {
        hooks[name] = fn;
        registrations.push({ hook: name });
      },
      registerCommand(name, cmd) {
        commands[name] = cmd;
        registrations.push({ name, description: cmd.description });
      },
    });
    const replies = [];
    for (
      const [name, event] of [
        ["before_agent_start", {
          systemPrompt: "test",
          systemPromptOptions: {},
        }],
        ["context_with_system", { messages: [] }],
        ["session_shutdown", {}],
      ]
    ) replies.push({ name, reply: await hooks[name](event) });
    let stopped;
    try {
      await commands.context.handler("", {});
    } catch (e) {
      stopped = e.message;
    }
    await record("./registration.json", { registrations, replies, stopped });
    const rows = [];
    for (const data of cases) {
      const pi = {
        getActiveTools: () => data.tools.map((t) => t.name),
        getAllTools: () => data.tools,
        getCommands: () => data.commands ?? [],
      };
      const projection = {
        entries: data.entries,
        messages: data.entries.flatMap((e) => e.messages),
      };
      const ctx = {
        getContextUsage: () => data.usage,
        getSystemPrompt: () => data.prompt,
        model: data.model,
        sessionManager: {
          getBranch: () => [],
          buildSessionProjection: () => projection,
        },
      };
      const handlers = {}, commands = {};
      let report;
      await createContextViewExtension({
        async show(value) {
          report = value;
        },
      })({
        ...pi,
        on(name, fn) {
          handlers[name] = fn;
        },
        registerCommand(name, cmd) {
          commands[name] = cmd;
        },
      });
      ctx.getSystemPromptOptions = () => data.options;
      if (data.name === "rich") {
        await handlers.before_agent_start({
          systemPrompt: data.prompt,
          systemPromptOptions: data.options,
        });
        ctx.getSystemPrompt = () => "";
        ctx.getSystemPromptOptions = () => {
          throw Error("should use the latest prompt options");
        };
      }
      if (data.project !== undefined) {
        await handlers.context_with_system({
          messages: [{
            role: "custom",
            customType: "felan-project-instructions",
            details: { contextText: data.project },
          }],
        });
      }
      await commands.context.handler("", ctx);
      await handlers.session_shutdown({});
      rows.push({ data, report });
    }
    await record("./reports.json", rows);
    const { recordUi } = await import("./ui-cases.mjs");
    await recordUi(root, record);
  }
} finally {
  await rm(temp, { recursive: true, force: true });
}
