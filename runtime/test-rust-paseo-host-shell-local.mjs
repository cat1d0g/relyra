// Real packaged daemon and SDK. All agent/provider entities are synthetic.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';
const [, ,root,app,phase]=process.argv;assert(['prepare','verify'].includes(phase));
assert(root&&app&&process.versions.electron);
assert.equal(process.env.HOME,path.join(root,'home'));
assert.equal(process.env.PASEO_HOME,path.join(root,'paseo'));
const nm=path.join(app,'Resources/app.asar/node_modules');
const load=p=>import(pathToFileURL(path.join(nm,p)).href),server='@getpaseo/server/dist/server/server/';
const {createPaseoDaemon}=await load(server+'bootstrap.js');
const {BuiltinPluginLoader}=await load(server+'plugins/builtin/index.js');
const {default:pino}=await load('pino/pino.js');
const {DaemonClient}=await load('@getpaseo/client/dist/daemon-client.js');
const {createPaseoApi}=await load('@getpaseo/client/dist/index.js');
const {createTestAgentClients}=await load(server+'test-utils/fake-agent-client.js');
const id='lyra-rust-host-shell-request',cwd=path.join(root,'home','project');
const config={listen:'127.0.0.1:0',paseoHome:process.env.PASEO_HOME,daemonVersion:'0.22.4',corsAllowedOrigins:[],hostnames:[],mcpEnabled:true,mcpDebug:false,agentClients:createTestAgentClients({supportsMcpServers:true}),agentStoragePath:path.join(process.env.PASEO_HOME,'agents'),relayEnabled:false,relayEndpoint:'relay.paseo.sh:443',appBaseUrl:'https://app.paseo.sh',voiceLlmProvider:null,voiceLlmProviderExplicit:false,voiceLlmModel:null,pluginsEnabled:true,plugins:{[id]:{source:'directory',path:path.join(root,'plugin'),enabled:true,required:true}}};
let daemon,client,api;
async function openDaemon(){
 daemon=await createPaseoDaemon(config,pino({level:'warn'}),{builtinPlugins:new BuiltinPluginLoader(undefined,[]),lazyTerminalWorker:true,startOwnerListener:async()=>null});
 await daemon.start();
 const listen=daemon.getListenTarget();assert.equal(listen.type,'tcp');
 client=new DaemonClient({url:'ws://127.0.0.1:'+listen.port+'/ws',clientType:'cli',clientId:'fixture-host-shell'});
 await client.connect();api=createPaseoApi(client);
 assert(JSON.stringify(await client.getPluginCatalog()).includes(id));
}
async function closeDaemon(){await api?.dispose();api=null;await client?.close();client=null;await daemon?.stop({keepTerminals:false});await daemon?.agentManager.flush();daemon=null;}
try {
 let line;
 for(let i=0;i<200&&!line;i++){try{line=fs.readFileSync(path.join(root,'owner.log'),'utf8').split('\n').find(l=>l.startsWith('Lyra Runtime: '));}catch{}if(!line)await delay(50);}
 const match=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line??'');assert(match,'Owner not ready');
 const [,url,key]=match,token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())?.[1];assert(token);
 const owner=async(operation,extra={})=>{
  assert(['add','share-project','shell-proposal-inbox'].includes(operation),'No host execution API');
  const r=await fetch(url+'/api/project',{method:'POST',headers:{Origin:url,'Content-Type':'application/json','X-Lyra-Token':token,'X-Lyra-Owner':key},body:JSON.stringify({name:'',operation,...extra}),signal:AbortSignal.timeout(10000)});assert.equal(r.status,200,operation);return r.json();
 };
 const req={program:'/bin/cat',args:['input0'],inputs:['proof.txt']};
 const invoke=(spec,a)=>daemon.agentManager.executePluginTool({pluginId:id,toolName:'host_shell_request',agentId:a.id,input:spec,signal:new AbortController().signal});
 await openDaemon();
 if(phase==='prepare'){
  const {key:project}=await owner('add',{path:cwd});await owner('share-project',{project,shared:true});
  const ws=await api.workspaces.open(cwd);assert.equal(ws.directory,cwd);
  const agent=await ws.agents.create({config:{provider:'codex/gpt-5.4-mini',modeId:'default'},title:'Synthetic shell',background:false});
  assert.equal((await invoke(req,agent)).structuredContent.status,'draft-not-executed');
  const source={agent:agent.id,workspace:ws.id,cwd},ref=await owner('shell-proposal-inbox',{request:{op:'bind',project,source}});
  const serverId=(await api.hosts.list()).self.serverId;assert(serverId);
  fs.writeFileSync(path.join(root,'binding.json'),JSON.stringify({version:1,project,scope:ref.scope,serverId,source}),{flag:'wx',mode:0o600});
  console.log('PASS actual packaged Paseo registration and owner-authorized synthetic binding');
 }else{
  const {project,scope,serverId,source}=JSON.parse(fs.readFileSync(path.join(root,'binding.json'),'utf8'));
  assert.equal((await api.hosts.list()).self.serverId,serverId);
  const ws=await api.workspaces.open(cwd);assert.equal(ws.id,source.workspace);
  const agent=api.agents.ref(source.agent);assert.equal((await agent.refresh()).agent.status,'closed');
  await agent.send('Synthetic fixture: deterministic no-op message.');
  const finished=await agent.waitForFinish(10000);assert.equal(finished.status,'idle');
  const returned=await invoke(req,agent);assert.equal(returned.structuredContent?.status,'queued-not-executed',JSON.stringify(returned));
  const list=()=>owner('shell-proposal-inbox',{request:{op:'list',project}});
  const receipt=returned.structuredContent;assert.equal(receipt.execution_supported,false);assert.match(receipt.request_id,/^[a-f0-9]{32}$/);
  assert.deepEqual(Object.keys(receipt).sort(),['status','request_id','execution_supported'].sort());
  const saved=(await list()).scopes[0].requests;assert.equal(saved.length,1);assert.equal(saved[0].request_id,receipt.request_id);
  assert.deepEqual(saved[0].proposal.source,source);assert.deepEqual(saved[0].proposal.spec,req);
  assert.deepEqual((await invoke(req,agent)).structuredContent,receipt);assert.equal((await list()).scopes[0].requests.length,1);
  const other=await ws.agents.create({config:{provider:'codex/gpt-5.4-mini',modeId:'default'},title:'Unbound synthetic agent',background:false});
  assert.equal((await invoke(req,other)).structuredContent.status,'draft-not-executed');assert.equal((await list()).scopes[0].requests.length,1);
  await owner('shell-proposal-inbox',{request:{op:'revoke',project,scope}});
  const next={...req,args:['-n','input0']};const rejected=await invoke(next,agent);assert.equal(rejected.structuredContent.status,'submission-unresolved');assert(rejected.isError);assert.deepEqual((await invoke(next,agent)).structuredContent,rejected.structuredContent);
  assert.deepEqual((await list()).scopes,[]);
  await daemon.agentManager.closeAgent(other.id);await daemon.agentManager.closeAgent(agent.id);
  console.log('PASS actual packaged Paseo daemon identity, owner-bound local Host Shell UDS request, exact deduplication, manual fallback for other agent, revocation and no reroute or execution');
 }
} finally {delete process.env.LYRA_RUST_SHELL_PROPOSAL_BINDING;await closeDaemon();}
