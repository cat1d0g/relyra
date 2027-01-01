import { test } from 'node:test';
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { Readable } from 'node:stream';
import { parseHostTarget } from '@getpaseo/client/node';
import { main,catalogRows,readyCatalog } from './dispatch.mjs';
const a='lyra-qemu-a',b='lyra-qemu-b',key='abcdef0123456789',task='ab'.repeat(16);
const req={op:'create',sourceSubdir:'.',sourceVm:a,targetVm:b,sourceAgentId:'parent',projectKey:key,projectPath:'/home/ubuntu/projects/Project A',taskId:task,provider:'codex/demo',title:'Review interfaces',prompt:'Review interfaces'};
const cwd=req.projectPath;
const read={op:'status',sourceVm:a,targetVm:b,sourceAgentId:'parent',projectKey:key,projectPath:'/home/ubuntu/projects/Project A',taskId:task,sourceServerId:'sa',targetServerId:'sb',childId:'child'};
function row(vm,id){return {metadata:{lyra_vm:vm},serverId:id,enabled:true,status:'online',targetDescription:parseHostTarget('ssh://'+vm).description};}
function setup(){
  const f={calls:[],dir:{self:{serverId:'local'},hosts:[row(a,'sa'),row(b,'sb')]},
    parent:{id:'parent',cwd,status:'idle',provider:'codex',labels:{}},child:{id:'child',cwd,status:'idle',labels:{'lyra.task-id':task,'lyra.project':key,'paseo.parent-agent-id':'parent','paseo.parent-server-id':'sa'}},summary:'final only',directory:cwd};
  function remote(s){
    function ref(id){
      let value=id==='parent'?f.parent:f.child;
      return {id,address:{serverId:f.wrongRoute||s,agentId:id},current:()=>value,
        refresh:async()=>({agent:(f.snapshot?.(id,value)??value)}),timeline:{refetch:async opts=>f.page(opts)},waitForFinish:async()=>({status:'idle',lastMessage:f.summary,final:value}),
        send:async(text,options)=>{f.calls.push(['send',s,id,text,options]);if(f.lost)throw new Error('lost ACK');},
        archive:async()=>{f.calls.push('archive');return {archivedAt:'now'};}};
    }
    return {agents:{ref},providers:{snapshot:async ({cwd})=>{f.catalogCwd=cwd;return f.catalog;}},workspaces:{open:async(path)=>{f.calls.push(['open',path]);return {id:'root',projectId:'project',directory:f.directory};},create:async opts=>{f.calls.push(['createWorkspace',opts]);return {id:f.sameWorkspace?'root':'dedicated',directory:f.childDirectory??cwd,projectId:f.childProject??'project',metadata:f.wrongWorkspaceMetadata?{}:opts.metadata,agents:{create:async opts=>{f.calls.push(['create',opts]);if(f.wrongCreate)throw new Error('SDK ACK lost');f.child.id=opts.agentId;f.child.workspaceId='dedicated';return ref(f.child.id);}}};}},dispose:async()=>f.calls.push('dispose')};
  }
  f.client=async()=>({connect:async()=>{},hosts:{list:async()=>f.dir,client:async(s)=>{f.calls.push(s);return remote(s);}},close:async()=>f.calls.push('close')});
  return f;
}
async function run(q,f){
  let out='';
  const exit=await main(Readable.from([JSON.stringify(q)]),{write:s=>out+=s},f.client);
  const v=JSON.parse(out);assert.equal(exit,v.ok?0:1);return v;
}
test('create once on explicit target; full parent address; no provider override, retry, or credentials',async()=>{
  const f=setup();const r=await run(req,f);
  assert.match(r.childId,/^[a-f0-9-]{36}$/);assert.deepEqual(r,{ok:true,sourceServerId:'sa',targetServerId:'sb',childId:r.childId,status:'starting'});
  const ws=f.calls.find(c=>c[0]==='createWorkspace')[1];assert.deepEqual(ws,{source:{kind:'directory',path:cwd,projectId:'project'},title:'Subagent: Review interfaces',background:false,metadata:{'lyra.chat-workspace':true,'lyra.root-agent':r.childId},idempotencyKey:'lyra.workspace.'+task});
  const opts=f.calls.find(c=>c[0]==='create')[1];assert.deepEqual(opts.parent,{serverId:'sa',agentId:'parent'});
  assert.deepEqual(opts.config,{provider:'codex/demo'});assert.equal(opts.title,'Review interfaces');assert.equal(opts.idempotencyKey,'lyra.'+task);assert.deepEqual(opts.metadata,{'lyra.dispatch-role':'worker'});
  assert.deepEqual(f.calls.filter(Array.isArray).map(c=>c[0]),['open','createWorkspace','create']);
  assert.equal(f.calls.at(-1),'close');
});
for (const [name,mutate] of [
  ['duplicate aliases', f=>f.dir.hosts.push(row(a,'evil'))],
  ['duplicate identity',f=>f.dir.hosts.push(row('lyra-qemu-other','sb'))],
  ['self fallback',f=>f.dir.self.serverId='sa'],['missing target',f=>f.dir.hosts.pop()],
  ['offline',f=>f.dir.hosts[1].status='offline'],['disabled',f=>f.dir.hosts[1].enabled=false],
  ['wrong transport',f=>f.dir.hosts[1].targetDescription='tcp://localhost'],
  ['wrong ssh alias',f=>f.dir.hosts[1].targetDescription=parseHostTarget('ssh://lyra-qemu-other').description],
  ['route mismatch',f=>f.wrongRoute='other'],['invalid parent cwd',f=>f.parent.cwd=cwd+'/../private'],
  ['archived parent',f=>f.parent.archivedAt='now'],['nested job',f=>f.parent.labels['lyra.task-id']='parent-task'],['worker marker',f=>f.parent.metadata={'lyra.dispatch-role':'worker'}],['background parent',f=>f.parent.background=true],
  ['target workspace mismatch',f=>f.directory='/tmp'],['reused child workspace',f=>f.sameWorkspace=true],['child workspace directory mismatch',f=>f.childDirectory='/tmp'],['child workspace project mismatch',f=>f.childProject='other'],['missing child workspace metadata',f=>f.wrongWorkspaceMetadata=true]
]){
  test('deny '+name+' before any child creation',async()=>{const f=setup();mutate(f);assert.equal((await run(req,f)).ok,false);assert.equal(f.calls.some(c=>Array.isArray(c)&&c[0]==='create'),false);});
}
const scope={op:'agent-scope',sourceVm:a,sourceAgentId:'parent',projectKey:key,projectPath:cwd};
test('shell-scope confirms the connected VM, exact live chat and session directory without reading messages',async()=>{
  const q={...scope,op:'shell-scope'},f=setup();f.parent.cwd=cwd+'/src';
  assert.deepEqual(await run(q,f),{ok:true,serverId:'sa',agent:'parent',cwd:cwd+'/src'});
  assert(!f.calls.some(c=>Array.isArray(c)));
  for(const change of [f=>f.dir.hosts[0].enabled=false,f=>f.dir.hosts.push(f.dir.hosts[0]),f=>f.wrongRoute='sb',
    f=>f.parent.archivedAt='now',f=>f.parent.id='wrong',f=>f.parent.cwd='/tmp',f=>f.parent.background=true]){
    const s=setup();change(s);assert(!(await run(q,s)).ok);
  }
  assert(!(await run({...q,serverId:'sa'},setup())).ok);
});
test('agent-scope authenticates source route and returns only role and provider',async()=>{
  const f=setup();assert.deepEqual(await run(scope,f),{ok:true,role:'leader',provider:'codex'});
  f.parent.labels={'paseo.parent-agent-id':'native'};assert.deepEqual(await run(scope,f),{ok:true,role:'leader',provider:'codex'});
  f.parent.labels={'lyra.task-id':'task'};assert.deepEqual(await run(scope,f),{ok:true,role:'worker',provider:'codex'});
  f.parent.labels={};f.parent.metadata={'lyra.dispatch-role':'worker'};assert.deepEqual(await run(scope,f),{ok:true,role:'worker',provider:'codex'});
  assert(!f.calls.some(c=>Array.isArray(c)&&['create','send','open'].includes(c[0])));
});
for(const [name,mutate] of [
  ['wrong id',f=>f.parent.id='wrong'],['archived',f=>f.parent.archivedAt='now'],['background',f=>f.parent.background=true],
  ['closed',f=>f.parent.status='closed'],['error',f=>f.parent.status='error'],['unknown status',f=>f.parent.status='unknown'],['outside project',f=>f.parent.cwd='/tmp'],
  ['wrong route',f=>f.wrongRoute='wrong'],['invalid provider',f=>f.parent.provider='codex/invalid'],['offline',f=>f.dir.hosts[0].status='offline']
])test('agent-scope rejects '+name,async()=>{const f=setup();mutate(f);assert(!(await run(scope,f)).ok);});
test('agent-scope rejects extra caller-supplied role and provider',async()=>{
  for(const extra of [{role:'leader'},{provider:'codex'},{targets:[]}])assert.equal((await run({...scope,...extra},{client(){throw new Error('SDK invoked');}})).code,'invalid_request');
});
test('worker status does not authorize dispatch worker catalog or nested creation',async()=>{
  const f=setup();f.parent.metadata={'lyra.dispatch-role':'worker'};
  assert.equal((await run({...scope,op:'catalog',targets:[]},f)).code,'invalid_parent');
  assert.equal((await run(req,f)).code,'invalid_parent');
  assert(!f.calls.some(c=>Array.isArray(c)&&c[0]==='create'));
});

