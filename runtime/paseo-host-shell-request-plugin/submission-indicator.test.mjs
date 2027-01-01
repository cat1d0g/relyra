import assert from 'node:assert/strict';
import test from 'node:test';
import fs from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {createSubmissionIndicator} from './server/submission-indicator.mjs';
const receipt=status=>({status,request_id:'f'.repeat(32),execution_supported:false});
async function waitFor(fn){for(let i=0;i<100&&!fn();i++)await delay(5);assert(fn());}
test('status streams validate exact local context and never poll other agents',async()=>{
 const dir=fs.mkdtempSync(join(fs.realpathSync('/tmp'),'lyra-pill-'));
 const cwd=join(dir,'project'),trustDir=join(dir,'trust');for(const d of [cwd,trustDir])fs.mkdirSync(d,{mode:0o700});
 const source={agent:'agent',workspace:'workspace',cwd},binding={source,serverId:'local'};
 let serverId='local',current={id:source.agent,workspaceId:source.workspace,cwd,status:'idle'},reads=0,hostReads=0;
 const paseo={hosts:{list:async()=>{hostReads++;return {self:{serverId}};}},agents:{ref:id=>{assert.equal(id,source.agent);return {address:{serverId,agentId:id},refresh:async()=>{reads++;return {agent:current};}};}},workspaces:{ref:id=>{assert.equal(id,source.workspace);return{id,refresh:async()=>({id,workspaceDirectory:cwd})};}}};
 const indicator=createSubmissionIndicator({binding,trustDir}),abort=new AbortController(),events=[],push=async e=>events.push(e),input={agentId:source.agent,workspaceId:source.workspace};
 try{
  const wrong=await indicator.subscribe({...input,agentId:'other'},{paseo,signal:abort.signal,push});wrong();assert.equal(reads,0);assert.equal(hostReads,0);assert.deepEqual(events,[]);
  const stop=await indicator.subscribe(input,{paseo,signal:abort.signal,push});assert.deepEqual(events,[{state:'none'}]);const initial=reads;await delay(20);assert.equal(reads,initial);
  indicator.record(receipt('not-submitted'));assert.equal(reads,initial);indicator.record(receipt('queued-not-executed'));await waitFor(()=>events.length===2);assert.deepEqual(events[1],{state:'submitted'});
  const previous=reads;indicator.record(receipt('queued-not-executed'));await delay(20);assert.equal(reads,previous);
  current={...current,cwd:join(dir,'wrong')};indicator.record(receipt('submission-unresolved'));await waitFor(()=>events.length===3);assert.deepEqual(events[2],{state:'none'});
  current={...current,cwd};const resumed=[],abort2=new AbortController();const stop2=await indicator.subscribe(input,{paseo,signal:abort2.signal,push:async e=>resumed.push(e)});assert.deepEqual(resumed,[{state:'unresolved'}]);
  abort2.abort();stop2();abort.abort();stop();indicator.close();indicator.record(receipt('queued-not-executed'));const after=reads;await delay(20);assert.equal(reads,after);
  const closed=await indicator.subscribe(input,{paseo,signal:new AbortController().signal,push});closed();assert.equal(events.length,3);
 }finally{indicator.close();fs.rmSync(dir,{recursive:true});}
});

test('guest indicator scopes cosmetic state, clears only exact owner replies and never subscribes to unknown sources',async()=>{
 const {createGuestSubmissionIndicator}=await import('./server/submission-indicator.mjs');
 const indicator=createGuestSubmissionIndicator(),abort=new AbortController();
 const a={agent:'agent-a',workspace:'workspace-a',cwd:'/fixture/a'};
 const b={agent:'agent-b',workspace:'workspace-a',cwd:'/fixture/a'};
 const current=new Map([[a.agent,a],[b.agent,b]]);
 const paseo={hosts:{list:async()=>({self:{serverId:'guest'}})},agents:{ref:id=>({address:{serverId:'guest',agentId:id},refresh:async()=>({agent:{id,workspaceId:current.get(id)?.workspace,cwd:current.get(id)?.cwd,status:'idle'}})})},
  workspaces:{ref:id=>({id,refresh:async()=>({id,workspaceDirectory:a.cwd})})}};
 const eventsA=[],eventsB=[],unknown=[];
 const subscribe=(source,events)=>indicator.subscribe({agentId:source.agent,workspaceId:source.workspace},{paseo,signal:abort.signal,push:async e=>events.push(e)});
 const r=(status,n)=>({status,request_id:String(n).repeat(32),execution_supported:false});
 try{
  indicator.register(a);indicator.register(b);
  await subscribe(a,eventsA);await subscribe(b,eventsB);await subscribe({...a,agent:'other'},unknown);assert.deepEqual(unknown,[]);
  indicator.record(a,r('queued-not-executed',1));await waitFor(()=>eventsA.length===2);
  assert.deepEqual(eventsA,[{state:'none'},{state:'submitted'}]);assert.deepEqual(eventsB,[{state:'none'}]);
  indicator.record(a,r('queued-not-executed',2));indicator.record(b,r('owner-result',1));indicator.record(a,r('owner-result',1));
  await delay(20);assert.equal(eventsA.length,2);
  indicator.record(a,r('owner-result',2));await waitFor(()=>eventsA.length===3);assert.equal(eventsA.at(-1).state,'none');
  indicator.record(b,r('submission-unresolved',3));await waitFor(()=>eventsB.length===2);assert.equal(eventsB.at(-1).state,'unresolved');
  indicator.record(b,r('owner-result',3));await delay(20);assert.equal(eventsB.at(-1).state,'unresolved');
  current.set(b.agent,{...b,cwd:'/fixture/changed'});indicator.record(b,r('queued-not-executed',4));
  await waitFor(()=>eventsB.length===3);assert.equal(eventsB.at(-1).state,'none');
  abort.abort();indicator.record(a,r('queued-not-executed',5));await delay(20);assert.equal(eventsA.length,3);
 }finally{abort.abort();indicator.close();}
});
