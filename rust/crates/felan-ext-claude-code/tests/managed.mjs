import {mkdtemp,rm,writeFile,readFile,mkdir} from 'node:fs/promises';
import {join} from 'node:path';
const dir=await mkdtemp('/tmp/felan-claude-managed-');
try {
 for(const k of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']){process.env[k]=join(dir,k);await mkdir(process.env[k]);}
 const {HostAgentRuntime}=await import('../../../../packages/agent-core/dist/index.js');
 const {installManagedClaudeAgentSdk:install}=await import('../../../../packages/ext-claude-code/dist/managed/index.js');
 const cases=[];
 for(const scenario of ['no-npm','ci-fails','installed']){
  const root=join(dir,scenario);await mkdir(root);await mkdir(join(root,'agent'));const rt=new HostAgentRuntime(root,{agentStorageRoot:join(root,'agent'),sessionStorageRoot:join(root,'session')});const calls=[],status=[];
  rt.exec=async(command,args,{cwd,timeout})=>{
   calls.push({command,args,cwd:cwd===root?'workspace':'staging',timeout});
   if(scenario==='no-npm'||scenario==='ci-fails'&&args[0]==='ci')return {code:1,stderr:'\u001b[33mOffline\u001b[0m\nfixture',stdout:'',killed:false};
   if(args[0]==='ci') {
    const {dependencies}=JSON.parse(await readFile(join(cwd,'package.json'),'utf8'));
    const binary=`@anthropic-ai/claude-agent-sdk-${process.platform}-${process.arch}${process.platform==='linux'&&!process.report.getReport().header.glibcVersionRuntime?'-musl':''}`;
    for(const [name,version] of Object.entries({...dependencies,[binary]:dependencies['@anthropic-ai/claude-agent-sdk']})){
     const p=join(cwd,'node_modules',name);await mkdir(p,{recursive:true});await writeFile(join(p,'package.json'),JSON.stringify({version}));if(name===binary)await writeFile(join(p,'claude'),'');
    }
   }
   return {code:0,stderr:'',stdout:'',killed:false};
  };
  const result=await install(rt,msg=>status.push(msg));if(result.available)delete result.entryPath;cases.push({scenario,result,status,calls});
 }
 const target=new URL('./managed.json',import.meta.url),data=JSON.stringify(cases,null,2)+'\n';if(process.argv.includes('--write'))await writeFile(target,data);else if(await readFile(target,'utf8')!==data)throw Error('Managed SDK oracle changed');
} finally{await rm(dir,{recursive:true,force:true});}