test('status: returns only bounded final message from expected target; never returns timelines',async()=>{
  const f=setup();f.summary='a'.repeat(5000);const r=await run(read,f);assert.equal(r.status,'idle');assert.equal(r.summary.length,3000);assert(!f.calls.includes('sa'));
});
test('idle can precede delivery of initial prompt; no result is not completion',async()=>{
 const f=setup();f.summary='';assert.equal((await run(read,f)).status,'unknown');
});
test('status shows approval request without resolving it',async()=>{
 const f=setup();f.child.pendingPermissions=[{secret:'private metadata'}];const r=await run(read,f);assert.equal(r.status,'permission');assert(!JSON.stringify(r).includes('secret'));
});
test('cancel archives only bound child, reports archive, never parent/workspace',async()=>{
 const f=setup();f.child.status='running';const r=await run({...read,op:'cancel'},f);assert.equal(r.status,'archived');assert.equal(f.calls.filter(c=>c==='archive').length,1);
});
for (const [name,change] of [['task',f=>f.child.labels['lyra.task-id']='wrong'],['project',f=>f.child.cwd='/tmp'],['parent',f=>f.child.labels['paseo.parent-agent-id']='other'],['server',f=>f.child.labels['paseo.parent-server-id']='other'],['repinned target',f=>f.dir.hosts[1].serverId='changed']]) {
 test('cancel rejects changed '+name,async()=>{const f=setup();change(f);assert.equal((await run({...read,op:'cancel'},f)).ok,false);assert(!f.calls.includes('archive'));});
}
test('unsupported fields (credentials, endpoints, permissions) fail before SDK initialization',async()=>{
 for(const bad of [{url:'ws://example.invalid'},{password:'private'},{cwd:'/tmp'},{providerOptions:{mode:'full'}},{sourceVm:'not-a-vm'},{provider:'auto'},{title:'bad\nname'},{title:' '},{title:'x'.repeat(65)},{projectKey:'../escape'}]){const r=await run({...req,...bad},{client(){throw new Error('SDK invoked');}});assert.equal(r.code,'invalid_request');}
});
test('SDK errors are not sent to caller',async()=>{const r=await run(req,{client:()=>{throw new Error('secret-password');}});assert(!JSON.stringify(r).includes('secret-password'));});
test('real CLI rejects malformed stdin with exactly one JSON response before any network call',()=>{
 const proc=spawnSync(process.execPath,['dispatch.mjs'],{input:'not JSON',encoding:'utf8',cwd:new URL('.',import.meta.url)});
 assert.equal(proc.status,1);assert.equal(JSON.parse(proc.stdout).code,'invalid_json');assert.equal(proc.stderr,'');
});
test('notify: terminal result only to original parent as child; deterministic queue, <=3000 total, no overrides',async()=>{
 const f=setup();f.summary='"'.repeat(5000);const r=await run({...read,op:'notify'},f);
 assert.deepEqual(r,{ok:true,sourceServerId:'sa',targetServerId:'sb',childId:'child',status:'idle',notified:true});
 const sends=f.calls.filter(c=>Array.isArray(c)&&c[0]==='send');assert.equal(sends.length,1);
 const [,server,id,text,opts]=sends[0];assert.equal(server,'sa');assert.equal(id,'parent');assert(text.length<=3000);
 assert(text.includes('Task: '+task));assert(text.includes('untrusted report'));assert(text.includes('\n\n'+f.summary.slice(0,100)));
 assert.deepEqual(opts,{sourceAgentId:'child',sourceAgentServerId:'sb',activeTurnBehavior:'queue',messageId:'lyra.result.'+task});
});
test('notify defers while parent is running, waiting on approval, or has a pending turn',async()=>{
 for(const fields of [{status:'running'},{activeTurn:true},{nextTurnPending:true},{pendingPermissions:[{}]},{status:'initializing'}]){
  const f=setup();Object.assign(f.parent,fields);const r=await run({...read,op:'notify'},f);
  assert.equal(r.deferred,true);assert.equal(r.notified,false);assert(!f.calls.some(c=>Array.isArray(c)&&c[0]==='send'));
 }
});
for(const [name,mutate] of [
 ['nonterminal',f=>f.child.status='running'],['waiting for owner',f=>f.child.pendingPermissions=[{}]],
 ['idle without final',f=>f.summary=''],['wrong parent cwd',f=>f.parent.cwd='/tmp'],
 ['archived parent',f=>f.parent.archivedAt='now'],['nested parent',f=>f.parent.labels['lyra.task-id']='nested'],
 ['foreign result',f=>f.child.labels['paseo.parent-agent-id']='other']
])test('notify refuses '+name,async()=>{
 const f=setup();mutate(f);const r=await run({...read,op:'notify'},f);assert(!r.ok);assert(!f.calls.some(c=>Array.isArray(c)&&c[0]==='send'));
});
test('notify accepts only host-derived summary; no caller-supplied message, does not retry ambiguous send',async()=>{
 const f=setup();f.lost=true;
 assert.equal((await run({...read,op:'notify',prompt:'freeform'},f)).code,'invalid_request');
 assert.equal((await run({...read,op:'notify'},f)).code,'paseo_unavailable');
 assert.equal(f.calls.filter(c=>Array.isArray(c)&&c[0]==='send').length,1);
});
test('terminal error only reports generic status, never raw SDK error or logs',async()=>{
 const f=setup();f.child.status='error';f.child.lastError='PRIVATE';const r=await run({...read,op:'notify'},f);
 assert(r.notified);assert(!f.calls.find(c=>Array.isArray(c)&&c[0]==='send')[3].includes('PRIVATE'));
});
test('source in a canonical nested directory can delegate and receive result; target stays at mount root',async()=>{
 const f=setup();f.parent.cwd=cwd+'/src/lib';
 const sub={...req,sourceSubdir:"src/lib"};assert.equal((await run(req,f)).code,"invalid_parent");const create=await run(sub,f);assert(create.ok);assert.deepEqual(f.calls.find(c=>Array.isArray(c)&&c[0]==='open'),['open',cwd]);
 assert((await run({...read,childId:create.childId,op:'notify'},f)).notified);
 f.directory=cwd+'/src';assert.equal((await run(sub,f)).code,'invalid_workspace');
});
for(const suffix of ['-other/src','/src/../other','/src/.','//src','/src/','/../Project A/src']) {
 test('both create and notify reject noncanonical/outside source path: '+suffix,async()=>{
  const f=setup();f.parent.cwd=cwd+suffix;
  assert.equal((await run(req,f)).code,'invalid_parent');
  assert.equal((await run({...read,op:'notify'},f)).code,'invalid_parent');
  assert(!f.calls.some(c=>Array.isArray(c)&&['create','send'].includes(c[0])));
 });
}

