import assert from 'node:assert/strict';
import { existsSync, readFileSync, readdirSync, mkdirSync, statSync, writeFileSync } from 'node:fs';
import { dirname, join, relative, resolve } from 'node:path';
import { syncBuiltinESMExports } from 'node:module';
import net from 'node:net';
import dgram from 'node:dgram';
import dns from 'node:dns';

assert.equal(process.version, 'v22.23.4');
assert.equal(process.env.FELAN_DEPENDENCY_INSTALLS, 'deny');
const root = resolve('./fixture');
assert.equal(process.env.HOME, join(root, 'home'));
assert.equal(process.env.PATH, join(root, 'bin'));
assert.equal(process.permission.has('child'), false);
const denied = () => { throw new Error('Network access is disabled during transcript recording'); };
net.Socket.prototype.connect = net.Server.prototype.listen = dgram.createSocket = denied;
for (const name of Object.keys(dns).filter(name => /^(lookup|resolve|reverse)/.test(name))) {
  dns[name] = denied;
  if (name in dns.promises) dns.promises[name] = denied;
}
globalThis.fetch = denied;
syncBuiltinESMExports();

const pkg = new URL('../../../../original/packages/ext-claude-code/', import.meta.url);
const bridge = name => import(new URL(`dist/bridge/${name}.js`, pkg));
const {
  createSession, deleteSession, getProjectDir, getSessionPath, openSession, repairToolPairing,
} = await import(new URL('node_modules/cc-session-io/dist/index.js', pkg));
const { __test } = await bridge('index');
const { collectCarriedAttachments, placeCarriedAttachments } = await bridge('attachments');
const { convertPiMessages } = await bridge('convert');
const { verifyWrittenSession } = await bridge('session-verify');

const now = Date.parse('2024-02-29T23:59:59.998Z');
Date.now = () => now;
const previous = '11111111-2222-4333-8444-555555555555';
const text = text => ({ type: 'text', text });
const image = { type: 'image', data: 'YWJj', mimeType: 'image/png' };
const user = content => ({ role: 'user', content });
const assistant = (...content) => ({ role: 'assistant', provider: 'claude-code', content });
const call = (id, name = 'Read') => ({ type: 'toolCall', id, name, arguments: { path: 'fixture.txt', e: 1e21, t: 1e-7, 42: 'a', 2: 'b' } });
const result = (toolCallId, content, isError = false) => ({ role: 'toolResult', toolCallId, content, isError });
const rawCall = id => ({ type: 'tool_use', id, name: 'Read', input: { file: 'fixture' } });
const rawResult = (tool_use_id, content) => ({ type: 'tool_result', tool_use_id, content, extra: true });
const file = (name, data = 'file contents') => ({type:'file',filename:name, content:{type:'text',file:{content:data}}});
const oldUser = (uuid, content) => ({ type: 'user', uuid, sessionId: previous, message: user(content) });
const oldAttachment = (uuid, parentUuid, attachment) => ({ type: 'attachment', uuid, parentUuid, attachment });
const samePrompt = 'read @one and @two';
const oldRecords = [
  oldUser('image', [{ type:'image' }]),
  oldUser('mixed', [text('not a prompt'), rawResult('ignored', 'result')]),
  oldUser('one', samePrompt),
  oldAttachment('skill', 'one', {type:'skill_listing'}),
  oldAttachment('file1', 'skill', file('one')),
  { type:'queue-operation', uuid:'ignored', parentUuid:'file1' },
  oldAttachment('file2', 'file1', file('two')),
  oldAttachment('file3', 'ignored', file('unlinked')),
  oldAttachment('file4', null, file('null-parent')),
  oldUser('repeat', samePrompt),
  oldAttachment('file5', 'repeat', file('same-text-second-prompt')),
  oldUser('later', 'old wording'),
  oldAttachment('file6', 'later', file('changed-or-removed')),
  oldUser('last', 'last prompt'),
  oldAttachment('file7', 'last', file('last')),
];
const attachmentHistory = [user([image]), assistant(text('image')), user(samePrompt), assistant(text('first')),
  user(samePrompt), assistant(text('repeat')), user('new wording'), assistant(text('changed'))];
