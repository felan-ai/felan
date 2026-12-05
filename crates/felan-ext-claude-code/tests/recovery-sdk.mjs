import {existsSync, readFileSync, realpathSync} from 'node:fs';
import {join} from 'node:path';

const sessionId = '00000000-0000-4000-8000-000000000001';

export function recoveryQuery({prompt, options}, scenario, generation, trace, hardExit) {
  const {resume, effort, cwd} = options;
  const project = realpathSync(cwd).normalize('NFC').replace(/[^a-zA-Z0-9]/g, '-');
  const path = join(process.env.CLAUDE_CONFIG_DIR, 'projects', project, `${resume}.jsonl`);
  const history = resume && existsSync(path)
    ? readFileSync(path, 'utf8').trim().split('\n').map(l => JSON.parse(l).message.content) : [];
  trace({spawn:generation, resume:resume === sessionId ? 'same' : resume ? 'rotated' : null, effort, history});
  if(scenario==='effort-timeout'&&generation===1) {
    const timer=globalThis.setTimeout;
    globalThis.setTimeout=(cb,ms,...args)=>{
      if(ms!==10000)return timer(cb,ms,...args);
      globalThis.setTimeout=timer;
      const handle=timer(cb,0,...args);
      handle.unref=()=>handle;
      return handle;
    };
  }
  let close;
  const closed = new Promise(resolve => { close = resolve; });
  const q = (async function* () {
    let turns = 0;
    for await (const p of prompt) {
      turns++;
      trace({prompt:p.message.content});
      if (scenario === 'exit-before-answer' && turns === 2 && generation === 1) {
        if (hardExit) process.exit(1);
        return;
      }
      yield {type:'system',subtype:'init',session_id:resume ?? sessionId};
      if (scenario === 'abort-response' && turns === 2 && generation === 1) {
        for (const event of [
          {type:'message_start',message:{id:'partial',usage:{}}},
          {type:'content_block_start',index:0,content_block:{type:'text',text:''}},
          {type:'content_block_delta',index:0,delta:{type:'text_delta',text:'unfinished'}},
        ]) yield {type:'stream_event',event};
        await closed;
        return;
      }
      yield {type:'result',subtype:'success',result:`Answer ${generation}.${turns}`};
      if (generation === 1 && scenario === 'idle-failure') throw Error('Claude Code process exited with code 1');
      if (generation === 1 && scenario === 'stale') {
        yield {type:'assistant',message:{id:'stray',content:[{type:'text',text:'Unprompted.'}]}};
        return;
      }
    }
    if(generation===1 && scenario==='effort-stray') yield {type:'system',subtype:'status',status:null};
  })();
  q.close=close;
  q.interrupt=async()=>close();
  q.applyFlagSettings=async settings=>{trace({settings});if(generation===1&&['effort-failure','effort-stray'].includes(scenario))throw Error('rejected');if(generation===1&&scenario==='effort-timeout')return new Promise(()=>{});};
  return q;
}
