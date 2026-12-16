import {
  access,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import crypto from "node:crypto";
import assert from "node:assert/strict";
import { syncBuiltinESMExports } from "node:module";
import { answers, cases, model, response } from "./cases.mjs";

const temp = await mkdtemp("/tmp/felan-model-tools-oracle-");
async function record(path, text) {
  const file = new URL(path, import.meta.url);
  if (process.argv.includes("--write")) await writeFile(file, text);
  else if (await readFile(file, "utf8") !== text) {
    throw Error(`Oracle differs: ${path}`);
  }
}
try {
  for (
    const [key, dir] of Object.entries({
      HOME: "home",
      FELAN_AGENT_DIR: "agent",
      PI_CODING_AGENT_DIR: "pi",
      TMPDIR: "tmp",
    })
  ) {
    process.env[key] = `${temp}/${dir}`;
    await mkdir(process.env[key]);
  }
  const root = new URL(
    "../../../original/packages/ext-model-tools/dist/",
    import.meta.url,
  );
  const dist = new URL("extension.js", root);
  if (
    !(await Promise.all(
      [dist, new URL("../../agent-core/dist/index.js", root)].map((url) =>
        access(url).then(() => true, () => false)
      ),
    )).every(Boolean)
  ) console.warn("SKIP: ext-model-tools or agent-core dist is missing.");
  else {
    let uuid = 0;
    crypto.randomUUID = () =>
      `00000000-0000-4000-8000-${String(++uuid).padStart(12, "0")}`;
    syncBuiltinESMExports();
    const ext = (await import(dist)).default;
    const { createPiClassifier, MODELS_SERVICE } = await import(
      new URL("../../agent-core/dist/index.js", root)
    );
    assert.deepEqual(ext.serviceRequirements, { optional: [MODELS_SERVICE] });
    const { imageFormat, decodeImage } = await import(
      new URL("image-data.js", root)
    );
    const formats = [];
    for (
      const data of [
        [137, 80, 78, 71, 13, 10, 26, 10],
        [255, 216, 255, 224],
        "GIF89a",
        "GIF87a",
        "RIFF0000WEBP",
        "BM000000000000",
        "",
        "<svg/>",
        "not an image",
        "GIF",
        "RIFF0000WAVE",
        "BM",
      ]
    ) {
      const bytes = Buffer.from(data), b64 = bytes.toString("base64");
      try {
        const format = imageFormat(bytes);
        formats.push({
          b64,
          format,
          decoded: decodeImage(b64, format.mimeType).bytes.toString("base64"),
        });
      } catch (e) {
        formats.push({ b64, error: e.message });
      }
    }
    await record("./formats.json", JSON.stringify(formats, null, 2) + "\n");
    const definitions = {}, rows = [];
    for (const settings of cases()) {
      uuid = 0;
      const { discovery, tool, input } = settings;
      let calls = 0, writes = 0, controller = new AbortController();
      const log = [], tools = new Map(), hooks = new Map();
      const models = {
        classifier: {
          classify() {
            throw Error("wrong classifier");
          },
        },
        async getAvailableOfType(type, provider, options) {
          log.push([
            "discover",
            type,
            provider ?? null,
            Boolean(options?.signal),
          ]);
          const step = discovery[Math.min(calls++, discovery.length - 1)];
          if (step === "err") throw Error("private");
          if (step === "abort") controller.abort();
          return step === "ok" ? [settings.model ?? model] : [];
        },
        async generateImages(ref, ctx, options) {
          log.push(["generate", ref, ctx, Boolean(options.signal)]);
          if (settings.abort === "generate") controller.abort();
          if (settings.providerError) throw Error("private");
          return settings.response ?? response;
        },
      };
      let evaluation = settings.evaluation ?? { answers };
      const judge = {
        type: "classifier",
        api: "typesafe-system-one",
        provider: "fake",
        id: "judge",
        cost: { input: 0, output: 0 },
      };
      const piClassifier = settings.native &&
        createPiClassifier({
          async classify(model, request, options) {
            assert.equal(model, judge);
            assert.deepEqual(JSON.parse(JSON.stringify(request)), input);
            assert.equal(options.timeoutMs, 20000);
            assert.equal(options.maxRetries, 0);
            assert.equal(options.signal, controller.signal);
            return {
              stopReason: "stop",
              answers,
              usage: { input: 10, output: 2, cost: { total: 0 } },
            };
          },
        }, judge);
      const classifier = {
        canEvaluate() {
          log.push(["admit"]);
          return !settings.deny;
        },
        async classify(state, questions, signal) {
          log.push(["classify", state, questions, Boolean(signal)]);
          if (settings.abort === "classify") controller.abort();
          if (settings.providerError) throw Error("private");
          if (piClassifier) {
            evaluation = await piClassifier.classify(state, questions, signal);
          }
          return evaluation;
        },
      };
      const storage = {
        root: "/session",
        async mkdir(path, opts) {
          log.push(["mkdir", path, Boolean(opts?.recursive)]);
          if (!opts && settings.storage === "collision") {
            throw Error("collision");
          }
        },
        async writeFile(path, data) {
          log.push(["write", path, Buffer.from(data).toString("base64")]);
          writes++;
          if (settings.storage === "fail" && writes === 2) {
            throw Error("private");
          }
          if (settings.storage === "abort") controller.abort();
        },
        async remove(path, opts) {
          log.push(["remove", path, opts.recursive]);
        },
      };
      const runtime = {
        classifier: settings.classifier ? classifier : undefined,
        storage(scope) {
          log.push(["storage", scope]);
          return storage;
        },
        async readFile(path) {
          log.push(["read", path]);
          if (settings.read === "fail") throw Error("private");
          return Buffer.from(
            settings.read === "bad" ? "YmFk" : "iVBORw0KGgo=",
            "base64",
          );
        },
      };
      await ext({
        runtime,
        services: {
          get(contract) {
            assert.equal(contract, MODELS_SERVICE);
            return discovery ? models : undefined;
          },
        },
        registerTool(t) {
          log.push(["tool", t.name]);
          definitions[t.name] = t;
          tools.set(t.name, t);
        },
        on(event, fn) {
          log.push(["on", event]);
          hooks.set(event, fn);
        },
      });
      if (hooks.size && settings.starts) {
        const start = () =>
          hooks.get("session_start")({
            type: "session_start",
            reason: "startup",
          }, {});
        if (settings.overlap) await Promise.all([start(), start()]);
        else for (let i = 0; i < settings.starts; i++) await start();
      }
      const results = [];
      if (tool) {
        if (settings.abort === "before") controller.abort();
        for (let i = 0; i < (settings.repeat ?? 1); i++) {
          try {
            const old = Date.now;
            Date.now = () => 500;
            try {
              results.push(
                await tools.get(tool).execute("case", input, controller.signal),
              );
            } finally {
              Date.now = old;
            }
          } catch (e) {
            results.push({ error: e.message });
          }
        }
      }
      rows.push({
        settings: {
          ...settings,
          ...(tool === "classify" ? { evaluation } : {}),
          ...(discovery
            ? {
              model: settings.model ?? model,
              response: settings.response ?? response,
            }
            : {}),
        },
        log,
        results,
      });
    }
    await record(
      "../src/definitions.json",
      JSON.stringify(definitions, null, 2) + "\n",
    );
    await record(
      "./cases.jsonl",
      rows.map((r) => JSON.stringify(r)).join("\n") + "\n",
    );
  }
} finally {
  await rm(temp, { recursive: true, force: true });
}