const richHistory = [
  { role:'system', content:'Do not import prompt state' },
  user([text('Read 🙂 @fixture.txt'), image]),
  assistant({ type:'thinking', thinking:'signed', thinkingSignature:'cc-sig' }, call('ID 1🙂', 'ReAd'), call('missing')),
  result('ID 1🙂', [text('tool result'), image], true), result('orphan', [text('drop this')]),
  {role:'assistant',provider:'other',content:[{type:'thinking',thinking:'drop this',thinkingSignature:'sig'}]},
  user('loose text'), assistant(text('all done')),
];
const cases = [
  { name:'fresh-mapped-tools-and-images', pi:richHistory, model:'claude-opus-5', tools:[['read','mcp__custom-tools__Read']] },
  { name:'fresh-default-model', pi:[user('hello'), assistant(text('hi'))] },
  { name:'empty-model-is-default', pi:[user('hello'), assistant(text('hi'))], model:'' },
  { name:'preserve-and-relink-attachments', pi:attachmentHistory, previous:true, seed:oldRecords, companion:true },
  { name:'rotate-and-relink-attachments', pi:attachmentHistory, previous:true, seed:oldRecords, companion:true, rotate:true },
  { name:'rotate-with-truncated-previous-transcript', pi:attachmentHistory, previous:true, seed:oldRecords, tail:'{"unfinished":', companion:true, rotate:true },
  { name:'preserve-missing-previous-transcript', pi:[user('new prompt')], previous:true, companion:true },
  { name:'converted-empty-fresh', pi:[] },
  { name:'converted-empty-preserve', pi:[], previous:true, seed:oldRecords, companion:true },
  { name:'same-id-overwrites-entire-transcript', pi:[user('new prompt')], previous:true, seed:oldRecords, companion:true },
  { name:'mixed-tool-results-and-text-do-not-anchor', previous:true, seed:[oldUser('one','keep'), oldAttachment('att','one', file('kept'))],
    messages:[assistant(rawCall('a'),rawCall('b'),rawCall('a')), user([rawResult('b','found'), text('not a prompt')]), user('keep')] },
  { name:'orphan-first-result-and-flush-before-assistant-and-eof', messages:[user([rawResult('z','orphan')]), assistant(rawCall('x')), assistant('next'), user([rawResult('y','orphan')]), assistant(rawCall('last'))] },
  { name:'missing-results-precede-user-text', messages:[assistant(rawCall('missing')), user('text'), assistant('next')] },
  { name:'empty-content-blocks', messages:[user([]), assistant([]), user('')] },
  { name:'preserve-canonical-symlink-path', pi:[user('hello'), assistant(text('hi'))], previous:true, seed:oldRecords, cwd:'alias', alias:'actual' },
  { name:'missing-decomposed-cwd', pi:[user('hello')], cwd:'missing-cafe\u0301/각-q\u0315\u0300-𝄞' },
  { name:'exactly-200-utf16-units', pi:[user('hello')], cwd:'a'.repeat(198)+'🗿' },
  { name:'long-project-hash-uses-signed-utf16', pi:[user('hello')], cwd:'a'.repeat(197)+'🗿'+'漢/ABC_xyz'.repeat(3) },
];

function normalizeText(text, base, id) {
  return text.replaceAll(base, '<ROOT>').replaceAll(id, id === previous ? '<PREVIOUS>' : '<FRESH>');
}
function snapshotRecords(path, base, id) {
  const content = readFileSync(path, 'utf8');
  assert.ok(content.endsWith('\n'));
  let parent = null;
  const seen = new Set();
  let slug;
  return content.slice(0, -1).split('\n').map((line, index) => {
    const record = JSON.parse(line);
    assert.equal(JSON.stringify(record), line);
    assert.equal(record.parentUuid, parent);
    assert.equal(record.sessionId, id);
    assert.equal(record.timestamp, new Date(now + index).toISOString());
    assert.match(record.uuid, /^[a-f0-9]{8}-[a-f0-9]{4}-4[a-f0-9]{3}-[89ab][a-f0-9]{3}-[a-f0-9]{12}$/);
    assert.ok(!seen.has(record.uuid));
    seen.add(record.uuid);
    parent = record.uuid;
    slug ??= record.slug;
    assert.match(slug, /^[a-z]+-[a-z]+-[a-z]+$/);
    assert.equal(record.slug, slug);
    record.slug = '<SLUG>';
    record.parentUuid = index === 0 ? null : `<RECORD ${index - 1}>`;
    record.uuid = `<RECORD ${index}>`;
    record.sessionId = normalizeText(id, base, id);
    record.cwd = normalizeText(record.cwd, base, id);
    if (record.type === 'assistant') {
      assert.match(record.requestId, /^req_syn_[a-f0-9]{24}$/);
      assert.match(record.message.id, /^msg_syn_[a-f0-9]{24}$/);
      record.requestId = '<REQUEST>';
      record.message.id = '<MESSAGE>';
    }
    return JSON.stringify(record);
  });
}