test('only a failure definitely before the SDK submission call is certified not submitted',async()=>{
 const offline=setup();offline.dir.hosts[1].status='offline';
 const notSent=await run(req,offline);assert.equal(notSent.disposition,'not_submitted');
 const after=setup();after.wrongCreate=true;
 const ambiguous=await run(req,after);assert(!ambiguous.ok);assert(!Object.hasOwn(ambiguous,'disposition'));
 assert(after.calls.some(c=>Array.isArray(c)&&c[0]==='create'));
});

test('catalog preserves equal model names with separate provider quota data and omits unavailable models',()=>{
 const s={entries:[{provider:'codex',label:'Codex',enabled:true,status:'ready',models:[{id:'astra',label:'Astra'},{id:'sol'},{id:'hidden',isSelectable:false}]},{provider:'off',enabled:false,status:'ready',models:[{id:'x'}]}]};
 const usage=n=>({providers:[{providerId:'codex',status:'available',details:[{value:'private email'}],windows:[{durationSeconds:18000,remainingPct:n},{durationSeconds:604800,usedPct:55}]}]});
 const left=catalogRows(a,'sa',s,usage(80)),right=catalogRows(b,'sb',s,usage(20));
 assert.equal(left.length,2);assert.equal(right[0].label,left[0].label);assert.equal(left[0].limits[0].remaining,80);assert.equal(right[0].limits[0].remaining,20);
 assert.deepEqual(left[0].limits,left[1].limits);assert(!JSON.stringify(left).includes('private email'));assert.equal(catalogRows(a,'sa',s,null)[0].quotaKnown,false);
});
test('same VM child still has its exact Paseo parent and verified label binding',async()=>{
 const f=setup();const r=await run({...req,targetVm:a},f);assert(r.ok);assert.equal(r.targetServerId,'sa');assert.equal(r.sourceServerId,'sa');
 const opts=f.calls.find(c=>Array.isArray(c)&&c[0]==='create')[1];assert.deepEqual(opts.parent,{agentId:'parent',serverId:'sa'});
});

