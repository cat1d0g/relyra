// Disposable offline Mac ARM64 test; fresh owner state/projects and cloned
// pinned base image. No provider, network, installed VM or Host Shell run.
import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join} from "node:path";
const [dist,image]=process.argv.slice(2);
assert(process.platform==="darwin" && process.arch==="arm64");
assert(dist && image && process.argv.length===4);
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert.equal(basename(image),fp);
assert(fs.lstatSync(image).isFile());
const base=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-proposal-proof-"));
const home=join(base,"home"),state=join(base,"state"),name="lyra-qemu-proposaltest";
for(const p of [home,state,join(home,"project"),join(home,"other")])fs.mkdirSync(p,{mode:0o700});
const proof=join(home,"project","proof.txt");
fs.writeFileSync(proof,"proposal-not-executed\n",{mode:0o600});
let child,exit,success=false;
console.log("fixture",base);
async function open(enabled){
 child=spawn(join(fs.realpathSync(dist),"Lyra.sh"),["0"],{env:{
   HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,
   PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin",
   ...(enabled?{LYRA_RUST_VM_SHELL_PROPOSALS:"1"}:{})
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
 const command="printf '%s\\n' '"+request(1)+"' '"+request(2)+"' | /usr/local/sbin/lyra-mounts --shell-proposal-session; printf '\\nCLIENT_%s\\n' \"$?\"\n";
 await put(command);
 const requestDeadline=Date.now()+30000;
 let seen;
 while(Date.now()<requestDeadline){
   await read();
   seen=await view([200,409]);
   if(seen.status===200 && seen.requests.length===2 && /(^|\n)CLIENT_0\r?\n/.test(out))break;
   await delay(250);
 }
 assert.equal(seen.status,200);assert.equal(seen.requests.length,2);
 assert(/(^|\n)CLIENT_0\r?\n/.test(out),"actual guest client did not receive both receipts");
 assert.equal(seen.source,"unverified-vm-workload");assert.equal(seen.source_chat_verified,false);
 assert.equal(seen.execution_supported,false);
 for(const [i,row] of seen.requests.entries()){
   assert.equal(row.request_id,(i+1).toString(16).padStart(32,"0"));
   assert.equal(row.status,"draft-not-executed");
   assert.deepEqual(row.spec,{program:"/bin/cat",args:["input0"],inputs:["proof.txt"]});
 }
 assert.equal(seen.remaining,14);
 assert.equal(fs.readFileSync(proof,"utf8"),"proposal-not-executed\n");
 console.log("real guest CLI: two sequential receipts and exact owner drafts, ubuntu non-root access");
 await api("qemu-shell-proposal-view",{name,generation:generation+1},409);
 await api("qemu-shell-proposal-dismiss",{name,generation,request_id:seen.requests[0].request_id});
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
 console.log("PASS: default off, explicit owner-only mounted-project selection, exact generation/peer, two guest CLI drafts, dismiss/revoke, restart absent device, stop/remove/cleanup; no execution");
}finally{
 await close();
 if(success)fs.rmSync(base,{recursive:true});
 else console.error("Retained private proposal fixture:",base);
}
