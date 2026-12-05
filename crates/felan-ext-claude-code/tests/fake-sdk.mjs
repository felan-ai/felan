import { raceQuery } from './race-sdk.mjs';
import { setTimeout as sleep } from 'node:timers/promises';
import { recoveryQuery } from './recovery-sdk.mjs';
import { liveQuery } from './live-sdk.mjs';
import { relative } from 'node:path';
import { history } from './records.mjs';
process.env.CLAUDE_CONFIG_DIR=process.cwd()+'/claude-fixture';
import {readFileSync,writeFileSync,existsSync,appendFileSync,realpathSync} from 'node:fs';
import assert from 'node:assert/strict';
export const CallToolRequestSchema={method:'tools/call'};
export const ListToolsRequestSchema={method:'tools/list'};
export class McpServer {
  handlers=new Map();
  server={setRequestHandler:(schema,handler)=>this.handlers.set(schema.method,handler)};
}
export function query({prompt,options}) {
 if(existsSync('auth-script') && (options.includePartialMessages || options.maxTurns===1)) {
   const keys = ['ANTHROPIC_API_KEY','ANTHROPIC_AUTH_TOKEN','ANTHROPIC_BASE_URL','FELAN_BRIDGE_TEST_ENV',
     'DISABLE_AUTO_COMPACT','ENABLE_CLAUDEAI_MCP_SERVERS','CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC'];
   const env = Object.fromEntries(keys.filter(k=>k in options.env).map(k=>[k,options.env[k]]));
   writeFileSync('auth-options',JSON.stringify({env,autoMemory:options.settings.autoMemoryEnabled}));
   const script = JSON.parse(readFileSync('auth-script','utf8'));
   if(script.syncError)throw Error(script.syncError);
   const q=(async function*(){
     if(typeof prompt!=='string')await prompt.next();
     if(script.asyncError)throw Error(script.asyncError);
     yield script.frame;
   })();
   q.close=()=>{};q.interrupt=async()=>{};return q;
 }
 if(existsSync('race-script') && (options.includePartialMessages || options.maxTurns===1)) {
   const generation=readFileSync('race-trace','utf8').trim().split('\n').filter(l=>l && JSON.parse(l).spawn).length+1;
   return raceQuery({prompt,options},readFileSync('race-script','utf8'),generation,e=>appendFileSync('race-trace',JSON.stringify(e)+'\n'),async key=>{
     while(!existsSync(`race-release-${key}`)) await sleep(10);
   });
 }
 if(existsSync('recovery-script') && options.includePartialMessages) {
   const generation=readFileSync('recovery-trace','utf8').trim().split('\n').filter(l=>l && JSON.parse(l).spawn).length+1;
   return recoveryQuery({prompt,options},readFileSync('recovery-script','utf8'),generation,e=>appendFileSync('recovery-trace',JSON.stringify(e)+'\n'),true);
 }
 if(existsSync('live-script') && options.includePartialMessages)return liveQuery({prompt,options},e=>appendFileSync('live-trace',JSON.stringify(e)+'\n'));
 const q=(async function*(){
  const {cwd,env,mcpServers,...sdk}=options;
  assert.equal(env.ENABLE_CLAUDEAI_MCP_SERVERS,'0');assert.equal(env.DISABLE_AUTO_COMPACT,'1');assert.equal(env.CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC,'1');
  for(const key of ['ANTHROPIC_AUTH_TOKEN','ANTHROPIC_API_KEY','ANTHROPIC_BASE_URL'])assert.equal(env[key],undefined);
  const input=typeof prompt==='string'?prompt:(await prompt[Symbol.asyncIterator]().next()).value;
  const request={options:sdk,prompt:input,...(existsSync('sdk-check-worker')&&{cwd:relative(realpathSync(process.cwd()),realpathSync(cwd))})};
  if(sdk.resume){request.history=history(cwd,sdk.resume);sdk.resume='<resume>';}
  if(mcpServers)request.tools=(await mcpServers['custom-tools'].instance.handlers.get('tools/list')({})).tools;
  writeFileSync('sdk-request.json',JSON.stringify(request));
  for(const m of JSON.parse(readFileSync('messages.json','utf8')))yield m;
 })();q.close=()=>{};q.supportedModels=async()=>existsSync('race-script') && readFileSync('race-script','utf8')==='effort-report'
   ? [{value:'claude-opus-5-5'}] : [{value:'haiku',resolvedModel:'claude-haiku-4-5'},null,{value:3}];return q;
}
