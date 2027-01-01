// Test only: use the packaged Paseo compiler and actual SDK with a fake daemon.
// Only the disposable Rust owner and its local Unix bridge are started.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import os from 'node:os';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';

const [dist,resources]=process.argv.slice(2);
assert(dist&&resources&&process.versions.electron,'Run with the Paseo Electron helper in Node mode and pass dist, Resources paths');
const dir=path.dirname(fileURLToPath(import.meta.url)), nm=path.join(resources,'app.asar/node_modules');
const pkg=n=>JSON.parse(fs.readFileSync(path.join(nm,'@getpaseo',n,'package.json'),'utf8'));
const version=pkg('server').version;
assert.equal(version,'0.22.4'); assert.equal(pkg('client').version,version); assert.equal(pkg('plugin').version,version);
const load=p=>import(pathToFileURL(path.join(nm,p)).href);
const compiler=await load('@getpaseo/server/dist/server/server/plugins/compiler-build.js');
const {evaluateBundle}=await load('@getpaseo/server/dist/server/server/plugins/bundle-evaluator.js');
const {createPaseoApi}=await load('@getpaseo/client/dist/index.js');
const {clientBundle,serverBundle,manifest}=await compiler.compileDirectoryPlugin(dir,version);
assert.equal(manifest.id,'lyra-rust-dispatch-queue');assert(clientBundle.length&&serverBundle.length);
const setup=evaluateBundle(serverBundle);
const launcher=fs.realpathSync(path.join(dist,'Lyra.sh'));
const root=fs.mkdtempSync(path.join(fs.realpathSync(os.tmpdir()),'lyra-sdk-'));
const [home,state,trust]=['home','state','trust'].map(n=>path.join(root,n));
const cwd=path.join(home,'project');for(const d of [home,state,trust,cwd])fs.mkdirSync(d,{mode:0o700});
const owner=spawn(launcher,['0'],{env:{HOME:home,TMPDIR:root,PATH:'/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin',
 LYRA_RUST_STATE:state,LYRA_RUST_DISPATCH_TRUST_DIR:trust},stdio:['ignore','pipe','inherit']});
