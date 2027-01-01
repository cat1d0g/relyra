// Bundle/evaluate the actual Paseo 0.22.4 server plugin and use its public
// SDK with a synthetic daemon, connected only to a disposable real Rust owner.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {setTimeout as delay} from 'node:timers/promises';
const [dist,resources]=process.argv.slice(2);assert(dist&&resources&&process.versions.electron);
const nm=path.join(resources,'app.asar/node_modules');
const pkg=n=>JSON.parse(fs.readFileSync(path.join(nm,'@getpaseo',n,'package.json'),'utf8'));
const version=pkg('server').version;assert.equal(version,'0.22.4');assert.equal(pkg('plugin').version,version);assert.equal(pkg('client').version,version);
const load=p=>import(pathToFileURL(path.join(nm,p)).href);
const compiler=await load('@getpaseo/server/dist/server/server/plugins/compiler-build.js');
const {evaluateBundle}=await load('@getpaseo/server/dist/server/server/plugins/bundle-evaluator.js');
const {createPaseoApi}=await load('@getpaseo/client/dist/index.js');
const dir=path.dirname(fileURLToPath(import.meta.url));
const {serverBundle,clientBundle,manifest}=await compiler.compileDirectoryPlugin(dir,version);
assert.equal(manifest.id,'lyra-rust-host-shell-request');assert(serverBundle.length&&clientBundle.length);
const setup=evaluateBundle(serverBundle);
const launcher=fs.realpathSync(path.join(dist,'Lyra.sh'));
const root=fs.mkdtempSync(path.join(fs.realpathSync('/tmp'),'lyra-spa-'));
const [home,state,trust]=['h','s','t'].map(n=>path.join(root,n));
const cwd=path.join(home,'project');for(const d of [home,state,trust,cwd])fs.mkdirSync(d,{mode:0o700});
const owner=spawn(launcher,['0'],{env:{HOME:home,TMPDIR:root,PATH:'/usr/bin:/bin:/usr/sbin:/sbin:/opt/homebrew/bin',
 LYRA_RUST_STATE:state,LYRA_RUST_HOST_SHELL:'1',LYRA_RUST_SHELL_PROPOSAL_TRUST_DIR:trust},stdio:['ignore','pipe','inherit']});
