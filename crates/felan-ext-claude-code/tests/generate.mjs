import { mkdtemp, mkdir, rm, readFile,writeFile } from 'node:fs/promises';
import { prefixes,commands } from './cases.mjs';
const dir = await mkdtemp('/tmp/felan-claude-cmd-');
async function record(path,v){const file=new URL(path,import.meta.url), data=JSON.stringify(v,null,2)+'\n'; if(process.argv.includes('--write'))await writeFile(file,data);else if(await readFile(file,'utf8')!==data)throw Error(`Difference in ${path}`);}
try {
 for(const key of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']){process.env[key]=`${dir}/${key}`;await mkdir(process.env[key]);}
 const {default:extension,CLAUDE_CODE_CONFIG:config,claudeCodeSettingsFromConfig:settings}=await import('../../../original/packages/ext-claude-code/dist/index.js');
 await record('../src/config.json',config);
 const invalid=[['plan','team'],['longContextExtraUsage','true'],['forceTwoHundredK','claude-opus-4-6'],['forceTwoHundredK',[42]],['forceTwoHundredK',null],['strictMcpConfig',1],['autoMemoryEnabled',null],['pathToClaudeCodeExecutable','bin/claude'],['pathToClaudeCodeExecutable','~/bin/claude'],['pathToClaudeCodeExecutable',''],['pathToClaudeCodeExecutable',1],['pathToClaudeCodeExecutable','/bin/claude\0'],['inheritAnthropicEnvironment','false'],['unknown',true]];
 const configs=[{}, {plan:'max',forceTwoHundredK:['claude-opus-4-6'],strictMcpConfig:false,autoMemoryEnabled:true,longContextExtraUsage:true,pathToClaudeCodeExecutable:'/opt/claude/bin/claude',inheritAnthropicEnvironment:true}, ...invalid.map(([k,v])=>({[k]:v}))];
 await record('config-cases.json',configs.map(input=>{try{return {input,values:settings(input)}}catch(e){return {input,error:e.message}}}));
 const cases=[];
 for(const overrides of [{},{plan:'max',forceTwoHundredK:['a'],longContextExtraUsage:true}]) {
  for(const install of ['absent','installed','cancelled','unavailable','failed','aborted']) {
   const service={async install(){if(install==='failed'||install==='aborted')throw Error('offline');return {status:install,message:'not approved'};}};
   const pi={config:settings(overrides),runtime:{kind:'host',storage(){return {root:'C:\\fixture'}},logger:{warn(){}}},services:{get(){return install==='absent'?undefined:service}},ui:{notify(n){notifications.push(n)}},registerCommand(name,c){command={name,...c}}};
   let command, notifications=[];await extension(pi);
   const replies=[];for(const args of commands){notifications=[];await command.handler(args,{signal:install==='aborted'?AbortSignal.abort():undefined});replies.push({args,notifications});}
   cases.push({overrides,install,name:command.name,description:command.description,completions:prefixes.map(prefix=>({prefix,items:command.getArgumentCompletions(prefix)})),replies});
  }
 }
 await record('command-cases.json',cases);
}finally{await rm(dir,{recursive:true,force:true});}
