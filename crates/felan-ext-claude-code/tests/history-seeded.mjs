import assert from 'node:assert/strict';
import {mkdir, readFile, realpath, writeFile} from 'node:fs/promises';
import {dirname, join} from 'node:path';
import * as helper from '../helper/history.mjs';
import {normalizeRecords, originalSessionIo, pkg, readRecords} from './history-import.mjs';

const previous = '10000000-0000-4000-8000-000000000001';
const model = 'claude-sonnet-4-6';
const text = text => ({type:'text',text});
const user = content => ({role:'user',content});
const assistant = (...content) => ({role:'assistant',content});
const image = {type:'image', source:{type:'base64',media_type:'image/png',data:'eA=='}};
const call = {type:'tool_use',id:'t1',name:'mcp__custom-tools__read',input:{}};
const result = user([{type:'tool_result',tool_use_id:'t1',content:'ok'}]);
const prompt = 'review @a.js and @c.js';
const attachment = (uuid, parentUuid, type, filename) => ({
  type:'attachment',uuid,parentUuid,
  attachment:{type,filename,...(filename ? {content:{type:'text',file:{filePath:filename,content:`Body of ${filename}`}}} : {})},
});
const record = (uuid, message) => ({type:message.role,uuid,message});
const seed = [
  record('u1',user('first')),
  record('u2',user([image])),
  record('a1',assistant(call)),
  record('r1',result),
  attachment('b1','r1','file','/tool-result.js'),
  attachment('b2','missing','file','/dangling.js'),
  record('u3',user([text('review @a.js'),text('and @c.js')])),
  attachment('b3','u3','file','/a.js'),
  attachment('b4','b3','edited_text_file','/b.js'),
  attachment('b5','b4','file','/c.js'),
  attachment('b6','u3','skill_listing'),
  attachment('b7','u3','task_reminder'),
  attachment('b8','u3','mcp_instructions_delta'),
  record('a2',assistant(text('Noted.'))),
];
const lead = [user('first'),user([image]),assistant(call),result];
const full = [...lead,user(prompt.replace(' and','\nand')),assistant(text('Noted.'))];

export async function seededHistoryCases(dir, replay) {
  const cwd = await realpath(dir);
  const claudeDir = process.env.CLAUDE_CONFIG_DIR;
  let verify = helper.verifyWrittenSession;
  let sessionPath = id => helper.getSessionPath(id,cwd);
  let rebuild = async (history,rotate,warn) => helper.rebuild(cwd,model,history,previous,rotate,warn);
  if (!replay) {
    const {createSession, deleteSession, getSessionPath, openSession, repairToolPairing} = await originalSessionIo();
    const {collectCarriedAttachments, placeCarriedAttachments} = await import(new URL('dist/bridge/attachments.js',pkg));
    ({verifyWrittenSession:verify} = await import(new URL('dist/bridge/session-verify.js',pkg)));
    sessionPath = id => getSessionPath(id,cwd,claudeDir);
    rebuild = async (history,rotate,warn) => {
      let carried;
      try { carried = collectCarriedAttachments(openSession({sessionId:previous,projectPath:cwd,claudeDir}).records); }
      catch { carried = []; }
      if (!rotate) deleteSession(previous,cwd,claudeDir);
      const session = createSession({projectPath:cwd,claudeDir,model,sessionId:rotate ? undefined : previous});
      const repaired = repairToolPairing(history);
      const {attachments} = placeCarriedAttachments(carried,repaired);
      session.importMessages(repaired,{attachments});
      session.save();
      for (const warning of verify(session.jsonlPath,session.sessionId,session.records.length)) warn(warning);
      return session.sessionId;
    };
  }
  const priorPath = sessionPath(previous);
  await mkdir(dirname(priorPath),{recursive:true});
  const prior = seed.map(r=>JSON.stringify({...r,sessionId:previous})).join('\n')+'\n';
  const attachments = {};
  for (const {name,history,rotate=false,torn=false} of [
    {name:'rebuild-carries-seeded-files',history:full},
    {name:'rotate-carries-seeded-files',history:full,rotate:true},
    {name:'changed-prompt-is-not-reassigned',history:[...lead,user('new prompt'),...full.slice(4)]},
    {name:'missing-prompt',history:lead},
    {name:'torn-prior-drops-attachments',history:full,rotate:true,torn:true},
  ]) {
    const seeded = prior + (torn ? '{' : '');
    await writeFile(priorPath,seeded);
    const warnings = [];
    const id = await rebuild(history,rotate,warning=>warnings.push(warning));
    const records = normalizeRecords(await readRecords(sessionPath(id)),cwd,id);
    const preserved = id === previous;
    const priorUntouched = await readFile(priorPath,'utf8') === seeded;
    assert.equal(preserved,!rotate,name);
    assert.equal(priorUntouched,rotate,name);
    assert.deepEqual(warnings,[],name);
    attachments[name] = {records,preserved,priorUntouched,warnings};
  }

  const files = {
    'round-trip': ['{"sessionId":"abc-123"}\n\n{"sessionId":"abc-123"}\n',2],
    'missing-file': [undefined,0],
    'count-mismatch': ['{"sessionId":"abc-123","contents":"🧪"}\n',5],
    'session-id-drift': ['{"sessionId":"abc-123"}\n{"sessionId":"different-sid"}\n',2],
    'malformed-jsonl': ['{\n',1],
  };
  const integrity = {};
  for (const [name,[contents,count]] of Object.entries(files)) {
    const path = join(cwd,`${name}.jsonl`);
    if (contents !== undefined) await writeFile(path,contents);
    integrity[name] = verify(path,'abc-123',count).map(warning=>warning.replaceAll(cwd,'<CWD>'));
  }
  return {attachments,integrity};
}
