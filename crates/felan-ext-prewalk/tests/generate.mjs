import {
  access,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import { collect } from "./cases.mjs";
const base = new URL("../../../original/packages/ext-prewalk/dist/", import.meta.url);
const dir = await mkdtemp("/tmp/felan-prewalk-oracle-");
async function record(name, value) {
  const file = new URL(name, import.meta.url),
    data = JSON.stringify(value, null, 2) + "\n";
  if (process.argv.includes("--write")) await writeFile(file, data);
  else if (await readFile(file, "utf8") !== data) {
    throw Error(`Stale fixture: ${name}`);
  }
}
try {
  for (
    const key of ["HOME", "TMPDIR", "FELAN_AGENT_DIR", "PI_CODING_AGENT_DIR"]
  ) {
    process.env[key] = `${dir}/${key}`;
    await mkdir(process.env[key]);
  }
  if (
    await Promise.all(
      ["extension.js", "../../agent-core/dist/index.js"].map((p) =>
        access(new URL(p, base)).then(() => true, () => false)
      ),
    ).then((a) => a.every(Boolean))
  ) {
    await collect((n) => import(new URL(n + ".js", base)), record);
  } else console.warn("SKIP: ext-prewalk or agent-core dist missing.");
} catch (error) {
  if (
    error.code !== "ERR_MODULE_NOT_FOUND" || !error.message.includes("/dist/")
  ) throw error;
  console.warn("SKIP: built TypeScript dependency missing: " + error.message);
} finally {
  await rm(dir, { recursive: true, force: true });
}
