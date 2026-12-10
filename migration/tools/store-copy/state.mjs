import { createHash } from 'node:crypto';
import { closeSync, createReadStream, existsSync, lstatSync, mkdtempSync, openSync, readSync, readlinkSync, readdirSync, realpathSync, rmSync, writeSync } from 'node:fs';
import { dirname, isAbsolute, join, normalize, relative } from 'node:path';
import { DatabaseSync } from 'node:sqlite';
import { canonical, digest, rowData, sessionLabel } from './canonical.mjs';

const reserved = new Set(['base', 'bin', 'boot', 'dev', 'etc', 'lib', 'lib64', 'mnt', 'out', 'proc', 'run', 'sbin', 'state', 'sys', 'tmp', 'usr', 'var', 'work']);
const dbPath = base => join(base, 'daemon-control/control.sqlite');

function allowDirectory(path) {
  return typeof path === 'string' && isAbsolute(path) && normalize(path) === path && !path.includes('\0') &&
    Buffer.byteLength(path) < 4096 && path !== '/' && !reserved.has(path.split('/')[1]);
}

function copyBytes(source, destination) {
  const input = openSync(source, 'r');
  try {
    const output = openSync(destination, 'wx', 0o600);
    try {
      const buffer = Buffer.allocUnsafe(256 * 1024);
      let count;
      while ((count = readSync(input, buffer)) !== 0) {
        let written = 0;
        while (written < count) written += writeSync(output, buffer, written, count - written);
      }
    } finally { closeSync(output); }
  } finally { closeSync(input); }
}

export function withDatabase(base, fn) {
  const scratch = mkdtempSync('/tmp/control-meta-');
  try {
    const source = dbPath(realpathSync(base)), destination = join(scratch, 'control.sqlite');
    for (const suffix of ['', '-wal']) {
      const file = source + suffix;
      if (suffix === '-wal' && !existsSync(file)) continue;
      if (!lstatSync(file).isFile() || realpathSync(file) !== file) throw new Error('Invalid SQLite source');
      copyBytes(file, destination + suffix);
    }
    const db = new DatabaseSync(destination, { readOnly: true });
    try { return fn(db); } finally { db.close(); }
  } finally { rmSync(scratch, { recursive: true, force: true }); }
}

export function metadata(base) {
  return withDatabase(base, db => {
    const query = db.prepare('SELECT value FROM meta WHERE key = ?');
    const agent = query.get('agentDir')?.value;
    if (query.get('namespace')?.value !== 'production' || !allowDirectory(agent) || !allowDirectory(dirname(agent))) {
      throw new Error('A canonical production agent directory outside container system paths is required');
    }
    const workspaces = new Set();
    for (const row of db.prepare('SELECT data FROM sessions').iterate()) {
      const { cwd } = JSON.parse(row.data);
      if (!allowDirectory(cwd)) throw new Error('Session working directory overlaps a container system path');
      workspaces.add(cwd);
    }
    return { agent, workspaces };
  });
}

function sqlName(name) { return `"${name.replaceAll('"', '""')}"`; }

const idFrom = key => {
  if (typeof key === 'string' && key.startsWith('[')) {
    try { return JSON.parse(key)[0]; } catch { return undefined; }
  }
  return key;
};

export function rows(base, output) {
  withDatabase(base, db => {
    const fd = openSync(output, 'w', 0o600);
    const save = row => writeSync(fd, `${JSON.stringify(row)}\n`);
    try {
      const tables = db.prepare("SELECT name, sql FROM sqlite_schema WHERE type = 'table' ORDER BY name").all();
      for (const { name, sql } of tables) {
        const table = sqlName(name);
        const columns = db.prepare(`PRAGMA table_info(${table})`).all();
        const primary = columns.filter(col => col.pk).sort((a, b) => a.pk - b.pk).map(col => col.name);
        const query = db.prepare(`SELECT * FROM ${table}`);
        query.setReadBigInts(true);
        save({ table: name, id: '$schema', value: { sql } });
        let count = 0;
        for (const row of query.iterate()) {
          const id = primary.length ? digest(JSON.stringify(canonical(primary.map(key => row[key])))) : String(++count);
          const value = rowData(row);
          const session = name === 'sessions' ? row.id : row.session ?? value.data?.session ?? value.data?.sessionId
            ?? (name === 'projections' ? idFrom(row.id) : undefined);
          save({ table: name, id, session: sessionLabel(session), value });
        }
      }
    } finally { closeSync(fd); }
  });
}

async function fileDigest(file) {
  const sha = createHash('sha256');
  for await (const chunk of createReadStream(file)) sha.update(chunk);
  return sha.digest('hex');
}

export async function files(base, output) {
  const fd = openSync(output, 'w', 0o600);
  const save = row => writeSync(fd, `${JSON.stringify(row)}\n`);
  try { await walk(base); } finally { closeSync(fd); }
  async function walk(dir) {
    for (const name of readdirSync(dir).sort()) {
      const path = join(dir, name), stat = lstatSync(path);
      const mode = stat.mode & 0o7777;
      const kind = stat.isDirectory() ? 'directory' : stat.isFile() ? 'file' : stat.isSymbolicLink() ? 'symlink' : 'special';
      const key = relative(base, path);
      const session = key.split('/').find(part => sessionLabel(part) === part);
      const value = { kind, mode };
      if (kind === 'file') {
        value.length = stat.size;
        value.digest = stat.size === 0 ? digest('') : await fileDigest(path);
      } else if (kind === 'symlink') {
        const target = readlinkSync(path);
        value.length = Buffer.byteLength(target);
        value.digest = digest(target);
      }
      save({ id: digest(key), session: session ?? '_', value });
      if (kind === 'directory') await walk(path);
    }
  }
}
