import { existsSync, mkdirSync, realpathSync } from 'node:fs';
import { basename, join, relative, resolve, sep } from 'node:path';
import { DaemonControlStore } from '../../../original/apps/daemon/dist/daemon/control-store.js';
import { accountPrincipal } from '../../../original/apps/daemon/dist/daemon/native-ownership.js';
import {
  assertPathIdentity,
  canonicalProspectivePath,
  pathIdentity,
} from '../../../original/apps/daemon/dist/daemon/target.js';

export const now = 1800000000000;
export const root = realpathSync(process.argv[2]);
if (
  !basename(root).startsWith('b4-') ||
  !root.startsWith(realpathSync(process.platform === 'win32' ? process.env.TEMP : '/tmp') + sep) ||
  resolve(process.env.HOME) !== join(root, 'home') || resolve(process.env.FELAN_AGENT_DIR) !== join(root, 'agent')
) throw Error('Expected an isolated fixture');
export const agent = join(root, 'agent');
export const target = {
  kind: 'isolated',
  principal: accountPrincipal(),
  directory: root,
  runtimeDirectory: join(root, 'runtime'),
  agentDir: agent,
  namespaceId: 'b4',
  rootSet: [agent],
};
mkdirSync(agent, { recursive: true, mode: 0o700 });
let current = true;
export function revoke() {
  current = false;
}
if (realpathSync(agent) !== agent) throw Error('Fixture agent directory must not be a symlink');
const pins = new Map();
const owner = {
  target,
  assertCurrent() {
    if (!current) throw Object.assign(Error('Ownership lost'), { code: 'ownership_lost' });
    for (const pin of pins.values()) assertPathIdentity(pin);
  },
  assertOwnsPath(input) {
    const p = canonicalProspectivePath(input);
    if (!target.rootSet.some((r) => !relative(r, p).startsWith('..'))) throw Error('Outside fixture');
    return p;
  },
  watchPath(path) {
    const pin = pathIdentity(path);
    pins.set(pin, pin);
    return () => pins.delete(pin);
  },
  async ownRoot(path) {
    if (!path.startsWith(root + sep) || !existsSync(path)) throw Error('Outside fixture');
    target.rootSet.push(path);
  },
};
export function store(options = {}) {
  return new DaemonControlStore(owner, { now: () => now, ...options });
}
export function inspect(s) {
  const db = s.file.db;
  return {
    schema: db.prepare('SELECT type, name, tbl_name, sql FROM sqlite_master ORDER BY type, name').all().map((row) =>
      Object.values(row)
    ),
    pragmas: Object.fromEntries(
      ['journal_mode', 'synchronous', 'fullfsync', 'checkpoint_fullfsync', 'busy_timeout', 'wal_autocheckpoint'].map(
        (k) => [k, Object.values(db.prepare(`PRAGMA ${k}`).get())[0]],
      ),
    ),
    rows: Object.fromEntries(
      ['sessions', 'requests', 'interactions', 'continuations', 'resources', 'projections'].map(
        (k) => [k, db.prepare(`SELECT id, ord, data FROM ${k} ORDER BY ord`).all()],
      ),
    ),
    held: s.heldRuns(),
    records: s.database.records('remote'),
    outbox: s.database.outbox('s'),
  };
}
export function session(id, parent) {
  return {
    id,
    root: parent ?? id,
    ...(parent ? { parent } : {}),
    cwd: '/fixture',
    piPath: join(agent, id + '.jsonl'),
    state: 'open',
    residency: 'warm',
    run: { state: 'idle' },
    policy: { effective: 'host-default', generation: 0 },
    title: '',
  };
}
export const request = (n, op, params, session = 's') => ({
  v: 1,
  id: `01a3185c-5000-7000-8000-${String(n).padStart(12, '0')}`,
  op,
  session,
  params,
});
export const ask = (id) => ({
  id,
  scope: { kind: 'session', session: 's', root: 's' },
  request: { kind: 'input', title: 'Continue?' },
  deferrable: true,
  state: 'waiting',
  createdAt: now,
});
export const answer = { kind: 'input', text: 'yes' };
export const record = { version: 1, session: 's', root: 's', run: { id: 'run' }, leaf: 'entry', queue: [] };
export function state(s) {
  return { snapshot: s.snapshot(), ...inspect(s) };
}
export function json(v) {
  return JSON.stringify(v, (_, x) => x instanceof Set ? [...x] : x);
}
