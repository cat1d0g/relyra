import test from 'node:test';
import assert from 'node:assert/strict';
import fs from 'node:fs';
import {join} from 'node:path';
import http from 'node:http';
import {once} from 'node:events';
import {parseBinding} from './server/binding.mjs';
import {makeSubmitter} from './server/transport.mjs';

async function fixture(handler){
 const base=fs.mkdtempSync(join(fs.realpathSync('/tmp'),'lyra-spt-'));
 const project=join(base,'project'),trust=join(base,'trust'),socket=join(trust,'shell-proposal.sock');
 for(const d of [project,trust])fs.mkdirSync(d,{mode:0o700});
 const token='a'.repeat(64),cap=join(trust,'shell-proposal-capability.json');
 fs.writeFileSync(cap,JSON.stringify({version:1,token}),{mode:0o600});
 let calls=0;
 const server=http.createServer((req,res)=>{
  calls++;assert.equal(req.method,'POST');assert.equal(req.url,'/api/shell-proposals');assert.equal(req.headers.host,'localhost');
  assert.equal(req.headers['x-lyra-shell-proposal'],token);assert.equal(req.headers['x-lyra-owner'],undefined);
  assert.equal(req.headers['x-lyra-token'],undefined);assert.equal(req.headers['x-lyra-dispatch'],undefined);
  let text='';req.on('data',v=>text+=v);req.on('end',()=>handler(JSON.parse(text),res));
 });
 server.listen(socket);await once(server,'listening');fs.chmodSync(socket,0o600);
 const source={agent:'agent',workspace:'workspace',cwd:project};
 const binding=parseBinding(JSON.stringify({version:1,project:'b'.repeat(16),scope:'c'.repeat(32),serverId:'local',source}));assert(binding);
 const a={id:source.agent,workspaceId:source.workspace,cwd:project,status:'running'};
 const w={id:source.workspace,workspaceDirectory:project};
 const paseo={hosts:{list:async()=>({self:{serverId:'local'}})},agents:{ref:id=>({address:{serverId:'local',agentId:id},refresh:async()=>({agent:a})})},
  workspaces:{ref:id=>({id,refresh:async()=>w})}};
 const proposal={version:1,type:'host-shell-proposal',status:'draft-not-executed',source,spec:{program:'/bin/cat',args:['input0'],inputs:['file.txt']}};
 return {project,trust,cap,binding,paseo,proposal,a,w,calls:()=>calls,async close(){server.close();await once(server,'close');fs.rmSync(base,{recursive:true});}};
}

test('invalid binding, mismatched live SDK context and invalid capability never submit',async()=>{
 const f=await fixture((_,res)=>res.end('forbidden'));
 try{
  assert.equal(parseBinding(JSON.stringify({...f.binding,owner:'not allowed'})),null);
  assert.equal(parseBinding(JSON.stringify({...f.binding,source:{...f.binding.source,cwd:'/a/../b'}})),null);
  const submit=makeSubmitter({binding:f.binding,trustDir:f.trust}),signal=new AbortController().signal;
  f.a.cwd='/another';
  assert.equal((await submit(f.proposal,f.paseo,signal)).result.status,'not-submitted');
  f.a.cwd=f.project;f.w.workspaceDirectory='/another';
  assert.equal((await submit(f.proposal,f.paseo,signal)).result.status,'not-submitted');
  f.w.workspaceDirectory=f.project;
  fs.chmodSync(f.cap,0o644);
  assert.equal((await submit(f.proposal,f.paseo,signal)).result.status,'not-submitted');
  fs.chmodSync(f.cap,0o600);
  // This exact previous attempt stays blocked until explicit reconfiguration.
  assert.equal((await submit(f.proposal,f.paseo,signal)).duplicate,true);
  assert.equal(f.calls(),0);
 }finally{await f.close();}
});
test('uncertain or invalid receipt is never retried, including duplicate tool call',async()=>{
 const f=await fixture((q,res)=>{res.writeHead(200,{'Content-Type':'application/json'});res.end(JSON.stringify({status:'queued-not-executed',request_id:'0'.repeat(32),execution_supported:false}));});
 try{
  const submit=makeSubmitter({binding:f.binding,trustDir:f.trust}),signal=new AbortController().signal;
  const first=await submit(f.proposal,f.paseo,signal);assert.equal(first.result.status,'submission-unresolved');assert(first.result.request_id);
  const second=await submit(f.proposal,f.paseo,signal);assert.deepEqual(second,{result:first.result,duplicate:true});
  assert.equal(f.calls(),1);
 }finally{await f.close();}
});
test('concurrent identical proposals make one submit and return historical receipt',async()=>{
 const f=await fixture((q,res)=>{
  assert.deepEqual(Object.keys(q).sort(),['op','project','scope','request_id','proposal'].sort());
  assert.equal(q.op,'submit');assert.equal(q.proposal.status,'draft-not-executed');
  setTimeout(()=>{res.writeHead(200,{'Content-Type':'application/json'});res.end(JSON.stringify({status:'queued-not-executed',request_id:q.request_id,execution_supported:false}));},20);
 });
 try{
  const submit=makeSubmitter({binding:f.binding,trustDir:f.trust}),signal=new AbortController().signal;
  const two=await Promise.all([submit(f.proposal,f.paseo,signal),submit(f.proposal,f.paseo,signal)]);
  assert.equal(f.calls(),1);assert.equal(two.filter(x=>x.duplicate).length,1);
  const queued=two.find(x=>x.result.status==='queued-not-executed');assert(queued);
  const third=await submit(f.proposal,f.paseo,signal);assert.deepEqual(third,{result:queued.result,duplicate:true});
  assert.equal(f.calls(),1);
 }finally{await f.close();}
});
