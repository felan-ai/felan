import {
  access,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import {
  catalogCases,
  execution,
  models,
  pages,
  routingCases,
  toolCases,
} from "./cases.mjs";
const pkg = new URL(
  "../../../original/packages/ext-subagents/dist/",
  import.meta.url,
);
const temp = await mkdtemp("/tmp/felan-subagents-oracle-");
async function record(path, data) {
  const url = new URL(path, import.meta.url),
    bytes = JSON.stringify(data, null, 2) + "\n";
  if (process.argv.includes("--write")) await writeFile(url, bytes);
  else if (await readFile(url, "utf8") !== bytes) {
    throw Error(`Original output differs: ${path}`);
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
  try {
    await access(new URL("extension.js", pkg));
    await generate();
  } catch (e) {
    if (
      e.code !== "ENOENT" &&
      !(e.code === "ERR_MODULE_NOT_FOUND" && e.message.includes("/dist/"))
    ) throw e;
    if (e.code === "ENOENT" && !e.path?.endsWith("/dist/extension.js")) throw e;
    console.warn(
      `SKIP: built subagents or agent-core dist is missing. ${e.message}`,
    );
  }
} finally {
  await rm(temp, { recursive: true, force: true });
}
async function generate() {
  const { default: extension, createSubagentsExtension } = await import(
    new URL("extension.js", pkg)
  );
  const { discoverSubagents } = await import(new URL("catalog.js", pkg));
  const { createLogger, SessionsServiceError } = await import(
    new URL("../../agent-core/dist/index.js", pkg)
  );
  async function host(c) {
    const logs = [];
    let prepared = false;
    const calls = [],
      io = [],
      tools = new Map(),
      hooks = {},
      capabilities = [],
      controller = new AbortController();
    let contribution;
    const runtime = {
      userHome: "home",
      logger: createLogger({
        level: "debug",
        destination: {
          write: ({ level, fields, msg }) => logs.push({ level, fields, msg }),
        },
      }),
      async listFiles(dir, opts) {
        if (dir === ".") {
          calls.push(["files", opts.recursive, opts.limit, opts.ignore]);
          if (c.abort === "files") controller.abort();
          if (c.fileError) throw Error("listing failed");
          return Array(c.fileCount ?? 20).fill("file");
        }
        io.push(["list", dir, opts.pattern]);
        return Object.keys(c.files ?? {}).filter((f) =>
          f.startsWith(dir + "/") && !f.slice(dir.length + 1).includes("/")
        ).map((f) => f.slice(dir.length + 1));
      },
      async readFile(path) {
        io.push(["read", path]);
        return Buffer.from(c.files[path]);
      },
      ...(c.classified
        ? {
          classifier: {
            async classify(state, questions) {
              calls.push(["classify", state, questions]);
              if (c.classified === "throw") {
                throw Error("classifier unavailable");
              }
              return {
                answers: {
                  model_tier: { type: "choice", choice: c.classified },
                },
              };
            },
          },
        }
        : {}),
    };
    const row = c.row ?? execution;
    function check() {
      if (c.error) throw new SessionsServiceError(c.error, "service rejected");
    }
    const sessions = {
      current: { id: c.child ? "child" : "root", root: "root" },
      async create(input, options) {
        calls.push(["create", input, options?.signal === controller.signal]);
        check();
        return row;
      },
      async executions(opts) {
        calls.push(["executions", opts]);
        if (c.abort === "children") controller.abort();
        check();
        const list = c.pages ?? pages;
        const i = Number(opts.cursor ?? 0);
        return {
          items: list[i],
          ...(i + 1 < list.length ? { nextCursor: String(i + 1) } : {}),
        };
      },
      async execution(id, opts) {
        calls.push(["execution", id, opts?.acknowledge ?? false]);
        check();
        return row;
      },
      async steer(id, msg) {
        calls.push(["steer", id, msg]);
        check();
      },
      async cancel(id, reason) {
        calls.push(["cancel", id, reason ?? null]);
        check();
      },
    };
    const ctx = {
      mode: c.mode ?? "interactive",
      sessionManager: {
        getSessionId: () => sessions.current.id,
        getHeader: () => c.fork ? { parentSession: "parent.jsonl" } : {},
      },
      model: c.noParent ? undefined : models[2],
      scopedModels: [],
      modelRegistry: { getAvailable: () => c.noModels ? [] : models },
    };
    const pi = {
      services: { get: () => sessions },
      agentDir: "agent",
      runtime,
      registerTool: (t) => tools.set(t.name, t),
      registerCapability: (v) => capabilities.push(v),
      on: (k, f) => hooks[k] = f,
      getThinkingLevel: () => c.parentThinking ?? "high",
    };
    const saved = {};
    if (c.savings) {
      sessions.subscribe = () => () => {};
      runtime.storage = () => ({
        async readFile(path) {
          if (!(path in saved)) throw Error("missing");
          return Buffer.from(saved[path]);
        },
        async mkdir() {},
        async writeFile(path, data) {
          saved[path] = Buffer.from(data).toString();
        },
      });
      pi.savings = {
        async report() {
          throw Error("No completed execution in this case");
        },
      };
    }
    if (c.routing && !c.static) {
      pi.turnClassification = {
        register: (t) => contribution = t,
        async result(id, request) {
          calls.push(["result", id, request]);
          if (c.result === "error") throw Error("registry unavailable");
          if (c.result === "missing" || !prepared) return;
          return {
            answers: {
              broad_discovery: "answer" in c
                ? c.answer
                : { type: "bool", probability: 0.8 },
            },
          };
        },
      };
    }
    const load = () =>
      c.empty ? createSubagentsExtension(sessions, [])(pi) : extension(pi);
    const registration = () => ({
      tools: [...tools.values()].map((
        { name, label, description, parameters, promptSnippet },
      ) => ({ name, label, description, parameters, promptSnippet })),
      capabilities,
      hooks: Object.keys(hooks),
    });
    return {
      logs,
      calls,
      io,
      saved,
      tools,
      hooks,
      ctx,
      controller,
      runtime,
      load,
      registration,
      setPrepared: (v) => prepared = v,
      get contribution() {
        return contribution;
      },
    };
  }
  const base = await host({ empty: true });
  await base.load();
  await record("../src/registration.json", base.registration());
  const catalog = [];
  for (const c of catalogCases) {
    const h = await host(c);
    try {
      const definitions = await discoverSubagents(h.runtime, "agent");
      const io = h.io.slice();
      await h.load();
      catalog.push({ c, definitions, io, registration: h.registration() });
    } catch (e) {
      catalog.push({ c, io: h.io, error: e.message });
    }
  }
  await record("../src/bundled.json", catalog[0].definitions);
  await record("catalog.json", catalog);
  const cases = [];
  for (const c of toolCases) {
    const h = await host(c);
    await h.load();
    if (c.savings) await h.hooks.session_start();
    const result = await h.tools.get(c.tool).execute(
      "call",
      c.args,
      h.controller.signal,
      undefined,
      h.ctx,
    );
    if (c.savings) await h.hooks.session_shutdown();
    cases.push({
      c,
      calls: h.calls,
      logs: h.logs,
      result,
      ...(c.savings ? { saved: h.saved, hooks: Object.keys(h.hooks) } : {}),
    });
  }
  await record("tools.json", { models, execution, pages, cases });
  const routing = [];
  for (const settings of routingCases) {
    const c = { ...settings, routing: true };
    const h = await host(c);
    await h.load();
    const req = { prompt: "Survey", imageCount: c.imageCount ?? 0 };
    if (c.abort === "before") h.controller.abort();
    let prepared, error;
    try {
      prepared = await h.contribution?.prepare(req, h.ctx, h.controller.signal);
    } catch (e) {
      error = e.message;
    }
    h.setPrepared(prepared !== undefined);
    const event = {
      messageType: c.custom ? "custom" : "user",
      prompt: req.prompt,
      images: Array(req.imageCount).fill({}),
      systemPromptOptions: { sections: { other: "Keep" } },
    };
    const reply = await h.hooks.before_agent_start?.(event, h.ctx);
    routing.push({
      c: settings,
      hooks: Object.keys(h.hooks),
      contribution: h.contribution?.id,
      prepared,
      error,
      calls: h.calls,
      logs: h.logs,
      sections: event.systemPromptOptions.sections,
      reply,
    });
  }
  await record("../src/discovery.json", {
    questions: routing[0].prepared.questions,
    guidance: routing[0].sections.subagent_routing,
  });
  await record("routing.json", routing);
  console.log(
    `Checked ${catalog.length} catalogs, ${cases.length} tool calls and ${routing.length} routing cases.`,
  );
}
