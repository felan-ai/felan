export async function recordUi(root, record) {
  const { createContextViewUiHost } = await import(new URL("ui.js", root));
  const { createUnavailableExtensionUi } = await import(
    new URL("../../agent-core/dist/index.js", root)
  );
  const base = {
    breakdown: {
      systemPrompt: 1,
      systemTools: 2,
      extensions: 3,
      contextFiles: 4,
      skills: 5,
      memory: 6,
      messages: 7,
      other: 8,
      available: 64,
    },
    usedTokens: 36,
    contextWindow: 100,
    usagePercent: 36,
    estimated: true,
    systemToolCount: 1,
    extensionToolCount: 12,
    contextFileCount: 1,
    skillCount: 12,
    memory: { summary: 1, index: 2, schema: 3, recalls: 4 },
    extensionDetails: Array.from(
      { length: 12 },
      (_, i) => ({ label: `extension-${i}`, toolCount: 1, tokens: i }),
    ),
    skillDetails: Array.from(
      { length: 12 },
      (_, i) => ({ label: `skill-${i}`, tokens: i, promptVisible: i !== 0 }),
    ),
    modelLabel: "Test model",
  };
  const cases = [
    ["full", {}],
    ["labels", {
      modelLabel: "<script>x</script> [link](javascript:alert(1))\u001b",
      extensionDetails: [{
        label: "name|forged\n# heading",
        toolCount: 2,
        tokens: 9,
      }],
    }],
    ["unknown", { contextWindow: null, usagePercent: null, modelLabel: null }],
    ...([6.204411764705883, 9.96, 10.4, 99.6, 0, 0.01, 2.25, 10.5].map(
      (x) => ["precision", { usagePercent: x }],
    )),
    ["large-tokens", { usedTokens: 1250, contextWindow: 1_250_000 }],
    ["oversized", {}],
    ["partial", { skillDetailsTotal: 13 }],
    ["unavailable", {}],
    ["pre-abort", {}],
    ["stale", {}],
    ["abort-late", {}],
    ["close-error", {}],
  ];
  const rows = [];
  for (const [name, patch] of cases) {
    const report = { ...base, ...patch };
    if (name === "oversized") report.modelLabel = "x".repeat(256 * 1024);
    const calls = [];
    let opt, doc, error, actionError, finish;
    const controller = new AbortController();
    if (name === "pre-abort") controller.abort();
    const handle = {
      async close() {
        calls.push("close");
        if (name === "close-error") throw Error("close failed");
      },
    };
    const ui = {
      async present(d, o) {
        calls.push("present");
        doc = d;
        opt = o;
        if (name === "abort-late") {
          return new Promise((resolve) => {
            finish = resolve;
          });
        }
        return handle;
      },
    };
    const host = createContextViewUiHost(
      name === "unavailable" ? createUnavailableExtensionUi() : ui,
    );
    const work = host.show(report, controller.signal).catch((e) => {
      error = e.message;
    });
    if (name === "abort-late") {
      controller.abort();
      finish(handle);
    } else if (opt) {
      await Promise.resolve();
      const action = {
        elementId: doc.id,
        revision: 1,
        actionId: "close",
        outcome: "cancel",
        values: {},
      };
      if (name === "stale") {
        try {
          await opt.onAction({ ...action, revision: 2 }, {
            requestId: "bad",
            signal: controller.signal,
          });
        } catch (e) {
          actionError = e.message;
        }
      }
      await opt.onAction(action, {
        requestId: "close",
        signal: controller.signal,
      });
    }
    await work;
    rows.push({ name, patch, doc, calls, error, actionError });
  }
  await record("./ui.json", { base, rows });
}
