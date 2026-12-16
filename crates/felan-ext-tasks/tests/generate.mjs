import {
  access,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import crypto, { createHash } from "node:crypto";
import { syncBuiltinESMExports } from "node:module";
import { setImmediate as tick } from "node:timers/promises";
const root = new URL("../../../original/packages/ext-tasks/dist/", import.meta.url);
const temp = await mkdtemp("/tmp/felan-tasks-oracle-");
async function record(path, value) {
  const file = new URL(path, import.meta.url),
    text = JSON.stringify(value, null, 2) + "\n";
  if (process.argv.includes("--write")) await writeFile(file, text);
  else if (await readFile(file, "utf8") !== text) {
    throw Error(`Oracle differs: ${path}`);
  }
}
try {
  for (
    const [k, v] of Object.entries({
      HOME: "home",
      FELAN_AGENT_DIR: "agent",
      PI_CODING_AGENT_DIR: "pi",
      TMPDIR: "tmp",
    })
  ) {
    process.env[k] = `${temp}/${v}`;
    await mkdir(process.env[k]);
  }
  let available = true;
  try {
    await access(new URL("index.js", root));
    await access(new URL("../../agent-core/dist/index.js", root));
  } catch {
    console.warn("SKIP: ext-tasks or agent-core dist is missing.");
    available = false;
  }
  if (available) await generate();
} finally {
  await rm(temp, { recursive: true, force: true });
}
async function generate() {
  const g = await import(new URL("index.js", root)),
    p = await import(new URL("presentation.js", root)),
    d = await import(new URL("data.js", root)),
    detail = await import(new URL("detail-data.js", root)),
    ui = await import(new URL("portable-ui.js", root));
  let tools = [], capability;
  const hooks = {};
  g.default({
    runtime: { kind: "host", storage: () => ({ root: temp }) },
    ui: {},
    registerCapability: (c) => capability = c,
    registerTool: ({ name, label, description, promptSnippet, parameters }) =>
      tools.push({ name, label, description, promptSnippet, parameters }),
    registerCommand() {},
    on: (name, fn) => hooks[name] = fn,
  });
  await record("../src/definitions.json", { capability, tools });
  await hooks.session_shutdown();
  const now = "2026-01-01T00:00:00.000Z",
    A = "T-AAAAAA",
    B = "T-BBBBBB",
    C = "T-CCCCCC";
  let state = g.emptyTaskState(), ops = [];
  function run(op, args, fn) {
    const row = { op, args };
    try {
      row.ok = fn();
    } catch (e) {
      row.error = e.message;
    }
    ops.push(row);
    return row.ok;
  }
  const create = (id, input) =>
    run("create", [input, id, now], () => {
      let r = g.createTask(state, input, id, now);
      state = r.state;
      return r.task;
    });
  const update = (taskId, input, actor = "worker") =>
    run("update", [{ taskId, ...input }, actor, now], () => {
      let r = g.updateTask(state, { taskId, ...input }, actor, now);
      state = r.state;
      return r.task;
    });
  function display() {
    run("presentation", [], () => ({
      summary: p.formatTaskSummary(state),
      context: p.formatTaskContext(state),
      counts: g.taskCounts(state),
      layers: p.taskGraphLayers(state).map((l) => l.map((t) => t.id)),
      lists: Object.fromEntries(
        ["current", "ready", "active", "blocked", "pending", "completed", "all"]
          .map(
            (v) => [v, p.formatTaskList(state, g.listTasks(state, v), v, 1)],
          ),
      ),
      details: state.tasks.map((t) => p.formatTaskDetails(state, t)),
      lines: state.tasks.map((t) => p.formatTaskLine(t, state)),
      mutations: state.tasks.map((t) =>
        p.formatTaskMutation("Updated", state, t)
      ),
    }));
  }
  display();
  create(A, {
    title: "  Foundation  ",
    description: "line\r\n\nnext",
    priority: 0,
    acceptanceCriteria: "verified",
  });
  create(B, { title: "Dependent", blockedBy: [A] });
  create(C, { title: "Independent" });
  display();
  for (const dep of [A, B, "T-ZZZZZZ"]) update(A, { addBlockedBy: [dep] });
  update(B, { status: "in_progress" });
  update(A, { status: "completed", result: "Done" });
  update(A, { status: "blocked" });
  update(A, { status: "in_progress", notes: "Working" });
  update(C, { status: "in_progress" });
  update(C, { status: "in_progress" }, "other");
  update(A, { status: "pending" }, "other");
  update(A, { status: "completed" });
  update(A, { status: "completed", result: " wrong" }, "other");
  display();
  update(A, { status: "pending", force: true }, "other");
  update(A, { status: "blocked", blockedReason: " Access\n pending  " });
  display();
  update(A, { status: "in_progress" });
  update(A, { status: "pending" });
  update(A, { status: "in_progress" });
  update(A, { status: "completed", result: "Verified" });
  update(B, { status: "in_progress" });
  display();
  update(A, { status: "pending" });
  update(B, { status: "pending" });
  update(A, { status: "pending" });
  update(C, { status: "cancelled" }, "other");
  update(C, { addBlockedBy: [A] });
  update(A, { addBlockedBy: [C], removeBlockedBy: [C] });
  update(A, { title: "Foundation" });
  update(A, { priority: 5 });
  update(A, { notes: "  " });
  update(B, { blockedReason: "bad" });
  update(B, { result: "bad" });
  update("T-000000", {});
  create(A, { title: "already" });
  create("bad", { title: "bad" });
  display();
  for (
    const bad of [
      { ...state, schemaVersion: 2 },
      { ...state, tasks: "bad" },
      { ...state, tasks: [...state.tasks, state.tasks[0]] },
      ...Object.entries({
        blockedBy: ["T-MISSING"],
        status: "bad",
        priority: -1,
        id: "bad",
        ownerSessionId: "stale",
        title: " ",
        notes: "",
        result: "stale",
        createdAt: " ",
      }).map(([k, v]) => ({
        ...state,
        tasks: [{ ...state.tasks[0], [k]: v }],
      })),
      {
        ...state,
        tasks: [
          {
            ...state.tasks[0],
            status: "in_progress",
            ownerSessionId: "test",
            claimedAt: now,
            blockedBy: [B],
          },
          state.tasks[1],
          state.tasks[2],
        ],
      },
      {
        ...state,
        tasks: [state.tasks[0], {
          ...state.tasks[1],
          status: "in_progress",
          ownerSessionId: "worker",
          claimedAt: now,
          blockedBy: [A],
        }],
      },
      state,
    ]
  ) run("parse", [bad], () => g.parseTaskState(bad));
  const legacy = {
    ...state,
    tasks: [{ ...state.tasks[0], status: [["completed"]] }],
  };
  run("parse", [legacy], () => g.parseTaskState(legacy));
  await record("graph.json", ops);
  // Use the store's actual writer rather than reformatting graph results here.
  const storage = {
    root: temp,
    readFile: async () => {
      if (!bytes) throw Error("not found");
      return bytes;
    },
    mkdir: async () => {},
    writeFile: async (_, content) => {
      bytes = content;
    },
  };
  let bytes;
  const store = new g.TaskStore({ kind: "host", storage: () => storage }),
    stored = [];
  const DateOriginal = globalThis.Date, randomBytes = crypto.randomBytes;
  let stamp, id;
  try {
    globalThis.Date = class extends DateOriginal {
      constructor(...args) {
        super(...(args.length ? args : [stamp]));
      }
    };
    crypto.randomBytes = (n) => Buffer.alloc(n, 0xAA);
    syncBuiltinESMExports();
    for (
      const [op, input] of [
        ["create", {
          title: " ordered ",
          acceptanceCriteria: "Verified",
          description: " raw\r\n text",
        }],
        ["update", { status: "in_progress", notes: "before claim" }],
        ["update", { description: "after claim" }],
        ["update", { status: "blocked", blockedReason: "need input" }],
        ["update", { status: "pending" }],
        ["update", { status: "in_progress" }],
        ["update", { status: "completed", result: "Done ✓" }],
      ]
    ) {
      stamp = DateOriginal.parse(now) + 1001 * stored.length;
      const args = op === "create" ? input : { taskId: id, ...input };
      const result = op === "create"
        ? await store.create(args)
        : await store.update(args, "actor");
      id = result.task.id;
      stored.push({
        op,
        input: args,
        now: new DateOriginal(stamp).toISOString(),
        file: new TextDecoder().decode(bytes),
        task: result.task,
      });
    }
  } finally {
    store.close();
    globalThis.Date = DateOriginal;
    crypto.randomBytes = randomBytes;
    syncBuiltinESMExports();
  }
  await record("storage.json", stored);
  let tasks = g.emptyTaskState();
  const idAt = (i) => "T-" + i.toString(16).toUpperCase().padStart(6, "0");
  for (let i = 0; i < 25; i++) {
    tasks = g.createTask(
      tasks,
      {
        title: `Task ${i}`,
        description: `Full description ${i}`,
        ...(i === 2 ? { blockedBy: [idAt(0)] } : {}),
      },
      idAt(i),
      "2026-01-01",
    ).state;
  }
  let element, callbacks, subscribed = false;
  const h = {
    present: async (e, c) => {
      element = e;
      callbacks = c;
      return {
        close: async () => {},
        update: async (e) => {
          element = e;
        },
      };
    },
  };
  const controller = new AbortController();
  const showing = ui.createTasksUi(h).show(
    {
      snapshot: async () => tasks,
      subscribe() {
        subscribed = true;
        return () => {};
      },
    },
    controller.signal,
    {},
  );
  while (!subscribed) await tick();
  const act = async (actionId, values = {}, itemId) =>
    callbacks.onAction({
      elementId: element.id,
      revision: element.revision,
      actionId,
      values,
      outcome: actionId === "close" ? "cancel" : "submit",
      ...(itemId ? { itemId } : {}),
    }, { signal: controller.signal });
  const invalidActions = [];
  for (
    const [a, values, itemId, overrides] of [
      ["detail", {}, idAt(24)],
      ["create", { title: "x", force: true }],
      ["create", { title: "", priority: 2 }],
      ["create", { title: "bad", priority: 1.2 }],
      ["create", { title: "bad", blockedBy: "../private" }],
      ["create", { title: "x" }, undefined, { revision: 0 }],
      ["refresh", {}, idAt(0)],
      ["filter", {}],
      ["refresh", {}, undefined, { outcome: "cancel" }],
    ]
  ) {
    const request = {
      elementId: element.id,
      revision: element.revision,
      actionId: a,
      outcome: "submit",
      values,
      ...(itemId ? { itemId } : {}),
      ...overrides,
    };
    try {
      await callbacks.onAction(request, { signal: controller.signal });
      throw Error("Expected invalid action");
    } catch (e) {
      if (e.message === "Expected invalid action") throw e;
      invalidActions.push({ request, error: e.message });
    }
  }
  await record("invalid-actions.json", invalidActions);
  const actions = {}, uiRows = [];
  const capture = (actionId = null, values = {}, itemId) => {
    for (const a of element.actions) actions[`${element.kind}.${a.id}`] = a;
    uiRows.push({
      actionId,
      values,
      itemId,
      digest: createHash("sha256").update(JSON.stringify(element)).digest(
        "hex",
      ),
    });
  };
  capture();
  const listFields = element.fields;
  let graphFields;
  for (
    const [a, v, i] of [
      ["next"],
      ["detail", {}, idAt(22)],
      ["graph"],
      ["back"],
      ["filter", { filter: "all", search: "Task 24" }],
      ["refresh"],
    ]
  ) {
    await act(a, v, i);
    capture(a, v, i);
    if (a === "graph") graphFields = element.fields;
  }
  await act("close");
  await showing;
  await record("ui.json", uiRows);
  const publication = d.createTaskViewPublication(tasks, {
    viewId: "view",
    selectedTaskId: idAt(0),
  }, 10);
  const assembled = d.assembleTaskView(
    [publication.manifest, ...publication.pages].reverse(),
    "view",
  );
  await record("publication.json", {
    state: tasks,
    publication,
    assembled,
    detail: detail.taskDetailDataPages(tasks, tasks.tasks[0]),
  });

  function digest(v) {
    return createHash("sha256").update(JSON.stringify(v)).digest("hex");
  }
  const maximal = {
    schemaVersion: 1,
    revision: 1,
    tasks: Array.from({ length: 200 }, (_, i) => ({
      id: idAt(i),
      title: "Repeated title",
      priority: 2,
      status: "completed",
      blockedBy: i ? [idAt(i - 1)] : [],
      createdAt: "2026-01-01",
      updatedAt: "2026-01-02",
      completedAt: "2026-01-02",
      result: "🦙".repeat(4000),
      notes: '"'.repeat(8000),
      description: "Context ".repeat(500),
      acceptanceCriteria: "Verified",
    })),
  };
  const pub = d.createTaskViewPublication(maximal, {
    viewId: "view",
    selectedTaskId: idAt(199),
  }, 10);
  const maxView = {
    publication: digest(pub),
    assembled: digest(
      d.assembleTaskView([pub.manifest, ...pub.pages].reverse(), "view"),
    ),
  };
  let large = g.createTask(
    g.emptyTaskState(),
    {
      title: "<script>x</script> [x](javascript:bad)",
      description: "🙂".repeat(2000),
    },
    A,
    "2026",
  ).state;
  large.tasks[0].notes = "NOTE_END" + "\u0001".repeat(7990);
  for (let i = 0; i < 30; i++) {
    large = g.createTask(
      large,
      { title: "<" + "x".repeat(7900) + ">", blockedBy: [A] },
      idAt(i),
      "2026",
    ).state;
  }
  const pages = detail.taskDetailDataPages(large, large.tasks[0]);
  const detailDigests = pages.map((page) => ({
    data: digest(page.data),
    records: digest(detail.readTaskDetailData(page.data).records),
  }));
  subscribed = false;
  const readOnly = ui.createTasksUi(h).show({
    snapshot: async () => large,
    subscribe() {
      subscribed = true;
      return () => {};
    },
  }, controller.signal);
  while (!subscribed) await tick();
  await act("detail", {}, A);
  const docs = [];
  for (;;) {
    docs.push(digest(element));
    for (const a of element.actions) actions[`${element.kind}.${a.id}`] = a;
    if (!element.actions.some((a) => a.id === "next")) break;
    await act("next");
  }
  await act("close");
  await readOnly;
  await record("../src/controls.json", { actions, listFields, graphFields });
  await record("page-digests.json", { maxView, detailDigests, docs });
}