for (const item of cases) {
  const base = join(root, item.name);
  mkdirSync(base, {recursive:true});
  process.chdir(base);
  const cwd = item.cwd ?? 'missing-cwd';
  const claudeDir = join(base, 'claude');
  process.env.CLAUDE_CONFIG_DIR = claudeDir;
  const old = item.previous ? previous : undefined;
  const oldPath = getSessionPath(previous, cwd, claudeDir);
  if (item.seed) {
    mkdirSync(dirname(oldPath), { recursive: true });
    writeFileSync(oldPath, item.seed.map(record => JSON.stringify(record)+'\n').join('')+(item.tail??''));
  }
  const companion = oldPath.slice(0, -6);
  if (item.companion) {
    mkdirSync(companion, { recursive:true });
    writeFileSync(join(companion, 'old-state'), 'companion');
  }
  let messages;
  let id;
  if (item.pi) {
    const priors = [...item.pi, assistant()];
    const tools = item.tools ? new Map(item.tools) : undefined;
    messages = convertPiMessages(priors, tools).anthropicMessages;
    __test.resetSharedSession();
    if (old) __test.setSharedSession('fixture', { sessionId:old, cwd, cursor:0, needsRebuild:true, forceRotate:item.rotate });
    id = __test.syncSharedSession([...priors,user('current prompt')], cwd, tools, item.model, 'fixture').sessionId;
  } else {
    messages = item.messages.map(({role,content}) => ({role,content}));
    let carried = [];
    if (old) {
      try { carried = collectCarriedAttachments(openSession({ sessionId:old, projectPath:cwd, claudeDir }).records); }
      catch { /* The bridge drops all attachments if reading the old transcript fails. */ }
      if (!item.rotate) deleteSession(old, cwd, claudeDir);
    }
    const session = createSession({ projectPath:cwd, claudeDir, sessionId:item.rotate ? undefined : old, model:item.model || undefined });
    const repaired = repairToolPairing(messages);
    const { attachments } = placeCarriedAttachments(carried, repaired);
    session.importMessages(repaired, { attachments });
    session.save();
    id = session.sessionId;
  }
  assert.ok(id);
  const path = getSessionPath(id, cwd, claudeDir);
  const directory = getProjectDir(cwd, claudeDir);
  const files = existsSync(directory) ? readdirSync(directory) : [];
  const records = files.includes(`${id}.jsonl`) ? snapshotRecords(path, base, id) : [];
  item.kind = 'rebuild';
  item.input = { messages, cwd, model:item.model, previous:old, rotate:item.rotate, seed:item.seed,
    tail:item.tail, companion:item.companion, alias:item.alias, seedDir:relative(claudeDir,dirname(oldPath)).replaceAll(base.replace(/[^a-zA-Z0-9]/g, '-'), '<HASH>') };
  item.expected = {
    id: normalizeText(id,base,id),
    entries: files.map(name => normalizeText(name,base,id).replace(previous,'<PREVIOUS>')).sort(),
    records,
    warnings: verifyWrittenSession(path,id,records.length).map(message => normalizeText(message,base,id)),
  };
  if (old && id !== old && item.seed) {
    assert.equal(readFileSync(oldPath,'utf8'),item.seed.map(record => JSON.stringify(record)+'\n').join('')+(item.tail??''));
  }
}

