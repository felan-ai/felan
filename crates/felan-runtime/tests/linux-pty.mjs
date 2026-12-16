import { readdirSync, readFileSync, readlinkSync } from "node:fs";
import { HostAgentRuntime } from "../../../original/packages/agent-core/dist/host-agent-runtime.js";
const r = new HostAgentRuntime(process.cwd(), {
  sessionStorageRoot: process.cwd(),
  agentStorageRoot: process.cwd(),
});
const opts = { shellFlavor: "posix", login: false };
function slaves() {
  return readdirSync("/proc/self/fd").filter((fd) => {
    try {
      return /^\/dev\/pts\/\d+$/.test(readlinkSync("/proc/self/fd/" + fd));
    } catch (e) {
      if (e.code === "ENOENT") return false;
      throw e;
    }
  });
}
async function run(command) {
  const h = await r.terminals.startShell(command, opts);
  try {
    const deadline = Date.now() + 15000;
    let offset = 0;
    while (Date.now() < deadline) {
      const s = await h.read(offset, { waitMs: 1000 });
      offset = s.nextOffset;
      if (!s.running) {
        return [
          offset,
          s.exitCode,
          Buffer.from((await h.read(0, { maxBytes: 80 })).output).toString(
            "hex",
          ),
        ];
      }
    }
    throw Error("timed out waiting for PTY exit");
  } finally {
    await h.dispose();
  }
}
const cmd = process.argv[2];
const before = slaves();
const runs = [
  await run(cmd),
  await run(cmd),
  ...await Promise.all([run(cmd), run(cmd)]),
];
const h = await r.terminals.startShell("exec sleep 30", opts);
let flags;
try {
  flags = slaves().filter((fd) => !before.includes(fd)).map((fd) =>
    Boolean(
      parseInt(
        readFileSync(`/proc/self/fdinfo/${fd}`, "utf8").match(
          /^flags:\s+([0-7]+)$/m,
        )[1],
        8,
      ) & 0o2000000,
    )
  );
} finally {
  await h.dispose();
  await h.dispose();
}
console.log(
  JSON.stringify([
    runs,
    flags,
    JSON.stringify(before) === JSON.stringify(slaves()),
  ]),
);
