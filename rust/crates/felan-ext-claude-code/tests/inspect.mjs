import {mkdtemp,mkdir,readFile,rm,writeFile} from 'node:fs/promises';
import {existsSync} from 'node:fs';
import {dirname,join} from 'node:path';
if (!existsSync(new URL('../../../../packages/agent-core/dist/index.js',import.meta.url))) {
  console.error('Skipping Claude SDK inspection oracle: built agent-core dist is missing');
  process.exit(77);
}
const {formatRecording, inspectCases, oracle}=await import('./managed.mjs');
const root=await mkdtemp('/tmp/felan-claude-inspect-');
try {
 for(const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']){process.env[k]=join(root,k);await mkdir(process.env[k]);}
 const {HostAgentRuntime}=await import('../../../../packages/agent-core/dist/index.js');
 const {inspectClaudeCodeRuntime:inspect,MANAGED_CLAUDE_AGENT_SDK_VERSION:version}=await import('../../../../packages/ext-claude-code/dist/managed/index.js');
 const lock=JSON.parse(await readFile(new URL('../../../../packages/ext-claude-code/src/managed/agent-sdk-package-lock.json',import.meta.url),'utf8'));
 const deps=lock.packages[''].dependencies, sdk='@anthropic-ai/claude-agent-sdk',entry='felan-claude-agent-sdk.mjs',target=`claude-code/agent-sdk-${version}`,nodeModules=`${target}/node_modules`, binary=`${sdk}-${process.platform}-${process.arch}${process.platform==='linux'&&!process.report.getReport().header.glibcVersionRuntime?'-musl':''}`;
 const put=(name,data)=>[name,data];
 const paths=Object.entries(deps).map(([name,value])=>put(`${nodeModules}/${name}/package.json`,JSON.stringify({version:value})));
 const files=[[`${target}/${entry}`, 'export {};'],...paths,[`${nodeModules}/$platform/package.json`,JSON.stringify({version})],[`${nodeModules}/$platform/claude`,'']];
 const old=v=>[[`claude-code/agent-sdk-${v}/${entry}`,'export {};'],[`claude-code/agent-sdk-${v}/node_modules/${sdk}/package.json`,JSON.stringify({version:v})]];
 const cases=[];
 for(const [name,edits] of [
   ['installed',[]],...Object.keys(deps).map(n=>['version '+n,[[`${nodeModules}/${n}/package.json`,'{"version":"0.0.0"}']]]),
   ...['null','{}','{"version":293}'].map(v=>['manifest '+v,[[`${nodeModules}/${sdk}/package.json`,v]]]),
   ['platform-version',[[`${nodeModules}/$platform/package.json`,'{"version":"older"}']]],['missing-binary',[[`${nodeModules}/$platform/claude`,null]]],
   ['older-installed',[[`${target}/${entry}`,null],...old('0.2.9')]],['newest-complete',[[`${target}/${entry}`,null],...old('0.2.9'),...old('0.2.10'),...old('staging-1'),...old('0.3.111').slice(0,1)]],
 ]){
   const agent=join(root,`agent-${cases.length}`),resolved=new Map([...files,...edits]);await mkdir(agent);
   for(const [p,data] of resolved){if(data===null)continue;const path=join(agent,p.replace('$platform',binary));await mkdir(dirname(path),{recursive:true});await writeFile(path,data);}
   const result=await inspect(new HostAgentRuntime(root,{agentStorageRoot:agent,sessionStorageRoot:join(root,'session')}));
   if(result.available)result.entryPath=result.entryPath.slice(agent.length+1);
   if(result.reason)result.reason=result.reason.replaceAll(binary,'$platform').replace(`for ${process.platform}/${process.arch}${binary.endsWith('-musl')?'-musl':''}:`,'for $host:');
   cases.push({name,edits,result});
 }
 const replay=await Promise.all(inspectCases.map(([name,options])=>oracle(name,options,'inspect')));
 const targetFile=new URL('inspect.json',import.meta.url), data=formatRecording({files,cases,replay});if(process.argv.includes('--write'))await writeFile(targetFile,data);else if(await readFile(targetFile,'utf8')!==data)throw Error('Inspection oracle changed');
} finally {await rm(root,{recursive:true,force:true});}
