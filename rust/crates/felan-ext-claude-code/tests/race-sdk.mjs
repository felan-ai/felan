import {existsSync, readFileSync, realpathSync} from 'node:fs';
import {basename, join} from 'node:path';

const sessionId = n => `00000000-0000-4000-8000-${String(n).padStart(12, '0')}`;

export function raceQuery({prompt, options}, name, generation, trace, wait) {
  const {cwd, resume, persistSession, mcpServers} = options;
  const project = realpathSync(cwd).normalize('NFC').replace(/[^a-zA-Z0-9]/g, '-');
  const file = join(process.env.CLAUDE_CONFIG_DIR, 'projects', project, `${resume}.jsonl`);
  const history = resume && existsSync(file) ? readFileSync(file, 'utf8').trim().split('\n')
    .map(line => JSON.parse(line).message.content) : [];
  trace({spawn: generation, cwd: realpathSync(cwd)===realpathSync(process.cwd())?'<runtime-cwd>':basename(cwd), resume: resume ? resume.startsWith('00000000-0000-4000-8000-') ? resume : 'rotated' : null, ...(history.length && {history}), ...(persistSession === false && {isolated: true, system: options.systemPrompt ?? null, tools: !!mcpServers})});
  if (name==='thinking-off') trace({thinking:options.thinking ?? null,effort:options.effort ?? null});
  const server = mcpServers?.['custom-tools'].instance;
  const answer = text => ({type:'result', subtype:'success', result:text});
  const q = (async function* () {
    if (persistSession === false) {
      trace({prompt});
      await wait('summary');
      yield answer(`Summary in ${basename(cwd)}`);
      return;
    }
    let i = 0;
    const iterator = prompt[Symbol.asyncIterator]();
    let step = await iterator.next();
    while (!step.done) {
      i++;
      trace({prompt: step.value});
      yield {type:'system', subtype:'init', session_id:resume ?? sessionId(generation)};
      if (name.startsWith('late-') && generation === 1) {
        trace({gate:'late'});
        await wait('late');
        if(name==='late-error') throw Error('Late failure');
        if(name==='late-abort') return;
      }
      if(name==='failed-retry'&&generation===1) {
        yield {type:'result',subtype:'error_during_execution',errors:['offline']};
        return;
      }
      if (name==='cross-child'&&i===1) {
        const gate=generation===1?'late':'child';
        trace({gate});await wait(gate);
      }
      if ((name.startsWith('orphan-')&&name!=='orphan-start'&&generation===1&&i===1) || (name.startsWith('rewrite') && name !== 'rewrite-before-query' && generation <= (['rewrite-twice','rewrite-siblings','rewrite-late-result','rewrite-both','rewrite-unattributed'].includes(name) ? 2 : 1) && i === 1) || (name.startsWith('steer') && generation === 1 && i === 1)) {
        const id = `toolu_${generation}`;
        yield {type:'assistant',message:{id:`tool-${generation}`,content:[{type:'tool_use',id,name:'mcp__custom-tools__read',input:{file_path:id}}]}};
        const pending = server.handlers.get('tools/call')({params:{name:'read',_meta:{'claudecode/toolUseId':id}}});
        let next;
        if(name==='steer-rejected') next=await iterator.return();
        trace({parked: id});
        if (name.startsWith('steer') && name!=='steer-rejected') {
          const steer = await iterator.next();
          trace({steer: steer.value});
          next = iterator.next();
        }
        const result = await pending;
        if (name.startsWith('orphan-')) return;
        trace({tool: id, result});
        if (name.startsWith('rewrite') && !['rewrite-siblings','rewrite-late-result','rewrite-unattributed'].includes(name)) return;
        if (name.startsWith('rewrite') && result.isError !== true) {
          if(name==='rewrite-late-result') yield answer('Abandoned answer');
          return;
        }
        yield answer('Tool answer');
        if (name==='steer-undrained') yield answer('Undrained answer');
        step = await (next ?? iterator.next());
        continue;
      }
      yield answer(`Answer ${generation}.${i}`);
      step = await iterator.next();
    }
    if (name === 'cancel-retire' && generation === 1) {
      trace({gate:'retire'});
      await wait('retire');
    }
  })();
  q.close=()=>{};
  q.interrupt=async()=>{};
  q.applyFlagSettings=async settings=>{trace({settings}); await wait('effort');};
  return q;
}
