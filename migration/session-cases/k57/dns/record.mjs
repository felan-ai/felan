import assert from "node:assert/strict";
import dns from "node:dns";
import { readFile, writeFile } from "node:fs/promises";
import { createRequire, syncBuiltinESMExports } from "node:module";

assert.equal(process.version, "v22.23.4");
const require = createRequire(import.meta.url);
const { DNSException } = require("internal/errors");
const uv = process.binding("uv");
for (const name of ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY", "http_proxy", "https_proxy", "all_proxy"]) {
  process.env[name] = "";
}
const root = new URL("../../../../", import.meta.url);
const pi = new URL("original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/", root);
const { PI_AI_VERSION } = await import(new URL("utils/version.js", pi));
assert.equal(PI_AI_VERSION, "1.10.0");
const { withCauseDetail } = await import(new URL("utils/error-body.js", pi));
const { postJsonRequest } = await import(new URL("api/json-request.js", pi));
const matrix = JSON.parse(await readFile(new URL("crates/felan-models-responses/tests/matrix.json", root), "utf8"));
let active;
let lookupCount = 0;
const originalLookup = dns.lookup;
dns.lookup = (hostname, options, callback) => {
  assert.equal(hostname, active.hostname);
  if (typeof options === "function") callback = options;
  lookupCount++;
  const error = new DNSException(active.errno, "getaddrinfo", hostname);
  process.nextTick(callback, error);
};
syncBuiltinESMExports();
const responses = [];
const json = [];
try {
  for (const [code, errno] of [["ENOTFOUND", uv.UV_EAI_NONAME], ["EAI_AGAIN", uv.UV_EAI_AGAIN]]) {
    for (const hostname of ["offline.invalid", "retry.invalid"]) {
      active = { hostname, errno };
      const baseUrl = `http://${hostname}/v1`;
      const offlineFetch = (input, init) => {
        const url = new URL(input instanceof Request ? input.url : input);
        assert.equal(url.hostname, hostname);
        assert.equal(url.protocol, "http:");
        return fetch(input, { ...init, redirect: "error" });
      };
      for (const name of ["openai-responses", "azure-openai-responses", "openai-codex-responses"]) {
        const { model, context, options } = matrix.find((row) => row.name === `${name}:full`);
        const { stream } = await import(new URL(`api/${name}.js`, pi));
        const before = lookupCount;
        const result = await stream({ ...model, baseUrl }, context, {
          ...options, fetch: offlineFetch, azureBaseUrl: baseUrl, azureApiVersion: "v1",
          maxRetries: 0, timeoutMs: 5000,
        }).result();
        assert.equal(result.stopReason, "error");
        assert.ok(lookupCount > before);
        responses.push({ name, code, hostname, errorMessage: result.errorMessage });
      }
      const { model } = matrix[0];
      const before = lookupCount;
      let failed = false;
      try {
        await postJsonRequest("fixture", `${baseUrl}/json`, model, {}, {
          apiKey: "fixture-only", fetch: offlineFetch, maxRetries: 0, timeoutMs: 5000,
        });
      } catch (error) {
        failed = true;
        assert.ok(lookupCount > before);
        json.push({ code, hostname, rawMessage: error.message, errorMessage: withCauseDetail(error) });
      }
      assert.ok(failed);
    }
  }
} finally {
  dns.lookup = originalLookup;
  syncBuiltinESMExports();
}
for (const [path, cases] of [
  ["crates/felan-models-responses/tests/dns-errors.json", responses],
  ["crates/felan-models/tests/dns-errors.json", json],
]) {
  const target = new URL(path, root);
  const output = JSON.stringify(cases, null, 2) + "\n";
  if (process.argv.includes("--check")) assert.equal(await readFile(target, "utf8"), output);
  else await writeFile(target, output, { flag: "wx" });
}
console.log(`Checked ${responses.length} Responses and ${json.length} JSON DNS cases, ${lookupCount} offline lookups.`);
