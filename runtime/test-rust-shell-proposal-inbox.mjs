// Disposable real Rust owner, no daemon/provider/VM/command execution.
// Synthetic trusted local adapter uses only the separate submit-only UDS.
import {spawn} from 'node:child_process';
import fs from 'node:fs';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import assert from 'node:assert/strict';
import {setTimeout as delay} from 'node:timers/promises';
import {join} from 'node:path';
import http from 'node:http';
const launcher=fs.realpathSync(join(process.argv[2],'Lyra.sh'));
const base=fs.mkdtempSync(join(fs.realpathSync('/tmp'),'lyra-sp-'));
const [home,state,trust,dispatch]=['h','s','t','d'].map(n=>join(base,n));
const [project,other]=[join(home,'one'),join(home,'two')];
for(const d of [home,state,trust,dispatch,project,other])fs.mkdirSync(d,{mode:0o700});
let child,exit,ownerToken,bridgeToken,dispatchToken;
async function start(enabled=true){
 child=spawn(launcher,['0'],{env:{HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,
  PATH:'/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin',LYRA_RUST_HOST_SHELL:'1',
  LYRA_RUST_DISPATCH_TRUST_DIR:dispatch,...(enabled?{LYRA_RUST_SHELL_PROPOSAL_TRUST_DIR:trust}:{})},stdio:['ignore','pipe','inherit']});
 exit=once(child,'exit');
 const line=await Promise.race([once(createInterface({input:child.stdout}),'line').then(v=>v[0]),exit.then(()=>''),delay(20000,'',{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line);assert(m);
 const [,url,key]=m;ownerToken=key;
 const token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())?.[1];assert(token);
 const cap=path=>JSON.parse(fs.readFileSync(path,'utf8')).token;
 dispatchToken=cap(join(dispatch,'dispatch-capability.json'));
 if(enabled){const next=cap(join(trust,'shell-proposal-capability.json'));if(bridgeToken)assert.notEqual(next,bridgeToken);bridgeToken=next;
  assert.notEqual(bridgeToken,dispatchToken);assert.notEqual(bridgeToken,ownerToken);
 }else assert.deepEqual(fs.readdirSync(trust),[]);
 return async(op,extra={},expected=200,headers={})=>{
  const response=await fetch(url+'/api/project',{method:'POST',headers:{Origin:url,'X-Lyra-Token':token,'X-Lyra-Owner':key,
   'Content-Type':'application/json',...headers},body:JSON.stringify({name:'',operation:op,...extra}),signal:AbortSignal.timeout(10000)});
  const body=await response.json();assert.equal(response.status,expected,op+' '+body.error);return body;
 };
}
function submit(body,expected=200,{token=bridgeToken,path='/api/shell-proposals',header='X-Lyra-Shell-Proposal',socket=join(trust,'shell-proposal.sock'),extra={}}={}){
 return new Promise((resolve,reject)=>{
  const raw=JSON.stringify(body);
  const req=http.request({socketPath:socket,path,method:'POST',agent:false,headers:{
   Host:'localhost','Content-Type':'application/json','Content-Length':Buffer.byteLength(raw),[header]:token,...extra},
   signal:AbortSignal.timeout(10000)},res=>{
   let text='';res.on('data',b=>text+=b);
   res.on('end',()=>{try{const v=JSON.parse(text);assert.equal(res.statusCode,expected,body.op+' '+v.error);resolve(v);}catch(e){reject(e);}});
  });req.on('error',reject);req.end(raw);
 });
}
async function stop(){
 if(!child)return;
 if(child.exitCode===null&&child.signalCode===null)child.kill('SIGTERM');
 const [code]=await exit;child=null;assert.equal(code,0);
 assert.deepEqual(fs.readdirSync(trust),[]);assert.deepEqual(fs.readdirSync(dispatch),[]);
 assert(!fs.existsSync(join(state,'.runtime-cleanup-required')));
}
const src={agent:'fixture-agent',workspace:'fixture-workspace',cwd:project};
let success=false;
try{
 let api=await start(false);
 const p=(await api('add',{path:project})).key;
 const q=(await api('add',{path:other})).key;
 await api('share-project',{project:p,shared:true});await api('share-project',{project:q,shared:true});
 assert.equal((await api('catalog')).qemu.capabilities.host_shell_proposal_inbox,false);
 const bind={op:'bind',project:p,source:src};
 await api('shell-proposal-inbox',{request:bind},409);
 await stop();api=await start();
 const owner=(request,expected=200,headers)=>api('shell-proposal-inbox',{request},expected,headers);
 assert.equal((await api('catalog')).qemu.capabilities.host_shell_proposal_inbox,true);
 await api('add',{path:trust},400);
 await owner(bind,403,{'X-Lyra-Owner':bridgeToken});
 await owner({...bind,source:{...src,cwd:'/home/ubuntu/projects/one'}},409);
 const {scope}=await owner(bind);assert.match(scope,/^[a-f0-9]{32}$/);
 await owner(bind,409);
 const proposal={version:1,type:'host-shell-proposal',status:'draft-not-executed',source:src,
  spec:{program:'/bin/cat',args:['input0'],inputs:['data.txt']}};
 const r=(i=0)=>({op:'submit',project:p,scope,request_id:i.toString(16).padStart(32,'0'),proposal});
 await submit({...r(),scope:'f'.repeat(32)},409);
 await submit(r(),403,{token:dispatchToken});
 await submit(r(),403,{token:ownerToken});
 await submit(r(),403,{extra:{'X-Lyra-Owner':ownerToken}});
 await submit({op:'list',project:p,scope},400);
 await submit(bind,400);
 await submit({...r(),op:'approve'},400);
 await submit(r(),403,{path:'/api/project'});
 await submit({op:'list',project:p,scope},403,{socket:join(dispatch,'dispatch.sock'),path:'/api/dispatch-queue',header:'X-Lyra-Dispatch'});
 await submit({...r(),project:q},409);
 for(const wrong of [{...src,agent:'other'},{...src,workspace:'other'},{...src,cwd:other}]){
  await submit({...r(),proposal:{...proposal,source:wrong}},409);
 }
 await submit({...r(),proposal:{...proposal,spec:{...proposal.spec,inputs:['../wrong']}}},400);
 await owner(r(),400);
 const saved=await submit(r());assert.deepEqual(saved,{status:'queued-not-executed',request_id:r().request_id,execution_supported:false});
 assert.deepEqual((await owner({op:'list',project:q})).scopes,[]);
 let row=(await owner({op:'list',project:p})).scopes[0];
 assert.equal(row.scope,scope);assert.deepEqual(row.requests,[{request_id:r().request_id,proposal}]);assert.equal(row.remaining,15);
 await submit(r(),409);
 for(let i=1;i<4;i++)await submit(r(i));
 await submit(r(4),409);
 await owner({op:'dismiss',project:q,scope,request_id:r().request_id},409);
 await owner({op:'dismiss',project:p,scope,request_id:r().request_id});
 await submit(r(),409);
 await submit(r(4));
 await api('share-project',{project:p,shared:false});
 await submit(r(5),400);
 await api('share-project',{project:p,shared:true});
 assert.deepEqual((await owner({op:'list',project:p})).scopes,[]);
 await submit(r(5),409);
 const fresh=(await owner(bind)).scope;assert.notEqual(fresh,scope);
 await submit({...r(6),scope:fresh});
 await owner({op:'revoke',project:p,scope:fresh});
 await submit({...r(7),scope:fresh},409);
 const last=(await owner(bind)).scope;
 await submit({...r(8),scope:last});
 // Restart loses all drafts/scopes and retires the bridge capability.
 const oldToken=bridgeToken;await stop();api=await start();
 assert.deepEqual((await api('shell-proposal-inbox',{request:{op:'list',project:p}})).scopes,[]);
 await submit({...r(9),scope:last},403,{token:oldToken});
 await submit({...r(9),scope:last},409);
 await stop();success=true;
 console.log('PASS: disabled by default, distinct UDS/token, exact owner binding/project identity, submit only, one-use IDs/capacity, owner-only list/dismiss/revoke, unshare/restart invalidate, no execution.');
}finally{
 if(child)await stop();
 if(success)fs.rmSync(base,{recursive:true});
 else console.error('Retained private synthetic inbox fixture',base);
}
