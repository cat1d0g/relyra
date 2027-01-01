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
let test;
try{
 test=await createTestPaseoDaemon({daemonVersion:'0.22.4',pluginsEnabled:true,plugins:{[id]:{source:'directory',path:plugin,enabled:true}},relayEnabled:false,hostnames:[],mcpEnabled:false,startOwnerListener:async()=>null});
 const mgr=test.daemon.agentManager;
 console.log('actual isolated daemon listening loopback');
 const agent=await mgr.createAgent({provider:'codex',model:'gpt-5.4-mini',cwd:test.workDir,title:'Synthetic fixture',modeId:'default'},undefined,{workspaceId:'fixture-workspace',env:{},labels:{},metadata:{}});
 console.log('synthetic agent registered');
 const tools=mgr.getPluginTools(agent.id);assert(tools.some(t=>t.pluginId===id && t.name==='host_shell_request'));
 const spec={program:'/bin/cat',args:['input0'],inputs:['fixture.txt']};
 const call=input=>mgr.executePluginTool({pluginId:id,toolName:'host_shell_request',agentId:agent.id,input,signal:new AbortController().signal});
 const result=await call(spec);assert.equal(result.structuredContent?.status,'draft-not-executed');assert.deepEqual(result.structuredContent.spec,spec);
 assert.equal((await call({...spec,inputs:['../bad']})).isError,true);
 console.log('PASS real isolated Paseo daemon and AgentManager plugin invocation with official fake provider; manual request only');
 await mgr.closeAgent(agent.id);
}finally{if(test){await test.close();assert(!fs.existsSync(test.paseoHome));assert(!fs.existsSync(test.workDir));console.log('PASS isolated daemon closed and fixture removed');}else fs.rmSync(root,{recursive:true});}
