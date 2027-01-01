import test from 'node:test';
import assert from 'node:assert/strict';
import {makeAdapter} from './server/adapter.mjs';
const scope='a'.repeat(32),project='b'.repeat(16),task='c'.repeat(32),receipt='d'.repeat(64),parentId='parent-a',workspaceId='ws-a',serverId='local-daemon';
const q={scope,project,task};
function fixture({reasoning='medium',failCreate=false,failSend=false,secondSnapshot={}}={}){
 let childReads=0;
 let revision=1,state='pending-handoff',claims=0,creates=0,sends=0,reported=0,cancels=0,childId='',last=null;
 const p={id:parentId,workspaceId,cwd:'/local/project',provider:'codex',model:'chosen-model',status:'idle',background:false,archivedAt:null};
 const ws={id:workspaceId,workspaceDirectory:p.cwd,background:false};
 const result=()=>({id:task,scope,title:'Review',prompt:'Synthetic task',reasoning,state,created_revision:1,previous:null,reported_summary:null});
 const reply=()=>({revision,execution_supported:false,handoff_only:true,parent_scope:{scope,project,parent:parentId,active_count:state==='pending-handoff'||state==='handoff-claimed'?1:0,active_limit:4}});
 const call=async input=>{
  assert.equal(input.project,project);assert.equal(input.scope,scope);
  if(input.op==='list')return {...reply(),tasks:[result()]};
  assert.equal(input.task,task);
  if(input.op==='status')return {...reply(),task:result()};
  assert.equal(input.expected_revision,revision);
  if(input.op==='claim'){assert.equal(state,'pending-handoff');claims++;state='handoff-claimed';revision++;return {...reply(),task:result(),receipt};}
  if(input.op==='report'){assert.equal(input.receipt,receipt);assert.equal(input.summary,'Owner-reviewed result');reported++;state='completion-reported';revision++;return {...reply(),task:result()};}
  if(input.op==='cancel'){cancels++;state='cancelled';revision++;return {...reply(),task:result()};}
  throw Error('unexpected operation');
 };
 const parent={id:parentId,address:{agentId:parentId,serverId},refresh:async()=>({agent:{...p}})};
 const handle={
  get id(){return childId;},get address(){return {agentId:childId,serverId};},
  refresh:async()=>{if(++childReads===2)last={...last,...secondSnapshot};return{agent:last&&{...last}};},
  send:async(prompt,options)=>{
   sends++;assert.equal(prompt,'Synthetic task');assert.equal(options.activeTurnBehavior,'queue');assert(options.messageId);
   if(failSend)throw Error('uncertain');
   last={...last,status:'running',activeTurn:{turnId:'one'},lastUserMessageAt:'now'};
  },
  waitForFinish:async()=>({status:'idle',final:{...last},error:null,lastMessage:'not copied'}),
  archive:()=>assert.fail('never fake cancellation'),detach:()=>assert.fail('never fake cancellation')
 };
 const paseo={
  hosts:{list:async()=>({self:{serverId},hosts:[{serverId:'other-host'}]}),client:()=>assert.fail('never route to other host')},
  agents:{ref:id=>id===parentId?parent:id===childId?handle:assert.fail('wrong child')},
  workspaces:{ref:id=>{assert.equal(id,workspaceId);return {refresh:async()=>({...ws}),agents:{create:async opts=>{
   creates++;assert.equal(opts.config.provider,'codex/chosen-model');assert.equal(opts.config.thinkingOptionId,reasoning);
   assert.deepEqual(opts.parent,parent.address);assert.equal(opts.prompt,undefined);assert.equal(opts.background,false);
   assert.equal(opts.idempotencyKey,'lyra-handoff-'+task);assert.equal(opts.env,undefined);assert.equal(opts.config.options,undefined);
   childId=opts.agentId;if(failCreate)throw Error('unknown');
   last={id:childId,workspaceId,cwd:ws.workspaceDirectory,provider:p.provider,model:p.model,background:false,
      thinkingOptionId:reasoning,effectiveThinkingOptionId:reasoning,status:'idle',activeTurn:null,nextTurnPending:false,lastUserMessageAt:null,pendingPermissions:[],
      labels:{...opts.labels,'paseo.parent-agent-id':parentId,'paseo.parent-server-id':serverId}};
   return handle;
  }}};}},
  providers:{listModels:async(provider,options)=>{
   assert.equal(provider,'codex');assert.equal(options.cwd,p.cwd);
   return {provider,models:[{provider,id:'chosen-model',thinkingOptions:[{id:'medium'},{id:'high'}]}]};
  }}
 };
 const adapter=makeAdapter({call});
 return {run:op=>adapter(paseo,{...q,...op}),counts:()=>({claims,creates,sends,reported,cancels}),p,ws,
  idle(extra={}){last={...last,status:'idle',activeTurn:null,attentionReason:'finished',...extra};}};
}
test('owner explicitly reviews exact target before one SDK create and send; manual stop only',async()=>{
 const f=fixture(),review=await f.run({op:'prepare'});
 assert.equal(review.kind,'review');assert.equal(review.route.directory,'/local/project');assert.equal(review.route.parentId,parentId);
 assert.equal(review.route.model,'chosen-model');assert.deepEqual(f.counts(),{claims:0,creates:0,sends:0,reported:0,cancels:0});
 assert.equal((await f.run({op:'confirm',confirmation:'wrong'})).kind,'error');
 const launched=await f.run({op:'confirm',confirmation:review.confirmation});
 assert.equal(launched.phase,'submitted');assert.equal(launched.status,'running');
 assert.equal((await f.run({op:'confirm',confirmation:review.confirmation})).kind,'error');
 assert.equal((await f.run({op:'withdraw'})).error,'manual-stop');assert.equal(f.counts().cancels,0);
 f.idle();assert.equal((await f.run({op:'observe'})).canReport,true);
 assert.deepEqual(await f.run({op:'report',summary:'Owner-reviewed result'}),{kind:'done',state:'completion-reported'});
 assert.deepEqual(f.counts(),{claims:1,creates:1,sends:1,reported:1,cancels:0});
});
test('stale target and unsupported reasoning are denied before claim',async()=>{
 const f=fixture(),r=await f.run({op:'prepare'});f.p.cwd='/other';
 assert.equal((await f.run({op:'confirm',confirmation:r.confirmation})).kind,'error');assert.equal(f.counts().claims,0);
 const unsupported=fixture({reasoning:'max'});
 assert.equal((await unsupported.run({op:'prepare'})).error,'unsupported-reasoning');assert.equal(unsupported.counts().creates,0);
});
test('uncertain creation/send never retries, receipt never reaches client',async()=>{
 for(const option of [{failCreate:true},{failSend:true}]){
  const f=fixture(option),r=await f.run({op:'prepare'}),out=await f.run({op:'confirm',confirmation:r.confirmation});
  assert.equal(out.phase,option.failCreate?'creation-unresolved':'submission-unresolved');
  assert(!JSON.stringify(out).includes(receipt));assert.equal((await f.run({op:'prepare'})).kind,'error');
  assert.equal(f.counts().creates,1);assert.equal(f.counts().sends,option.failCreate?0:1);
 }
});