const exited=once(owner,'exit');
let sdk;
try{
 const line=await Promise.race([once(createInterface({input:owner.stdout}),'line').then(v=>v[0]),exited.then(()=>''),delay(10000,'',{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line);assert(m,'isolated owner did not start');
 const url=m[1],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())[1];
 const api=async(operation,extra)=>{
  const response=await fetch(url+'/api/project',{method:'POST',headers:{Origin:url,'X-Lyra-Token':token,'X-Lyra-Owner':m[2],'Content-Type':'application/json'},
   body:JSON.stringify({name:'',operation,...extra}),signal:AbortSignal.timeout(10000)});
  assert.equal(response.status,200,operation);return response.json();
 };
 const {key:project}=await api('add',{path:cwd});await api('share-project',{project,shared:true});
 const parent='fixture-parent',serverId='fixture-host',workspaceId='fixture-workspace';
 const bind=await api('dispatch-queue',{request:{op:'bind-parent',project,parent,expected_revision:0}});
 const scope=bind.parent_scope.scope,capPath=path.join(trust,'dispatch-capability.json');
 for(let i=0;i<100&&!fs.existsSync(capPath);i++)await delay(50);const cap=JSON.parse(fs.readFileSync(capPath,'utf8')).token;
 const createTask=(revision)=>new Promise((resolve,reject)=>{
  const data=JSON.stringify({op:'create',project,scope,expected_revision:revision,title:'Local SDK smoke',prompt:'In-memory task',reasoning:'medium'});
  const req=http.request({socketPath:path.join(trust,'dispatch.sock'),path:'/api/dispatch-queue',method:'POST',headers:{Host:'localhost','X-Lyra-Dispatch':cap,
    'Content-Type':'application/json','Content-Length':Buffer.byteLength(data)},signal:AbortSignal.timeout(5000)},res=>{
   let text='';res.on('data',b=>text+=b);res.on('error',reject);res.on('end',()=>{try{assert.equal(res.statusCode,200);resolve(JSON.parse(text));}catch(e){reject(e);}});
  });req.on('error',reject);req.end(data);
 });
 const created=await createTask(bind.revision),task=created.task.id,base={project,scope,task};
 const p={id:parent,cwd,workspaceId,lastUserMessageAt:null,provider:'fixture',model:'test-model',status:'idle'};
 let child,creates=0,sends=0,modelListed=true,effective='medium';
 const fake={
  getLastServerInfoMessage:()=>({serverId}),listHosts:async()=>({self:{serverId,label:'Local'},hosts:[]}),
  fetchAgent:async({agentId})=>({agent:agentId===parent?p:agentId===child?.id?{...child}:null}),
  findWorkspace:async id=>id===workspaceId?{id,workspaceDirectory:cwd}:null,
  listProviderModels:async(provider,options)=>{assert.equal(provider,'fixture');assert.equal(options.cwd,cwd);return{provider,models:[{provider,id:p.model,thinkingOptions:modelListed?[{id:'medium'}]:[]}]};},
  createAgent:async opts=>{
   creates++;assert.equal(opts.config.provider,'fixture');assert.equal(opts.config.model,p.model);assert.equal(opts.config.thinkingOptionId,'medium');
   assert.equal(opts.config.cwd,cwd);assert.equal(opts.workspaceId,workspaceId);assert.equal(opts.callerAgentId,parent);
   assert.equal(opts.labels['paseo.parent-agent-id'],parent);assert.equal(opts.labels['paseo.parent-server-id'],serverId);
   assert.equal(opts.initialPrompt,undefined);assert.equal(opts.background,false);
   child={...p,id:opts.agentId,labels:opts.labels,thinkingOptionId:opts.config.thinkingOptionId,effectiveThinkingOptionId:effective};return child;
  },
  sendAgentMessage:async(id,text,opts)=>{sends++;assert.equal(id,child.id);assert.equal(text,'In-memory task');assert.equal(opts.activeTurnBehavior,'queue');
   assert.match(opts.messageId,/^[a-f0-9-]{36}$/);child={...child,status:'running',activeTurn:{turnId:'one'},lastUserMessageAt:new Date().toISOString()};},
  waitForFinish:async(id,ms)=>{assert.equal(id,child.id);assert.equal(ms,1000);return {status:'idle',final:{...child},error:null};},
 };
 sdk=createPaseoApi(fake);
 let contract,handler;
 process.env.LYRA_RUST_DISPATCH_TRUST_DIR=trust;
 try{await setup({handle:(c,h)=>{assert(!contract);contract=c;handler=h;}});}finally{delete process.env.LYRA_RUST_DISPATCH_TRUST_DIR;}
 assert.equal(contract.name,'lyra-rust.dispatch-owner-handoff');
 const rpc=async q=>contract.output.parse(await handler(contract.input.parse(q),{paseo:sdk}));
 assert.equal((await rpc({op:'list',project,scope})).tasks.length,1);
 modelListed=false;assert.equal((await rpc({op:'prepare',...base})).error,'unsupported-reasoning'); modelListed=true;
 const review=await rpc({op:'prepare',...base});assert.equal(review.kind,'review');assert.equal(review.route.reasoning,'medium');assert.equal(creates,0);
 const confirm={op:'confirm',...base,confirmation:review.confirmation};
 const handoff=await rpc(confirm);assert.equal(handoff.phase,'submitted');assert.equal(handoff.status,'running');
 assert.equal((await rpc(confirm)).error,'stale');assert.equal((await rpc({op:'withdraw',...base})).error,'manual-stop');
 child={...child,status:'idle',activeTurn:null};
 assert.equal((await rpc({op:'observe',...base})).canReport,true);
 assert.equal((await rpc({op:'report',...base,summary:'Owner-reviewed synthetic result'})).state,'completion-reported');
 const final=await rpc({op:'list',project,scope});
 assert.equal(final.parent_scope.active_count,0);assert.equal(final.tasks[0].state,'completion-reported');assert.equal(creates,1);assert.equal(sends,1);
 const other=await createTask(final.revision),alt={...base,task:other.task.id};
 effective='low';
 const nextReview=await rpc({op:'prepare',...alt});assert.equal(nextReview.route.reasoning,'medium');
 const held=await rpc({op:'confirm',...alt,confirmation:nextReview.confirmation});assert.equal(held.phase,'not-submitted');
 assert.equal(creates,2);assert.equal(sends,1);assert.equal((await rpc({op:'withdraw',...alt})).state,'cancelled');
 console.log('PASS: packaged Paseo '+version+' compiled client/server, evaluated registered server RPC, called real Rust owner/UDS, exercised real SDK with fake daemon (two synthetic drafts, one send; effective low blocked); zero provider calls.');
}finally{
 if(sdk)await sdk.dispose();
 if(owner.exitCode===null&&owner.signalCode===null)owner.kill('SIGTERM');
 const [code]=await exited;assert.equal(code,0);fs.rmSync(root,{recursive:true});
}
