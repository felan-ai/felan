import { existsSync, mkdtempSync, mkdirSync, rmSync } from 'node:fs';
const root = new URL('../../../original/packages/agent-core/', import.meta.url);
const pi = new URL('node_modules/@earendil-works/pi-coding-agent/dist/core/', root);
const modules = [new URL('dist/extensions.js', root), ...['extensions/loader.js', 'extensions/runner.js', 'event-bus.js'].map(name => new URL(name, pi))];
if (!modules.every(url => existsSync(url))) {
  console.log('SKIP: built agent-core or Pi dist is missing');
  process.exit(0);
}
const temp = mkdtempSync('/tmp/felan-channels-');
try {
  for (const key of ['HOME','FELAN_AGENT_DIR','PI_CODING_AGENT_DIR']) {
    process.env[key] = temp+'/'+key;
    mkdirSync(process.env[key]);
  }
  const [{bindFelanExtension},{createExtensionRuntime,loadExtensionFromFactory},{ExtensionRunner},{createEventBus}] = await Promise.all(modules.map(url=>import(url)));
  const bus = createEventBus(), runtime = createExtensionRuntime();
  const extensions = [], errors = [], refusals = [], lifecycle = [];
  let unsubscribe;
  for (const group of ['first', 'second']) {
    const bound = bindFelanExtension(group, api => {
      api.events.on('felan:run-hold', event => {
        if (group === 'first') unsubscribe();
        event.refuse(group);
      });
      if (group === 'first') api.events.on('felan:run-hold', ()=>{throw Error('listener failure')});
      if (group === 'second') unsubscribe = api.events.on('felan:run-hold', event=>event.refuse('last'));
      api.registerCommand('demo',{handler(){},getArgumentCompletions: async prefix=> prefix ? [{value:prefix,label:group}] : null});
      api.on('session_before_tree', () => {
        lifecycle.push(group);
        return group === 'first' ? {label:'one',replaceInstructions:true} : {cancel:true};
      });
    }, {cwd:temp},temp);
    extensions.push(await loadExtensionFromFactory(bound.factory,temp,bus,runtime,group));
  }
  const runner = new ExtensionRunner(extensions,runtime,temp,{},{});
  runner.onError(({extensionPath,event,error})=>errors.push([extensionPath,event,error]));
  for(let i=0;i<2;i++){
    const reasons=[];
    bus.emit('felan:run-hold',{refuse:s=>reasons.push(s)});
    refusals.push(reasons);
  }
  const reply=await runner.emit({type:'session_before_tree',preparation:{},signal:new AbortController().signal});
  const completions=[];
  for(const c of runner.getRegisteredCommands()) completions.push([c.invocationName, await c.getArgumentCompletions('x'),await c.getArgumentCompletions('')]);
  console.log(JSON.stringify({refusals,errors,lifecycle,reply,completions}));
} finally {
  rmSync(temp,{recursive:true,force:true});
}
