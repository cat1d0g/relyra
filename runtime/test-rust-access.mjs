// Disposable real launcher and sandboxed synthetic version probe.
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
import {writeFileSync,symlinkSync,renameSync,copyFileSync,chmodSync} from "node:fs";
import {createHash} from "node:crypto";
import {execFileSync} from "node:child_process";
try{
 const other=join(home,"other"),file=join(home,"sample"),tools=join(home,"tools");
 for(const d of [other,tools,tools+"/bin",tools+"/lib"])mkdirSync(d,{mode:0o700});
 writeFileSync(file,"public",{mode:0o600});symlinkSync(file,file+"-link");
 let api=await start(true);
 const p=(await api("add",{path:project})).key,q=(await api("add",{path:other})).key;
 const request=(path,saved=false,read=true,write=false,execute=false,ok=true)=>api("toolchain-request",{project:p,path,saved,rights:{read,write,execute}},ok);
 async function grant(...args){
   const {request:{id}}=await request(...args);
   await api("toolchain-approve",{project:q,id},false);
   await api("toolchain-approve",{project:p,id});
   await api("toolchain-approve",{project:p,id},false);return id;
 }
 const digest=(id,ok=true)=>api("toolchain-digest",{project:p,id},ok);
 const revoke=id=>api("toolchain-revoke",{project:p,id});
 for(const path of [project,state,mcp,home,file+"-link",tools+"/../sample"])await request(path,false,true,false,false,false);
 await api("toolchain-list",{project:p},false,{"X-Lyra-Owner":"wrong"});
 const once=await grant(file);
 await api("toolchain-digest",{project:q,id:once},false);
 assert.equal((await digest(once)).sha256,createHash("sha256").update("public").digest("hex"));
 await digest(once,false);
 const writeOnly=await grant(file,false,false,true);assert.equal((await digest(writeOnly)).status,"needs_permission");
 assert.equal((await api("toolchain-write-check",{project:p,id:writeOnly})).modified,false);
 await api("toolchain-write-check",{project:p,id:writeOnly},false);
 const blocked=join(home,"denied");writeFileSync(blocked,"denied",{mode:0o000});
 const denied=await digest(await grant(blocked));
 assert.equal(denied.status,"os_denied");assert.equal(denied.retry,false);assert.equal(denied.path,blocked);
 const saved=await grant(file,true);
 await api("remove",{project:p},false);
 await stop();api=await start(true);
 assert.deepEqual((await api("toolchain-list",{project:p})).grants.map(g=>g.id),[saved]);
 await digest(saved);
 renameSync(file,file+"-old");writeFileSync(file,"replacement",{mode:0o600});
 await digest(saved,false);await revoke(saved);await digest(saved,false);
 if(process.platform==="darwin"){
   const c=join(base,"version.c");
   writeFileSync(c,'#include <stdio.h>\n#include <string.h>\nint main(int n,char **v){if(n!=2||strcmp(v[1],"--version"))return 1; puts("rustc 1.99.0");return 0;}');
   execFileSync("/usr/bin/cc",[c,"-o",tools+"/bin/rustc"]);
   copyFileSync(tools+"/bin/rustc",tools+"/bin/cargo");
   execFileSync("/usr/bin/cc",["-dynamiclib",c,"-o",tools+"/lib/libLLVM.dylib"]);
   copyFileSync(tools+"/lib/libLLVM.dylib",tools+"/lib/librustc_driver-0123456789abcdef.dylib");
   for(const f of ["cargo","rustc"])chmodSync(tools+"/bin/"+f,0o700);
   const plan=(id,ok=true)=>api("host-shell-plan",{project:p,id,profile:"probe"},ok);
   const approve=(draft,ok=true)=>api("build-plan-approve",{project:p,profile:"probe",draft},ok);
   const ro=await grant(tools);await plan(ro,false);await revoke(ro);
   const id=await grant(tools,true,true,false,true);
   await api("host-shell-plan",{project:p,id,profile:"probe",argv:["sh"]},false);
   const draft=(await plan(id)).draft;await revoke(id);await approve(draft,false);
   const single=await grant(tools,false,true,false,true);
   const fresh=(await plan(single)).draft;
   assert.equal((await approve(fresh)).probe_version,"1.99.0");
   await approve(fresh,false);await plan(single,false);
 }
 await stop();passed=true;console.log("OK grants, scope, paths, replacement, expiry on reopen, revoke, separate plan approval and sandboxed macOS probe");
}finally{if(child)await stop();if(passed||!existsSync(join(state,'.runtime-cleanup-required')))rmSync(base,{recursive:true});}
