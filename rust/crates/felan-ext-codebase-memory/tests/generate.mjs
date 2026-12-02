import {
  access,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from 'node:fs/promises';
import { cases, collect } from './cases.mjs';
import { validationCases } from './catalog.mjs';
const temp = await mkdtemp('/tmp/felan-codebase-memory-oracle-');
async function record(path, value) {
  const file = new URL(path, import.meta.url),
    bytes = JSON.stringify(value, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(file, bytes);
  else if (await readFile(file, 'utf8') !== bytes) {
    throw Error(`Stale fixture: ${path}`);
  }
}
try {
  for (
    const [key, dir] of Object.entries({
      HOME: 'home',
      FELAN_AGENT_DIR: 'agent',
      PI_CODING_AGENT_DIR: 'pi',
      TMPDIR: 'tmp',
    })
  ) {
    process.env[key] = `${temp}/${dir}`;
    await mkdir(process.env[key]);
  }
  const entry = new URL(
    '../../../../packages/ext-codebase-memory/dist/runtime.js',
    import.meta.url,
  );
  if (!await access(entry).then(() => true, () => false)) {
    console.warn('SKIP: ext-codebase-memory dist is missing.');
  } else {
    const { createCodebaseMemoryExtension, CODEBASE_MEMORY_CONFIG } =
      await import(entry);
    const runs = [];
    const definitions = {};
    for (const spec of cases) {
      const logs = [];
      const run = await collect(
        createCodebaseMemoryExtension({
          log: (level, message, fields) =>
            logs.push({ level, message, fields }),
        }),
        spec,
      );
      const mode = spec.config?.mode ?? 'curated';
      const registration = run.tools.length ? mode : 'disabled';
      const { tools, capabilities: cs, commands, hooks, ...behavior } = run;
      const def = { tools, capabilities: cs, commands, hooks };
      if (
        definitions[registration] &&
        JSON.stringify(def) !== JSON.stringify(definitions[registration])
      ) throw Error('inconsistent registration');
      definitions[registration] = def;
      runs.push({ ...behavior, registration, logs });
    }
    await record(
      'validation.json',
      validationCases(await import(new URL('raw-catalog.js', entry))),
    );
    await record('../src/definitions.json', definitions);
    await record('sessions.json', runs);
    await record('config.json', CODEBASE_MEMORY_CONFIG);
    const validate = CODEBASE_MEMORY_CONFIG.fields.maxCacheBytes.validate;
    await record(
      'cache-limits.json',
      [
        0,
        64 * 1024 * 1024,
        -1,
        0.5,
        2 ** 53,
        Number.MAX_SAFE_INTEGER,
        '12',
        null,
      ].map((value) => ({ value, error: validate(value) ?? null })),
    );
  }
} catch (e) {
  if (e.code !== 'ERR_MODULE_NOT_FOUND' || !e.message.includes('/dist/')) {
    throw e;
  }
  console.warn(`SKIP: workspace dist missing: ${e.message}`);
} finally {
  await rm(temp, { recursive: true, force: true });
}
