const message = (id, role, content) => ({ id, type: 'message', timestamp: id, message: { role, content } });
const rich = [
  message('root', 'user', ' Choose the auth approach\u0000 '),
  message('active', 'assistant', [{ type: 'thinking', thinking: 'secret' }, { type: 'text', text: 'We chose tokens. [literal]' }]),
  message('tool', 'toolResult', [{type:'text', text:'auth result'}, {type:'image', data:'not text'}]),
  message('custom', 'custom', 'oauth is a word'),
  { id: 'shell', type: 'message', message: { role: 'bashExecution', command: 'status', output: 'auth check' } },
  { id: 'hidden', type: 'message', message: { role: 'bashExecution', excludeFromContext: true, output: 'auth' } },
  { id: 'summary', type: 'compaction', summary: 'auth checkpoint' },
  { id: 'branch', type: 'branch_summary', summary: 'old auth' },
  { id: 'note', type: 'custom_message', customType: 'note', content: 'auth hint' },
  ...['pi-progressive-context', 'felan-memory-context', 'felan-session-compaction-fallback'].map(t => ({id:t, type:'custom_message', customType:t, content:'auth'})),
  { id: 'diagnostic', type: 'custom', customType:'felan-session-compaction-fallback', data:'auth' },
  message('unknown', 'system', 'auth'), {}, null,
];
const cases = [
  ['auth', 'rich', { query: 'auth' }], ['literal regex', 'rich', { query: '[literal]' }],
  ['bounded literal search', 'rich', { query: '.*' }], ['sources', 'rich', { expand: ['active', 'shell'] }],
  ['missing expansion', 'rich', { expand: ['active', 'sibling'] }], ['metadata not expandable', 'rich', {expand:['diagnostic']}],
  ['newest', 'rich', {}], ['no matches', 'rich', {query:'unknown phrase'}],
  ['no entries', 'empty', {}], ['stale cursor', 'rich', {cursor:'other:0'}],
  ['unavailable', null, {query:'auth'}], ['abort', null, {}, true],
  ['bounded scan', 'many', {query:'earliest'}], ['bounded snippet', 'long', {}], ['bounded expansion', 'long', {expand:['long']}],
  ['phrase and word scores', 'rich', {query:'  auth\u00a0check  '}],
];
export async function collect(tool) {
  const branches = {rich, empty:[], long:[message('long','user','界'.repeat(680))], many:Array.from({length:4097}, (_,i)=>message(String(i),'user',i?'new':'earliest'))};
  const outputs=[];
  async function run(name, branch, args, abort=false) {
    const ctx = {sessionManager:{getBranch:()=>{if(branch===null)throw Error('unavailable');return branches[branch]},getSessionId:()=> 'session-1'}};
    try {
      const result = await tool.execute('recall', args, abort?AbortSignal.abort():undefined, undefined, ctx);
      outputs.push({name,branch,args,result});return result;
    } catch (e) { outputs.push({name,branch,args,abort,error:e.message}); }
  }
  for(const args of cases) await run(...args);
  const page=await run('first page','rich',{query:'auth',limit:2});
  const cursor=page.content[0].text.split('cursor: ').at(-1);
  await run('second page','rich',{query:'auth',limit:2,cursor});
  await run('query change','rich',{query:'tokens',cursor});
  await run('lineage change','long',{query:'auth',cursor});
  return {branches:{rich,empty:[],long:branches.long},cases:outputs};
}
