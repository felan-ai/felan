import { readFileSync, writeFileSync } from 'node:fs';
import { isAbsolute, join, relative } from 'node:path';
import { DatabaseSync } from 'node:sqlite';

const base = process.argv[2];
if (base !== '/out/store' || process.cwd() !== '/work') throw new Error('Use only on the synthetic copy in the container');
const db = new DatabaseSync(join(base, 'daemon-control/control.sqlite'));
try {
  const agent = db.prepare("SELECT value FROM meta WHERE key = 'agentDir'").get().value;
  if (agent !== '/home/store-fixture/.felan') throw new Error('Not the synthetic copy');
  const original = 'Synthetic prompt 2.';
  for (const row of db.prepare('SELECT id, data FROM sessions').all()) {
    const data = JSON.parse(row.data);
    if (typeof data.piPath !== 'string') continue;
    const path = relative(agent, data.piPath);
    if (!path || path.startsWith('..') || isAbsolute(path)) continue;
    const transcript = join(base, path);
    const lines = readFileSync(transcript, 'utf8').split('\n');
    const index = lines.findIndex(line => line && JSON.parse(line).message?.role === 'user' && line.includes(original));
    if (index < 0) continue;
    lines[index] = lines[index].replace(original, 'PLANTED_STORE_COPY_SECRET');
    writeFileSync(transcript, lines.join('\n'));
    data.profile.instructions = '/home/PLANTED_STORE_COPY_HOME';
    db.prepare('UPDATE sessions SET data = ? WHERE id = ?').run(JSON.stringify(data), row.id);
    break;
  }
  if (db.prepare('SELECT changes() AS count').get().count !== 1) throw new Error('No synthetic session found to plant');
} finally { db.close(); }
