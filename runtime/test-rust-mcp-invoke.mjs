// Real clean owner and explicitly configured synthetic Unix MCP endpoint.
// A manifest fixture is seeded offline in a newly initialized private state;
// the native picker itself is not automated. Never use an existing state.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {createHash} from 'node:crypto';
import {once} from 'node:events';
import {createServer,request} from 'node:http';
import {createInterface} from 'node:readline';
import {chmodSync,existsSync,mkdtempSync,mkdirSync,realpathSync,readFileSync,readdirSync,renameSync,rmSync,writeFileSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
import {makeTransport} from './paseo-mcp-catalog-plugin/server/transport.mjs';

assert.equal(process.argv.length,3,'pass the clean distribution directory');
const launcher=join(realpathSync(process.argv[2]),'Lyra.sh');
const base=mkdtempSync(join(realpathSync('/tmp'),'lmcp-http-'));
const home=join(base,'home'),state=join(base,'state'),trust=join(base,'trust'),endpoints=join(home,'ep'),endpoint=join(endpoints,'fixture'),project=join(home,'project');
for(const p of [home,state,trust,endpoints,endpoint,project])mkdirSync(p,{mode:0o700});
const socket=join(endpoint,'mcp.sock');
const manifest={version:1,id:'fixture',name:'Fixture',description:'Synthetic declarations',tools:[
 {name:'echo',description:'Echo fixture only',inputSchema:{additionalProperties:false,properties:{value:{type:'string'}},required:['value'],type:'object'}},
]};
const hash=v=>createHash('sha256').update(v).digest('hex');
const declared={version:1,revision:1,servers:{fixture:{manifest,manifest_sha256:hash(JSON.stringify(manifest)),enabled_intent:true,revoked:[]}}};
const bridge=makeTransport({trustDir:trust});
const calls=[],fixtureErrors=[];
let mode='success',child,exit,server,passed=false;

async function start(withEndpoint){
 child=spawn(launcher,['0'],{env:{HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,PATH:'/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin',LYRA_RUST_MCP_TRUST_DIR:trust,...(withEndpoint?{LYRA_RUST_MCP_ENDPOINTS_DIR:endpoints}:{})},stdio:['ignore','pipe','inherit']});
 exit=once(child,'exit');
 const line=await Promise.race([once(createInterface({input:child.stdout}),'line').then(v=>v[0]),exit.then(()=>''),delay(20000,'',{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line);assert(m,'owner did not start');
 const [,url,key]=m,token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())?.[1];assert(token);
 return async(operation,extra={},expected=true,headers={})=>{
  const r=await fetch(url+'/api/project',{method:'POST',headers:{Origin:url,'X-Lyra-Token':token,'X-Lyra-Owner':key,'Content-Type':'application/json',...headers},body:JSON.stringify({name:'',operation,...extra}),signal:AbortSignal.timeout(15000)});
  const b=await r.json();assert.equal(r.ok,expected,operation+' '+r.status+' '+(b.error??''));return b;
 };
}
async function stop(){
 if(!child)return;
 if(child.exitCode===null)child.kill('SIGTERM');
 const [code]=await exit;child=null;assert.equal(code,0);
 assert.deepEqual(readdirSync(trust),[]);assert(!existsSync(join(state,'.runtime-cleanup-required')));
}
async function startEndpoint(){
 server=createServer((req,res)=>{
  let raw='';req.setEncoding('utf8');req.on('data',v=>raw+=v);
  req.on('end',()=>{
   try{
    assert.equal(req.method,'POST');assert.equal(req.url,'/mcp');assert.equal(req.headers.host,'localhost');
    assert.equal(req.headers['mcp-protocol-version'],'2025-03-26');
    for(const h of Object.keys(req.headers))assert(!h.startsWith('x-lyra')&&!['authorization','cookie'].includes(h));
    assert.equal(Buffer.byteLength(raw),Number(req.headers['content-length']));
    const v=JSON.parse(raw);calls.push(v);assert.equal(v.jsonrpc,'2.0');
    if(v.method==='notifications/initialized'){
     assert.equal(v.id,undefined);res.writeHead(202,{'Content-Length':0});res.end();return;
    }
    let result;
    if(v.method==='initialize'){
     assert.equal(v.params.protocolVersion,'2025-03-26');
     result={protocolVersion:'2025-03-26',capabilities:{tools:{}},serverInfo:{name:'Synthetic',version:'1'}};
    }else if(v.method==='tools/list'){
     result={tools:mode==='mismatch'?manifest.tools.map(t=>({...t,description:'Changed'})):manifest.tools};
    }else if(v.method==='tools/call'){
     assert.deepEqual(v.params,{name:'echo',arguments:{value:'synthetic'}});
     if(mode==='disconnect'){res.destroy();return;}
     result={content:[{type:'text',text:'synthetic echo only'}],isError:mode==='tool-error'};
    }else throw Error('unexpected MCP method '+v.method);
    const body=JSON.stringify({jsonrpc:'2.0',id:v.id,result});
    res.writeHead(200,{'Content-Type':'application/json','Content-Length':Buffer.byteLength(body)});res.end(body);
   }catch(e){fixtureErrors.push(e);res.destroy();}
  });
 });
 server.listen(socket);await once(server,'listening');chmodSync(socket,0o600);
}
async function stopEndpoint(){if(server){await new Promise((resolve,reject)=>server.close(e=>e?reject(e):resolve()));server=null;}}
function rawBridge(input){
 // Test the actual Rust scoped route in addition to the SDK's input guard.
 const {token}=JSON.parse(readFileSync(join(trust,'mcp-capability.json'),'utf8'));
 const raw=JSON.stringify(input);
 return new Promise((resolve,reject)=>{
  const req=request({socketPath:join(trust,'mcp.sock'),path:'/api/mcp-catalog',method:'POST',agent:false,
   headers:{Host:'localhost','X-Lyra-Mcp':token,'Content-Type':'application/json','Content-Length':Buffer.byteLength(raw)},signal:AbortSignal.timeout(10000)},res=>{
   res.resume();res.on('end',()=>resolve(res.statusCode));res.on('error',reject);
  });req.on('error',reject);req.end(raw);
 });
}
const methods=()=>calls.map(v=>v.method);
const handshake=['initialize','notifications/initialized','tools/list'];
const exchange=[...handshake,'tools/call'];
try{
 let api=await start(false);assert.deepEqual(await api('mcp-plan-catalog'),{revision:0,invocation_supported:false,servers:[]});await stop();
 // Only the disposable state generated above is populated with synthetic data.
 writeFileSync(join(state,'clean-mcp-metadata.json'),JSON.stringify(declared),{flag:'wx',mode:0o600});
 api=await start(false);
 const prepare=(revision=1,expected=true)=>api('mcp-plan-call',{expected_revision:revision,server:'fixture',tool:'echo',arguments_json:' { "value" : "synthetic" } '},expected);
 const run=(ticket,expected=true,headers={})=>api('mcp-run-plan',{ticket},expected,headers);
 const inspect=(revision=1,server='fixture')=>bridge({op:'endpoint-status',expected_revision:revision,server});
 const status=endpoint_status=>({revision:1,server:'fixture',endpoint_status,invocation_supported:false});
 assert.deepEqual(await inspect(),status('not-configured'));assert.deepEqual(await inspect(0),{error:'stale'});
 assert.deepEqual(await inspect(1,'other'),{error:'stale'});
 let p=await prepare();assert.equal(p.execution_supported,false);await run(p.ticket,false);await run(p.ticket,false);assert.equal(calls.length,0);await stop();
 api=await start(true);assert.deepEqual(await inspect(),status('unavailable'));
 await startEndpoint();assert.deepEqual(await inspect(),status('pinned'));assert.equal(calls.length,0);
 const metadata=await api('mcp-plan-catalog');assert.equal(metadata.revision,1);assert.equal(metadata.invocation_supported,false);assert.equal(metadata.servers[0].tools[0].permission,'unverified');
 assert((await api('add',{path:project})).key);
 await api('add',{path:endpoints},false); // same HOME, but the endpoint is protected
 p=await prepare();assert.equal(p.execution_supported,true);assert.match(p.endpoint_binding_sha256,/^[a-f0-9]{64}$/);assert.equal(p.arguments_json,'{"value":"synthetic"}');assert.equal(p.arguments_sha256,hash(p.arguments_json));
 assert.equal(calls.length,0);await run(p.ticket,false,{'X-Lyra-Owner':'wrong'});assert.equal(calls.length,0);
 assert.deepEqual(await bridge({op:'invoke',server:'fixture',tool:'echo'}),{error:'denied'});
 assert((await rawBridge({op:'mcp-run-plan',ticket:p.ticket}))>=400);assert.equal(calls.length,0);
 assert.equal((await api('mcp-confirm-plan',{ticket:p.ticket})).state,'reviewed-not-executed');await run(p.ticket,false);assert.equal(calls.length,0);
 p=await prepare();assert.equal((await api('mcp-cancel-plan',{ticket:p.ticket})).state,'cancelled');await run(p.ticket,false);assert.equal(calls.length,0);
 for(const c of ['success','tool-error','mismatch','disconnect']){
  mode=c;calls.length=0;p=await prepare();const r=await run(p.ticket,c!=='mismatch');
  if(c==='mismatch')assert.deepEqual(methods(),handshake);
  else{
   assert.deepEqual(methods(),exchange);
   assert.equal(r.arguments_sha256,p.arguments_sha256);
   assert.equal(r.state,c==='success'?'completed':c==='tool-error'?'tool-error':'outcome-unknown');
   if(c==='disconnect')assert.equal(r.result_json,undefined);
   else assert.deepEqual(JSON.parse(r.result_json),{content:[{type:'text',text:'synthetic echo only'}],isError:c==='tool-error'});
  }
  await run(p.ticket,false);assert.deepEqual(methods(),c==='mismatch'?handshake:exchange);assert.deepEqual(fixtureErrors,[]);
 }
 mode='success';calls.length=0;p=await prepare();
 // Verify a prepared ticket cannot be retargeted to a different socket path.
 // Move the existing inode aside briefly; no permissions are widened.
 renameSync(socket,socket+'.old');
 try{assert.deepEqual(await inspect(),status('unavailable'));await run(p.ticket,false);assert.equal(calls.length,0);}finally{renameSync(socket+'.old',socket);}
 assert.deepEqual(await inspect(),status('pinned'));assert.equal(calls.length,0);
 await run(p.ticket,false);assert.equal(calls.length,0);p=await prepare();
 // Restart invalidates an outstanding ticket. Endpoint stays alive independently.
 await stop();api=await start(true);await run(p.ticket,false);assert.equal(calls.length,0);
 p=await prepare();
 const changed=await bridge({op:'revoke-tool',expected_revision:1,server:'fixture',tool:'echo'});
 assert.equal(changed.revision,2);assert.equal(changed.servers[0].tools[0].permission,'revoked');
 assert.deepEqual(await inspect(1),{error:'stale'});assert.deepEqual(await inspect(2),{...status('pinned'),revision:2});assert.equal(calls.length,0);
 await run(p.ticket,false);await prepare(2,false);assert.equal(calls.length,0);
 await stop();api=await start(true);assert.equal((await api('mcp-plan-catalog')).servers[0].tools[0].permission,'revoked');await prepare(2,false);assert.equal(calls.length,0);
 await stop();await stopEndpoint();assert.deepEqual(fixtureErrors,[]);passed=true;
 console.log('OK: real launcher owner MCP HTTP→Unix roundtrip, disabled endpoint, preview/cancel, unauthorized and scoped denial, exact response/error/unknown, mismatch/replay, endpoint diagnostics/disappearance, restart, revocation');
}finally{
 if(child)await stop();await stopEndpoint();
 if(passed||!existsSync(join(state,'.runtime-cleanup-required')))rmSync(base,{recursive:true});else console.error('Retained private synthetic fixture',base);
}
