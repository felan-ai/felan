import { createHash } from 'node:crypto';
import { access, mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { setImmediate } from 'node:timers/promises';

const pkg = new URL('../../../original/packages/ext-insights/', import.meta.url);
const file = new URL('./fixtures/extension.json', import.meta.url);
const temp = await mkdtemp('/tmp/felan-insights-oracle-');
const now = '2026-01-08T12:00:00.000Z';
const sha = value => createHash('sha256').update(value).digest('hex');

try {
  for (const [k, d] of Object.entries({ HOME: 'home', FELAN_AGENT_DIR: 'agent', PI_CODING_AGENT_DIR: 'pi', TMPDIR: 'tmp' })) {
    process.env[k] = `${temp}/${d}`;
    await mkdir(process.env[k]);
  }
  process.env.TZ = 'UTC';
  const dist = name => new URL(`dist/${name}.js`, pkg);
  await access(dist('extension'));
  const { default: extension, parseInsightsArgs, getInsightsArgumentCompletions, getSinceCutoff, renderReport } = await import(dist('extension'));
  const core = await import(new URL('../agent-core/dist/index.js', pkg));
  const { openReportOnHost } = await import(dist('open-report'));
  const { REPORT_APP_SCRIPT, REPORT_APP_STYLE, REPORT_FAVICON } = await import(dist('generated/report-app'));
  for (const [name, content] of Object.entries({ 'report.js': REPORT_APP_SCRIPT, 'report.css': REPORT_APP_STYLE, 'favicon.txt': REPORT_FAVICON })) {
    if (process.argv.includes('--write')) await writeFile(new URL(`../assets/${name}`, import.meta.url), content);
    else if (await readFile(new URL(`../assets/${name}`, import.meta.url), 'utf8') !== content) throw Error(`Static bundle differs: ${name}`);
  }
  const OriginalDate = Date;
  globalThis.Date = class FixedDate extends OriginalDate {
    constructor(...args) { super(...(args.length === 0 ? [now] : args)); }
    static now() { return new OriginalDate(now).getTime(); }
  };
  const cli = ['', '--no-open --since 30d --refresh --md', '-r', '--wat', 'project-a', '--since', ...['0d', '7', '7days', '-1d', '100000000d', '0007d'].map(s => `--since ${s}`), '\ufeff--md\u00a0--no-open'].map(input => {
    const parsed = parseInsightsArgs(input);
    return { input, parsed, cutoff: (parsed.ok ? getSinceCutoff(parsed.options, new Date('2025-03-15T12:00:00Z'))?.toISOString() : undefined) ?? null };
  });
  const prefixes = ['', '--no', '--since 7d --r', 'word', '--bogus', '-'];
  const info = (id, patch = {}) => ({id, root: id, title: id, cwd: `/workspace/${id}`, state: 'closed', updatedAt: 123, ...patch});
  const at = (sessionId, revision = 'r1', branch = 'm1') => ({sessionId, revision, branch});
  const entry = (id, timestamp, role, content, other = {}) => ({type:'message', id, parentId:null, timestamp, message:{role, content, ...other}});
  const user = entry('m1', '2026-01-07T04:30:00Z', 'user', 'hello');
  const assistant = entry('m2', '2026-01-07T04:31:00Z', 'assistant', [{type:'text',text:'Hi'}], { model:'test', provider:'example', usage:{input:10,output:2,cacheRead:1,cacheWrite:0,totalTokens:13,cost:{input:0.01,total:0.03}}, stopReason:'stop' });
  const base = { lists: [{items:[info('root', {parent:'fork-parent'})]}], history: { root: [{...at('root'), startedAt:'2026-01-07T04:25:00Z', entries:[user, assistant]}] } };
  const many = Array.from({length:42},(_,i) => info(`session-${i}`, {cwd:`/workspace/project-${i%2}`}));
  const definitions = [
    { name:'bad-flags', args:['--wat', '--since'] },
    { name:'no-sessions', args:[''], lists:[{items:[]}] },
    { name:'unavailable-list', args:[''], lists:[{error:'unavailable'}] },
    { name:'inaccessible-list', args:[''], lists:[{error:'inaccessible'}] },
    { name:'oversize-list', args:[''], lists:[{error:'oversize'}] },
    { name:'repeated-list-cursor', args:[''], lists:[{items:[],nextCursor:'loop'}] },
    { ...base, name:'cold-warm-refresh-and-prune', args:['--no-open --md','--no-open','-r --no-open'], seed: ['0'.repeat(64)+'.json', 'untouched.json'], lists:[{error:'stale'}, {items:[info('root', {parent:'fork-parent'})]}], history: { root:[
      {...at('root'), startedAt:'2025-12-01T04:25:00Z', entries:[user], nextCursor:'next'},
      {error:'stale'},
      {...at('root','r2'), startedAt:'2026-01-07T04:25:00Z', entries:[user], nextCursor:'next'},
      {...at('root','r2'), startedAt:'2026-01-07T04:45:00Z', entries:[assistant]},
      {...at('root','r2'), startedAt:'2026-01-07T04:25:00Z', entries:[user,assistant]},
    ] } },
    { ...base, name:'empty-range', args:['--since 1d'] },
    { ...base, name:'skip-diagnostic', args:['--no-open'], lists:[{items:[...base.lists[0].items,info('private',{diagnostic:'inaccessible'})]}] },
    { ...base, name:'skip-unparseable', args:['--no-open'], history: {root:[{...at('root'), entries:[]}]} },
    { ...base, name:'reject-cross-session', args:['--no-open'], history: {root:[{...at('root'), entries:[user], nextCursor:'next'}, {...at('foreign'), entries:[assistant]}]} },
    { ...base, name:'reject-revision-drift', args:['--no-open'], history: {root:[{...at('root'), entries:[user], nextCursor:'next'}, {...at('root','r2'), entries:[assistant]}]} },
    { ...base, name:'reject-duplicate-entry', args:['--no-open'], history: {root:[{...at('root'), entries:[user,user]}]} },
    { ...base, name:'stop-unavailable-read', args:['--no-open'], seed: ['0'.repeat(64)+'.json'], history: {root:[{error:'unavailable'}]} },
    { ...base, name:'stop-unavailable-warning-fails', args:['--no-open'], failWarning:true, seed: ['0'.repeat(64)+'.json'], history: {root:[{error:'unavailable'}]} },
    { ...base, name:'shared-root-and-copy', args:['--no-open','--no-open --since 7d'], lists:[{items:[...base.lists[0].items,info('child',{root:'root'}),info('copy',{parent:'root'})]}], history:{
      root:[{...at('root'), startedAt:'2025-12-01T04:25:00Z', entries:[entry('old','2025-12-01T04:25:01Z','user','original'),user,assistant]}],
      child:[{...at('child'), startedAt:'2026-01-07T04:40:00Z', entries:[entry('child-entry','2026-01-07T04:41:00Z','user','child work')]}],
      copy:[{...at('copy'), startedAt:'2026-01-07T04:50:00Z', entries:[user,assistant,entry('copy-entry','2026-01-07T04:55:00Z','user','copied session work')]}],
    } },
    { name:'dashboard-paging', args:['--since 7d'], lists:[{items:many}], history:Object.fromEntries(many.map(({id}) => [id, [{...at(id), startedAt:'2026-01-07T04:25:00Z', entries:[{...user,id:`entry-${id}`}]}]])), actions:[
      {actionId:'sessions-next'}, {actionId:'sessions-previous'}, {actionId:'sessions-search',values:{query:'project-1'}}, {actionId:'sessions-next'},
    ] },
    { ...base, name:'dashboard-actions', args:['--since 7d'], actions:[
      {actionId:'range', values:{range:'all'}},
      {actionId:'range', values:{range:'12d'}},
      {actionId:'range', elementId:'foreign', values:{range:'90d'}},
      {actionId:'range', itemId:'unexpected', values:{range:'90d'}},
      {actionId:'sessions-search', values:{query:'missing'}},
      {actionId:'sessions-search', revision:1, values:{query:''}},
      {actionId:'open-browser'},
      {actionId:'close'},
      {actionId:'range', values:{range:'all'}},
    ] },
  ];
  const cases = [];
  for (const input of definitions) {
    const trace = { notices:[], statuses:[], calls:[], reports:[], documents:[], forms:[], actionErrors:[], hooks:[], closed:0, deleted:[], cacheWrites:[] };
    const hooks = {};
    const registrations = { commands:[], tools:[], capabilities:[], hooks:[] };
    let command, onAction;
    const files = new Map((input.seed ?? []).map(name => [`insights/session-meta/${name}`, 'old']));
    const take = replies => replies.length > 1 ? replies.shift() : replies[0];
    const lists = structuredClone(input.lists);
    const history = structuredClone(input.history ?? {});
    const reply = result => { if (result.error) throw new core.SessionsServiceError(result.error); return result; };
    const service = {
      async list(query, {signal, ...options}) { trace.calls.push(['list',query,options]); return reply(take(lists)); },
      async history(id, {signal, ...options}) { trace.calls.push(['history',id,options]); return reply(take(history[id])); },
    };
    const runtime = {
      storage(scope) {
        if (scope !== 'agent') throw Error('Unexpected storage scope');
        return {
          root: '/agent',
          async mkdir() {},
          async readFile(path) { if (!files.has(path)) throw Error('Not found'); return new TextEncoder().encode(files.get(path)); },
          async writeFile(path, bytes) {
            const text = new TextDecoder().decode(bytes);
            files.set(path,text);
            if (path.endsWith('.html')) {
              const prefix = 'window.__FELAN_INSIGHTS_DATA__=';
              const start = text.indexOf(prefix)+prefix.length;
              trace.reports.push({path,analytics:JSON.parse(text.slice(start,text.indexOf(';</script>',start)))});
            } else if (path.endsWith('.md')) trace.reports.push({path,text});
            else trace.cacheWrites.push({path,sha256:sha(text)});
          },
          async listFiles(path) { return [...files.keys()].filter(k => k.startsWith(path+'/')).map(k => k.slice(path.length+1)); },
          async remove(path) { trace.deleted.push(path); files.delete(path); },
        };
      },
    };
    const ui = {
      async notify(value) { trace.notices.push(value); if(input.failWarning && value.level==='warning') throw Error('Notification unavailable.'); },
      async status(value) { trace.statuses.push(value); },
      async removeStatus(id) { trace.statuses.push(id); },
      async present(document, options) {
        trace.documents.push(document); onAction = options.onAction;
        return { async update(value) { trace.documents.push(value); }, async close() { ++trace.closed; } };
      },
      canRequest(form, options) { trace.forms.push({form,options}); return false; },
      async request() { throw Error('Unsupported forms cannot be requested'); },
    };
    extension({
      services: { get(key) { if (key !== core.SESSIONS_HISTORY_SERVICE) throw Error('Unexpected service'); return service; } },
      ui, runtime,
      on(name, fn) { (hooks[name] ??= []).push(fn); registrations.hooks.push(name); },
      registerCommand(name, {description,handler}) { registrations.commands.push({name,description}); command=handler; },
      registerTool(definition) { registrations.tools.push(definition); },
      registerCapability(definition) { registrations.capabilities.push(definition); },
    });
    for (const args of input.args) await command(args, {});
    for (const {actionId, values = {}, revision, elementId, itemId} of input.actions ?? []) {
      const doc = trace.documents.at(-1);
      try { await onAction({elementId:elementId ?? doc.id, revision:revision ?? doc.revision, actionId, outcome:actionId==='close'?'cancel':'submit', values, ...(itemId && {itemId})}, {signal:new AbortController().signal}); }
      catch (error) { trace.actionErrors.push(error.message); }
      await setImmediate();
    }
    for (const fn of hooks.session_shutdown ?? []) trace.hooks.push(await fn() ?? null);
    cases.push({input,trace});
    cases[0].registrations = registrations;
  }
  const reportInputs = [
    { projectName:'</script>&<>' },
    { export:{generatedAt:now,outputFormats:['html']} },
    { savings:{scope:'all',calls:2,baselineCostUsd:4,actualCostUsd:1,savedCostUsd:3,hasUnpricedMeasurements:false,buckets:[],diagnostics:[]} },
  ];
  const open = [];
  for (const input of [ {can:false}, {actionId:'cancel'}, {actionId:'open',code:0}, {actionId:'open',code:17}, {actionId:'open',code:1} ]) {
    const path = 'report with spaces.html';
    const forms = [], commands = [];
    const descriptor = Object.getOwnPropertyDescriptor(process, 'platform');
    Object.defineProperty(process, 'platform', {value:'darwin'});
    const outcome = await openReportOnHost({
      path, signal:new AbortController().signal,
      ui:{ canRequest(form,options) { forms.push({form,options}); return input.can ?? true; }, async request(form,{signal,...options}) { forms.push({form,options}); return {state:'answered', answer:{actionId:input.actionId}}; } },
      runtime:{async exec(command,args) { commands.push([command,args]); return {code:input.code,stdout:'',stderr:'',killed:false}; } },
    });
    Object.defineProperty(process, 'platform', descriptor);
    open.push({input,path,outcome,forms,commands});
  }
  const result = JSON.stringify({
    now, cli, completions:prefixes.map(input => ({input, result:getInsightsArgumentCompletions(input)})), cases, open,
    reports:reportInputs.map(input => ({input, sha256:sha(renderReport(input))})),
  }, null, 2)+'\n';
  if (process.argv.includes('--write')) await writeFile(file,result);
  else if (await readFile(file,'utf8') !== result) throw Error('Stale Insights extension fixture');
} catch (error) {
  if (error.code !== 'ENOENT' && !(error.code === 'ERR_MODULE_NOT_FOUND' && error.message.includes('/dist/'))) throw error;
  if (error.code === 'ENOENT' && !error.path.includes('/dist/')) throw error;
  console.error(`Skipping live Insights oracle: built TypeScript package is missing. ${error.message}`);
} finally {
  await rm(temp, {recursive:true,force:true});
}
