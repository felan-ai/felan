import assert from 'node:assert/strict';
import {createHash} from 'node:crypto';
import {mkdtemp, readFile, realpath, rm, writeFile} from 'node:fs/promises';
import {createInterface} from 'node:readline';
import {getSessionPath, rebuild, repairToolPairing} from '../helper/history.mjs';

export const pkg = new URL('../../../../packages/ext-claude-code/', import.meta.url);
export const originalSessionIo = () => import(new URL('node_modules/cc-session-io/dist/index.js', pkg));
const oracle = new URL('history-import.json', import.meta.url);
const model = 'claude-sonnet-4-6';

export async function readCorpus() {
  const contents = await readFile(new URL('test/upstream/fixtures/pi-history-310.jsonl', pkg), 'utf8');
  const rows = contents.trimEnd().split('\n').map(line => JSON.parse(line));
  assert.equal(rows.length, 310);
  return rows;
}

export async function withHistoryDir(run) {
  const directory = await mkdtemp('/tmp/felan-claude-import-');
  try { return await run(await realpath(directory)); }
  finally { await rm(directory, {recursive:true, force:true}); }
}

export async function readRecords(path) {
  const content = await readFile(path, 'utf8');
  assert.ok(content.endsWith('\n'), 'JSONL must terminate with a newline');
  return content.slice(0, -1).split('\n').map(line => JSON.parse(line));
}

const volatile = new Set(['uuid','parentUuid','sessionId','timestamp','slug','requestId']);
export function normalizeRecords(records, cwd, sessionId) {
  const seen = new Set();
  let parentUuid = null;
  return records.map(record => {
    assert.equal(record.sessionId, sessionId);
    assert.equal(record.cwd, cwd);
    assert.equal(record.parentUuid, parentUuid);
    assert.match(record.uuid, /^[a-f0-9-]{36}$/);
    assert.ok(!seen.has(record.uuid), `Duplicate record ID ${record.uuid}`);
    seen.add(record.uuid);
    parentUuid = record.uuid;
    const stable = Object.fromEntries(Object.entries(record).filter(([key]) => !volatile.has(key)));
    stable.cwd = '<CWD>';
    if (stable.message) {
      const {id, ...message} = stable.message;
      stable.message = message;
    }
    return stable;
  });
}

function settledPrefixes(history) {
  const pending = new Set();
  const settled = new Set([0]);
  for (const [i, message] of history.entries()) {
    if (message.role === 'assistant') {
      for (const b of message.content) if (b.type === 'toolCall') pending.add(b.id);
    }
    if (message.role === 'toolResult') pending.delete(message.toolCallId);
    if (!pending.size) settled.add(i + 1);
  }
  return settled;
}

const bytes = value => JSON.stringify(value);
const digest = value => createHash('sha256').update(bytes(value)).digest('hex');
const snapshot = (converted, repaired, records) => [digest(converted), digest(repaired), digest(records)];

function checkPrefix(previous, records, label) {
  assert.deepEqual(records.slice(0, previous.length).map(bytes), previous.map(bytes), label);
}

function toolResults(records) {
  return records.flatMap(r => Array.isArray(r.message?.content) ? r.message.content : [])
    .filter(b => b.type === 'tool_result');
}

function checkToolResults(records, ids) {
  const results = toolResults(records);
  assert.deepEqual(results.map(b => b.tool_use_id), ids);
  assert.ok(!results.some(b => b.content === '[no tool result recorded]'));
}

export async function recordImportCases(histories, convert) {
  const {createSession, repairToolPairing: repair} = await originalSessionIo();
  const trace = await withHistoryDir(async dir => {
    const cases = {};
    for (const [name, history] of Object.entries(histories)) {
      const settled = settledPrefixes(history);
      const ids = history.filter(m => m.role === 'toolResult').map(m => m.toolCallId);
      const toolIds = name === 'corpus' ? ids : undefined;
      const prefixes = [];
      let previous = [];
      for (let n = 0; n <= history.length; n++) {
        const converted = convert(history.slice(0,n));
        const repaired = repair(converted);
        assert.deepEqual(repair(repaired), repaired);
        const session = createSession({projectPath:dir, claudeDir:dir, model});
        session.importMessages(repaired);
        session.save();
        const records = session.records.length ? await readRecords(session.jsonlPath) : [];
        const stable = normalizeRecords(records, dir, session.sessionId);
        checkPrefix(previous, stable, `${name}[0..${n}]`);
        if (settled.has(n)) previous = stable;
        if (toolIds && n === history.length) checkToolResults(records, toolIds);
        prefixes.push(snapshot(converted,repaired,stable));
      }
      if (name === 'corpus') assert.ok(settled.size > 100 && settled.size < prefixes.length);
      cases[name] = {settled:[...settled], toolIds, prefixes};
    }
    return cases;
  });
  const data = JSON.stringify(trace, null, 2) + '\n';
  if (process.argv.includes('--write')) await writeFile(oracle,data);
  else assert.equal(await readFile(oracle,'utf8'),data,'History import oracle changed');
}

async function replay() {
  const cases = JSON.parse(await readFile(oracle, 'utf8'));
  await withHistoryDir(async dir => {
    process.env.CLAUDE_CONFIG_DIR = dir;
    const rows = createInterface({input:process.stdin, crlfDelay:Infinity})[Symbol.asyncIterator]();
    const stages = ['conversion', 'pairing repair', 'written records'];
    async function importHistory(converted, label) {
      const warnings = [];
      const id = rebuild(dir, model, converted, undefined, false, warning => warnings.push(warning));
      assert.deepEqual(warnings, [], label);
      return id ? normalizeRecords(await readRecords(getSessionPath(id,dir)), dir, id) : [];
    }
    for (const [name, {settled, toolIds, prefixes}] of Object.entries(cases)) {
      let previous = [];
      for (const [n, expected] of prefixes.entries()) {
        const label = `${name}[0..${n}]`;
        const row = await rows.next();
        assert.ok(!row.done, `Missing ${label}`);
        const {name:inputName, prefix, converted} = JSON.parse(row.value);
        assert.deepEqual([inputName,prefix],[name,n]);
        const repaired = repairToolPairing(converted);
        assert.equal(bytes(repairToolPairing(repaired)), bytes(repaired), `Repair is not idempotent at ${label}`);
        const records = await importHistory(converted,label);
        for (const [i, actual] of snapshot(converted,repaired,records).entries()) {
          assert.equal(actual,expected[i],`${label} ${stages[i]}`);
        }
        checkPrefix(previous, records, label);
        if (settled.includes(n)) previous = records;
        if (n === prefixes.length - 1) {
          assert.equal(bytes(await importHistory(converted,label)),bytes(records),`${label} rebuild changed`);
          if (toolIds) checkToolResults(records,toolIds);
        }
      }
    }
    assert.ok((await rows.next()).done,'Unexpected extra import cases');
  });
}

if (process.argv.includes('--replay-import')) await replay();
