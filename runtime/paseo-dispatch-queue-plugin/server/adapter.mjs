// Explicit owner review and one use of the public, same-daemon Paseo API.
// No cross-host clients, provider selection, auto wake, background worker,
// arbitrary command, alternate accounts, automatic retries or chat forwarding.
import {randomUUID} from 'node:crypto';
import {hex,queueReply} from './transport.mjs';
const id=s=>typeof s==='string'&&/^[A-Za-z0-9_.-]{1,128}$/.test(s);
const allowedStatus=new Set(['initializing','running','idle','error','closed']);
const exact=(a,b)=>JSON.stringify(a)===JSON.stringify(b);
const ref=(q)=>({project:q.project,scope:q.scope,task:q.task});
const check=(v,code='unavailable')=>{if(!v)throw Error(code);};
const quiet=s=>!s.activeTurn&&!s.nextTurnPending&&!s.pendingPermissions?.length&&!s.backgroundWork?.count&&!s.waitingOn&&!s.localWaitingOn;
const error=e=>({kind:'error',error:['denied','stale','unsupported-reasoning','unavailable','manual-stop','unresolved'].includes(e?.message)?e.message:'unavailable'});
async function target(paseo,parentId,reasoning){
 // Only the owning daemon's identity, never select another connected host.
 const serverId=(await paseo.hosts.list())?.self?.serverId;
 check(id(serverId)&&id(parentId),'denied');
 const parent=paseo.agents.ref(parentId), p=(await parent.refresh())?.agent;
 check(p?.id===parentId&&parent.address?.serverId===serverId&&parent.address?.agentId===parentId&&
  id(p.workspaceId)&&!p.background&&!p.internal&&!p.archivedAt&&['initializing','idle','running'].includes(p.status),'denied');
 const workspace=paseo.workspaces.ref(p.workspaceId),w=await workspace.refresh();
 check(w?.id===p.workspaceId&&w.workspaceDirectory===p.cwd&&typeof p.cwd==='string'&&p.cwd.startsWith('/')&&
  !p.cwd.split('/').some(s=>s==='.'||s==='..')&&!/[\x00-\x1f]/.test(p.cwd)&&!w.background&&!w.internal&&!w.archivingAt&&!w.archivedAt,
  'denied');
 // Inherit exactly the selected parent's model, and require the requested
 // native thinking-option ID on that model. No quota/provider/account routing.
 check(typeof p.provider==='string'&&p.provider.length>0&&p.provider.length<=128&&!p.provider.includes('/')&&
  typeof p.model==='string'&&p.model.length>0&&p.model.length<=256,'unsupported-reasoning');
 const models=await paseo.providers.listModels(p.provider,{cwd:p.cwd});
 check(models?.provider===p.provider&&!models.error,'unsupported-reasoning');
 const model=(models.models??[]).filter(m=>m.id===p.model&&m.provider===p.provider&&m.isSelectable!==false);
 check(model.length===1&&model[0].thinkingOptions?.some(o=>o.id===reasoning),'unsupported-reasoning');
 return {parent,workspace,route:{serverId,parentId,workspaceId:w.id,directory:w.workspaceDirectory,provider:p.provider,model:p.model,reasoning}};
}
function childValid(s,child,job){
 const r=job.route;
 return s?.id===job.childId&&child.id===job.childId&&child.address?.agentId===job.childId&&child.address?.serverId===r.serverId&&
    s.workspaceId===r.workspaceId&&s.cwd===r.directory&&s.provider===r.provider&&s.model===r.model&&
    s.labels?.['lyra.dispatch-task']===job.task&&s.labels?.['paseo.parent-agent-id']===r.parentId&&
    s.labels?.['paseo.parent-server-id']===r.serverId&&!s.background&&!s.internal;
}
function readyDraft(s,child,job){
 return childValid(s,child,job)&&!s.archivedAt&&['idle','initializing'].includes(s.status)&&quiet(s)&&s.lastUserMessageAt===null&&
  s.thinkingOptionId===job.route.reasoning&&s.effectiveThinkingOptionId===job.route.reasoning;
}
export function makeAdapter({call,now=()=>Date.now(),uuid=randomUUID}){
 const plans=new Map(),jobs=new Map(),locks=new Set();
 const lookup=async(q,op='status')=>{
   const request={op,...ref(q)};
   if(op==='list')delete request.task;
   const value=await call(request);
   check(queueReply(request,value));
   return value;
 };
 const getJob=q=>{const job=jobs.get(q.task);check(job&&exact(ref(job),ref(q)),'unresolved');return job;};
 const view=(job,s)=>({kind:'handoff',requested:job.route.reasoning,effective:typeof s?.effectiveThinkingOptionId==='string'&&/^[a-zA-Z0-9._-]{1,128}$/.test(s.effectiveThinkingOptionId)?s.effectiveThinkingOptionId:null,task:job.task,childId:job.childId,phase:job.phase,
   status:allowedStatus.has(s?.status)?s.status:null,active:!!s&&!quiet(s),manualStop:true,
   canReport:job.phase==='submitted'&&!!s&&s.status==='idle'&&quiet(s)&&!!s.lastUserMessageAt,
   canWithdraw:!!s&&['idle','closed','error'].includes(s.status)&&quiet(s)});
 async function observe(paseo,job){
  const child=paseo.agents.ref(job.childId),s=(await child.refresh())?.agent;
  check(childValid(s,child,job),'unresolved');return {child,s};
 }
 async function exclusive(q,fn){check(!locks.has(q.task),'stale');locks.add(q.task);try{return await fn();}finally{locks.delete(q.task);}}
 return async function perform(paseo,q){
  try{
   check(hex(q.project,16)&&hex(q.scope,32)&&(q.op==='list'||q.op==='enqueue'||hex(q.task,32)),'denied');
   switch(q.op){
    case 'enqueue':{
     const r=await lookup(q,'list');
     check(r.revision===q.revision&&r.parent_scope.active_count<r.parent_scope.active_limit,'stale');
     if(q.previous!==null)check(r.tasks.some(t=>t.id===q.previous&&t.state==='completion-reported'),'stale');
     const {project,scope,title,prompt,reasoning,previous}=q;
     const request={project,scope,title,prompt,reasoning,expected_revision:r.revision,
       ...(previous===null?{op:'create'}:{op:'new-task',previous})};
     // Only a queue mutation. Never create a chat or transmit a prompt here.
     try{
      const value=await call(request);
      check(queueReply(request,value));
      return {kind:'queued',task:value.task};
     }catch{return {kind:'error',error:'unresolved'};}
    }
    case 'list':{const r=await lookup(q,'list');return {kind:'queue',revision:r.revision,parent_scope:r.parent_scope,tasks:r.tasks};}
    case 'prepare':{
     const r=await lookup(q);check(r.task.state==='pending-handoff'&&!jobs.has(q.task),'stale');
     const t=await target(paseo,r.parent_scope.parent,r.task.reasoning);
     // No unbounded plans or hidden launch. Every plan needs a second click.
     for(const [key,p] of plans)if(p.expiry<=now()||p.task.id===q.task)plans.delete(key);
     check(plans.size<16,'unavailable');
     const confirmation=uuid();
     plans.set(confirmation,{route:t.route,task:r.task,revision:r.revision,project:q.project,scope:q.scope,expiry:now()+120000});
     return {kind:'review',confirmation,project:q.project,scope:q.scope,task:r.task,route:t.route};
    }
    case 'confirm':return await exclusive(q,async()=>{
     const plan=plans.get(q.confirmation);plans.delete(q.confirmation);
     check(plan&&plan.expiry>now()&&plan.project===q.project&&plan.scope===q.scope&&plan.task.id===q.task&&!jobs.has(q.task)&&jobs.size<64,'stale');
     const r=await lookup(q);check(r.revision===plan.revision&&r.parent_scope.parent===plan.route.parentId&&exact(r.task,plan.task),'stale');
     const t=await target(paseo,plan.route.parentId,plan.route.reasoning);check(exact(t.route,plan.route),'stale');
     // A durable claim precedes the single SDK submission. A lost response
     // or failed create never retries or sends a second prompt.
     let claimed;try{claimed=await call({op:'claim',...ref(q),expected_revision:plan.revision});}catch{throw Error('unresolved');}
     check(queueReply({op:'claim',...ref(q)},claimed)&&claimed.task.state==='handoff-claimed','unresolved');
     const job={...ref(q),route:plan.route,receipt:claimed.receipt,childId:uuid(),messageId:uuid(),phase:'creation-unresolved'};
     jobs.set(q.task,job);
     try{
      const latest=await target(paseo,plan.route.parentId,plan.route.reasoning);check(exact(latest.route,plan.route),'stale');
      const liveClaim=await lookup(q);check(liveClaim.task.state==='handoff-claimed'&&liveClaim.task.created_revision===plan.task.created_revision,'stale');
      const child=await latest.workspace.agents.create({agentId:job.childId,idempotencyKey:'lyra-handoff-'+q.task,
       config:{provider:plan.route.provider+'/'+plan.route.model,thinkingOptionId:plan.route.reasoning},
       parent:latest.parent.address,title:plan.task.title,background:false,labels:{'lyra.dispatch-task':q.task}});
      job.phase='not-submitted';
      const s=(await child.refresh())?.agent;
      if(!readyDraft(s,child,job))return view(job,childValid(s,child,job)?s:null);
      const again=await target(paseo,plan.route.parentId,plan.route.reasoning);check(exact(again.route,plan.route),'unresolved');
      const stillClaimed=await lookup(q);check(stillClaimed.task.state==='handoff-claimed'&&stillClaimed.task.created_revision===plan.task.created_revision,'unresolved');
      const last=(await child.refresh())?.agent;
      if(!readyDraft(last,child,job))return view(job,childValid(last,child,job)?last:null);
      job.phase='submission-unresolved';
      await child.send(plan.task.prompt,{messageId:job.messageId,activeTurnBehavior:'queue'});
      job.phase='submitted';
      const current=(await child.refresh())?.agent;
      return view(job,childValid(current,child,job)?current:null);
     }catch{return view(job,null);}
    });
    case 'observe':{const job=getJob(q);const {s}=await observe(paseo,job);return view(job,s);}
    case 'report':return await exclusive(q,async()=>{
      const job=getJob(q);check(job.phase==='submitted'&&typeof q.summary==='string'&&q.summary.trim()&&Buffer.byteLength(q.summary)<=8192,'unresolved');
      const {child,s}=await observe(paseo,job);
      check(s.status==='idle'&&quiet(s)&&s.lastUserMessageAt,'manual-stop');
      // Explicit owner action after reviewing the native chat. Do not copy
      // any transcript or report an idle/unsubmitted initial draft as complete.
      const result=await child.waitForFinish(1000);
      check(result?.status==='idle'&&childValid(result.final,child,job)&&quiet(result.final)&&result.final.lastUserMessageAt,'unresolved');
      const r=await lookup(q);check(r.task.state==='handoff-claimed','stale');
      await call({op:'report',...ref(q),expected_revision:r.revision,receipt:job.receipt,summary:q.summary});
      jobs.delete(q.task);return {kind:'done',state:'completion-reported'};
    });
    case 'withdraw':return await exclusive(q,async()=>{
      const job=getJob(q);const {s}=await observe(paseo,job);
      // The pinned public SDK cannot interrupt a running turn. Archive and
      // detach are not substitutes. User stops it through native Paseo.
      check(['idle','closed','error'].includes(s.status)&&quiet(s),'manual-stop');
      const r=await lookup(q);check(r.task.state==='handoff-claimed','stale');
      await call({op:'cancel',...ref(q),expected_revision:r.revision});jobs.delete(q.task);
      return {kind:'done',state:'cancelled'};
    });
    case 'archive':return await exclusive(q,async()=>{
      const r=await lookup(q);
      check(r.revision===q.revision&&['cancelled','completion-reported'].includes(r.task.state)&&!jobs.has(q.task),'stale');
      const request={op:'archive',...ref(q),expected_revision:r.revision};
      const saved=await call(request);
      check(queueReply(request,saved)&&saved.task.state==='archived','unresolved');
      return {kind:'done',state:'archived'};
    });
    case 'cancel-pending':return await exclusive(q,async()=>{
      const r=await lookup(q);check(r.task.state==='pending-handoff'&&!jobs.has(q.task),'stale');
      await call({op:'cancel',...ref(q),expected_revision:r.revision});return {kind:'done',state:'cancelled'};
    });
    default:return {kind:'error',error:'denied'};
   }
  }catch(e){return error(e);}
 };
}
