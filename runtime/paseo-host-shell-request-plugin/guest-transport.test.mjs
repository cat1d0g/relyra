import test from 'node:test';
import assert from 'node:assert/strict';
import {EventEmitter} from 'node:events';
import {PassThrough} from 'node:stream';
import {makeGuestSubmitter} from './server/guest-transport.mjs';
function fixture(){
 const c=new EventEmitter();c.stdin=new PassThrough();c.stdout=new PassThrough();c.exitCode=null;c.signalCode=null;let kills=0,starts=0;
 c.kill=()=>{kills++;c.signalCode='SIGTERM';return true;};
 const requests=[];c.stdin.on('data',v=>requests.push(JSON.parse(v.toString())));
 const client=makeGuestSubmitter({start:()=>{starts++;return c;},timeoutMs:75});
 return {c,client,requests,get starts(){return starts;},get kills(){return kills;},
  reply(id){c.stdout.write(JSON.stringify({execution_supported:false,request_id:id,status:'queued-not-executed'})+'\n');}};
}
const draft=(args=['input0'])=>({version:1,type:'host-shell-proposal',status:'draft-not-executed',source:{agent:'a',workspace:'w',cwd:'/home/ubuntu/projects/test'},spec:{program:'/bin/cat',args,inputs:['a.txt']}});
const signal=()=>new AbortController().signal;
test('exact spec only, two sequential receipts on one helper, duplicate not sent',async()=>{
 const f=fixture();
 let p=f.client.submit(draft(),signal());assert.equal(f.requests.length,1);
 const req=f.requests[0];assert.deepEqual(Object.keys(req).sort(),['op','request_id','spec','version']);
 assert.deepEqual(req.spec,draft().spec);assert.match(req.request_id,/^[0-9a-f]{32}$/);
 f.reply(req.request_id);assert.equal((await p).result.status,'queued-not-executed');
 const dup=await f.client.submit({...draft(),source:{agent:'other',workspace:'other',cwd:'/home/ubuntu/other'}},signal());
 assert.equal(dup.duplicate,true);assert.equal(f.requests.length,1);
 p=f.client.submit(draft(['second']),signal());assert.equal(f.requests.length,2);
 const second=f.requests[1];assert.notEqual(second.request_id,req.request_id);
 f.reply(second.request_id);assert.equal((await p).result.status,'queued-not-executed');assert.equal(f.starts,1);
 f.client.close();assert.equal(f.kills,1);
});
test('sequence is one proposal frame, invalid forward references never sent',async()=>{
 const f=fixture(),base=draft();
 const sequence={...base,spec:{steps:[base.spec,{program:'uniq',args:['input0'],inputs:['step:1']}]}};
 assert.equal((await f.client.submit({...sequence,spec:{steps:[base.spec,{program:'uniq',args:[],inputs:['step:2']}]}},signal())).result.status,'not-submitted');
 assert.equal(f.starts,0);
 const sent=f.client.submit(sequence,signal());
 assert.equal(f.requests.length,1);assert.deepEqual(f.requests[0].spec,sequence.spec);
 f.reply(f.requests[0].request_id);assert.equal((await sent).result.status,'queued-not-executed');
 assert.equal((await f.client.submit(sequence,signal())).duplicate,true);assert.equal(f.requests.length,1);
 f.client.close();
});
test("a completed owner result allows a fresh explicit identical request, not retries",async()=>{
 const f=fixture(),source=draft().source;
 let p=f.client.submit(draft(),signal()),id=f.requests[0].request_id;
 f.reply(id);await p;
 assert((await f.client.submit(draft(),signal())).duplicate);
 p=f.client.result(id,source,signal());
 f.c.stdout.write(JSON.stringify({execution_supported:false,outcome:"succeeded",request_id:id,status:"owner-result"})+"\n");
 assert.equal((await p).status,"owner-result");
 p=f.client.submit(draft(),signal());const next=f.requests.at(-1).request_id;
 assert.notEqual(next,id);f.reply(next);assert.equal((await p).duplicate,false);
 assert.equal((await f.client.result(id,source,signal())).status,"unavailable");
 f.client.close();
});
test('concurrency refused without bytes; malformed receipt retires helper, no reopen',async()=>{
 const f=fixture();const p=f.client.submit(draft(),signal());
 assert.equal((await f.client.submit(draft(['two']),signal())).result.status,'not-submitted');
 assert.equal(f.requests.length,1);f.c.stdout.write('{"status":"executed"}\n');
 assert.equal((await p).result.status,'submission-unresolved');
 assert.equal((await f.client.submit(draft(),signal())).duplicate,true);
 assert.equal((await f.client.submit(draft(['three']),signal())).result.status,'not-submitted');
 assert.equal(f.starts,1);assert.equal(f.kills,1);
});
test('no spawn for invalid or aborted spec',async()=>{
 const f=fixture();assert.equal((await f.client.submit(draft(['漢']),signal())).result.status,'not-submitted');
 const ac=new AbortController();ac.abort();assert.equal((await f.client.submit(draft(),ac.signal)).result.status,'not-submitted');
 assert.equal(f.starts,0);f.client.close();
});
test('timeout, abort, wrong ID, trailing bytes and helper exit all retire',async()=>{
 for(const mode of ['timeout','abort','wrong','trailing','exit']){
  const f=fixture(),ac=new AbortController();const p=f.client.submit(draft(),ac.signal);
  if(mode==='abort')ac.abort();
  if(mode==='wrong')f.reply('0'.repeat(32));
  if(mode==='trailing')f.c.stdout.write(JSON.stringify({execution_supported:false,request_id:f.requests[0].request_id,status:'queued-not-executed'})+'\nextra');
  if(mode==='exit'){f.c.exitCode=1;f.c.emit('exit',1);}
  assert.equal((await p).result.status,'submission-unresolved',mode);
  assert.equal((await f.client.submit(draft(['next']),signal())).result.status,'not-submitted',mode);
  assert.equal(f.starts,1);
 }
});
test('fragmented exact receipt admitted once, unsolicited later bytes retire',async()=>{
 const f=fixture();const p=f.client.submit(draft(),signal());
 const raw=JSON.stringify({execution_supported:false,request_id:f.requests[0].request_id,status:'queued-not-executed'})+'\n';
 f.c.stdout.write(raw.slice(0,20));f.c.stdout.write(raw.slice(20));assert.equal((await p).result.status,'queued-not-executed');
 f.c.stdout.write('extra\n');assert.equal((await f.client.submit(draft(['next']),signal())).result.status,'not-submitted');
 assert.equal(f.starts,1);
});
test('missing helper fails closed permanently without transport fallback',async()=>{
 let starts=0;const g=makeGuestSubmitter({start:()=>{starts++;throw Error('missing');}});
 assert.equal((await g.submit(draft(),signal())).result.status,'not-submitted');
 assert.equal((await g.submit(draft(['next']),signal())).result.status,'not-submitted');
 assert.equal(starts,1);g.close();
});
test('owner status pull requires exact SDK source and existing helper; one-time enum only',async()=>{
 const f=fixture(),source=draft().source;
 const sent=f.client.submit(draft(),signal()),id=f.requests[0].request_id;
 f.reply(id);await sent;
 for(const field of ['agent','workspace','cwd']){
  const wrong={...source,[field]:'other'};
  assert.deepEqual((await f.client.submit({...draft(),source:wrong},signal())).result,{status:'not-submitted',execution_supported:false});
  assert.equal((await f.client.result(id,wrong,signal())).status,'unavailable');
 }
 assert.equal((await f.client.result('f'.repeat(32),source,signal())).status,'unavailable');
 assert.equal(f.requests.length,1);
 let p=f.client.result(id,source,signal());
 assert.deepEqual(f.requests[1],{version:1,op:'result',request_id:id});
 f.c.stdout.write(JSON.stringify({execution_supported:false,request_id:id,status:'awaiting-owner'})+'\n');
 assert.equal((await p).status,'awaiting-owner');
 p=f.client.result(id,source,signal());
 const answer={execution_supported:false,outcome:'failed',request_id:id,status:'owner-result'};
 f.c.stdout.write(JSON.stringify(answer)+'\n');
 assert.deepEqual(await p,answer);
 assert.equal((await f.client.result(id,source,signal())).status,'unavailable');
 assert.equal(f.requests.length,3);f.client.close();
});
test('exact one-time owner text, UTF-8 byte limit and escaped JSON',async()=>{
 for(const owner_text of ['Ответ "да" \\ OK','я'.repeat(2048), 'line\n\tsecond','"'.repeat(4096),'\\'.repeat(4096)]){
  const f=fixture(),sent=f.client.submit(draft(),signal()),id=f.requests[0].request_id;
  f.reply(id);await sent;
  const source=draft().source;
  assert.equal((await f.client.result(id,{...source,agent:'other'},signal())).status,'unavailable');
  const p=f.client.result(id,source,signal());
  const answer={execution_supported:false,outcome:'failed',owner_text,request_id:id,status:'owner-result'};
  const line=Buffer.from(JSON.stringify(answer)+'\n');
  assert(Buffer.byteLength(JSON.stringify({sequence:'a'.repeat(32),receipt:answer}))<=9216);
  const split=Math.max(1,line.indexOf(0xd0)+1);
  f.c.stdout.write(line.subarray(0,split));f.c.stdout.write(line.subarray(split));
  assert.deepEqual(await p,answer);
  assert.equal((await f.client.result(id,source,signal())).status,'unavailable');
  f.client.close();
 }
});
test('wrong request, unexpected output or arbitrary result closes guest helper',async()=>{
 for(const bad of [{request_id:'1'.repeat(32)},{stdout:'private'},{outcome:'private'},...['','  ',null,1,'я'.repeat(2049),'line\r','a\u202e'].map(owner_text=>({owner_text}))]){
  const f=fixture(),sent=f.client.submit(draft(),signal()),id=f.requests[0].request_id;
  f.reply(id);await sent;
  const p=f.client.result(id,draft().source,signal());
  f.c.stdout.write(JSON.stringify({execution_supported:false,outcome:'failed',owner_text:bad.owner_text,request_id:id,status:'owner-result',...bad})+'\n');
  assert.deepEqual(await p,{execution_supported:false,request_id:id,status:'result-unresolved'});
  assert.equal(f.kills,1);
 }
});
