// Disposable real owner HTTP update configuration smoke. Never opts in across a
// restart, never contacts GitHub, never executes downloaded code, no real VM.
import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {createHash} from "node:crypto";
import {existsSync,mkdirSync,mkdtempSync,readFileSync,readdirSync,realpathSync,rmSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import {join} from "node:path";
import {createInterface} from "node:readline";
import {setTimeout as delay} from "node:timers/promises";
assert.equal(process.platform,"darwin");
const bundle=realpathSync(join(process.argv[2],"bundle"));
const exe=join(bundle,"native/lyra-runtime");
const pin=createHash("sha256").update(readFileSync(join(bundle,"bundle.json"))).digest("hex");
const base=mkdtempSync(join(realpathSync(tmpdir()),"relyra-release-owner-fixture-"));
const root=join(base,"install"),home=join(base,"home"),state=join(root,"state");
mkdirSync(home,{mode:0o700});
const env={HOME:home,RELYRA_SHOW_OWNER_LINK:"1",TMPDIR:base,PATH:"/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"};
const call=(app,args)=>{const p=spawnSync(app,args,{env,timeout:30000,encoding:"utf8"});assert.equal(p.status,0,p.stderr);return p;};
let child,exit,clean=false;
async function start(){
  child=spawn(join(root,"relyra.command"),["0"],{env,stdio:["ignore","pipe","inherit"]});
  exit=once(child,"exit");const lines=createInterface({input:child.stdout});
  const line=await Promise.race([once(lines,"line").then(x=>x[0]),exit.then(()=>null),delay(30000,null,{ref:false})]);
  const match=/^(?:relyra(?: Runtime)?|Lyra Runtime): (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/i.exec(line);
  assert(match,"no sealed disposable owner ready");
  const [,url,key]=match;
  const token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())?.[1];assert(token);
  return async(operation,extra={},headers={})=>{
    const response=await fetch(url+"/api/project",{method:"POST",headers:{"X-Lyra-Token":token,"X-Lyra-Owner":key,Origin:url,"Content-Type":"application/json",...headers},body:JSON.stringify({name:"",operation,...extra}),signal:AbortSignal.timeout(10000)});
    return {code:response.status,body:await response.json()};
  };
}
async function stop(){
  if(!child)return;
  if(child.exitCode===null&&child.signalCode===null)child.kill("SIGTERM");
  const [code]=await exit;child=null;assert.equal(code,0);
  assert(!existsSync(join(state,".runtime-cleanup-required")));
  assert.deepEqual(readdirSync(join(state,"host-runtime")),[]);
}
try {
  call(exe,["install-layout",bundle,pin,root]);
  let api=await start();
  assert.deepEqual(await api("release-update-status"),{code:200,body:{state:"unenrolled"}});
  assert.equal((await api("release-update-status",{},{"X-Lyra-Owner":"wrong"})).code,403);
  assert.notEqual((await api("release-auto-configure",{enabled:true})).code,200);
  assert(!existsSync(join(root,"updates")));
  await stop();
  const key=join(base,"fixture-key");
  call("/usr/bin/ssh-keygen",["-q","-t","ed25519","-N","","-C","fixture","-f",key]);
  call(join(root,"app/bundle/native/lyra-runtime"),["release-update","enroll",root,"1.0.0",pin,key+".pub"]);
  api=await start(); // automatic is still off; no external request
  const expected=automatic=>({code:200,body:{state:"enrolled",current:"1.0.0",highest:"1.0.0",automatic}});
  assert.deepEqual(await api("release-update-status"),expected(false));
  assert.equal((await api("release-auto-configure",{enabled:true},{"X-Lyra-Owner":"wrong"})).code,403);
  assert.equal((await api("release-auto-configure",{enabled:"true"})).code,400);
  assert.equal((await api("release-auto-configure",{enabled:true,path:"/"})).code,400);
  assert.deepEqual(await api("release-auto-configure",{enabled:true}),expected(true));
  assert.equal(readFileSync(join(root,"updates/auto-enabled"),"utf8"),"relyra-auto-v1\n");
  assert.deepEqual(await api("release-update-status"),expected(true));
  assert.deepEqual(await api("release-auto-configure",{enabled:false}),expected(false));
  assert(!existsSync(join(root,"updates/auto-enabled")));
  for(const operation of ["release-apply","release-rollback","release-enroll"])assert.notEqual((await api(operation)).code,200);
  assert.deepEqual(readdirSync(join(state,"vms")),[]);
  await stop();api=await start();assert.deepEqual(await api("release-update-status"),expected(false));await stop();
  // Simulate an interrupted transaction only after the actual owner stopped.
  const receipt=join(root,"updates/receipt.json"),before=readFileSync(receipt);
  const pending=JSON.parse(before);pending.pending=true;
  writeFileSync(receipt,JSON.stringify(pending),{mode:0o600});
  for(const [app,args] of [[join(root,"relyra.command"),["0"]],[join(root,"app/Lyra.sh"),["0"]],[join(root,"app/Lyra.command"),["0"]],
    [join(root,"app/bundle/native/lyra-runtime"),["launch",join(root,"app/bundle"),pin,state,"0"]]]){
    const r=spawnSync(app,args,{env:{...env,LYRA_RUST_STATE:state,TMPDIR:join(root,"temp")},timeout:5000,encoding:"utf8"});
    assert(!r.error && r.status>0,"direct launch bypassed pending receipt");
    assert(!existsSync(join(state,".runtime-cleanup-required")));
    assert.deepEqual(readdirSync(join(state,"host-runtime")),[]);
  }
  writeFileSync(receipt,before,{mode:0o600});api=await start();assert.deepEqual(await api("release-update-status"),expected(false));await stop();
  clean=true;console.log("OK: actual owner HTTP authorization, unenrolled status, explicit enrollment, live auto opt-in/off, no apply and no network");
} finally {
  if(child)await stop();
  if(clean||!existsSync(join(state,".runtime-cleanup-required")))rmSync(base,{recursive:true});
  else console.error("Cleanup fence retained in the disposable fixture");
}