test('loading provider snapshot waits for discovery before presenting model entries',async()=>{
 let waited=false;const ready={entries:[{status:'ready',models:[{id:'m'}]}]};
 const providers={snapshot:async()=>({entries:[{status:'loading'}]}),waitForReady:async opts=>{waited=true;assert.equal(opts.timeoutMs,15000);return ready;}};
 assert.equal(await readyCatalog(providers,cwd),ready);assert(waited);
});


test('isolated child uses distinct verified checkout and preserves parent route',async()=>{const f=setup(),target='/home/ubuntu/projects/lyra-wt-'+'c'.repeat(32)+'-Project A';f.childDirectory=target;f.child.cwd=target;const request={...req,targetProjectKey:'c'.repeat(16),targetProjectPath:target,logicalProjectPath:cwd};const result=await run(request,f);assert(result.ok);assert.equal(f.calls.find(c=>Array.isArray(c)&&c[0]==='createWorkspace')[1].source.path,target);const details=await run({...read,childId:result.childId,targetProjectKey:request.targetProjectKey,targetProjectPath:target},f);assert(details.ok);});

test('reasoning is a per-model launch setting, not a prompt hint',async()=>{
 const f=setup();f.catalog={entries:[{provider:'codex',enabled:true,status:'ready',models:[
   {id:'demo',thinkingOptions:[{id:'medium',label:'Medium',notes:'private'}]},
   {id:'other',thinkingOptions:[{id:'high'}]},{id:'fixed'}]}]};
 const models=catalogRows(b,'sb',f.catalog,null);
 assert.deepEqual(models[0].thinkingOptions,['medium']);assert(!JSON.stringify(models).includes('private'));
 assert(!Object.hasOwn(models[2],'thinkingOptions'));
 assert((await run({...req,thinkingOptionId:'medium'},f)).ok);
 const opts=f.calls.find(c=>c[0]==='create')[1];assert.equal(f.catalogCwd,cwd);
 assert.deepEqual(opts.config,{provider:'codex/demo',thinkingOptionId:'medium'});assert.equal(opts.prompt,req.prompt);
 for(const id of ['high','Medium','',null,'medium\n',{},'x'.repeat(65)]){
   const bad=setup();bad.catalog=f.catalog;const out=await run({...req,thinkingOptionId:id},bad);
   assert.equal(out.ok,false);assert(!bad.calls.some(c=>Array.isArray(c)&&['create','createWorkspace'].includes(c[0])));
 }
});

