import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join} from "node:path";

// Opt-in, macOS ARM64 only. No package install, network egress or live state.
// node test-rust-offline-vm.mjs /path/to/clean/release /path/to/pinned-base.img
const [dist,image]=process.argv.slice(2);
assert(process.platform==="darwin" && process.arch==="arm64","requires Apple Silicon and local QEMU");
assert(dist && image && process.argv.length===4,"pass clean release and pinned Ubuntu image");
const runtime=fs.realpathSync(dist);
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert(basename(image)===fp && fs.lstatSync(image).isFile(),"wrong base image");
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-offline-proof-")), h=b+"/home",s=b+"/s", name="lyra-qemu-realtest";
for(const p of [h,s,h+"/ro",h+"/rw"])fs.mkdirSync(p,{mode:0o700});
for(const p of ["ro","rw"])fs.writeFileSync(h+"/"+p+"/proof","source-"+p+"\n");
const git=(...args)=>execFileSync("/usr/bin/git",["-C",h+"/rw",...args],{env:{HOME:h,PATH:"/usr/bin:/bin",GIT_CONFIG_NOSYSTEM:"1"},stdio:"ignore"});
git("init","-q");git("add","proof");git("-c","user.name=Local","-c","user.email=test@invalid","commit","-qm","fixture");
let passed=false, c, done, previousKey, previousToken;
console.log("fixture",b);
async function openOwner(){
 c=spawn(runtime+"/Lyra.sh",["0"],{env:{HOME:h,LYRA_RUST_STATE:s,TMPDIR:b,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"},stdio:["ignore","pipe","inherit"]});
 done=once(c,"exit");
 const l=createInterface({input:c.stdout});
 const line=await Promise.race([once(l,"line").then(x=>x[0]),done.then(()=>""),delay(10000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner ready");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 assert.notEqual(key,previousKey,"owner key must change");assert.notEqual(token,previousToken,"browser token must change");
 previousKey=key;previousToken=token;
 return async(op,extra={},status=200)=>{const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key},body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(120000)});const o=await r.json();assert.equal(r.status,status,op+" "+r.status+" "+(o.error??""));return o;};
}
async function closeOwner(){
 if(!c)return;
 if(c.exitCode===null)c.kill("SIGTERM");const [code]=await done;c=null;assert.equal(code,0);
 assert(!fs.existsSync(s+"/.runtime-cleanup-required"));assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);
}
try{
 let api=await openOwner();
 fs.mkdirSync(s+"/cache/images",{mode:0o700,recursive:true});execFileSync("/bin/cp",["-c",fs.realpathSync(image),s+"/cache/images/"+fp]);fs.chmodSync(s+"/cache/images/"+fp,0o600);
 const projects=[];for(const p of ["ro","rw"]){const {key}=await api("add",{path:h+"/"+p});await api("share-project",{project:key,shared:true});projects.push({key,mode:p==="ro"?"read-only":"read-write"});}
 await api("qemu-create",{name,projects,network:"offline",ssh:true});console.log("create ok");
 assert.deepEqual((await api("qemu-catalog")).vms.find(v=>v.name===name).local_ssh,{state:"stopped"});
 await api("worktree-create",{name,project:projects[0].key},409);
 const tree=await api("worktree-create",{name,project:projects[1].key});assert.equal(tree.state,"registered");const folder=tree.checkout.split("/").pop();assert(/^lyra-wt-[a-f0-9]{32}-rw$/.test(folder));console.log("worktree registered");
 await api("qemu-action",{name,action:"start"});console.log("start ok");
 let {terminal}=await api("qemu-console-open",{name});let cursor=0,out="",serialLog;
 const read=async()=>{const r=await api("qemu-console-output",{name,terminal,cursor});cursor=r.cursor;out+=Buffer.from(r.output,"base64").toString();fs.writeFileSync(serialLog,out,{mode:0o600});};
 const put=text=>api("qemu-console-input",{name,terminal,text});
 async function check(reboot){
   cursor=0;out="";serialLog=b+(reboot?"/second-boot.log":"/first-boot.log");const deadline=Date.now()+180000;
   const cmd="P=/home/ubuntu/projects; W=$P/"+folder+"; "+
    "if mountpoint -q $P/ro && mountpoint -q $P/rw && mountpoint -q $W && test \"$(cat $P/ro/proof)\" = source-ro && test \"$(cat $W/proof)\" = source-rw && test ! -e $P/rw/.git && test ! -e $W/.git && ! (echo NO >$P/ro/must-not-write) 2>/dev/null && echo guest-rw >$P/rw/guest && echo guest-wt >$W/isolated; then printf '\\nGUEST_%s\\n' OK; else printf '\\nGUEST_%s\\n' FAIL; fi";
   let next=0;
   while(Date.now()<deadline){
    await read();
    if(/(^|\n)GUEST_OK\r?\n/.test(out))break;
    if(Date.now()>next && /ubuntu@[^\r\n]*[\$#]/.test(out)){await put(cmd+"\n");next=Date.now()+3000;}
    await delay(500);
   }
   assert(/(^|\n)GUEST_OK\r?\n/.test(out),"guest proof timed out, see "+serialLog);
   assert.equal(fs.readFileSync(h+"/rw/guest","utf8"),"guest-rw\n");assert.equal(fs.readFileSync(s+"/worktrees/"+folder+"/isolated","utf8"),"guest-wt\n");assert(!fs.existsSync(h+"/rw/isolated"));assert(!fs.existsSync(h+"/ro/must-not-write"));console.log(reboot?"second boot verified":"first boot verified");
 }
 await check(false);const previous=terminal;await api("qemu-action",{name,action:"restart"});({terminal}=await api("qemu-console-open",{name}));assert.notEqual(terminal,previous);await api("qemu-console-output",{name,terminal:previous,cursor:0},409);await check(true);
 await api("qemu-action",{name,action:"stop"});console.log("stop ok");
 await api("qemu-remove",{name},409);
 await closeOwner();api=await openOwner();
 const {worktrees}=await api("worktree-list",{name});assert.equal(worktrees.length,1);assert.equal(worktrees[0].token,tree.token);
 await api("worktree-detach",{name,token:worktrees[0].token});
 assert.deepEqual((await api("worktree-list",{name})).worktrees,[]);
 assert.equal(fs.readFileSync(s+"/worktrees/"+folder+"/isolated","utf8"),"guest-wt\n");
 await api("qemu-remove",{name});assert.deepEqual((await api("qemu-catalog")).vms,[]);passed=true;console.log("detach and remove ok");
}finally{await closeOwner();
 if(passed){fs.rmSync(b,{recursive:true});console.log("OK: offline VM, 2 boots, RO/RW FUSE and worktree, stale console, cleanup");}else{console.error("Retained private fixture:",b);}}