const exited=once(owner,'exit');
let sdk,cleanup,success=false;
const keys=['LYRA_RUST_HOST_SHELL_REQUESTS','LYRA_RUST_SHELL_PROPOSAL_BINDING','LYRA_RUST_SHELL_PROPOSAL_TRUST_DIR'];
try{
 const line=await Promise.race([once(createInterface({input:owner.stdout}),'line').then(v=>v[0]),exited.then(()=>''),delay(20000,'',{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line);assert(m);
 const url=m[1],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())[1];
 const api=async(operation,extra)=>{
  assert.doesNotMatch(operation,/^host-command-/);
  const response=await fetch(url+'/api/project',{method:'POST',headers:{Origin:url,'X-Lyra-Token':token,'X-Lyra-Owner':m[2],'Content-Type':'application/json'},
   body:JSON.stringify({name:'',operation,...extra}),signal:AbortSignal.timeout(10000)});
  assert.equal(response.status,200,operation);return response.json();
 };
 const {key:project}=await api('add',{path:cwd});await api('share-project',{project,shared:true});
 const source={agent:'fixture-agent',workspace:'fixture-workspace',cwd},serverId='fixture-local';
 const {scope}=await api('shell-proposal-inbox',{request:{op:'bind',project,source}});
 const list=()=>api('shell-proposal-inbox',{request:{op:'list',project}});
 const a={id:source.agent,workspaceId:source.workspace,cwd,status:'running',provider:'fixture'};
 const w={id:source.workspace,workspaceDirectory:cwd};
 let liveServer=serverId,reads=0;
 const fake={getLastServerInfoMessage:()=>({serverId}),listHosts:async()=>({self:{serverId:liveServer,label:'Local'},hosts:[]}),
  fetchAgent:async({agentId})=>{assert.equal(agentId,source.agent);reads++;return {agent:{...a}};},
  findWorkspace:async id=>{assert.equal(id,source.workspace);reads++;return {...w};}};
 sdk=createPaseoApi(fake);
 let hook,statusHandler,statusContract,removed=0;
 process.env[keys[0]]='1';process.env[keys[1]]=JSON.stringify({version:1,project,scope,serverId,source});
 process.env[keys[2]]=trust;
 try{cleanup=await setup({handle(contract,fn){assert.equal(contract.name,'host-shell.submission-status');statusContract=contract;statusHandler=fn;},addHook:(name,fn)=>{assert.equal(name,'agent.open.before');hook=fn;return()=>removed++;}});}
 finally{for(const key of keys)delete process.env[key];}
 assert(hook&&statusHandler);
 const open={agentId:source.agent,workspaceId:source.workspace,cwd,purpose:'interactive',background:false,capabilities:{tools:true,disabledTools:[]},tools:[]};
 const result=await hook({request:open});const tool=result.tools[0];assert.equal(tool.name,'host_shell_request');
 const spec={program:'/bin/cat',args:['input0'],inputs:['file.txt']};
 const ctx={agent:{id:source.agent,workspaceId:source.workspace,cwd},signal:new AbortController().signal,paseo:sdk,
  get notifications(){throw Error('notifications not allowed');}};
 const call=s=>tool.execute(tool.input.parse(s),ctx);
 const events=[],badEvents=[],listen=new AbortController(),subInput={agentId:source.agent,workspaceId:source.workspace};
 const badReads=reads;
 const noSub=await statusHandler({agentId:'unbound',workspaceId:source.workspace},{paseo:sdk,signal:listen.signal,push:async e=>badEvents.push(e)});
 assert.equal(reads,badReads);assert.deepEqual(badEvents,[]);noSub();
 liveServer='wrong';const wrong=await statusHandler(subInput,{paseo:sdk,signal:listen.signal,push:async e=>badEvents.push(e)});liveServer=serverId;
 assert.deepEqual(badEvents,[{state:'none'}]);wrong();
 const stopListen=await statusHandler(statusContract.input.parse(subInput),{paseo:sdk,signal:listen.signal,push:async e=>events.push(statusContract.event.parse(e))});
 assert.deepEqual(events,[{state:'none'}]);
 const awaitState=async state=>{for(let i=0;i<100&&events.at(-1)?.state!==state;i++)await delay(20);assert.equal(events.at(-1)?.state,state);};

 liveServer='other';assert.equal((await call(spec)).structuredContent.status,'not-submitted');liveServer=serverId;
 a.cwd='/other';assert.equal((await call(spec)).structuredContent.status,'not-submitted');a.cwd=cwd;
 w.workspaceDirectory='/other';assert.equal((await call(spec)).structuredContent.status,'not-submitted');w.workspaceDirectory=cwd;
 a.archivedAt='now';assert.equal((await call(spec)).structuredContent.status,'not-submitted');delete a.archivedAt;
 assert.equal((await list()).scopes[0].requests.length,0);
 const queued=await call(spec);
 assert.equal(queued.isError,undefined);assert.equal(queued.structuredContent.status,'queued-not-executed');
 assert.equal(queued.structuredContent.execution_supported,false);assert.match(queued.structuredContent.request_id,/^[a-f0-9]{32}$/);
 assert.deepEqual(Object.keys(queued.structuredContent).sort(),['status','request_id','execution_supported'].sort());
 const receipt=queued.structuredContent;await awaitState('submitted');assert.deepEqual(events,[{state:'none'},{state:'submitted'}]);
 assert(!JSON.stringify(queued).includes(scope));assert(!JSON.stringify(queued).includes(m[2]));
 const bridgeToken=JSON.parse(fs.readFileSync(path.join(trust,'shell-proposal-capability.json'),'utf8')).token;
 assert(!JSON.stringify(queued).includes(bridgeToken));
 const saved=(await list()).scopes[0].requests;
 assert.equal(saved.length,1);assert.equal(saved[0].request_id,receipt.request_id);
 assert.deepEqual(saved[0].proposal.source,source);assert.deepEqual(saved[0].proposal.spec,spec);
 a.cwd='/other';assert.equal((await call(spec)).structuredContent.status,'not-submitted');a.cwd=cwd;
 assert.deepEqual((await call(spec)).structuredContent,receipt);assert.equal((await list()).scopes[0].requests.length,1);assert.equal(events.length,2);
 // A different unbound agent keeps the manual feature without any SDK call.
 const unbound=await hook({request:{...open,agentId:'unbound'}});
 const manual=await unbound.tools[0].execute(spec,{agent:{id:'unbound',workspaceId:source.workspace,cwd},
  signal:ctx.signal,get paseo(){throw Error('manual mode must not contact SDK');}});
 assert.equal(manual.structuredContent.status,'draft-not-executed');assert.equal((await list()).scopes[0].requests.length,1);
 await api('shell-proposal-inbox',{request:{op:'revoke',project,scope}});
 const next={...spec,args:['-n','input0']};
 const uncertain=await call(next);assert.equal(uncertain.structuredContent.status,'submission-unresolved');
 assert(uncertain.isError);assert.match(uncertain.text,/do not resubmit/);await awaitState('unresolved');assert.deepEqual(events,[{state:'none'},{state:'submitted'},{state:'unresolved'}]);
 const repeated=await call(next);assert.deepEqual(repeated.structuredContent,uncertain.structuredContent);
 assert.deepEqual((await list()).scopes,[]);assert(reads>0);
 listen.abort();stopListen();assert.equal(events.length,3);
 const freshEvents=[];const fresh=new AbortController();const stopFresh=await statusHandler(subInput,{paseo:sdk,signal:fresh.signal,push:async e=>freshEvents.push(e)});assert.deepEqual(freshEvents,[{state:'unresolved'}]);fresh.abort();stopFresh();
 await cleanup();cleanup=null;assert.equal(removed,1);
 success=true;
 console.log('PASS: packaged Paseo SDK '+version+', exact local owner binding and real UDS inbox; live SDK mismatch rejected, one queued receipt, duplicate/uncertain blocked, manual fallback, no owner execution or provider calls.');
}finally{
 for(const key of keys)delete process.env[key];
 if(cleanup)await cleanup();if(sdk)await sdk.dispose();
 if(owner.exitCode===null&&owner.signalCode===null)owner.kill('SIGTERM');
 const [code]=await exited;assert.equal(code,0);assert.deepEqual(fs.readdirSync(trust),[]);
 assert(!fs.existsSync(path.join(state,'.runtime-cleanup-required')));
 if(success)fs.rmSync(root,{recursive:true});
 else console.error('Retained private synthetic fixture',root);
}
