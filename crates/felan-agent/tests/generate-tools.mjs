import { writeFile } from "node:fs/promises";
import { runToolCall } from "../../../original/packages/agent-core/node_modules/@earendil-works/pi-agent-core/dist/agent-loop.js";
Object.defineProperty(performance, "now", { value: () => 8 });
const object = (properties, required = [], extra = {}) => ({
  type: "object",
  properties,
  required,
  ...extra,
});
const s = { type: "string" }, i = { type: "integer" }, b = { type: "boolean" };
const cases = [
  [
    "nested coercion and single-item arrays",
    object({
      arr: { type: "array", items: object({ n: i, yes: b, unused: s }) },
      must: s,
    }, ["must"]),
    { arr: { n: "0x10", yes: "TRUE", unused: null }, must: null },
  ],
  [
    "primitive union types",
    object({
      nullable: { type: ["integer", "null"] },
      str: { type: ["string", "boolean"] },
      no: { type: ["boolean", "number"] },
    }),
    { nullable: "10", str: 12, no: "false" },
  ],
  [
    "local ref and tuple",
    object(
      {
        arr: { type: "array", prefixItems: [b, i], items: s },
        n: { $ref: "#/$defs/number" },
      },
      [],
      { $defs: { number: i } },
    ),
    { arr: ["0", "-3.1", 2], n: "3n" },
  ],
  [
    "anyOf and enum coercion",
    object({
      x: { anyOf: [b, i] },
      v: { enum: [true, 10] },
      tag: { const: 20 },
    }),
    { x: "42", v: "10", tag: "20" },
  ],
  ["non-number strings stay invalid", object({ x: i }), { x: "5.2n" }],
  [
    "negative validation by field",
    object(
      {
        list: {
          type: "array",
          minItems: 2,
          items: object({ v: { type: "string", minLength: 3 } }, ["v"], {
            additionalProperties: false,
          }),
        },
        age: { type: "number", maximum: 4 },
        name: { enum: ["a", "b"] },
      },
      ["missing", "list"],
      { additionalProperties: false },
    ),
    { name: "c", list: [{ v: "😊", extra: true }], age: 8, unknown: 1 },
  ],
  [
    "pattern-property coercion",
    object({ x: s }, [], {
      patternProperties: { "^n": i },
      additionalProperties: b,
    }),
    { x: 2, n1: "8", extra: "0" },
  ],
  [
    "closest union diagnostic",
    object({
      entry: {
        anyOf: [
          object({ path: s }, ["path"]),
          object({ command: s, limit: { type: "number" } }, [
            "command",
            "limit",
          ]),
        ],
      },
    }),
    { entry: { command: "x", limit: "invalid" } },
  ],
  [
    "tagged union diagnostic",
    object({
      entry: {
        oneOf: [
          object({ kind: { const: "a" }, n: i }, ["kind", "n"]),
          object({ kind: { const: "b" }, t: s }, ["kind", "t"]),
        ],
      },
    }),
    { entry: { kind: "z" } },
  ],
  [
    "dangling reference leaves other properties usable",
    object({ n: i, dangling: { $ref: "#/$defs/missing" } }),
    { n: "7" },
  ],
  [
    "dangling reference used",
    object({ n: i, dangling: { $ref: "#/$defs/missing" } }),
    { dangling: 7 },
  ],
  [
    "invalid local ref target",
    object({ n: { $ref: "#/$defs/myInteger" } }, [], {
      $defs: { myInteger: i },
    }),
    { n: "no" },
  ],
  ["external tools override context", object({ v: i }), { v: "3" }, {
    override: true,
  }],
  ["pre-aborted nested call", object({ v: i }), { v: "3" }, { abort: true }],
  ["nested before hook throws", object({ v: i }), { v: "3" }, {
    beforeThrows: true,
  }],
  ["await partials before final hook", object({ v: i }), { v: "3" }, {
    partial: true,
  }],
];
const results = [];
for (const [name, parameters, args, options = {}] of cases) {
  const controller = new AbortController();
  if (options.abort) controller.abort();
  const actions = [];
  const tool = {
    name: "nested",
    label: "nested",
    description: "nested",
    parameters,
    async execute(id, args, signal, update) {
      actions.push({ execute: args });
      if (options.partial) update({ content: [], details: 1 });
      return { content: [], details: args };
    },
  };
  const call = { type: "toolCall", id: "n", name: tool.name, arguments: args };
  const outcome = await runToolCall(call, {
    context: { messages: [], tools: options.override ? [] : [tool] },
    tools: options.override ? [tool] : undefined,
    assistantMessage: { role: "assistant", content: [call] },
    signal: controller.signal,
    beforeToolCall({ args }) {
      actions.push({ before: args });
      if (options.beforeThrows) throw new Error("before failed");
    },
    async onUpdate(partial) {
      actions.push({ partial });
      await Promise.resolve();
      actions.push("settled");
    },
    afterToolCall() {
      actions.push("after");
    },
  });
  results.push({ name, parameters, call, options, actions, outcome });
}
await writeFile(
  new URL("tool-cases.json", import.meta.url),
  JSON.stringify(results, null, 2) + "\n",
);
