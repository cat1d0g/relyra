// Real owner routes for preview-only plans. No picker, executable or VM.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {mkdtempSync,mkdirSync,realpathSync,existsSync,readdirSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
const launcher=join(realpathSync(process.argv[2]),'Lyra.sh');
const base=mkdtempSync(join(realpathSync('/tmp'),'lyra-owner-plans-'));
const home=join(base,'home'),state=join(base,'state'),mcp=join(base,'mcp'),project=join(home,'project');
for(const p of [home,state,mcp,project])mkdirSync(p,{mode:0o700});
let child,exit,passed=false;
async function start(enabled){
 child=spawn(launcher,['0'],{env:{HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,PATH:'/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin',...(enabled?{LYRA_RUST_BUILD_PLAN:'1',LYRA_RUST_MCP_TRUST_DIR:mcp}:{})},stdio:['ignore','pipe','inherit']});
 exit=once(child,'exit');const line=await Promise.race([once(createInterface({input:child.stdout}),'line').then(v=>v[0]),exit.then(()=>''),delay(20000,'',{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line);assert(m);
 const [,url,key]=m,token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())?.[1];assert(token);
 return async(operation,extra={},ok=true,headers={})=>{const response=await fetch(url+'/api/project',{method:'POST',headers:{Origin:url,'X-Lyra-Token':token,'X-Lyra-Owner':key,'Content-Type':'application/json',...headers},body:JSON.stringify({name:'',operation,...extra}),signal:AbortSignal.timeout(10000)});const body=await response.json();assert.equal(response.ok,ok,operation+' '+response.status+' '+(body.error??''));return body;};
}
async function stop(){if(child.exitCode===null)child.kill('SIGTERM');const [code]=await exit;child=null;assert.equal(code,0);assert(!existsSync(join(state,'.runtime-cleanup-required')));assert.deepEqual(readdirSync(mcp),[]);}
try{
 let api=await start(false);let caps=(await api('catalog')).qemu.capabilities;assert.equal(caps.build_plan,false);assert.equal(caps.host_build,false);assert.equal(caps.toolchain_probe,false);assert.equal(caps.rust_file_check,false);assert.equal(caps.mcp_owner_plan,false);
 await api('mcp-plan-catalog',{},false);await api('build-plan-status',{},false);await stop();
 api=await start(true);caps=(await api('catalog')).qemu.capabilities;assert.equal(caps.build_plan,process.platform==='darwin');assert.equal(caps.host_build,false);assert.equal(caps.toolchain_probe,process.platform==='darwin');assert.equal(caps.rust_file_check,process.platform==='darwin');assert.equal(caps.mcp_owner_plan,true);
 assert.deepEqual(await api('mcp-plan-catalog'),{revision:0,invocation_supported:false,servers:[]});await api('mcp-plan-catalog',{},false,{'X-Lyra-Owner':'wrong'});
 await api('mcp-confirm-plan',{ticket:'0'.repeat(32)},false);await api('mcp-run-plan',{ticket:'0'.repeat(32)},false);await api('mcp-plan-call',{expected_revision:0,server:'none',tool:'run',arguments_json:'{}'},false);
 if(process.platform==='darwin'){
 const status=await api('build-plan-status');assert.equal(status.status,'idle');assert.equal(status.execution_supported,false);assert.equal(status.executed,false);
 await api('build-plan',{project:'0'.repeat(16),profile:'build'},false);await api('build-plan',{project:'0'.repeat(16),profile:'test',argv:['sh']},false);
 const {key}=await api('add',{path:project});await api('build-plan-approve',{project:key,profile:'build',draft:'0'.repeat(32)},false);await api('build-plan-approve',{project:key,profile:'probe',draft:'0'.repeat(32)},false);await api('build-plan-approve',{project:key,profile:'check',draft:'0'.repeat(32)},false);await api('build-plan',{project:key,profile:'check',input:'/outside'},false);await api('build-plan',{project:key,profile:'check',check:{entry:'src/lib.rs',kind:'lib',files:['src/lib.rs','../outside.rs']}},false);await api('build-plan',{project:key,profile:'build',check:{entry:'src/lib.rs',kind:'bin',files:['src/lib.rs']}},false);
 }
 await stop();passed=true;console.log('OK: owner preview routes disabled by default, explicit opt-in, exact admission and forged confirmation denied; no execution');
}finally{if(child)await stop();if(passed||!existsSync(join(state,'.runtime-cleanup-required')))rmSync(base,{recursive:true});}
