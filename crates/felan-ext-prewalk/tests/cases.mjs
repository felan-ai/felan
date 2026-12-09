import { createHash } from "node:crypto";
export async function collect(load, record) {
  const { default: extension, PREWALK_CONFIG: config } = await load(
    "extension",
  );
  const prompts = await load("prompts"), s = await load("state");
  const { createPrewalkClassifier, ENTRY_QUESTIONS } = await load(
    "classification",
  );
  const { plannerProfiles } = await load("planner-profile");
  const model = (id, provider = "openai-codex", extra = {}) => ({
    id,
    provider,
    name: id,
    reasoning: true,
    api: "openai-completions",
    baseUrl: "https://invalid.example",
    input: ["text"],
    cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    contextWindow: 128000,
    maxTokens: 4000,
    ...extra,
  });
  const low = model("gpt-6-luna"),
    high = model("gpt-6-sol", "openai-codex", {
      thinkingLevelMap: { xhigh: "xhigh", max: "max" },
    }),
    strong = model("gpt-6-astra"),
    other = model("claude-opus-4-6", "anthropic");
  const profiles = [];
  for (const thinking of ["off", "low", "medium", "high", "xhigh", "max"]) {
    for (
      const [current, scope, available] of [
        [low, [], [low, high, strong]],
        [high, [], [low, high, strong]],
        [strong, [], [high, strong]],
        [low, [], [low, other]],
        [low, [low, high, strong], [low, strong]],
        [low, [low], [low, high]],
        [low, [], [low, { ...high, reasoning: false }, strong]],
        [high, [], [{
          ...high,
          thinkingLevelMap: { high: null, xhigh: null, max: null },
        }, model("gpt-5.5")]],
        [low, [], [low, { ...high, thinkingLevelMap: undefined }]],
        [low, [], [low, {
          ...high,
          thinkingLevelMap: { high: null, xhigh: null, max: null },
        }]],
        [null, [], [high]],
      ]
    ) {
      const models = scope.length ? scope : available;
      profiles.push({
        current,
        models: models.filter((m) => available.includes(m)),
        thinking,
        result: plannerProfiles({
          model: current,
          scopedModels: scope.map((model) => ({ model })),
          modelRegistry: {
            getAvailable: () => available,
            hasConfiguredAuth: (m) => available.includes(m),
          },
        }, thinking).map(({ model, tier, thinking }) => ({
          model: `${model.provider}/${model.id}`,
          tier,
          thinking,
        })),
      });
    }
  }
  await record("profiles.json", profiles);
  const arming = [
    ["read", "edit"],
    ["read", "write"],
    ["read", "apply_patch"],
    ["read", "bash", "exec_command", "write_stdin"],
  ];
  await record(
    "arming.json",
    arming.map((tools) => ({ tools, result: s.validateArmingTools(tools) })),
  );
  const reductions = [];
  function step(options, turns) {
    let state = s.createRunState(options);
    const steps = [];
    for (
      const [begin, calls, results, allow = true, approve = false] of turns
    ) {
      if (begin) state = s.beginTurn(state);
      if (approve) state.reviewApproved = true;
      for (const [id, name, status] of calls) {
        state = s.recordToolCall(state, {
          toolCallId: id,
          toolName: name,
          input: { status },
        });
      }
      const replies = results.map(([toolCallId, isError = false]) => ({
        toolCallId,
        isError,
      }));
      const decision = s.reduceTurn(state, replies, {
        allowContinuation: allow,
      });
      state = decision.state;
      steps.push({ begin, calls, results: replies, allow, approve, decision });
    }
    reductions.push({ options, steps });
  }
  for (
    const name of [
      "edit",
      "write",
      "apply_patch",
      "TaskCreate",
      "TaskUpdate",
      "TaskList",
      "TaskGet",
      "read",
      "bash",
      "exec_command",
      "write_stdin",
    ]
  ) step({}, [[false, [["a", name]], [["a"]]]]);
  const mut = [["m", "edit"]], ok = [["m"]];
  step({ handoffArmed: false }, [[false, mut, ok], [true, mut, ok]]);
  step({}, [[false, mut, [["m", true], ["b"]]]]);
  step({ reviewRequired: true }, [[false, mut, ok], [
    true,
    mut,
    ok,
    true,
    true,
  ]]);
  const tasks = [
    ["c", "TaskCreate"],
    ["u", "TaskUpdate", "in_progress"],
    ...mut,
  ];
  step({ taskGateRequired: true }, [[true, mut, ok], [true, tasks, [
    ["c", true],
    ["u", true],
    ...ok,
  ]], [true, tasks, [["c"], ["u"], ...ok]]]);
  step({ taskGateRequired: true }, [[true, [tasks[0]], [["c"]]], [
    true,
    tasks.slice(1),
    [["u"], ...ok],
  ]]);
  step({ taskGateRequired: true }, [[true, [
    ["u", "TaskUpdate", "completed"],
    ["l", "TaskList"],
    ["g", "TaskGet"],
    ...mut,
  ], [["u"], ["l"], ["g"], ...ok]]]);
  step({}, [
    [true, [], [], false],
    [true, [], []],
    [true, [], []],
    [true, [], [["x", true]]],
    [true, [], []],
    ...Array.from({ length: 5 }, () => [[true, [], [["r"]]], [true, [], []]])
      .flat(),
  ]);
  await record("reductions.json", reductions);
  const questions = { entry: ENTRY_QUESTIONS }, evidence = [];
  for (const failed of [false, true]) {
    const messages = [
      { role: "user", content: "Fix this build" },
      {
        role: "assistant",
        content: [{
          type: "toolCall",
          id: "e",
          name: "apply_patch",
          arguments: { path: "src/index.ts" },
        }, {
          type: "toolCall",
          id: "c",
          name: "bash",
          arguments: { command: "pnpm test" },
        }],
      },
      ...[["e", false], ["c", failed]].map(([toolCallId, isError]) => ({
        role: "toolResult",
        toolCallId,
        isError,
        details: toolCallId === "c" ? { exitCode: failed ? 1 : 0 } : {},
        content: [{ type: "text", text: "PRIVATE_OUTPUT" }],
      })),
    ];
    const run = { request: "Fix this build", tasks: [] },
      ctx = {
        sessionManager: {
          getSessionId: () => "oracle",
          buildContextEntries: () =>
            messages.map((message) => ({ type: "message", message })),
        },
      };
    let state;
    const calls = [];
    const classifier = createPrewalkClassifier({
      runtime: {
        classifier: {
          classify: async (input, q, signal) => {
            calls.push({
              state: input,
              questions: q,
              signal: signal !== undefined,
            });
            state = input;
            const key = Object.keys(q)[0];
            questions[key] = q;
            return {
              answers: Object.fromEntries(
                Object.entries(q).map((
                  [k, v],
                ) => [k, {
                  type: "choice",
                  choice: Object.keys(v.criteria)[0],
                }]),
              ),
            };
          },
        },
      },
    });
    await classifier.explorationDepth(run, ctx);
    await classifier.implementationProfile(run, ctx);
    const verdict = await classifier.completion(run, "Done", ctx);
    evidence.push({ messages, state, verdict, calls });
  }
  await record("evidence.json", evidence);
  const { createPrewalkUiHost } = await load("ui");
  const cancellations = [];
  for (const shutdown of [true, false]) {
    const controller = new AbortController();
    let finish, signal, drained = false;
    const { host, dispose } = createPrewalkUiHost({
      request(_form, options) {
        signal = options.signal;
        return new Promise((resolve) => {
          finish = resolve;
        });
      },
    });
    const result = host.review({}, "Plan", controller.signal).then(
      () => null,
      (e) => e.message,
    );
    const work = shutdown
      ? dispose().then(() => {
        drained = true;
      })
      : (controller.abort(), Promise.resolve());
    await Promise.resolve();
    const before = { forwarded: signal.aborted, drained };
    finish({
      state: "answered",
      answer: {
        kind: "form",
        actionId: "approve",
        outcome: "submit",
        values: {},
      },
    });
    const error = await result;
    await work;
    await dispose();
    cancellations.push({ shutdown, ...before, error });
  }
  await record("cancellations.json", cancellations);
  const registrations = {
      config,
      tools: [],
      hooks: [],
      events: [],
      services: extension.serviceRequirements,
    },
    cases = [];
  const answer = (actionId, values = {}, outcome = "submit") => ({
    state: "answered",
    answer: { kind: "form", actionId, values, outcome },
  });
  const unsupported = { state: "cancelled", reason: "unsupported" };
  const plan = "Review <item> & [test]\n\u001b";
  const mixed = [{ role: "user", timestamp: 1, content: "Task" }, {
    role: "assistant",
    timestamp: 2,
    content: [{ type: "toolCall", id: "a", name: "enter_prewalk" }, {
      type: "toolCall",
      id: "b",
      name: "read",
    }],
  }, {
    role: "toolResult",
    toolCallId: "a",
    toolName: "enter_prewalk",
    isError: false,
  }, {
    role: "custom",
    customType: prompts.PLANNING_MESSAGE_TYPE,
    content: "stale",
  }];
  const enter = ["tool", "enter_prewalk", {}],
    review = ["tool", "exit_plan_mode", { plan }],
    status = ["command", "status"];
  for (
    const [label, overrides, actions, answers, child = false, mode = "tui"] of [
      ["default", {}, [
        enter,
        ["before", "Complex request"],
        ["command", ""],
        status,
        ["before", "Complex request"],
        review,
        ["command", "off"],
      ], []],
      ["deny", { entryApproval: "deny" }, [enter], []],
      ["approved", { entryApproval: "ask" }, [enter, review, review], [
        answer("enter"),
        answer("approve"),
      ]],
      ["feedback", { entryApproval: "allow", planReview: "ask" }, [
        enter,
        review,
        review,
      ], [
        answer("feedback", { feedback: " Add a recovery test. " }),
        answer("approve"),
      ]],
      ...[
        answer("cancel", {}, "cancel"),
        unsupported,
        { state: "deferred", interactionId: "wait" },
        answer("approve", {}, "cancel"),
        answer("feedback", { feedback: "  " }),
      ].map((
        a,
        i,
      ) => ["review" + i, { entryApproval: "allow", planReview: "ask" }, [
        enter,
        review,
      ], [a]]),
      ...["print", "json"].map(
        (mode) => [
          "headless-" + mode,
          { entryApproval: "ask" },
          [enter, review],
          [answer("enter"), answer("approve")],
          false,
          mode,
        ],
      ),
      ["unavailable-print", { entryApproval: "ask" }, [enter], [unsupported], false, "print"],
      ["form-limits", { entryApproval: "allow", planReview: "ask" }, [
        enter,
        ...[
          ["[界", 16000, ""],
          ["[", 26214, "ab"],
          ["[", 26214, "abc"],
          ["[", 32000, ""],
          ["x", 32001, ""],
          ["😀", 16001, ""],
        ].map((spec) => ["large", spec]),
      ], []],
      ["armed", {}, [
        ["hold"],
        ["command", ""],
        ["hold"],
        ["before", "Task"],
        ["context"],
        ["context", mixed],
        ["settle"],
        ["hold"],
        ["command", "off"],
        ["hold"],
      ], []],
      ["manual-race", { entryApproval: "allow" }, [
        enter,
        ["begin"],
        ["call", "edit"],
        ["race"],
        status,
        ["hold"],
      ], []],
      ["entry-route", { entryApproval: "ask" }, [["before", "Complex request"]], []],
      ["subagent", {}, [enter], [], true],
      ["selection", { entryApproval: "allow" }, [
        status,
        enter,
        ["context"],
        ["begin"],
        ["call", "edit"],
        ["turn"],
        ["context"],
        status,
        ["settle"],
        ["command", "off"],
        status,
      ], []],
      ["review-off", { entryApproval: "allow" }, [enter, review], []],
      ["idle", {}, [
        review,
        ["tool", "exit_plan_mode", { plan: " " }],
        ["command", ""],
        status,
        ["command", "off"],
      ], []],
    ]
  ) {
    const trace = [],
      hooks = new Map(),
      bus = new Map(),
      tools = new Map(),
      cmds = new Map();
    let thinking = "high",
      sel = high,
      active = ["read", "write", "enter_prewalk", "exit_plan_mode"];
    const queue = [...answers];
    const capture = cases.length === 0;
    let pause, resume, contribution;
    const classified = label === "entry-route";
    const defaults = Object.fromEntries(
      Object.entries(config.fields).map(([k, v]) => [k, v.default]),
    );
    const ctx = {
      get model() {
        return sel;
      },
      hasUI: mode === "tui",
      mode,
      scopedModels: [],
      modelRegistry: {
        getAvailable: () => [high, low],
        hasConfiguredAuth: () => true,
        find: (p, i) => [high, low].find((m) => m.id === i && m.provider === p),
      },
      sessionManager: { getSessionId: () => "oracle" },
      isIdle: () => true,
      ui: {
        setStatus: (k, v) => trace.push(["status", k, v ?? null]),
        notify: (m, t) => trace.push(["notify", m, t]),
      },
    };
    extension({
      config: { ...defaults, ...overrides },
      ui: {
        request: async (form) => {
          if (form.markdown?.length > 1000) {
            const { markdown, ...rest } = form;
            trace.push([
              "large-request",
              rest,
              Buffer.byteLength(markdown),
              createHash("sha256").update(markdown).digest("hex"),
            ]);
          } else trace.push(["request", form]);
          return queue.shift() ?? unsupported;
        },
      },
      services: {
        get: () =>
          child ? { current: { id: "child", root: "root" } } : undefined,
      },
      runtime: classified ? { classifier: {} } : {},
      turnClassification: classified
        ? {
          register(c) {
            contribution = c;
          },
          async result(id, request, ctx) {
            const p = contribution.prepare(request, ctx);
            trace.push(["classification", id, request, p]);
            return {
              answers: {
                route: { type: "choice", choice: "prewalk" },
                planner: { type: "choice", choice: "p1" },
              },
            };
          },
        }
        : undefined,
      registerCapability: (c) => {
        if (capture) registrations.capability = c;
      },
      registerTool: (t) => {
        tools.set(t.name, t);
        if (capture) registrations.tools.push(t);
      },
      registerCommand: (k, c) => {
        cmds.set(k, c);
        if (capture) {
          registrations.command = { name: k, description: c.description };
        }
      },
      on: (k, f) => {
        hooks.set(k, [...hooks.get(k) ?? [], f]);
        if (capture) registrations.hooks.push(k);
      },
      events: {
        on: (k, f) => {
          bus.set(k, f);
          if (capture) registrations.events.push(k);
        },
      },
      getThinkingLevel: () => thinking,
      setThinkingLevel: (v, o) => {
        trace.push(["thinking", v, o]);
        thinking = v;
      },
      setModel: async (m, o) => {
        trace.push(["model", m.id, o]);
        if (pause) {
          pause();
          pause = undefined;
          await new Promise((r) => {
            resume = r;
          });
        }
        sel = m;
        return true;
      },
      getActiveTools: () => active,
      setActiveTools: (t) => {
        trace.push(["tools", t]);
        active = t;
      },
    });
    const hook = async (k, e) => {
      let r;
      for (const f of hooks.get(k) ?? []) r = await f(e, ctx);
      return r;
    };
    await hook("session_start", {});
    for (const [op, a, b] of actions) {
      try {
        if (op === "race") {
          const entered = new Promise((r) => {
            pause = r;
          });
          const work = hook("turn_end", {
            message: { role: "assistant", content: [], stopReason: "toolUse" },
            toolResults: [{ toolCallId: "x", isError: false }],
          });
          await entered;
          sel = high;
          thinking = "xhigh";
          await hook("model_select", { model: high });
          resume();
          await work;
        } else if (op === "large") {
          const [str, n, suffix] = a;
          trace.push([
            "result",
            await tools.get("exit_plan_mode").execute(
              "tool",
              { plan: str.repeat(n) + suffix },
              undefined,
              undefined,
              ctx,
            ),
          ]);
        } else if (op === "hold") {
          const refusals = [];
          bus.get("felan:run-hold")({ refuse: (r) => refusals.push(r) });
          trace.push(["hold", refusals]);
        } else if (op === "before") {
          const r = await hook("before_agent_start", {
            messageType: "user",
            prompt: a,
          });
          trace.push(["before", r?.message ? [r.message] : []]);
        } else if (op === "tool") {
          trace.push([
            "result",
            await tools.get(a).execute("tool", b, undefined, undefined, ctx),
          ]);
        } else if (op === "command") await cmds.get("prewalk").handler(a, ctx);
        else if (op === "context") {
          const { messages } = await hook("context", {
            messages: a ?? [{ role: "user", timestamp: 1, content: "Task" }],
          });
          trace.push([
            "context",
            messages.map((m) =>
              m.role === "custom" ? { ...m, timestamp: 0 } : m
            ),
          ]);
        } else if (op === "begin") await hook("turn_start", {});
        else if (op === "call") {
          await hook("tool_call", { toolName: a, toolCallId: "x", input: {} });
        } else if (op === "turn") {
          await hook("turn_end", {
            message: { role: "assistant", stopReason: "toolUse", content: [] },
            toolResults: [{ toolCallId: "x", isError: false }],
          });
        } else await hook("agent_settled", {});
      } catch (e) {
        trace.push(["error", e.message]);
      }
    }
    await hook("session_shutdown", {});
    cases.push({ label, overrides, child, mode, actions, answers, trace });
  }
  await record("../src/definitions.json", registrations);
  await record("../src/prompts.json", prompts);
  await record("../src/questions.json", questions);
  await record("lifecycle.json", cases);
}
