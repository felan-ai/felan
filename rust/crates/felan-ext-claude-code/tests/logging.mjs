import {mkdtemp, mkdir, readFile, readdir, rm, writeFile} from 'node:fs/promises';
import {spawnSync} from 'node:child_process';
import {join, relative} from 'node:path';
import assert from 'node:assert/strict';

const dir = await mkdtemp('/tmp/felan-claude-logs-');
try {
  const env = {...process.env};
  for(const key of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']) {
    env[key]=process.env[key]=join(dir,key); await mkdir(env[key]);
  }
  delete process.env.CLAUDE_BRIDGE_DEBUG_PATH;
  const replay = process.argv.includes('--replay');
  const paths = replay ? await import('../helper/logging.mjs') : await import('../../../../packages/ext-claude-code/dist/bridge/log-paths.js');
  const options = [
    {root:'first-agent',override:undefined},
    {root:'second-agent',override:join(dir,'custom','test.log')},
    {root:'next-agent',override:undefined},
  ];
  const rows = [];
  for (const {root,override} of options) {
    const agentDir = join(dir,root);
    if(override) process.env.CLAUDE_BRIDGE_DEBUG_PATH=override;
    else delete process.env.CLAUDE_BRIDGE_DEBUG_PATH;
    let result;
    if(replay) result=paths.logPaths(agentDir);
    else {
      paths.setBridgeAgentDir(agentDir);
      result={debug:paths.debugLogPath(),diagnostic:paths.diagLogPath()};
    }
    rows.push({debug:relative(dir,result.debug),diagnostic:relative(dir,result.diagnostic)});
  }
  const target=new URL('./logging.json',import.meta.url), data=JSON.stringify(rows,null,2)+'\n';
  if(process.argv.includes('--write')) await writeFile(target,data);
  else assert.equal(data,await readFile(target,'utf8'));
  if(replay) {
    const entry=join(dir,'fake.mjs'), messages=join(dir,'stream.jsonl'), agentDir=join(dir,'recording-agent');
    await writeFile(entry, `
      import { writeFileSync } from 'node:fs';
      export const CallToolRequestSchema={}, ListToolsRequestSchema={};
      export class McpServer {}
      export function query({prompt,options}) {
        options.stderr('SDK test stderr');
        writeFileSync(options.debugFile, 'CLI trace');
        const q=(async function*(){ await prompt.next(); yield {type:'result',subtype:'success',result:'Fake SDK reply'}; })();
        q.close=()=>{}; return q;
      }
    `);
    const helper = (await Promise.all(['history','mcp-server','prompt-stream','logging','main'].map(name=>readFile(new URL(`../helper/${name}.mjs`,import.meta.url),'utf8')))).join('\n');
    const request = {agentDir,entry,settings:{},options:{cwd:dir},op:'query',diagnostic:{contextLength:0,messageRoles:''},prompt:[]};
    const {status,stderr,stdout,error} = spawnSync(process.execPath,['--input-type=module','--eval',helper], {
      cwd:dir, input:JSON.stringify(request)+'\n', encoding:'utf8', timeout:5000,
      env:{...env,CLAUDE_BRIDGE_DEBUG:'1',CLAUDE_BRIDGE_DEBUG_PATH:join(dir,'override','debug.log'),CLAUDE_BRIDGE_RECORD_STREAM:messages},
    });
    assert.ifError(error);
    assert.equal(status,0,stderr);
    assert.match(stdout,/Fake SDK reply/);
    const log=await readFile(join(dir,'override','debug.log'),'utf8');
    assert.match(log,/SDK test stderr/);
    assert.match(log,/SDK event: result\/success/);
    const logs=await readdir(join(dir,'override','cc-cli-logs'));
    assert.equal(logs.length,1);
    assert.equal(await readFile(join(dir,'override','cc-cli-logs',logs[0]),'utf8'),'CLI trace');
    assert.equal(JSON.parse(await readFile(join(agentDir,'claude-bridge-diag.log'),'utf8')).label,'empty_prompt');
    assert.equal(JSON.parse(await readFile(messages,'utf8')).result,'Fake SDK reply');
  }
} finally { await rm(dir,{recursive:true,force:true}); }
