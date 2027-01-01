import assert from 'node:assert/strict';
import fs from 'node:fs';
import path from 'node:path';
import {fileURLToPath,pathToFileURL} from 'node:url';
const resources=process.argv[2];assert(resources&&process.versions.electron);
const nm=path.join(resources,'app.asar/node_modules');
const pkg=n=>JSON.parse(fs.readFileSync(path.join(nm,'@getpaseo',n,'package.json'),'utf8'));
const version=pkg('server').version;assert.equal(version,'0.22.4');assert.equal(pkg('plugin').version,version);
const load=p=>import(pathToFileURL(path.join(nm,p)).href);
const compiler=await load('@getpaseo/server/dist/server/server/plugins/compiler-build.js');
const {evaluateBundle}=await load('@getpaseo/server/dist/server/server/plugins/bundle-evaluator.js');
const dir=path.dirname(fileURLToPath(import.meta.url));
const {serverBundle,clientBundle,manifest}=await compiler.compileDirectoryPlugin(dir,version);
assert.equal(manifest.id,'lyra-rust-host-shell-request');assert(serverBundle.length&&clientBundle.length);
const setup=evaluateBundle(serverBundle);
let hook,statusHandler,removed=0;
const server={handle(contract,fn){assert.equal(contract.name,'host-shell.submission-status');statusHandler=fn;},addHook:(name,fn)=>{assert.equal(name,'agent.open.before');assert(!hook);hook=fn;return()=>removed++;}};
const key='LYRA_RUST_HOST_SHELL_REQUESTS';
delete process.env[key];await setup(server);assert.equal(hook,undefined);
process.env[key]='1';
try{
 const cleanup=await setup(server);assert(hook&&statusHandler);
 const events=[];const finish=await statusHandler({agentId:"x",workspaceId:"y"},{signal:new AbortController().signal,push:async e=>events.push(e)});assert.deepEqual(events,[]);await finish();
 const request={agentId:'fixture-agent',workspaceId:'fixture-workspace',cwd:'/home/ubuntu/projects/fixture',purpose:'interactive',
  background:false,capabilities:{tools:true,disabledTools:[]},tools:[]};
 for(const r of [{...request,purpose:'history'},{...request,background:true},{...request,workspaceId:null},
  {...request,capabilities:{tools:false}},{...request,capabilities:{tools:true,disabledTools:['host_shell_request']}}])
    assert.equal(await hook({request:r}),undefined);
 const result=await hook({request});assert.equal(result.tools.length,1);
 const tool=result.tools[0];assert.equal(tool.name,'host_shell_request');
 const spec={program:'/bin/cat',args:['input0'],inputs:['src/fixture.txt']};
 const ctx={agent:{id:request.agentId,workspaceId:request.workspaceId,cwd:request.cwd},
  signal:new AbortController().signal,get paseo(){throw Error('SDK must not be used by a data-only tool');},get notifications(){throw Error('notification forbidden');}};
 const reply=await tool.execute(tool.input.parse(spec),ctx);
 assert.equal(reply.structuredContent.status,'draft-not-executed');assert.deepEqual(reply.structuredContent.spec,spec);
 const seq={steps:[spec,{program:'uniq',args:['input0'],inputs:['step:1']}]};
 const sequence=await tool.execute(tool.input.parse(seq),ctx);
 assert.deepEqual(sequence.structuredContent.spec,seq);
 assert.equal((await tool.execute(tool.input.parse({...spec,steps:seq.steps}),ctx)).isError,true);
 assert.equal((await tool.execute(tool.input.parse({steps:[seq.steps[1],spec]}),ctx)).isError,true);
 assert.deepEqual(reply.structuredContent.source,{agent:request.agentId,workspace:request.workspaceId,cwd:request.cwd});
 assert.match(reply.text,/Nothing was executed or authorized/);
 assert.equal((await tool.execute(spec,{agent:{...ctx.agent,id:'wrong'},signal:ctx.signal})).isError,true);
 assert.equal((await tool.execute({...spec,inputs:['../wrong']},ctx)).isError,true);
 assert.equal((await tool.execute({...spec,program:'grant:wrong'},ctx)).isError,true);
 const aborted=new AbortController();aborted.abort();
 assert.equal((await tool.execute(spec,{agent:ctx.agent,signal:aborted.signal})).isError,true);
 assert.throws(()=>tool.input.parse({...spec,owner:'not-allowed'}));
 await cleanup();assert.equal(removed,1);
 // Explicit guest mode on Mac must fail closed instead of copying a manual draft.
 hook=undefined;
 process.env.LYRA_RUST_VM_SHELL_PROPOSALS="1";
 let guestCleanup;
 try{
  guestCleanup=await setup(server);
  const guestTool=(await hook({request})).tools[0];
  const rejected=await guestTool.execute(spec,ctx);
  assert.equal(rejected.isError,true);
  assert.match(rejected.text,/Guest proposal mode is not available/);
  assert.equal(rejected.structuredContent,undefined);
 }finally{
  await guestCleanup?.();delete process.env.LYRA_RUST_VM_SHELL_PROPOSALS;
 }
  console.log('PASS: packaged Paseo '+version+' compiler, native hook and defineAgentTool; strict data-only proposal, capability/identity checks and cleanup; no daemon, provider, process or owner call.');
}finally{delete process.env[key];}