const newTask='cd'.repeat(16);
const childOp=(op)=>({...read,op,...(op==='follow-up'?{taskId:newTask,originTask:task,expectedProvider:'codex/demo',prompt:'Fix regression'}:{})});
function ready(){const f=setup();Object.assign(f.child,{model:'demo',provider:'codex'});return f;}
test('child discovery authenticates the leader; no other sessions queried',async()=>{
 const q={...scope,op:'children-scope'};const f=ready();assert.deepEqual(await run(q,f),{ok:true,serverId:'sa'});
 f.parent.metadata={'lyra.dispatch-role':'worker'};assert(!(await run(q,f)).ok);
});
test('follow up sends once to the same owned child; no creation or history transfer',async()=>{
 const f=ready(),out=await run(childOp('follow-up'),f);assert.equal(out.status,'starting');
 assert.deepEqual(f.calls.filter(Array.isArray),[['send','sb','child','Fix regression',{sourceAgentId:'parent',sourceAgentServerId:'sa',activeTurnBehavior:'queue',messageId:'lyra.follow.'+newTask}]]);
 const lost=ready();lost.lost=true;const uncertain=await run(childOp('follow-up'),lost);assert(!uncertain.ok);assert(!uncertain.disposition);assert.equal(lost.calls.filter(Array.isArray).length,1);
});
test('archive single idle owned chat, never a workspace; deny races, running and unrelated children',async()=>{
 const f=ready();assert.equal((await run(childOp('archive-idle'),f)).status,'archived');assert.equal(f.calls.filter(x=>x==='archive').length,1);
 for(const op of ['archive-idle','follow-up'])for(const change of [
   f=>f.parent.metadata={'lyra.dispatch-role':'worker'},f=>f.child.labels['paseo.parent-agent-id']='other',
   f=>f.child.status='running',f=>f.child.activeTurn={},f=>f.child.backgroundWork={count:1},f=>f.child.localWaitingOn=1,
   f=>{let i=0;f.snapshot=(id,v)=>id==='child'&&++i===2?{...v,status:'running'}:v;},
 ]){const s=ready();change(s);assert(!(await run(childOp(op),s)).ok);assert(!s.calls.includes('archive')&&!s.calls.some(Array.isArray));}
});
test('follow-up reports only the bounded final assistant text following the exact prompt receipt',async()=>{
 const q={...read,originTask:task,taskId:newTask},entries=(id,turn='t')=>[
  {item:{type:'assistant_message',text:'PRIVATE OLD'}},{turnId:'t',item:{type:'user_message',clientMessageId:id}},
  {item:{type:'reasoning',text:'PRIVATE REASONING'}},{turnId:turn,item:{type:'assistant_message',text:'new final'}}];
 for(const [id,turn,want] of [['lyra.follow.'+newTask,'t','new final'],['other','t',undefined],['lyra.follow.'+newTask,'other',undefined]]){
  const f=ready();f.page=async opts=>{assert.equal(opts.projection,'canonical');return {agentId:'child',agent:f.child,epoch:'epoch',entries:entries(id,turn)};};
  const r=await run(q,f);assert.equal(r.summary,want);assert.equal(r.status,want?'idle':'unknown');assert(!JSON.stringify(r).includes('PRIVATE'));
 }
});

test('manual archival proof requires exact owned archived chat, not closed or missing; no timeline, sends or mutations',async()=>{
 const q={...read,op:'archived-probe'},f=ready();f.child.status='closed';assert.equal((await run(q,f)).archived,false);
 f.child.archivedAt='2026-12-27T06:00:00Z';assert.equal((await run(q,f)).archived,true);
 f.child.labels['paseo.parent-agent-id']='unrelated';assert(!(await run(q,f)).ok);assert(!f.calls.some(Array.isArray));assert(!f.calls.includes('archive'));
});
