import assert from 'node:assert/strict';
import { readdirSync, readFileSync } from 'node:fs';
import { join, relative } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { cases, cleanup, isolate } from './isolation.mjs';
import { drive } from './driver.mjs';
import { provider } from './provider.mjs';

const jsonl = (rows) => rows.map((r) => JSON.stringify(r) + '\n').join('');
export async function capture(name, cmd) {
  assert(/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(name));
  const scenario = JSON.parse(readFileSync(join(cases, 'scenarios', name + '.json'), 'utf8'));
  const i = isolate(), art = { client: [], server: [], provider: [] };
  let p;
  try {
    p = await provider(i, scenario.provider, art.provider);
    await drive(i, cmd, scenario, art, p);
    p.verify();
    const files = {
      'client-frames.jsonl': art.client.join('\n') + '\n',
      'server-frames.jsonl': art.server.join('\n') + '\n',
      'provider-requests.jsonl': jsonl(art.provider),
    };
    if (art.output !== undefined) files['cli-output.jsonl'] = art.output;
    const entries = readdirSync(i.agent, { recursive: true, withFileTypes: true }).filter((e) => e.isFile()).map((e) =>
      join(e.parentPath, e.name)
    );
    const databases = entries.filter((e) => e.endsWith('/daemon-control/control.sqlite'));
    assert.equal(databases.length, 1);
    const db = new DatabaseSync(databases[0], { readOnly: true });
    const tables = Object.create(null);
    try {
      for (const { name } of db.prepare("SELECT name FROM sqlite_schema WHERE type='table' ORDER BY name").all()) {
        tables[name] = db.prepare('SELECT * FROM "' + name.replaceAll('"', '""') + '" ORDER BY rowid').all();
      }
    } finally {
      db.close();
    }
    files['control-store.json'] = JSON.stringify(tables, null, 2) + '\n';
    const transcripts = [];
    for (const entry of entries.filter((e) => e.endsWith('.jsonl'))) {
      const data = readFileSync(entry, 'utf8');
      if (JSON.parse(data.split('\n')[0] || 'null')?.type === 'session') transcripts.push({ entry, data });
    }
    assert.equal(
      transcripts.length,
      1,
      `Expected one transcript: ${entries.map((e) => relative(i.agent, e)).join(', ')}`,
    );
    files['transcripts/1.jsonl'] = transcripts[0].data;
    files['transcripts/paths.json'] = JSON.stringify([relative(i.agent, transcripts[0].entry)]) + '\n';
    return files;
  } finally {
    p?.close();
    await cleanup(i);
  }
}
