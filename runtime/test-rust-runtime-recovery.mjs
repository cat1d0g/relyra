// Only a disposable private owner. No real VM, project or installed state.
import {spawn,spawnSync} from "node:child_process";
import {mkdtempSync,mkdirSync,writeFileSync,readdirSync,readFileSync,realpathSync,rmSync,existsSync,statSync} from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import {setTimeout as delay} from "node:timers/promises";
import assert from "node:assert/strict";
import {tmpdir} from "node:os";
const launcher=realpathSync(process.argv[2]+"/Lyra.sh");
const base=mkdtempSync(realpathSync(tmpdir())+"/lyra-rust-recovery-");
const home=base+"/home",state=base+"/state",project=home+"/sample",fence=state+"/.runtime-cleanup-required";
for(const path of [home,state,project])mkdirSync(path,{mode:0o700});
const env={HOME:home,LYRA_RUST_STATE:state,PATH:"/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",TMPDIR:base};
let child,exit,closed,clean=false,url;
const timeout=ms=>delay(ms,null,{ref:false});
async function start(){
 child=spawn(launcher,["0"],{env,stdio:["ignore","pipe","pipe"]});
 exit=once(child,"exit");closed=once(child,"close");child.stderr.resume();
 const lines=createInterface({input:child.stdout});
 const line=await Promise.race([once(lines,"line").then(x=>x[0]),exit.then(()=>null),timeout(20000)]);
 const match=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);
 assert(match,"no fixture owner ready");
 const [,origin,key]=match;url=origin;
 const page=await (await fetch(origin)).text();
 const token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(page)?.[1];assert(token);
 return async(operation,extra={})=>{
  const r=await fetch(origin+"/api/project",{method:"POST",headers:{"X-Lyra-Token":token,"X-Lyra-Owner":key,Origin:origin,"Content-Type":"application/json"},body:JSON.stringify({name:"",operation,...extra}),signal:AbortSignal.timeout(10000)});
  assert.equal(r.status,200,operation);return r.json();
 };
}
async function stop(){
 if(child.exitCode===null && child.signalCode===null)child.kill("SIGTERM");
 const [code]=await exit;assert.equal(code,0);await closed;child=null;
 assert(!existsSync(fence));assert.deepEqual(readdirSync(state+"/host-runtime"),[]);
}
function reject(){
 const result=spawnSync(launcher,["0"],{env,timeout:12000,encoding:"utf8"});
 assert(!result.error&&result.status!==0,"unsafe fixture readmission");
 assert.match(result.stderr,/recovery needs confirmation in a terminal/);
}
function simulatePriorBoot(){
 // This is a private synthetic state after all old test processes drained.
 // Do not change any actual boot ID, machine setting, or normal Owner state.
 const old=readFileSync(fence,"utf8");const fields=old.trimEnd().split(":");assert.equal(fields[0],"lyra-runtime-fence-v1");
 fields[1]=fields[1][0]==="1"?"21111111-1111-1111-1111-111111111111":"11111111-1111-1111-1111-111111111111";
 writeFileSync(fence,fields.join(":")+"\n",{mode:0o600});
}
try {
 const api=await start();const {key}=await api("add",{path:project});assert(key);
 const oldRuns=readdirSync(state+"/host-runtime");assert.equal(oldRuns.length,1);
 // Exact fixture supervisor dies; lease EOF instructs the real owner to drain.
 child.kill("SIGKILL");const [code,signal]=await exit;assert.equal(signal,"SIGKILL");
 assert(await Promise.race([closed,timeout(20000)]),"old owner did not close its output");child=null;
 await assert.rejects(fetch(url,{signal:AbortSignal.timeout(2000)}));
 assert(existsSync(fence));assert.deepEqual(readdirSync(state+"/host-runtime"),oldRuns);
 reject();assert.deepEqual(readdirSync(state+"/host-runtime"),oldRuns);
 simulatePriorBoot();
 const next=await start();assert((await next("catalog")).projects.some(p=>p.key===key));
 assert(!existsSync(state+"/host-runtime/"+oldRuns[0]));await stop();
 // Legacy empty marker cannot be cleared based on lock availability alone.
 writeFileSync(fence,"",{mode:0o600});reject();assert(statSync(fence).size>0);reject();
 simulatePriorBoot();const later=await start();assert((await later("catalog")).projects.some(p=>p.key===key));await stop();clean=true;
 console.log("OK: packaged Runtime crash, same-boot denial, prior-boot recovery, legacy fence and preserved project");
} finally {
 if(child && child.signalCode===null && child.exitCode===null)await stop();
 if(clean||!existsSync(fence))rmSync(base,{recursive:true});else console.error("Temporary recovery fixture retained for diagnosis",base);
}
