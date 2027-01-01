// Actual Linux Paseo daemon via checksum-pinned official ARM64 image layers and a same-version synthetic agent.
// Only a disposable offline VM; no real providers, external guest network or host command execution.
import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join,dirname} from "node:path";
import {fileURLToPath} from "node:url";
import {createHash} from "node:crypto";
const [dist,image,paseoLayer,nodeLayer,fakeClient,outcome="declined"]=process.argv.slice(2);
assert(["declined","succeeded"].includes(outcome));
const assets=[[paseoLayer,"paseo-arm64.tar.gz","2f92cb82e8c97724f654f9ae065b3e92ad7ed9a1902abc552809a424a22f267e"],[nodeLayer,"node-layer-arm64.tar.gz","042c2244eb12952989fd54fc98cf6e825a5c90ca290a0b2bc18288496fd8e684"],[fakeClient,"official-fake-agent-client.js","59914e717163870baa9651a388f70637cf72850e0ad5213249ccd808da360e59"]];
for(const [file,,hash] of assets)assert.equal(createHash("sha256").update(fs.readFileSync(file)).digest("hex"),hash);
assert(process.platform==="darwin" && process.arch==="arm64");
assert(dist && image && [7,8].includes(process.argv.length));
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert.equal(basename(image),fp);
assert(fs.lstatSync(image).isFile());
const base=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-proposal-proof-"));
const home=join(base,"home"),state=join(base,"state"),name="lyra-qemu-proposaltest";
for(const p of [home,state,join(home,"project"),join(home,"other")])fs.mkdirSync(p,{mode:0o700});
const proof=join(home,"project","proof.txt");
fs.writeFileSync(proof,"proposal-not-executed\n",{mode:0o600});
const fixture=join(home,"project","adapter-proof");
fs.mkdirSync(fixture,{mode:0o700});
const plugin=join(dirname(fileURLToPath(import.meta.url)),"paseo-host-shell-request-plugin");
for(const f of ["index.server.ts","index.client.tsx","paseo-plugin.json","server","shared","isolated-linux-daemon-guest.mjs"]){
 fs.cpSync(join(plugin,f),join(fixture,f),{recursive:true});
}
fs.copyFileSync(join(dirname(fileURLToPath(import.meta.url)),"guest/paseo/stage-pack.sh"),join(fixture,"stage-pack.sh"));
for(const [file,name] of assets){fs.copyFileSync(file,join(home,"project",name));fs.chmodSync(join(home,"project",name),0o600);}
let child,exit,success=false;
console.log("fixture",base);
async function open(enabled){
 child=spawn(join(fs.realpathSync(dist),"Lyra.sh"),["0"],{env:{
   HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,
   PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin",
   ...(enabled?{LYRA_RUST_VM_SHELL_PROPOSALS:"1",LYRA_RUST_HOST_SHELL:"1"}:{})
 },stdio:["ignore","pipe","inherit"]});
 exit=once(child,"exit");
 const line=await Promise.race([once(createInterface({input:child.stdout}),"line").then(x=>x[0]),exit.then(()=>""),delay(20000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 return async(op,extra={},expected=200,headers={})=>{
   const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key,...headers},
     body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(120000)});
   const o=await r.json();assert([expected].flat().includes(r.status),op+" "+r.status+" "+(o.error??""));return {status:r.status,...o};
 };
}
async function close(){
 if(!child)return;
 if(child.exitCode===null)child.kill("SIGTERM");
 const [code]=await exit;child=null;assert.equal(code,0);
 assert(!fs.existsSync(join(state,".runtime-cleanup-required")));
 assert.deepEqual(fs.readdirSync(join(state,"host-runtime")),[]);
}
try {
 let api=await open(false);
 assert.equal((await api("catalog")).qemu.capabilities.vm_shell_proposals,false);
 await api("qemu-shell-proposal-start",{name,project:"a".repeat(16)},409);
 await close();
 api=await open(true);
 assert.equal((await api("catalog")).qemu.capabilities.vm_shell_proposals,true);
 fs.mkdirSync(join(state,"cache/images"),{mode:0o700,recursive:true});
 execFileSync("/bin/cp",["-c",fs.realpathSync(image),join(state,"cache/images",fp)]);
 fs.chmodSync(join(state,"cache/images",fp),0o600);
 const project=(await api("add",{path:join(home,"project")})).key;
 const other=(await api("add",{path:join(home,"other")})).key;
 await api("share-project",{project,shared:true});
 await api("share-project",{project:other,shared:true});
 await api("qemu-create",{name,projects:[{key:project,mode:"read-only"}],network:"offline"});
 await api("qemu-shell-proposal-start",{name,project},403,{"X-Lyra-Owner":"wrong"});
 await api("qemu-shell-proposal-start",{name,project:other},409);
 assert.equal((await api("qemu-catalog")).vms.find(v=>v.name===name).state,"Stopped");
 const catalog=await api("qemu-shell-proposal-start",{name,project});
 const binding=catalog.vms.find(v=>v.name===name).shell_proposal;
 assert.equal(binding.source,"unverified-vm-workload");assert.equal(binding.project,project);assert.equal(binding.execution_supported,false);
 const {generation}=binding;assert(Number.isSafeInteger(generation));
 console.log("opt-in exact VM generation bound",generation);
 let {terminal}=await api("qemu-console-open",{name}),cursor=0,out="";
 const read=async()=>{const r=await api("qemu-console-output",{name,terminal,cursor});cursor=r.cursor;out+=Buffer.from(r.output,"base64").toString();fs.writeFileSync(join(base,"serial.log"),out,{mode:0o600});};
 const put=text=>api("qemu-console-input",{name,terminal,text});
 const view=(expected=200)=>api("qemu-shell-proposal-view",{name,generation},expected);
 let ready=false;
 const deadline=Date.now()+180000;
 while(Date.now()<deadline){
   await read();
   if(/ubuntu@[^\r\n]*[\$#]/.test(out) && (await view([200,409])).status===200){ready=true;break;}
   await delay(500);
 }
 assert(ready,"mount witness/guest shell not ready");
 const request=n=>JSON.stringify({version:1,op:"submit",request_id:n.toString(16).padStart(32,"0"),
   spec:{program:"/bin/cat",args:["input0"],inputs:["proof.txt"]}});
 // The ordinary ubuntu user must have read/write access to the exact
 // proposal-only device. No sudo/chmod or host command execution.
 await put("P=/dev/virtio-ports/org.lyra.shell-proposal; if test -r \"$P\" && test -w \"$P\"; then printf '\\nPORT_%s\\n' OK; else ls -lL \"$P\"; printf '\\nPORT_%s\\n' FAIL; fi\n");
 const portDeadline=Date.now()+15000;
 while(Date.now()<portDeadline){await read();if(/(^|\n)PORT_(OK|FAIL)\r?\n/.test(out))break;await delay(250);}
 assert(/(^|\n)PORT_OK\r?\n/.test(out),"ordinary guest proposal port inaccessible");
 const path="/home/ubuntu/projects/project";
 const temp="/tmp/lyra-linux-paseo-proof";
 const packageRoot=temp+"/package";
 const commands=[
  "mkdir -p "+temp+"/home "+temp+"/tmp",
  "cd "+temp,
  ...assets.map(([,name,hash])=>"printf '%s  %s\\n' '"+hash+"' '"+path+"/"+name+"' | sha256sum -c -"),
  "if sh "+path+"/adapter-proof/stage-pack.sh "+path+"/adapter-proof "+temp+"/invalid; then exit 1; else test ! -e "+temp+"/invalid; fi",
  "sh "+path+"/adapter-proof/stage-pack.sh "+path+" "+packageRoot,
  "if sh "+path+"/adapter-proof/stage-pack.sh "+path+" "+packageRoot+"; then exit 1; else test -x "+packageRoot+"/usr/local/bin/node; fi",
  "mkdir -p "+packageRoot+"/opt/paseo/packages/server/dist/server/server/test-utils",
  "cp "+path+"/official-fake-agent-client.js "+packageRoot+"/opt/paseo/packages/server/dist/server/server/test-utils/fake-agent-client.js",
  "cp -R "+path+"/adapter-proof plugin",
  packageRoot+"/usr/local/bin/node --version",
  "env HOME="+temp+"/home TMPDIR="+temp+"/tmp PATH="+packageRoot+"/usr/local/bin:/usr/bin:/bin LYRA_RUST_HOST_SHELL_REQUESTS=1 LYRA_RUST_VM_SHELL_PROPOSALS=1 timeout --foreground 100s "+packageRoot+"/usr/local/bin/node "+temp+"/plugin/isolated-linux-daemon-guest.mjs "+packageRoot+"/opt/paseo/node_modules "+temp+"/plugin "+path+" "+outcome
 ];
 fs.writeFileSync(join(fixture,"stage-proof.sh"),commands.join(" && ")+"\n",{mode:0o600});
 const command="sh "+path+"/adapter-proof/stage-proof.sh; printf '\\nCLIENT_%s\\n' \"$?\"";
 await put(command+"\n");
 const requestDeadline=Date.now()+180000;
 let seen,ids;
 while(Date.now()<requestDeadline){
   await read();
   seen=await view([200,409]);
   ids=/(?:^|\n)ADAPTER_IDS ([0-9a-f]{32}) ([0-9a-f]{32})\r?\n/.exec(out);
   if(/(^|\n)CLIENT_[1-9][0-9]*\r?\n/.test(out))throw Error("guest daemon smoke failed; see private serial.log");
   if(seen.status===200 && seen.requests.length===2 && ids)break;
   await delay(500);
 }
 assert.equal(seen.status,200);assert.equal(seen.requests.length,2);
 assert(ids,"actual Linux Paseo daemon did not receive both receipts");
 assert.equal(seen.source,"unverified-vm-workload");assert.equal(seen.source_chat_verified,false);assert.equal(seen.execution_supported,false);
 for(const [i,id] of [ids[1],ids[2]].entries()){
   const row=seen.requests.find(r=>r.request_id===id);assert(row,"exact adapter request missing");assert.equal(row.status,"draft-not-executed");
   assert.deepEqual(row.spec,{program:i?"cat":"/bin/cat",args:i?["-n","input0"]:["input0"],inputs:["proof.txt"]});
 }
 const suggestion=await api("toolchain-resolve",{project,program:"cat"});
 assert.equal(suggestion.status,"suggested");assert.equal(suggestion.program,"cat");assert.equal(suggestion.path,"/bin/cat");
 console.log("PASS owner resolves bare guest selector via real PATH without execution");
 assert.equal(seen.remaining,14);
 assert.equal(fs.readFileSync(proof,"utf8"),"proposal-not-executed\n");
 console.log("real Linux Paseo daemon + SDK: exact two VM receipts, duplicate blocked, no host execution");
 await api("qemu-shell-proposal-view",{name,generation:generation+1},409);
 if(outcome==="succeeded"){
   // Only this disposable synthetic owner approves and runs the exact first request.
   // A request ID is not a ticket; a second project or wrong owner cannot run it.
   const entry=seen.requests.find(r=>r.request_id===ids[1]);assert(entry);
   await api("host-command-run",{project,ticket:entry.request_id},409);
   await api("host-command-prepare",{project,spec:entry.spec},403,{"X-Lyra-Owner":"wrong"});
   const review=await api("host-command-prepare",{project,spec:entry.spec});
   assert.match(review.ticket,/^[a-f0-9]{32}$/);assert.notEqual(review.ticket,entry.request_id);
   assert.equal(review.review.inputs[0].sha256,createHash("sha256").update(fs.readFileSync(proof)).digest("hex"));
   await api("host-command-run",{project:other,ticket:review.ticket},409);
   await api("host-command-run",{project,ticket:review.ticket},403,{"X-Lyra-Owner":"wrong"});
   const executed=await api("host-command-run",{project,ticket:review.ticket});
   assert.equal(executed.status,"complete");assert.equal(executed.stdout,"proposal-not-executed\n");
   assert.equal(executed.stderr,"");assert(executed.receipt);
   await api("host-command-run",{project,ticket:review.ticket},409);
   console.log("PASS exact real Linux agent request, separate synthetic owner prepare/run, actual host output, wrong project/owner and replay denied");
 }
 assert.equal((await api("qemu-shell-proposal-result",{name,generation,project,request_id:ids[1],outcome,owner_text:'Ответ "да" \\ OK',confirm_owner_text:'Ответ "да" \\ OK'})).status,"owner-result-ready");
 await put("check-status\n");
 const finishBy=Date.now()+15000;
 while(Date.now()<finishBy){await read();if(/(^|\n)CLIENT_0\r?\n/.test(out))break;await delay(200);}
 assert(/(^|\n)CLIENT_0\r?\n/.test(out)&&out.includes("ADAPTER_RESULT_OK")&&out.includes("LINUX_DAEMON_CLEAN"),"one-time owner report missing");
 console.log("PASS real Linux daemon + SDK exact agent source, waiting, distinct-agent refusal, one explicit owner report and clean daemon");
 assert.equal((await view()).requests.length,1);
 await api("qemu-shell-proposal-revoke",{name,generation});
 await view(409);
 assert.equal((await api("qemu-catalog")).vms.find(v=>v.name===name).shell_proposal,null);
 // Ordinary restart is default-off and cannot inherit an old scope or port.
 await api("qemu-action",{name,action:"restart"});
 ({terminal}=await api("qemu-console-open",{name}));cursor=0;out="";
 let restarted=false;
 const restartDeadline=Date.now()+180000;
 while(Date.now()<restartDeadline){
   await read();if(/ubuntu@[^\r\n]*[\$#]/.test(out)){restarted=true;break;}await delay(500);
 }
 assert(restarted);
 await put("if test ! -e /dev/virtio-ports/org.lyra.shell-proposal; then printf '\\nDEFAULT_%s\\n' OK; else printf '\\nDEFAULT_%s\\n' FAIL; fi\n");
 const defaultDeadline=Date.now()+15000;
 while(Date.now()<defaultDeadline){await read();if(/(^|\n)DEFAULT_(OK|FAIL)\r?\n/.test(out))break;await delay(250);}
 assert(/(^|\n)DEFAULT_OK\r?\n/.test(out));
 await view(409);
 assert.equal((await api("qemu-catalog")).vms.find(v=>v.name===name).shell_proposal,null);
 await api("qemu-action",{name,action:"stop"});
 await api("qemu-remove",{name});
 assert.deepEqual((await api("qemu-catalog")).vms,[]);
 await close();success=true;
 console.log("PASS: default off, explicit owner-only mounted-project selection, exact generation/peer, two real Linux Paseo requests, owner status/revoke, restart absent device, stop/remove/cleanup; mode "+outcome+"");
}finally{
 await close();
 if(success)fs.rmSync(base,{recursive:true});
 else console.error("Retained private proposal fixture:",base);
}
