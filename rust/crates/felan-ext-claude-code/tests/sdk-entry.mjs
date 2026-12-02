import {mkdtemp,mkdir,readFile,rm,writeFile} from 'node:fs/promises';
const dir=await mkdtemp('/tmp/felan-claude-entry-');
try {
 for(const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']){process.env[k]=`${dir}/${k}`;await mkdir(process.env[k]);}
 const {loadClaudeAgentSdk}=await import('../../../../packages/ext-claude-code/dist/sdk/runtime.js');
 const required={query:'function query(){return {supportedModels:async()=>[],close(){}}}',McpServer:'class McpServer{}',CallToolRequestSchema:'const CallToolRequestSchema={};',ListToolsRequestSchema:'const ListToolsRequestSchema={};'};
 const cases=[];
 for(const key of ['valid',...Object.keys(required),'invalid-schema','throw']){
   const declarations=Object.entries(required).filter(([name])=>name!==key).map(([name,value])=>'export '+(key==='invalid-schema'&&name==='CallToolRequestSchema'?'const CallToolRequestSchema=null;':value));
   const source=key==='throw'?'throw Error("broken entry");':declarations.join('\n'),entry=`${dir}/${key}.mjs`;
   await writeFile(entry,source);let result;
   try{const sdk=await loadClaudeAgentSdk(entry);result=await sdk.query({}).supportedModels();}catch(e){result=e.message;}
   cases.push({key,source,result});
 }
 const target=new URL('sdk-entry.json',import.meta.url),data=JSON.stringify(cases,null,2)+'\n';if(process.argv.includes('--write'))await writeFile(target,data);else if(await readFile(target,'utf8')!==data)throw Error('SDK entry oracle changed');
}finally{await rm(dir,{recursive:true,force:true});}
