import { mkdtemp, mkdir, rm, readFile,writeFile } from 'node:fs/promises';
const dir = await mkdtemp('/tmp/felan-claude-cmd-');
async function record(path,v){const file=new URL(path,import.meta.url), data=JSON.stringify(v,null,2)+'\n'; if(process.argv.includes('--write'))await writeFile(file,data);else if(await readFile(file,'utf8')!==data)throw Error(`Difference in ${path}`);}
try {
 for(const key of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']){process.env[key]=`${dir}/${key}`;await mkdir(process.env[key]);}
 const {claudeCodeSettingsFromConfig:settings}=await import('../../../original/packages/ext-claude-code/dist/index.js');
 const invalid=[['plan','team'],['longContextExtraUsage','true'],['forceTwoHundredK','claude-opus-4-6'],['forceTwoHundredK',[42]],['forceTwoHundredK',null],['strictMcpConfig',1],['autoMemoryEnabled',null],['pathToClaudeCodeExecutable','bin/claude'],['pathToClaudeCodeExecutable','~/bin/claude'],['pathToClaudeCodeExecutable',''],['pathToClaudeCodeExecutable',1],['pathToClaudeCodeExecutable','/bin/claude\0'],['inheritAnthropicEnvironment','false'],['unknown',true]];
 const configs=[{}, {plan:'max',forceTwoHundredK:['claude-opus-4-6'],strictMcpConfig:false,autoMemoryEnabled:true,longContextExtraUsage:true,pathToClaudeCodeExecutable:'/opt/claude/bin/claude',inheritAnthropicEnvironment:true}, ...invalid.map(([k,v])=>({[k]:v}))];
 await record('config-cases.json',configs.map(input=>{try{return {input,values:settings(input)}}catch(e){return {input,error:e.message}}}));
}finally{await rm(dir,{recursive:true,force:true});}