test('send only into a fresh draft with the exact effective thinking option',async()=>{
 for(const delta of [{effectiveThinkingOptionId:'low'},{effectiveThinkingOptionId:null},{effectiveThinkingOptionId:undefined},
  {lastUserMessageAt:'already-used'},{status:'error'},{status:'closed'},{waitingOn:1}]){
  const f=fixture({secondSnapshot:delta}),r=await f.run({op:'prepare'});
  const out=await f.run({op:'confirm',confirmation:r.confirmation});assert.equal(out.phase,'not-submitted');
  assert.equal(f.counts().creates,1);assert.equal(f.counts().sends,0);assert.equal((await f.run({op:'prepare'})).error,'stale');
 }
});
test('idle agent awaiting other work cannot report completion or withdraw',async()=>{
 const f=fixture(),r=await f.run({op:'prepare'});await f.run({op:'confirm',confirmation:r.confirmation});
 f.idle({waitingOn:1});const status=await f.run({op:'observe'});assert.equal(status.canReport,false);assert.equal(status.canWithdraw,false);
 assert.equal((await f.run({op:'report',summary:'premature'})).error,'manual-stop');assert.equal((await f.run({op:'withdraw'})).error,'manual-stop');
 assert.equal(f.counts().reported,0);assert.equal(f.counts().cancels,0);
});
test('requested and observed reasoning are different fields, including missing values',async()=>{
 for(const level of ['low',null,undefined]){
  const f=fixture({secondSnapshot:{effectiveThinkingOptionId:level}});
  const r=await f.run({op:'prepare'});
  const view=await f.run({op:'confirm',confirmation:r.confirmation});
  assert.equal(view.requested,'medium');assert.equal(view.effective,level??null);
  assert.equal(view.phase,'not-submitted');assert.equal(f.counts().sends,0);
 }
});
