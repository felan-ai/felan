export async function collectController({ createSubscriptionController }) {
  const steps=[];
  const wall=Date.now;
  let now=1786010400000, calls=[],response;
  Date.now=()=>now;
  const ctl=createSubscriptionController({fetchUsage:async q=>{calls.push([q.modelProvider,q.modelId]); return response;}});
  const rate_limit={primary_window:{limit_window_seconds:18000,used_percent:25},secondary_window:{limit_window_seconds:604800,used_percent:30}};
  const data={rate_limit,additional_rate_limits:[{limit_name:'Spark',rate_limit}],five_hour:{utilization:12,resets_at:'2026-08-06T09:00:00Z'},seven_day:{utilization:24}};
  const good={ok:true,data},missing={ok:false,error:{code:'NO_CREDENTIALS'}},failed={ok:false,error:{code:'FETCH_FAILED'}},limited={ok:false,error:{code:'HTTP_ERROR',httpStatus:429,retryAfterMs:120000}};
  try { for(const [provider,id,delta,force,result,max=3,headers] of [
    ['openai','gpt',0,false,good], ['openai','gpt',1,false,good],['openai','gpt',30000,false,missing],['openai','gpt',1,true,limited],['openai','gpt',119999,true,good],['openai','gpt',1,true,good],
    ['openai-codex','Spark',0,false,good,2],['openai-codex','Spark',1,true,good,3],['openai-codex','Spark',1,true,limited],['openai-codex','Spark',1000,true,good],['anthropic','claude',0,false,good],['claude-code','opus',0,false,good,3,{'anthropic-ratelimit-unified-5h-utilization':'0.14'}],['anthropic','claude',0,true,failed],['anthropic','claude',0,true,missing],['anthropic','claude',0,true,failed],['claude-code','opus',0,false,good],['unsupported','foo',0,false,good],['xai','grok',1,false,good],
  ]) {now+=delta;calls=[];response=result;await ctl.refresh({provider,id},{force});if(headers)ctl.observeProviderResponse({provider,id},headers);const s=ctl.state;const {error}=s.usage??{};
    const values={loading:s.loading,windows:(s.usage?.windows??[]).filter(w=>s.provider!=='codex'||!w.label.includes(' ')).slice(0,max),...(s.provider?{provider:s.provider}:{}),...(error?{error:{code:error.code,...(error.httpStatus===undefined?{}:{httpStatus:error.httpStatus})}}:{})};steps.push({provider,id,now,force,result,calls,values,...(max!==3?{max}:{}),...(headers?{headers}:{})});}
  }finally{ctl.clear();Date.now=wall;}
  return steps;
}
