// Disposable offline Mac ARM64 test; fresh owner state/projects and cloned
// pinned base image. No provider, external network or installed VM; one separately confirmed synthetic Host Shell run.
import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import {StringDecoder} from "node:string_decoder";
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
const toolkit=join(home,"toolkit"),bin=join(toolkit,"bin");
fs.mkdirSync(bin,{recursive:true,mode:0o700});
const driver=join(bin,"fixture-driver"),helper=join(bin,"fixture-reader");
execFileSync("/usr/bin/cc",["-x","c","-","-o",driver],{input:`
#include <unistd.h>
int main(int argc,char **argv){if(argc!=2)return 4;execlp("fixture-reader","fixture-reader",argv[1],(char*)0);return 5;}
`});
execFileSync("/usr/bin/cc",["-x","c","-","-o",helper],{input:`
#include <stdio.h>
int main(int argc,char **argv){if(argc!=2)return 4;FILE *f=fopen(argv[1],"r");if(!f)return 5;int c;while((c=fgetc(f))!=EOF)putchar(c);return 0;}
`});
fs.chmodSync(driver,0o700);fs.chmodSync(helper,0o700);
let child,exit,success=false;
console.log("fixture",base);
async function open(enabled){
 child=spawn(join(fs.realpathSync(dist),"Lyra.sh"),["0"],{env:{
   HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,
   PATH:bin+":/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin",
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
 assert.deepEqual((await api("toolchain-list",{project})).grants,[]);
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
 let {terminal}=await api("qemu-console-open",{name}),cursor=0,out="",decoder=new StringDecoder("utf8");
 const read=async()=>{const r=await api("qemu-console-output",{name,terminal,cursor});cursor=r.cursor;out+=decoder.write(Buffer.from(r.output,"base64"));fs.writeFileSync(join(base,"serial.log"),out,{mode:0o600});};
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
 const first={program:"fixture-driver",args:["input0"],inputs:["proof.txt"]};
 const different={program:"fixture-driver",args:["input0","changed"],inputs:["proof.txt"]};
 const id=n=>n.toString(16).padStart(32,"0");
 const request=(n,spec)=>JSON.stringify({version:1,op:"submit",request_id:id(n),spec});
 const query=n=>JSON.stringify({version:1,op:"result",request_id:id(n)});
 const command="{ printf '%s\\n' '"+request(1,first)+"' '"+request(2,first)+"' '"+request(3,different)+"'; read -r gate && printf '%s\\n' '"+query(1)+"' '"+query(2)+"' '"+query(3)+"' '"+query(1)+"'; } | /usr/local/sbin/lyra-mounts --shell-proposal-session; printf '\\nCLIENT_%s\\n' \"$?\"\n";
 await put(command);
 const requestDeadline=Date.now()+30000;
 let seen;
 while(Date.now()<requestDeadline){
   await read();seen=await view([200,409]);
   if(seen.status===200&&seen.requests.length===3&&out.includes(id(3)))break;
   await delay(250);
 }
 assert.equal(seen.requests.length,3);
 const prepare=(n,expected=200,headers={})=>api("host-command-prepare-vm",{project,vm:name,generation,request_id:id(n)},expected,headers);
 const run=(ticket,approval,delivery,expected=200,headers={})=>api("host-command-run-vm",{project,ticket,approval,delivery},expected,headers);
 const rules=()=>api("host-command-rules-list",{project});
 const access=(n,expected=200,headers={})=>api("host-command-access-vm",{project,vm:name,generation,request_id:id(n)},expected,headers);
 const grant=(ticket,saved,expected=200,headers={})=>api("host-command-grant-vm",{project,ticket,saved},expected,headers);
 await prepare(1,403,{"X-Lyra-Owner":"wrong"});
 await prepare(1,409);
 await access(1,403,{"X-Lyra-Owner":"wrong"});
 const a0=await access(1);
 assert.equal(a0.status,"access_needed");assert.equal(a0.program,driver);assert.equal(a0.directory,bin);
 assert.deepEqual(a0.rights,{read:true,write:false,execute:true});assert.equal(a0.directory_tree,true);
 // The suggested executable is never granted automatically. Changing its metadata
 // invalidates the first review before approval, without publishing any grant.
 fs.chmodSync(driver,0o500);
 await grant(a0.ticket,false,409);
 fs.chmodSync(driver,0o700);
 const a1=await access(1);
 await grant(a1.ticket,false,403,{"X-Lyra-Owner":"wrong"});
 const onceGrant=await grant(a1.ticket,false);assert.equal(onceGrant.status,"access_granted");assert.equal(onceGrant.saved,false);
 assert.deepEqual((await api("toolchain-list",{project})).grants,[]);
 await grant(a1.ticket,false,409);
 // A changed executable invalidates an already granted temporary root;
 // explicit re-review can recover rather than silently broaden or deadlock.
 fs.chmodSync(driver,0o500);
 await prepare(1,409);
 const retry=await access(1);assert.equal(retry.status,"access_needed");
 fs.chmodSync(driver,0o700);
 await grant(retry.ticket,false,409);
 const fresh=await access(1);
 const freshGrant=await grant(fresh.ticket,false);
 assert.equal(freshGrant.saved,false);
 await prepare(2,409); // same raw spec, different request: never inherits one-time directory
 await api("host-command-prepare",{project,spec:{program:driver,args:["input0"],inputs:["proof.txt"]}},409);
 const one=await prepare(1);assert.equal(one.review.program.path,driver);assert.equal(one.rememberable,false);
 assert(one.review.sandbox.toolchain_roots.some(g=>g.grant===freshGrant.grant&&!g.saved));
 await run(one.ticket,"always","text",409); // cannot save a repeat rule with one-time roots
 const one2=await prepare(1);assert.equal(one2.rememberable,false);
 const a=await run(one2.ticket,"once","text");
 assert.equal(a.status,"complete");assert.equal(a.vm_delivery,"ready");assert.equal(a.stdout,"proposal-not-executed\n");
 assert.deepEqual((await api("toolchain-list",{project})).grants,[]);
 // Exact independent saved scope for the second request; it appears in Toolchain
 // but has not granted any right to execute the proposed command automatically.
 await prepare(2,409);
 const a2=await access(2);assert.equal(a2.directory,bin);
 const save=await grant(a2.ticket,true);assert.equal(save.saved,true);
 const entries=(await api("toolchain-list",{project})).grants;
 assert.equal(entries.length,1);assert.equal(entries[0].id,save.grant);assert.equal(entries[0].path,bin);assert(entries[0].directory_tree&&entries[0].saved);
 assert.deepEqual((await api("toolchain-list",{project:other})).grants,[]);
 assert.equal((await access(2)).status,"no_missing_toolchain");
 const two=await prepare(2);assert(two.rememberable&&two.rule===null);
 const b=await run(two.ticket,"always","text");assert.equal(b.stdout,a.stdout);assert.equal(b.vm_delivery,"ready");
 const three=await prepare(3);assert.equal(three.rule,null);assert(three.rememberable);
 const c=await run(three.ticket,"once","status");assert.equal(c.status,"failed");assert.equal(c.vm_delivery,"ready");
 const rule=(await rules()).rules[0];await api("host-command-rule-revoke",{project,id:rule.id});
 await api("toolchain-revoke",{project,id:save.grant});assert.deepEqual((await api("toolchain-list",{project})).grants,[]);
 console.log("PASS exact VM access ticket, stale executable denied, temporary root isolated by request, saved tree persists independently, execution separately approved, revoke works.");
 await put("read-status\n");
 const finishBy=Date.now()+15000;
 while(Date.now()<finishBy){await read();if(/(^|\n)CLIENT_0\r?\n/.test(out))break;await delay(200);}
 assert(/(^|\n)CLIENT_0\r?\n/.test(out),"guest status session did not finish");
 const receipts=out.replaceAll("\x1b[?2004l\r","").split(/\r?\n/).filter(l=>l.startsWith('{"execution_supported":')).map(l=>JSON.parse(l));
 assert.equal(receipts.length,7);
 assert.deepEqual(receipts.slice(0,3),[1,2,3].map(n=>({execution_supported:false,request_id:id(n),status:"queued-not-executed"})));
 const owner_text="stdout:\nproposal-not-executed\n\n";
 assert.deepEqual(receipts.slice(3),[
  {execution_supported:false,request_id:id(1),status:"owner-result",outcome:"succeeded",owner_text},
  {execution_supported:false,request_id:id(2),status:"owner-result",outcome:"succeeded",owner_text},
  {execution_supported:false,request_id:id(3),status:"owner-result",outcome:"failed"},
  {execution_supported:false,request_id:id(1),status:"unavailable"}
 ]);
 assert.equal((await view()).requests.length,0);
 console.log("PASS real VM: directory permission on demand, separate once/always command approval and exact result delivery.");
 await api("qemu-shell-proposal-revoke",{name,generation});
 await api("qemu-action",{name,action:"stop"});
 await api("qemu-remove",{name});
 assert.deepEqual((await api("qemu-catalog")).vms,[]);
 await close();success=true;
 console.log("PASS disposable VM stopped, removed and owner cleaned");
}finally{
 await close();
 if(success)fs.rmSync(base,{recursive:true});
 else console.error("Retained private proposal fixture:",base);
}
