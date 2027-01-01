// Synthetic tool request on the actual Linux guest helper. No SDK daemon,
// provider, network, local binding or command execution is involved.
import {once} from 'node:events';
import assert from 'node:assert/strict';
import {makeGuestSubmitter} from './server/guest-transport.mjs';
assert.equal(process.platform,'linux');
const g=makeGuestSubmitter();
const draft=(args,program="/bin/cat")=>({version:1,type:'host-shell-proposal',status:'draft-not-executed',
 source:{agent:'fixture',workspace:'fixture',cwd:'/home/ubuntu/projects/project'},
 spec:{program,args,inputs:['proof.txt']}});
const signal=()=>new AbortController().signal;
try{
 const a=await g.submit(draft(['input0']),signal());
 assert.equal(a.result.status,'queued-not-executed');assert.equal(a.result.execution_supported,false);assert.equal(a.duplicate,false);
 const dup=await g.submit(draft(['input0']),signal());
 assert.equal(dup.duplicate,true);assert.deepEqual(dup.result,a.result);
 const b=await g.submit(draft(['-n','input0'],'cat'),signal());
 assert.equal(b.result.status,'queued-not-executed');assert.equal(b.result.execution_supported,false);assert.notEqual(b.result.request_id,a.result.request_id);
 const source=draft([]).source,id=a.result.request_id;
 assert.equal((await g.result(id,{...source,agent:'other'},signal())).status,'unavailable');
 assert.equal((await g.result(id,source,signal())).status,'awaiting-owner');
 const gate=once(process.stdin,'data',{signal:AbortSignal.timeout(30000)});
 console.log('ADAPTER_IDS '+a.result.request_id+' '+b.result.request_id);
 const [trigger]=await gate;
 assert.equal(trigger.toString().trim(),'check-status');
 const reply=await g.result(id,source,signal());
 assert.deepEqual(reply,{request_id:id,status:'owner-result',execution_supported:false,outcome:'declined',owner_text:'Ответ "да" \\ OK'});
 assert.equal((await g.result(id,source,signal())).status,'unavailable');
 console.log('ADAPTER_RESULT_OK');
}finally{process.stdin.pause();g.close();}