const checks = [
  {name:'correct-round-trip-with-unicode-blank-line', text:'{"sessionId":"same"}\n\uFEFF \n{"sessionId":"same"}\n', count:2},
  {name:'file-missing', count:0},
  {name:'file-unreadable-directory', directory:true, count:0},
  {name:'count-mismatch-uses-utf16-length', text:'{"sessionId":"same","text":"🙂é"}\n', count:2},
  {name:'session-id-drift', text:'{"sessionId":"same"}\n{"sessionId":"different"}\n', count:2},
  {name:'undefined-null-and-numeric-session-ids', text:'{}\n{"sessionId":null}\n{"sessionId":42}\n', count:3},
  {name:'missing-and-null-session-ids', text:'{}\n{"sessionId":null}\n', count:2},
  {name:'empty-at-expected-zero-is-malformed', text:'\n', count:0},
  {name:'malformed-first-json', text:'not json\n', count:1},
  {name:'malformed-last-json-truncated', text:'{"sessionId":"same"}\n{"sessionId":', count:2},
  {name:'null-first-record', text:'null\n', count:1},
  {name:'malformed-middle-json-is-not-checked', text:'{"sessionId":"same"}\nnot json\n{"sessionId":"same"}\n', count:3},
];
for (const check of checks) {
  const dir = join(root, check.name);
  mkdirSync(dir);
  const path = join(dir, 'verify.jsonl');
  if (check.directory) mkdirSync(path);
  if ('text' in check) writeFileSync(path, check.text);
  check.kind = 'verify';
  check.expected = verifyWrittenSession(path,'same',check.count).map(message => {
    const relative = message.replaceAll(dir,'<ROOT>');
    return check.directory ? relative.replace(`size=${statSync(path).size}`, 'size=<SIZE>') : relative;
  });
}

const output = cases.map(({name,kind,input,expected}) => ({name,kind,now,input,expected})).concat(checks);

// Derive the ordering of nonzero combining classes from Node's canonical decomposition.
const mark = /^\p{M}$/u;
const low = '\u0334';
const high = '\u0345';
const nfd = s => s.normalize('NFD');
const nfc = s => s.normalize('NFC');
const nonstarters = [];
const decompositions = [];
const compositions = [];
const hex = s => s.codePointAt(0).toString(16);
for (let point=0; point<=0x10ffff; point++) {
  if ((point>=0xac00 && point<=0xd7a3) || (point>=0xd800 && point<=0xdfff)) continue;
  const scalar = String.fromCodePoint(point);
  const decomposed = nfd(scalar);
  if (decomposed !== scalar) {
    const parts = [...decomposed];
    decompositions.push(`d ${hex(scalar)} ${parts.map(hex).join(' ')}`);
    if (parts.length > 1 && nfc(decomposed) === scalar) {
      const last = parts.pop();
      const prefix = nfc(parts.join(''));
      assert.equal([...prefix].length, 1, hex(scalar));
      compositions.push(`c ${hex(prefix)} ${hex(last)} ${hex(scalar)}`);
    }
  } else if (mark.test(scalar) && (nfd(high+scalar) !== high+scalar || nfd(scalar+low) !== scalar+low)) {
    nonstarters.push(scalar);
  }
}
function compareClass(a,b) {
  if (a === b) return 0;
  if (nfd(a+b) === b+a) return 1;
  if (nfd(b+a) === a+b) return -1;
  return 0;
}
nonstarters.sort(compareClass);
let rank = 0;
const classes = nonstarters.map((scalar,i) => {
  if (i===0 || compareClass(nonstarters[i-1],scalar) !== 0) rank++;
  return `r ${hex(scalar)} ${rank.toString(16)}`;
});
writeFileSync(join(root, 'normalization.txt'), [...decompositions,...compositions,...classes].join('\n')+'\n');
const corpus = [
  'cafe\u0301/각-q\u0315\u0300-𝄞', 'a\u034f\u0315\u0300', 'a\u0300\u0301',
  '\u0315\u0300/a\u0301\u0323', '\u0344/①/한/피', 'a\u0334\u0345',
  ...decompositions.map(line => line.split(' ').slice(1).map(hex => String.fromCodePoint(parseInt(hex,16))).join('/')),
];
let random = 0x156c561b;
for (let i=0; i<128; i++) {
  const select = () => {
    random = (Math.imul(1664525, random) + 1013904223) >>> 0;
    return nonstarters[random % nonstarters.length];
  };
  corpus.push(`a${select()}${select()}${select()}/é${select()}${select()}/가${select()}ᆨ`);
}
output.push({name:'node-22-nfc-corpus', kind:'normalize', input:corpus, expected:corpus.map(nfc)});
writeFileSync(join(root,'recorded.jsonl'), output.map(record => JSON.stringify(record)+'\n').join(''));
console.log(`Recorded ${cases.length} rebuilds, ${checks.length} integrity checks and ${corpus.length} normalization inputs; ${decompositions.length} decompositions, ${compositions.length} compositions and ${classes.length} nonstarters.`);
