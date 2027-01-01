import {localDirectory,verifySdk} from './binding.mjs';
// One configured local agent/workspace. No polling, logging or Runtime reads.
// A submission receipt is historical; dismiss/revoke/approval/execution are unknown.
export function createSubmissionIndicator({binding,trustDir}){
 let state='none',closed=false;
 const listeners=new Set();
 function record(result){
  if(closed||!binding||result?.execution_supported!==false||typeof result.request_id!=='string'||!/^[a-f0-9]{32}$/.test(result.request_id))return;
  // An unresolved actual attempt remains uncertain for this plugin lifetime.
  // The caller records only nonduplicate terminal attempt results.
  const next=result.status==='submission-unresolved'?'unresolved':result.status==='queued-not-executed'&&state==='none'?'submitted':state;
  if(next===state)return;state=next;
  for(const listener of listeners)void listener.publish();
 }
 async function subscribe(input,{paseo,signal,push}){
  if(closed||!binding||signal.aborted||input.agentId!==binding.source.agent||input.workspaceId!==binding.source.workspace||listeners.size>=16)return ()=>{};
  let alive=true,last,tail=Promise.resolve();
  const stop=()=>{if(!alive)return;alive=false;signal.removeEventListener('abort',stop);listeners.delete(listener);};
  const listener={stop,publish(){
   tail=tail.then(async()=>{
    if(!alive||closed||signal.aborted)return;
    if(!localDirectory(binding.source,trustDir)||!await verifySdk(paseo,binding,binding.source,signal)){
     if(alive&&!closed&&!signal.aborted)await push({state:'none'});
     stop();return;
    }
    if(!alive||closed||signal.aborted||last===state)return;
    const next=state;await push({state:next});last=next;
   }).catch(stop);
   return tail;
  }};
  listeners.add(listener);signal.addEventListener('abort',stop,{once:true});
  if(signal.aborted)stop();else await listener.publish();
  return stop;
 }
 function close(){closed=true;state='none';for(const listener of [...listeners])listener.stop();listeners.clear();}
 // Make abort cleanup explicit even if the host hasn't cancelled yet.
 return {record,subscribe,close};
}

// Guest-only, informational. The local daemon validates a current agent/workspace
// before emitting a state; neither these identities nor the receipt grant host authority.
export function createGuestSubmissionIndicator(){
 const sources=new Map(), listeners=new Set();
 let closed=false;
 const key=s=>JSON.stringify([s.agent,s.workspace]);
 function register(source){
  if(closed)return;
  const k=key(source),old=sources.get(k);
  if(old?.source.cwd===source.cwd)return;
  if(!old&&sources.size>=64)return;
  sources.set(k,{source,attempts:new Map()});
  for(const l of listeners)if(l.key===k)void l.publish();
 }
 function record(source,result){
  const entry=sources.get(key(source));
  if(closed||!entry||entry.source.cwd!==source.cwd||
     result?.execution_supported!==false||!/^[a-f0-9]{32}$/.test(result.request_id??''))return;
  const id=result.request_id,old=entry.attempts.get(id);
  if(result.status==='owner-result'){
   if(old!=='submitted')return;
   entry.attempts.delete(id);
  }else if(result.status==='queued-not-executed'||result.status==='submission-unresolved'){
   if(old||entry.attempts.size>=16)return;
   entry.attempts.set(id,result.status==='queued-not-executed'?'submitted':'unresolved');
  }else return;
  for(const l of listeners)if(l.key===key(source))void l.publish();
 }
 const state=e=>[...e.attempts.values()].includes('unresolved')?'unresolved':e.attempts.size?'submitted':'none';
 async function subscribe(input,{paseo,signal,push}){
  const k=JSON.stringify([input.agentId,input.workspaceId]),entry=sources.get(k);
  if(closed||!entry||signal.aborted||listeners.size>=16)return ()=>{};
  let alive=true,last,tail=Promise.resolve();
  const stop=()=>{if(!alive)return;alive=false;signal.removeEventListener('abort',stop);listeners.delete(listener);};
  const listener={key:k,stop,publish(){
   tail=tail.then(async()=>{
    if(!alive||closed||signal.aborted)return;
    const current=sources.get(k);
    let serverId;
    // The guest SDK is only used to scope its own cosmetic indicator.
    // Avoid an unbounded host RPC if the daemon disconnects.
    let timer;
    try{serverId=await Promise.race([paseo.hosts.list().then(x=>x?.self?.serverId),new Promise(resolve=>{timer=setTimeout(resolve,3000);timer.unref?.();})]);}
    catch{}finally{clearTimeout(timer);}
    if(!serverId||current!==entry||!await verifySdk(paseo,{source:entry.source,serverId},entry.source,signal)){
     if(alive&&!closed&&!signal.aborted)await push({state:'none'});
     stop();return;
    }
    if(!alive||closed||signal.aborted||sources.get(k)!==entry)return;
    const next=state(entry);
    if(last!==next){await push({state:next});last=next;}
   }).catch(stop);
   return tail;
  }};
  listeners.add(listener);signal.addEventListener('abort',stop,{once:true});
  if(signal.aborted)stop();else await listener.publish();
  return stop;
 }
 function close(){closed=true;for(const listener of [...listeners])listener.stop();sources.clear();}
 return {register,record,subscribe,close};
}
