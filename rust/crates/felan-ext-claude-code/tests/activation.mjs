import assert from 'node:assert/strict';
import {mkdir,mkdtemp,readFile,rm,writeFile} from 'node:fs/promises';
import {join} from 'node:path';

const dir=await mkdtemp('/tmp/felan-claude-activation-');
try {
  process.chdir(dir);
  for(const key of ['HOME','CLAUDE_CONFIG_DIR','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']) {
    process.env[key]=join(dir,key);await mkdir(process.env[key]);
  }
  delete process.env.CLAUDE_BRIDGE_DEBUG;
  delete process.env.CLAUDE_BRIDGE_RECORD_STREAM;
  const {default:extension,activateClaudeCodeBridge}=await import('../../../../packages/ext-claude-code/dist/index.js');
  const {getExtensionConfigDefinition}=await import('../../../../packages/agent-core/dist/index.js');
  const {id,title}=getExtensionConfigDefinition(extension);
  const requirements={id,title,optional:extension.serviceRequirements.optional.map(k=>k.id)};
  const missing=[];
  for(const kind of ['host','docker']) {
    const commands=new Map(),warnings=[],errors=[],providers=[],hooks=[],requests=[],notifications=[];
    const unexpected=()=>assert.fail('Attempted to install an SDK during offline activation');
    const runtime={kind,cwd:dir,storage:scope=>{
      requests.push(scope);
      return {root:dir,writeFile:unexpected,remove:unexpected,mkdir:unexpected,
        async readFile(path){return readFile(join(dir,path));},async listFiles(){return [];}};
    },exec:unexpected,logger:{warn:(fields,msg)=>warnings.push({msg,installHint:fields.reason.includes('/claude-code install')}),error:(...a)=>errors.push(a)}};
    await extension({runtime,agentDir:dir,services:{get:()=>({install:unexpected})},
      registerCommand:(name,command)=>commands.set(name,command),registerProvider:n=>providers.push(n),on:n=>hooks.push(n),ui:{notify(n){notifications.push({...n,text:n.text.split('\n').slice(1).join('\n')});}}});
    await commands.get('claude-code').handler('status',{});
    missing.push({kind,commands:[...commands.keys()],warnings,errors,providers,hooks,requests:[...new Set(requests)],notifications});
  }
  const registrations=[];
  for(const existing of [false,true]) {
    const registered=[],hooks={};
    activateClaudeCodeBridge({on(n,f){hooks[n]=f;},registerProvider(n,cfg){registered.push({name:n,models:cfg.models.map(m=>m.id)});}},
      {settings:{},agentDir:dir,supportedModels:[{value:'claude-haiku-4-5'}]});
    const before=structuredClone(registered);
    const ctx={cwd:dir,sessionManager:{getSessionId:()=> 'activate'},modelRegistry:{getProvider:()=>existing?{name:'claude-code'}:undefined}};
    const passive=[];
    for(const name of ['session_before_compact','session_before_tree']) passive.push(hooks[name]({signal:new AbortController().signal},ctx)??null);
    hooks.session_start({reason:'new'},ctx);hooks.session_start({reason:'resume'},ctx);hooks.session_shutdown({},ctx);
    registrations.push({existing,before,after:registered,passive});
  }
  const target=new URL('./activation.json',import.meta.url),data=JSON.stringify({requirements,missing,registrations},null,2)+'\n';
  if(process.argv.includes('--write'))await writeFile(target,data);else assert.equal(data,await readFile(target,'utf8'));
} finally {process.chdir('/tmp');await rm(dir,{recursive:true,force:true});}
