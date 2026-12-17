import { existsSync, mkdtempSync, mkdirSync, rmSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { createHash } from "node:crypto";
const dir = new URL("../../../original/apps/daemon/dist/remote/", import.meta.url);
if (!existsSync(new URL("text.js", dir))) {
  console.warn("SKIP: build the TypeScript daemon before recording");
  process.exit(0);
}
const root = mkdtempSync("/tmp/felan-remote-content-");
process.env.HOME = join(root, "home");
process.env.FELAN_AGENT_DIR = join(root, "agent");
try {
  for (const d of [process.env.HOME, process.env.FELAN_AGENT_DIR, join(root, "runtime")]) mkdirSync(d);
  const { RemoteTextSanitizer } = await import(new URL("text.js", dir));
  const { publishableChange, publishedTaskDetails, publishedSession } = await import(new URL("content.js", dir));
  const id = "01900000-0000-7000-8000-000000000001";
  const secret = createHash("sha256").update("remote-content-fixture").digest("hex").slice(0, 32);
  const streams = [["Hello 🌍 ", "step"], ["fln_", `pat_${secret}`, " end"], ["Bear", "er ", secret, "; ok"], ["?co", "de=", "yes &state=ok"], ['credentials: "', "quoted secret", '"!'], ["sk-abc", "de", "fgh", "ij 🔐"], ["last sk-"]].map((chunks) => {
    const state = new RemoteTextSanitizer();
    let offset = 0;
    const ops = chunks.map((text) => {
      const event = { v: 1, session: id, stream: { message: "m", id: "s", kind: "assistant", offset }, text };
      offset += Array.from(text).length;
      return { event, expected: state.push(event) ?? null };
    });
    return { ops, end: state.finish(id, "m") };
  });
  const changes = [{ type: "metadata.updated", title: `fln_pat_${secret}`, state: "open", residency: "warm" }, { type: "run.updated", run: { state: "running", id: "run", origin: { kind: "web", user: id, command: id } } }, { type: "message.completed", message: { id: "m", entryId: "e", role: "assistant", content: [{ type: "text", text: `Bearer ${secret}` }], timestamp: 12 } }].map((input) => ({ input, result: publishableChange(input) }));
  const tasks = [{ id: "T-ABC123", title: "Task", status: "pending", blockedBy: [], result: `sk-${secret}`, createdAt: "2026-03-04T00:00:00.000Z" }];
  const session = { session: id, cwd: "/test/project", home: "/test/user", shared: true, title: "Project", run: { state: "idle" }, state: "open", tasks, skills: [{ name: "a", filePath: "/test/user/skills/a/SKILL.md", description: "helper", scope: "user" }], processes: [] };
  writeFileSync(new URL("fixtures/content.json", import.meta.url), JSON.stringify({ streams, changes, tasks, details: publishedTaskDetails(tasks), session, row: publishedSession(session) }, null, 2) + "\n");
} finally {
  rmSync(root, { recursive: true, force: true });
}
