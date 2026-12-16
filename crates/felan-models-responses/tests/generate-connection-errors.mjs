import assert from "node:assert/strict";
import { once } from "node:events";
import { readFile, writeFile } from "node:fs/promises";
import { createServer } from "node:net";

const pi = new URL(
  "../../../original/packages/agent-core/node_modules/@earendil-works/pi-ai/dist/",
  import.meta.url,
);
const { PI_AI_VERSION } = await import(new URL("utils/version.js", pi));
assert.equal(PI_AI_VERSION, "1.10.0");
assert.equal(process.version, "v22.23.4");
const matrix = JSON.parse(await readFile(new URL("matrix.json", import.meta.url), "utf8"));
const cases = [];
for (const name of ["openai-responses", "azure-openai-responses", "openai-codex-responses"]) {
  const { model, context, options } = matrix.find((row) => row.name === `${name}:full`);
  const { stream } = await import(new URL(`api/${name}.js`, pi));
  for (const kind of ["refused", "reset", "headers-timeout"]) {
    const sockets = new Set();
    const server = createServer((socket) => {
      sockets.add(socket);
      socket.once("close", () => sockets.delete(socket));
      if (kind === "reset") socket.once("data", () => socket.resetAndDestroy());
      else socket.resume();
    });
    server.listen(0, "127.0.0.1");
    await once(server, "listening");
    const { port } = server.address();
    const baseUrl = `http://127.0.0.1:${port}/v1`;
    if (kind === "refused") await new Promise((resolve) => server.close(resolve));
    try {
      const opts = {
        ...options,
        azureBaseUrl: baseUrl,
        azureApiVersion: "v1",
        timeoutMs: kind === "headers-timeout" ? 200 : 5000,
        fetch: (input, init) => {
          const url = new URL(input instanceof Request ? input.url : input);
          assert.equal(url.origin, `http://127.0.0.1:${port}`);
          return fetch(input, { ...init, redirect: "error" });
        },
      };
      const result = await stream({ ...model, baseUrl }, context, opts).result();
      assert.equal(result.stopReason, "error");
      cases.push({
        name, kind, timeoutMs: opts.timeoutMs,
        errorMessage: result.errorMessage.replace(`127.0.0.1:${port}`, "127.0.0.1:<port>"),
      });
    } finally {
      for (const socket of sockets) socket.destroy();
      if (server.listening) await new Promise((resolve) => server.close(resolve));
    }
  }
}
const target = new URL("connection-errors.json", import.meta.url);
const output = JSON.stringify(cases, null, 2) + "\n";
if (process.argv.includes("--check")) assert.equal(await readFile(target, "utf8"), output);
else await writeFile(target, output, { flag: "wx" });
console.log(`Checked ${cases.length} Pi connection error cases.`);
