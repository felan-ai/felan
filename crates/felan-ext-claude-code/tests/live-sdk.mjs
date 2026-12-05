export function liveQuery({prompt,options},trace){
  const server=options.mcpServers['custom-tools'].instance;
  const op=async function*(){
    let n=0;
    for await(const p of prompt){
      trace({prompt:p});
      if(++n===1){
        yield {type:'system',subtype:'init',session_id:'00000000-0000-4000-8000-000000000001'};
        yield {type:'assistant',message:{id:'m1',content:['alpha','beta'].map(id=>({type:'tool_use',id,name:'mcp__custom-tools__read',input:{file_path:id}}))}};
        const results=await Promise.all(['beta','alpha'].map(id=>server.handlers.get('tools/call')({params:{name:'read',_meta:{'claudecode/toolUseId':id}}})));
        trace({results});yield {type:'result',subtype:'success',result:results.map(r=>r.content[0].text).join('/')};
      }else yield {type:'result',subtype:'success',result:'next answer'};
    }
  };
  trace({spawn:true});const q=op();q.applyFlagSettings=async settings=>trace({settings});q.interrupt=async()=>{};q.close=()=>{};return q;
}
