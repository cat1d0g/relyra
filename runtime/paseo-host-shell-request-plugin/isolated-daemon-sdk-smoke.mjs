import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
const [base,plugin]=process.argv.slice(2);
const load=p=>import(pathToFileURL(path.join(base,p)).href);
const {createPaseoDaemon}=await load('@getpaseo/server/dist/server/server/bootstrap.js');
const {BuiltinPluginLoader}=await load('@getpaseo/server/dist/server/server/plugins/builtin/index.js');
const {createTestAgentClients}=await load('@getpaseo/server/dist/server/server/test-utils/fake-agent-client.js');
const {default:pino}=await load('pino/pino.js');
const root=fs.mkdtempSync(path.join(process.env.TMPDIR,'lyra-daemon-'));
const paseoHome=path.join(root,'.paseo'),workDir=path.join(root,'work');
fs.mkdirSync(paseoHome,{mode:0o700});fs.mkdirSync(workDir,{mode:0o700});
async function createTestPaseoDaemon(options){
 const config={listen:'127.0.0.1:0',paseoHome,daemonVersion:'0.22.4',corsAllowedOrigins:[],hostnames:[],
 mcpEnabled:true,mcpDebug:false,agentClients:createTestAgentClients({supportsMcpServers:true}),agentStoragePath:path.join(paseoHome,'agents'),
 relayEnabled:false,relayEndpoint:'relay.paseo.sh:443',appBaseUrl:'https://app.paseo.sh',
 voiceLlmProvider:null,voiceLlmProviderExplicit:false,voiceLlmModel:null,pluginsEnabled:options.pluginsEnabled,plugins:options.plugins};
 const daemon=await createPaseoDaemon(config,pino({level:'warn'}),{builtinPlugins:new BuiltinPluginLoader(undefined,[]),lazyTerminalWorker:true,startOwnerListener:async()=>null});
 try{await daemon.start();}catch(e){await daemon.stop();throw e;}
 return {daemon,paseoHome,workDir,async close(){await daemon.stop();await daemon.agentManager.flush();fs.rmSync(root,{recursive:true});}};
}
const id='lyra-rust-host-shell-request';
let test,client,api;
try{
 test=await createTestPaseoDaemon({daemonVersion:'0.22.4',pluginsEnabled:true,plugins:{[id]:{source:'directory',path:plugin,enabled:true}},relayEnabled:false,hostnames:[],mcpEnabled:false,startOwnerListener:async()=>null});
 const mgr=test.daemon.agentManager;
 const listen=test.daemon.getListenTarget();assert.equal(listen.type,'tcp');
 console.log('actual isolated daemon listening loopback');
 const {DaemonClient}=await load('@getpaseo/client/dist/daemon-client.js');
 const {createPaseoApi}=await load('@getpaseo/client/dist/index.js');
 client=new DaemonClient({url:'ws://127.0.0.1:'+listen.port+'/ws',clientType:'cli',clientId:'fixture-sdk-smoke'});
 await client.connect();api=createPaseoApi(client);
 const plugins=await client.getPluginCatalog();
 assert(JSON.stringify(plugins).includes(id),'client plugin catalog missing plugin');
 const workspace=await api.workspaces.open(test.workDir);assert.equal(workspace.directory,test.workDir);
 const ref=await workspace.agents.create({config:{provider:'codex/gpt-5.4-mini',modeId:'default'},title:'Synthetic fixture',background:false});
 const agent=mgr.getAgent(ref.id);assert(agent);assert.equal(agent.workspaceId,workspace.id);
 console.log('synthetic agent registered');
 const tools=mgr.getPluginTools(agent.id);assert(tools.some(t=>t.pluginId===id && t.name==='host_shell_request'));
 const spec={program:'cat',args:['input0'],inputs:['fixture.txt']};
 const call=input=>mgr.executePluginTool({pluginId:id,toolName:'host_shell_request',agentId:agent.id,input,signal:new AbortController().signal});
 const result=await call(spec);assert.equal(result.structuredContent?.status,'draft-not-executed');assert.deepEqual(result.structuredContent.spec,spec);
 const seq={steps:[spec,{program:'uniq',args:['input0'],inputs:['step:1']}]};
 const sequence=await call(seq);assert.deepEqual(sequence.structuredContent?.spec,seq);
 assert.equal((await call({...spec,steps:seq.steps})).isError,true);
 assert.equal((await call({steps:[seq.steps[1],spec]})).isError,true);
 assert.equal((await call({...spec,inputs:['../bad']})).isError,true);
 console.log('PASS real isolated Paseo daemon and AgentManager plugin invocation with official fake provider; manual request only');
 // Exercise the new guest-only indicator logic against the actual public SDK
 // and two real synthetic daemon entities. Receipts below are fabricated
 // data, not guest transport or owner execution.
 const {createGuestSubmissionIndicator}=await import(pathToFileURL(path.join(plugin,'server/submission-indicator.mjs')).href);
 const other=await workspace.agents.create({config:{provider:'codex/gpt-5.4-mini',modeId:'default'},title:'Second fixture',background:false});
 const i=createGuestSubmissionIndicator(),ac=new AbortController(),events=[],otherEvents=[];
 const source={agent:agent.id,workspace:workspace.id,cwd:test.workDir};
 const source2={...source,agent:other.id};
 i.register(source);i.register(source2);
 const receipt={request_id:'b'.repeat(32),status:'queued-not-executed',execution_supported:false};
 const sub=(s,arr)=>i.subscribe({agentId:s.agent,workspaceId:s.workspace},{paseo:api,signal:ac.signal,push:async e=>arr.push(e)});
 const wait=async s=>{for(let n=0;n<100&&events.at(-1)?.state!==s;n++)await new Promise(r=>setTimeout(r,20));assert.equal(events.at(-1)?.state,s);};
 try{
  await sub(source,events);await sub(source2,otherEvents);
  assert.deepEqual(events,[{state:'none'}]);assert.deepEqual(otherEvents,[{state:'none'}]);
  i.record(source,receipt);await wait('submitted');assert.deepEqual(otherEvents,[{state:'none'}]);
  i.record(source,{...receipt,status:'owner-result'});await wait('none');
  console.log('PASS guest receipt indicator with real Paseo SDK/daemon and two synthetic agents; no guest or owner authority');
 }finally{ac.abort();i.close();await mgr.closeAgent(other.id);}
 await mgr.closeAgent(agent.id);
}finally{if(api)await api.dispose();if(client)await client.close();if(test){await test.close();assert(!fs.existsSync(test.paseoHome));assert(!fs.existsSync(test.workDir));console.log('PASS isolated daemon closed and fixture removed');}else fs.rmSync(root,{recursive:true});}
