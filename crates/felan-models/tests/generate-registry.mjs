import assert from "node:assert/strict";
import { mkdir, mkdtemp, rm, writeFile } from "node:fs/promises";
import { join } from "node:path";
const dir = await mkdtemp("/tmp/felan-model-registry-");
try {
  const agent = join(dir, "agent");
  await mkdir(agent);
  Object.assign(process.env, {
    HOME: dir,
    PI_CODING_AGENT_DIR: agent,
    FELAN_AGENT_DIR: agent,
    PI_OFFLINE: "1",
    FELAN_TEST_PROVIDER_KEY: "environment-fixture",
    FELAN_TEST_HEADER: "env-header",
  });
  const core =
    "../../../original/packages/agent-core/node_modules/@earendil-works/pi-coding-agent/dist/core/";
  const { PI_AI_VERSION } = await import(
    "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/utils/version.js"
  );
  assert.equal(PI_AI_VERSION, "1.10.0");
  const { ModelRuntime } = await import(core + "model-runtime.js");
  const { ModelRegistry } = await import(core + "model-registry.js");
  const { ModelsConfigSchema } = await import(core + "model-config.js");
  const { findExactModelReferenceMatch } = await import(
    core + "model-resolver.js"
  );
  await writeFile(
    new URL("../src/models.schema.json", import.meta.url),
    JSON.stringify(ModelsConfigSchema) + "\n",
  );
  const cfg = {
    providers: {
      "fixture/team": {
        api: "openai-completions",
        baseUrl: "http://localhost:12345/v1",
        apiKey: "$FELAN_TEST_PROVIDER_KEY",
        headers: { "X-Mode": "provider", "X-Env": "${FELAN_TEST_HEADER}:$$" },
        authHeader: true,
        models: [{ id: "one" }, {
          id: "a/b",
          headers: { "x-mode": "model" },
          cost: { input: 1, output: 2, cacheRead: .1, cacheWrite: .5 },
          reasoning: true,
          thinkingLevelMap: { high: "heavy" },
        }],
        modelOverrides: {
          "a/b": {
            name: "Override",
            maxTokens: 900,
            cost: { output: 3 },
            headers: { "X-Mode": "override" },
            thinkingLevelMap: { max: "max" },
          },
        },
      },
      "fixture-stored": {
        baseUrl: "http://localhost:12345/v1",
        api: "openai-completions",
        apiKey: "unused-fixture",
        headers: { "X-Env": "${FELAN_TEST_HEADER}" },
        models: [{ id: "stored" }],
      },
      "fixture-no-key": {
        baseUrl: "http://localhost:12345/v1",
        api: "openai-completions",
        models: [{ id: "bare" }],
      },
    },
  };
  const credentials = {
    "fixture-stored": {
      type: "api_key",
      key: "$STORED",
      env: { STORED: "stored-fixture", FELAN_TEST_HEADER: "stored-header" },
    },
  };
  const modelsPath = join(agent, "models.json"),
    authPath = join(agent, "auth.json");
  await writeFile(modelsPath, "\ufeff// models\n" + JSON.stringify(cfg));
  await writeFile(authPath, "\ufeff" + JSON.stringify(credentials));
  const rt = await ModelRuntime.create({
    modelsPath,
    authPath,
    refreshOnCreate: false,
  });
  const registry = new ModelRegistry(rt);
  const models = registry.getAll().filter((m) =>
    Object.hasOwn(cfg.providers, m.provider)
  );
  const auth = await Promise.all(
    models.map((m) => registry.getApiKeyAndHeaders(m)),
  );
  const refs = ["FIXTURE/TEAM/A/B", " a/b ", "fixture-stored/stored", "absent"];
  const resolutions = refs.map((ref) =>
    findExactModelReferenceMatch(ref, models)?.id ?? null
  );
  const changedCredentials = {
    "fixture-stored": {
      type: "api_key",
      key: "new-stored-fixture",
      env: { FELAN_TEST_HEADER: "new-header" },
    },
  };
  await writeFile(authPath, JSON.stringify(changedCredentials));
  const stored = models.find((m) => m.id === "stored");
  const changed = await registry.getApiKeyAndHeaders(stored);
  const missing = await registry.streamSimple(
    models.find((m) => m.id === "bare"),
    { messages: [] },
  ).result();
  missing.timestamp = 0;
  missing.durationMs = 0;
  const streamFn = await import(
    "../../../original/packages/agent-core/node_modules/@earendil-works/pi-agent-core/dist/stream-fn.js"
  );
  streamFn.setDefaultStreamFn(undefined);
  let missingDefault;
  try {
    streamFn.getDefaultStreamFn();
  } catch (e) {
    missingDefault = e.message;
  }
  await writeFile(
    new URL("registry.json", import.meta.url),
    JSON.stringify(
      {
        cfg,
        credentials,
        models,
        auth,
        refs,
        resolutions,
        changedCredentials,
        changed,
        missing,
        missingDefault,
      },
      null,
      2,
    ) + "\n",
  );
} finally {
  await rm(dir, { recursive: true, force: true });
}
