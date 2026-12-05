const text = { type: "text", text: "Untrusted description" };
const png = { type: "image", data: "iVBORw0KGgo=", mimeType: "image/png" };
const req = {
  action: "generate",
  provider: "fake",
  model: "draw",
  prompt: "A tree",
};
const cost = { input: 1, output: 2, cacheRead: 0, cacheWrite: 0, total: 3 };
export const model = {
  type: "image",
  provider: "fake",
  id: "draw",
  name: "Offline",
  api: "fake-images",
  input: ["text", "image"],
  output: ["text", "image"],
  cost,
  headers: { private: "unused" },
};
export const response = { stopReason: "stop", output: [text, png] };
const usage = {
  input: 10,
  output: 20,
  cacheRead: 0,
  cacheWrite: 0,
  totalTokens: 30,
  reasoning: 1,
  cacheWrite1h: 2,
  cost,
};
const questions = {
  route: {
    type: "choice",
    instructions: "Choose",
    criteria: { a: "A", b: "B" },
  },
  relevant: {
    type: "bool",
    instructions: "Relevant?",
    criteria: { true: "Yes", false: "No" },
  },
  quality: {
    type: "score",
    instructions: "Quality?",
    criteria: ["Low", "High"],
  },
};
export const answers = {
  quality: { type: "score", score: 2, confidence: 0.9 },
  relevant: { type: "bool", probability: 0.8 },
  route: {
    type: "choice",
    choice: "a",
    probabilities: { a: 0.7, b: 0.3 },
    confidence: 0.7,
  },
};
export function cases() {
  const rows = [];
  const add = (name, settings) => rows.push({ name, ...settings });
  for (const classifier of [false, true]) {
    for (
      const discovery of [null, ["ok"], ["err", "ok"], ["none", "ok"], [
        "none",
        "err",
      ], ["none", "none"]]
    ) {
      add(`registration-${classifier}-${discovery}`, {
        classifier,
        discovery,
        starts: 2,
      });
    }
  }
  add("overlapping-starts", {
    discovery: ["none", "ok"],
    starts: 2,
    overlap: true,
  });
  const image = (name, input, extra = {}) =>
    add(name, { discovery: ["ok"], tool: "generate_images", input, ...extra });
  image("list", { action: "list" });
  image("generated", req, { response: { ...response, usage }, repeat: 2 });
  image("reference", { ...req, referencePaths: ["ref.png"] });
  image("unpriced", req, {
    model: {
      ...model,
      cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0 },
    },
    response: {
      ...response,
      usage: {
        ...usage,
        cost: { input: 0, output: 0, cacheRead: 0, cacheWrite: 0, total: 0 },
      },
    },
  });
  image("invalid-usage", req, {
    response: { ...response, usage: { ...usage, input: -1 } },
  });
  for (
    const path of [
      "https://private.invalid/image",
      "file:///private/image",
      "Kustom:something",
      "C:/image",
      "C:\\image",
      "data:image/png;base64,abc",
      "//remote/image",
      "\\\\remote\\image",
      "../secret",
      "dir/../../secret",
      "dir\\..\\secret",
      "nul\0path",
      " \uFEFF",
    ]
  ) image(`path-${rows.length}`, { ...req, referencePaths: [path] });
  for (
    const input of [
      { action: "generate" },
      { ...req, prompt: " " },
      { ...req, apiKey: "forbidden" },
      { ...req, endpoint: "x" },
      { ...req, headers: {} },
      { action: "list", prompt: "x" },
      { ...req, referencePaths: [42] },
      { action: null },
    ]
  ) image(`invalid-image-${rows.length}`, input);
  for (const d of ["none", "err", "abort"]) {
    image(`discover-${d}`, req, { discovery: ["ok", d] });
  }
  image("text-only-model", { ...req, referencePaths: ["ref.png"] }, {
    model: { ...model, input: ["text"] },
  });
  for (const read of ["fail", "bad"]) {
    image(`reference-${read}`, { ...req, referencePaths: ["x"] }, { read });
  }
  for (
    const block of [
      { ...png, data: "%%%" },
      { ...png, mimeType: "image/jpeg" },
      { ...png, data: "PHN2Zy8+" },
      { ...png, data: "YWJ=" },
      { ...png, data: "" },
      { type: "thinking", thinking: "x" },
    ]
  ) {
    image(`invalid-output-${rows.length}`, req, {
      response: { ...response, output: [png, block] },
    });
  }
  for (
    const [name, extra] of Object.entries({
      empty: { response: { ...response, output: [text] } },
      providerError: { providerError: true },
      aborted: { response: { ...response, stopReason: "aborted" } },
      failed: { response: { ...response, stopReason: "error" } },
      preAbort: { abort: "before" },
      lateAbort: { abort: "generate" },
      collision: { storage: "collision" },
      rollback: {
        storage: "fail",
        response: { ...response, output: [png, png] },
      },
      cancelWrite: { storage: "abort" },
    })
  ) image(name, req, extra);
  const classify = (name, input, extra = {}) =>
    add(name, { classifier: true, tool: "classify", input, ...extra });
  const valid = { state: { evidence: 1 }, questions };
  classify("all-judgments", valid, {
    discovery: ["ok"],
    evaluation: {
      answers,
      metadata: {
        provider: "fake",
        model: "judge",
        elapsedMs: 17,
        usage: { requests: 1, inputTokens: 10, outputTokens: 2, costUsd: 0.2 },
      },
    },
  });
  classify("pi-bridge", valid, { native: true });
  classify("no-metadata", valid);
  for (
    const q of [
      {},
      { q: {} },
      { q: { ...questions.route, criteria: { a: "A" } } },
      { q: { ...questions.route, instructions: "" } },
      { q: { ...questions.relevant, criteria: { true: "Yes" } } },
      { q: { ...questions.quality, criteria: [1, 2] } },
      {
        q: {
          ...questions.relevant,
          criteria: { true: "Y", false: "N", extra: "bad" },
        },
      },
      { q: { ...questions.route, id: "extra" } },
      { ["🙂".repeat(65)]: questions.quality },
      { q: { ...questions.quality, instructions: "界".repeat(1366) } },
    ]
  ) classify(`bad-questions-${rows.length}`, { state: {}, questions: q });
  for (
    const input of [{ ...valid, apiKey: "extra" }, { state: [], questions }]
  ) classify(`bad-request-${rows.length}`, input);
  const ids = ["__proto__", "constructor", "toString"];
  classify("reserved", {
    state: {},
    questions: Object.fromEntries(ids.map((k) => [k, questions.relevant])),
  }, {
    evaluation: {
      answers: Object.fromEntries(ids.map((k) => [k, answers.relevant])),
    },
  });
  for (
    const [name, extra] of Object.entries({
      deny: { deny: true },
      classifierError: { providerError: true },
      missing: { evaluation: { answers: {} } },
      badChoice: {
        evaluation: {
          answers: { ...answers, route: { ...answers.route, choice: "bad" } },
        },
      },
      badConfidence: {
        evaluation: {
          answers: {
            ...answers,
            quality: { ...answers.quality, confidence: 2 },
          },
        },
      },
      earlyCancel: { abort: "before" },
      lateCancel: { abort: "classify" },
    })
  ) classify(name, valid, extra);
  return rows;
}
