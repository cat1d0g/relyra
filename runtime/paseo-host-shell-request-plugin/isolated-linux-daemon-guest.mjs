// Runs in an offline disposable ARM64 guest only, with the official packaged
// Paseo daemon and its same-version synthetic agent client. No real provider.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {once} from 'node:events';
import os from 'node:os';
const [base,plugin,workDir,outcome="declined"]=process.argv.slice(2);
assert(["declined","succeeded"].includes(outcome));
assert.equal(process.platform,'linux');assert.equal(process.arch,'arm64');
assert.equal(process.env.LYRA_RUST_VM_SHELL_PROPOSALS,'1');
assert.equal(process.env.LYRA_RUST_HOST_SHELL_REQUESTS,'1');
const load=p=>import(pathToFileURL(path.join(base,p)).href);
const {createPaseoDaemon}=await load('@getpaseo/server/dist/server/server/bootstrap.js');
const {BuiltinPluginLoader}=await load('@getpaseo/server/dist/server/server/plugins/builtin/index.js');
const {createTestAgentClients}=await load('@getpaseo/server/dist/server/server/test-utils/fake-agent-client.js');
const {default:pino}=await load('pino/pino.js');
const root=fs.mkdtempSync(path.join(os.tmpdir(),'lyra-daemon-'));
const paseoHome=path.join(root,'.paseo');
fs.mkdirSync(paseoHome,{mode:0o700});
const id='lyra-rust-host-shell-request';
let daemon,client,api;
try{
 const config={listen:'127.0.0.1:0',paseoHome,daemonVersion:'0.22.4',corsAllowedOrigins:[],hostnames:[],
 mcpEnabled:true,mcpDebug:false,agentClients:createTestAgentClients({supportsMcpServers:true}),agentStoragePath:path.join(paseoHome,'agents'),
 relayEnabled:false,relayEndpoint:'relay.paseo.sh:443',appBaseUrl:'https://app.paseo.sh',
 voiceLlmProvider:null,voiceLlmProviderExplicit:false,voiceLlmModel:null,pluginsEnabled:true,plugins:{[id]:{source:'directory',path:plugin,enabled:true,required:true}}};
 daemon=await createPaseoDaemon(config,pino({level:'warn'}),{builtinPlugins:new BuiltinPluginLoader(undefined,[]),lazyTerminalWorker:true,startOwnerListener:async()=>null});
 await daemon.start();
 const mgr=daemon.agentManager,listen=daemon.getListenTarget();assert.equal(listen.type,'tcp');
 const {DaemonClient}=await load('@getpaseo/client/dist/daemon-client.js');
 const {createPaseoApi}=await load('@getpaseo/client/dist/index.js');
 client=new DaemonClient({url:'ws://127.0.0.1:'+listen.port+'/ws',clientType:'cli',clientId:'fixture-linux-sdk'});
 await client.connect();api=createPaseoApi(client);
 const catalog=await client.getPluginCatalog();if(!JSON.stringify(catalog).includes(id)){console.log('PLUGIN_STATE '+JSON.stringify(await client.listPlugins()));console.log('PLUGIN_LOG '+JSON.stringify(await client.getPluginLogs(id)));}assert(JSON.stringify(catalog).includes(id));
 const ws=await api.workspaces.open(workDir);
 assert.equal(ws.directory,workDir);
 const ref=await ws.agents.create({config:{provider:'codex/gpt-5.4-mini',modeId:'default'},title:'Synthetic fixture',background:false});
 const agent=mgr.getAgent(ref.id);assert(agent);assert.equal(agent.workspaceId,ws.id);
 const tools=mgr.getPluginTools(agent.id);assert(tools.some(t=>t.pluginId===id && t.name==='host_shell_request'));assert(tools.some(t=>t.pluginId===id && t.name==='host_shell_result'));
 const invoke=(toolName,input,agentId=agent.id)=>mgr.executePluginTool({pluginId:id,toolName,agentId,input,signal:new AbortController().signal});
 const first={program:'/bin/cat',args:['input0'],inputs:['proof.txt']};
 const a=await invoke('host_shell_request',first);assert.equal(a.structuredContent?.status,'queued-not-executed');
 const dup=await invoke('host_shell_request',first);assert.deepEqual(dup.structuredContent,a.structuredContent);
 const b=await invoke('host_shell_request',{...first,program:'cat',args:['-n','input0']});assert.equal(b.structuredContent?.status,'queued-not-executed');
 const aid=a.structuredContent.request_id,bid=b.structuredContent.request_id;
 assert.notEqual(aid,bid);
 assert.equal((await invoke('host_shell_result',{request_id:aid})).structuredContent?.status,'awaiting-owner');
 const second=await ws.agents.create({config:{provider:'codex/gpt-5.4-mini',modeId:'default'},title:'Different synthetic agent',background:false});
 assert.equal((await invoke('host_shell_result',{request_id:aid},second.id)).isError,true);
 const gate=once(process.stdin,'data',{signal:AbortSignal.timeout(30000)});
 console.log('ADAPTER_IDS '+aid+' '+bid);
 const [trigger]=await gate;assert.equal(trigger.toString().trim(),'check-status');
 const reply=await invoke('host_shell_result',{request_id:aid});
 assert.deepEqual(reply.structuredContent,{request_id:aid,status:'owner-result',execution_supported:false,outcome,owner_text:'Ответ "да" \\ OK'});
 assert.equal((await invoke('host_shell_result',{request_id:aid})).isError,true);
 assert.equal((await invoke('host_shell_request',{...first,program:'grant:wrong'})).isError,true);
 await mgr.closeAgent(second.id);await mgr.closeAgent(agent.id);
 console.log('ADAPTER_RESULT_OK');
}finally{
 process.stdin.pause();if(api)await api.dispose();if(client)await client.close();if(daemon){await daemon.stop();await daemon.agentManager.flush();}
 fs.rmSync(root,{recursive:true});assert(!fs.existsSync(root));
 console.log('LINUX_DAEMON_CLEAN');
}
