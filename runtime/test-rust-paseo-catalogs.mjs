// Real packaged daemon and SDK RPC transport. Tests only synthetic catalogs.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {pathToFileURL} from 'node:url';
import {setTimeout as delay} from 'node:timers/promises';
const [, ,root,app]=process.argv;
assert(root&&app&&process.versions.electron);
assert.equal(process.env.HOME,path.join(root,'home'));
assert.equal(process.env.PASEO_HOME,path.join(root,'paseo'));
const nm=path.join(app,'Resources/app.asar/node_modules');
const load=p=>import(pathToFileURL(path.join(nm,p)).href),server='@getpaseo/server/dist/server/server/';
const {createPaseoDaemon}=await load(server+'bootstrap.js');
const {BuiltinPluginLoader}=await load(server+'plugins/builtin/index.js');
const {default:pino}=await load('pino/pino.js');
const {DaemonClient}=await load('@getpaseo/client/dist/daemon-client.js');
const {createTestAgentClients}=await load(server+'test-utils/fake-agent-client.js');
const skill='lyra-rust-skills',mcp='lyra-rust-mcp-catalog';
const plugins=Object.fromEntries([[skill,'skills-plugin'],[mcp,'mcp-plugin']].map(([id,dir])=>[id,{source:'directory',path:path.join(root,dir),enabled:true,required:true}]));
const config={listen:'127.0.0.1:0',paseoHome:process.env.PASEO_HOME,daemonVersion:'0.22.4',corsAllowedOrigins:[],hostnames:[],mcpEnabled:false,mcpDebug:false,agentClients:createTestAgentClients({supportsMcpServers:false}),agentStoragePath:path.join(process.env.PASEO_HOME,'agents'),relayEnabled:false,relayEndpoint:'relay.paseo.sh:443',appBaseUrl:'https://app.paseo.sh',voiceLlmProvider:null,voiceLlmProviderExplicit:false,voiceLlmModel:null,pluginsEnabled:true,plugins};
let daemon,client;
try {
 for(let i=0;i<200;i++){
  if(fs.existsSync(path.join(root,'skills','skills.sock'))&&fs.existsSync(path.join(root,'mcp','mcp.sock')))break;
  if(i===199)throw Error('Owner endpoints not ready');
  await delay(50);
 }
 daemon=await createPaseoDaemon(config,pino({level:'warn'}),{builtinPlugins:new BuiltinPluginLoader(undefined,[]),lazyTerminalWorker:true,startOwnerListener:async()=>null});
 await daemon.start();
 const listen=daemon.getListenTarget();assert.equal(listen.type,'tcp');
 client=new DaemonClient({url:'ws://127.0.0.1:'+listen.port+'/ws',clientType:'cli',clientId:'fixture-catalogs'});
 await client.connect();
 const catalog=await client.getPluginCatalog();for(const id of [skill,mcp])assert(JSON.stringify(catalog).includes(id),`Missing ${id}`);
 const s=input=>client.invokePluginRpc(skill,'lyra-rust.skills-owner',input);
 const m=input=>client.invokePluginRpc(mcp,'lyra-rust.mcp-catalog-owner',input);
 const sc=await s({op:'skills-catalog'});assert(sc.skills?.some(x=>x.id==='dispatch'),JSON.stringify(sc));
 const mc=await m({op:'catalog'});assert.equal(mc.revision,1);assert.equal(mc.invocation_supported,false);
 assert.equal(mc.servers.length,1);const entry=mc.servers[0];assert.equal(entry.id,'fixture');assert.equal(entry.invocation_supported,false);assert.equal(entry.tools[0].permission,'unverified');
 const op=(op,extra={},rev=1)=>m({op,server:'fixture',expected_revision:rev,...extra});
 assert.deepEqual(await op('endpoint-status'),{revision:1,server:'fixture',endpoint_status:'not-configured',invocation_supported:false});
 const revoked=await op('revoke-tool',{tool:'echo'});assert.equal(revoked.revision,2);assert.equal(revoked.servers[0].tools[0].permission,'revoked');
 assert.deepEqual(await op('set-enabled',{enabled:false}),{error:'stale'});
 const disabled=await op('set-enabled',{enabled:false},2);assert.equal(disabled.revision,3);assert.equal(disabled.servers[0].enabled_intent,false);
 const enabled=await op('set-enabled',{enabled:true},3);assert.equal(enabled.revision,4);assert.equal(enabled.servers[0].enabled_intent,true);assert.equal(enabled.servers[0].tools[0].permission,'revoked');
 assert.deepEqual(await op('remove',{},4),{revision:5,invocation_supported:false,servers:[]});
 const row={id:'fixture',name:'Fixture',description:'Synthetic skill',body:'# Test'};
 assert.deepEqual(await s({op:'save-skill',skill:row}),{accepted:true});
 assert.deepEqual(await s({op:'set-skill-enabled',id:'fixture',enabled:true}),{accepted:true});
 assert((await s({op:'skills-catalog'})).skills.some(x=>x.id===row.id&&x.enabled));
 assert.deepEqual(await s({op:'remove-skill',id:'fixture'}),{accepted:true});
 assert(!(await s({op:'skills-catalog'})).skills.some(x=>x.id===row.id));
 const reject=async f=>{try {const r=await f();assert(r.error||r.kind==='error','invalid RPC accepted');}catch(e){if(e.code==='ERR_ASSERTION')throw e;}};
 await reject(()=>s({op:'pick-import-skill',kind:'zip',path:'/unallowed'}));
 await reject(()=>m({op:'invoke',server:'fixture',tool:'run'}));
 await reject(()=>m({op:'pick-register',expected_revision:5,path:'/unallowed'}));
 await reject(()=>m({op:'allow',server:'fixture',tool:'run'}));
 console.log('PASS actual packaged Paseo SDK registered Skills and MCP catalogs; Skills CRUD, MCP declaration/diagnostics/revoke/disable/enable/remove and stale revision rejection and rejection of invocation/path/allow RPC');
} finally {await client?.close();await daemon?.stop({keepTerminals:false});await daemon?.agentManager.flush();}
