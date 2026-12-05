const stream=event=>({type:'stream_event',event});
const start=id=>stream({type:'message_start',message:{id}}),stop=stream({type:'message_stop'});
const block=(index,content_block)=>stream({type:'content_block_start',index,content_block});
const delta=(index,delta)=>stream({type:'content_block_delta',index,delta});
const end=index=>stream({type:'content_block_stop',index});
const call=(id,name='mcp__custom-tools__read')=>({type:'tool_use',id,name,input:{}});
const completed=(id,name)=>[block(0,call(id,name)),delta(0,{type:'input_json_delta',partial_json:'{"path":"file"}'}),end(0)];
const stalled=[start('stalled'),block(0,{type:'thinking',thinking:''}),delta(0,{type:'thinking_delta',thinking:'partial'}),block(1,call('broken')),delta(1,{type:'input_json_delta',partial_json:'{"p'})];
const cut=[start('cut'),block(0,{type:'text',text:''}),delta(0,{type:'text_delta',text:'Hi'}),end(0),block(1,call('no-result')),stop];
const final={type:'result',subtype:'success',result:'Hi'};
const assistant=(id,...content)=>({type:'assistant',message:{id,content}});
const failure={type:'result',subtype:'success',is_error:true,result:'Temporary error'};
const synthetic={type:'assistant',message:{model:'<synthetic>',content:[{type:'text',text:failure.result}]}};
export const scripted={
 'fallback-after-stall':[...stalled,assistant('new',{type:'thinking',thinking:'done',signature:'s'},call('a'),call('b'))],
 'stream-after-stall':[...stalled,start('new'),...completed('retry'),stop],
 'repeat-assistant':[start('kept'),block(0,{type:'text',text:''}),delta(0,{type:'text_delta',text:'Hi'}),end(0),assistant('kept',{type:'text',text:'Hi'}),stop,final],
 'cut-and-resume':[...cut,start('resumed'),...completed('retry'),stop],
 'cut-and-fallback':[...cut,assistant('resumed',call('retry'))],
 'completed-sibling':[start('batch'),...completed('kept'),block(1,call('cut')),stop],
 'served-retry':[start('unserved'),...completed('phantom','Read'),stop,start('fresh'),...completed('served'),stop],
 'served-fallback':[assistant('msg',call('unknown','Read'),call('served'))],
 'usage-patches':[stream({type:'message_start',message:{id:'usage',usage:{input_tokens:10,cache_read_input_tokens:15,cache_creation_input_tokens:7,cache_creation:{ephemeral_1h_input_tokens:4},output_tokens:100,output_tokens_details:{thinking_tokens:40}}}}),stream({type:'message_delta',usage:{output_tokens:120}}),stop,final],
 'callback-error':[{type:'rate_limit_event',rate_limit_info:{status:'allowed',resetsAt:1789770600,unifiedWindows:{five_hour:{utilization:0.14,resetsAt:1789770600},seven_day:{utilization:0.01,resetsAt:1790042400},seven_day_overage_included:{utilization:0.5},seven_day_opus:{utilization:0.3}}}},final],
 'rate-warning':[{type:'rate_limit_event',rate_limit_info:{status:'allowed_warning',rateLimitType:'five_hour'}},final],
 'rate-rejection':[{type:'rate_limit_event',rate_limit_info:{status:'rejected',rateLimitType:'five_hour'}},failure],
 'synthetic-error':[synthetic,failure], 'stalled-synthetic':[...stalled,synthetic,failure],
 'joined-errors':[{type:'result',subtype:'error_during_execution',errors:['one','two']}],
 'empty-error':[{...failure,result:''}], 'no-errors':[{type:'result',subtype:'error_during_execution',errors:[]}],
 'budget-error':[{type:'result',subtype:'error_max_budget_usd'}], 'auth-mention':[{...final,result:'What is an invalid API key?'}],
 'error-summary':[failure], 'default-effort-summary':[final],
};
