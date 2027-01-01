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
import {basename,join,dirname} from "node:path";
import {fileURLToPath,pathToFileURL} from "node:url";
const [dist,image,resources]=process.argv.slice(2);
assert(resources&&process.versions.electron);
assert(process.platform==="darwin" && process.arch==="arm64");
assert(dist && image && process.argv.length===5);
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
let child,exit,success=false,hostUrl;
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
 const host=m[1],key=m[2]; hostUrl=host;const token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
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
 const command="{ printf '%s\\n' '"+request(1,first)+"' '"+request(2,first)+"' '"+request(3,first)+"' '"+request(4,different)+"'; read -r gate && printf '%s\\n' '"+query(1)+"' '"+query(2)+"' '"+query(3)+"' '"+query(4)+"' '"+query(1)+"'; } | /usr/local/sbin/lyra-mounts --shell-proposal-session; printf '\\nCLIENT_%s\\n' \"$?\"\n";
 await put(command);
 const requestDeadline=Date.now()+30000;
 let seen;
 while(Date.now()<requestDeadline){
   await read();seen=await view([200,409]);
   if(seen.status===200&&seen.requests.length===4&&out.includes(id(4)))break;
   await delay(250);
 }
 assert.equal(seen.requests.length,4);
 // Invoke the actual installed Paseo SDK compiler and evaluated plugin
 // server handler. No production daemon, provider or local user account.
 const nm=join(resources,"app.asar/node_modules");
 const load=p=>import(pathToFileURL(join(nm,p)).href);
 const {compileDirectoryPlugin}=await load("@getpaseo/server/dist/server/server/plugins/compiler-build.js");
 const {evaluateBundle}=await load("@getpaseo/server/dist/server/server/plugins/bundle-evaluator.js");
 const bundle=await compileDirectoryPlugin(join(dirname(fileURLToPath(import.meta.url)),"paseo-approvals-plugin"),"0.22.4");
 assert(bundle.clientBundle.length);assert.equal(bundle.manifest.id,"lyra-approvals");
 const setup=evaluateBundle(bundle.serverBundle);
 const port=new URL(hostUrl).port;process.env.LYRA_PASEO_APPROVAL_PORT=port;
 let rpc,contract;
 const cleanup=await setup({handle(c,handler){contract=c;rpc=handler;}});
 delete process.env.LYRA_PASEO_APPROVAL_PORT;assert(rpc&&contract);
 const call=async input=>contract.output.parse(await rpc(contract.input.parse(input)));
 const unauth=await call({op:"list",key:"f".repeat(64)});assert.equal(unauth.error,"expired");
 const raw=(payload,key,extra={})=>fetch(hostUrl+"/api/paseo-approval",{method:"POST",headers:{"X-Lyra-Paseo":key,"Content-Type":"application/json",...extra},body:JSON.stringify(payload)});
 try{
  const ownerPair={project,vm:name,generation};
  const code=(await api("paseo-approval-issue",ownerPair)).code;assert.match(code,/^[a-f0-9]{32}$/);
  assert.equal((await raw({op:"pair"},code,{Origin:hostUrl})).status,403);
  const pair=await call({op:"pair",key:code});assert.equal(pair.scope.project,project);assert.equal(pair.scope.vm,name);
  const key=pair.session;assert.match(key,/^[a-f0-9]{64}$/);
  assert.equal((await call({op:"pair",key:code})).error,"expired");
  assert.equal((await raw({op:"list",project:other},key)).status,400);
  assert.equal((await raw({op:"catalog"},key)).status,400);
  assert.equal((await fetch(hostUrl+"/api/project",{method:"POST",headers:{"X-Lyra-Paseo":key,Origin:hostUrl,"Content-Type":"application/json"},body:'{"name":"","operation":"catalog"}'})).status,403);
  const list=()=>call({op:"list",key});
  const state=await list();assert.equal(state.requests.length,4);assert.equal(state.active,null);assert.equal(state.auto_request,null);
  const prepare=n=>call({op:"prepare",key,request_id:id(n)});
  const grant=(ticket,saved)=>call({op:"grant",key,ticket,saved});
  const run=(ticket,approval,delivery)=>call({op:"run",key,ticket,approval,delivery});
  const a=await prepare(1);assert.equal(a.status,"access_needed");assert.equal(a.directory,bin);
  assert.equal((await grant("f".repeat(32),false)).error,"stale");
  assert.equal((await prepare(2)).error,"stale");
  const x=await grant(a.ticket,false);assert.equal(x.status,"awaiting_owner");assert.equal(x.rememberable,false);
  assert.equal(x.review.program.path,driver);
  assert.equal((await api("toolchain-list",{project})).grants.length,0);
  assert.equal((await run("f".repeat(32),"once","text")).error,"stale");
  const result=await run(x.ticket,"once","text");assert.equal(result.status,"complete");assert.equal(result.vm_delivery,"ready");
  assert(!("stdout" in result));
  assert.equal((await run(x.ticket,"once","text")).error,"stale");
  const b=await prepare(2);assert.equal(b.status,"access_needed");
  const t=await grant(b.ticket,true);assert.equal(t.status,"awaiting_owner");assert(t.rememberable);
  assert.equal((await api("toolchain-list",{project})).grants[0].path,bin);
  const y=await run(t.ticket,"always","text");assert.equal(y.status,"complete");assert.equal(y.vm_delivery,"ready");
  // An actually remembered command can be reused without a new owner click.
  const next=await list();assert.equal(next.auto_request,id(3));
  assert.equal((await call({op:"reuse",key,request_id:id(4)})).error,"stale"); // changed argv
  const auto=await call({op:"reuse",key,request_id:id(3)});assert.equal(auto.status,"complete");assert.equal(auto.vm_delivery,"ready");
  assert.equal((await list()).auto_request,null);
  assert.equal((await call({op:"reuse",key,request_id:id(3)})).error,"stale"); // no replay
  const four=await prepare(4);assert.equal(four.status,"awaiting_owner");
  // Cancel review, then decline exact pending request without command launch.
  assert.equal((await call({op:"cancel",key,ticket:four.ticket})).status,"cancelled");
  assert.equal((await call({op:"decline",key,request_id:id(4)})).status,"declined");
  await api("paseo-approval-revoke",ownerPair);assert.equal((await list()).error,"expired");
  const regs=(await api("toolchain-list",{project})).grants;await api("toolchain-revoke",{project,id:regs[0].id});
  const rules=(await api("host-command-rules-list",{project})).rules;assert.equal(rules.length,1);await api("host-command-rule-revoke",{project,id:rules[0].id});
  console.log("PASS actual packaged Paseo SDK bridge: local pairing once, strict scope, no owner API, once/always Toolchain, separate command once/always, exact reuse, changed argv denied, cancel/decline and revoke.");
 }finally{await cleanup?.();}
 await put("read-status\n");
 const finishBy=Date.now()+15000;
 while(Date.now()<finishBy){await read();if(/(^|\n)CLIENT_0\r?\n/.test(out))break;await delay(200);}
 assert(/(^|\n)CLIENT_0\r?\n/.test(out),"guest status session did not finish");
 const receipts=out.replaceAll("\x1b[?2004l\r","").split(/\r?\n/).filter(l=>l.startsWith('{"execution_supported":')).map(l=>JSON.parse(l));
 assert.equal(receipts.length,9);
 assert.deepEqual(receipts.slice(0,4),[1,2,3,4].map(n=>({execution_supported:false,request_id:id(n),status:"queued-not-executed"})));
 const owner_text="stdout:\nproposal-not-executed\n\n";
 assert.deepEqual(receipts.slice(4),[
  {execution_supported:false,request_id:id(1),status:"owner-result",outcome:"succeeded",owner_text},
  {execution_supported:false,request_id:id(2),status:"owner-result",outcome:"succeeded",owner_text},
  {execution_supported:false,request_id:id(3),status:"owner-result",outcome:"succeeded",owner_text},
  {execution_supported:false,request_id:id(4),status:"owner-result",outcome:"declined"},
  {execution_supported:false,request_id:id(1),status:"unavailable"}
 ]);
 assert.equal((await view()).requests.length,0);
 console.log("PASS real VM: paired local Paseo SDK issued exact actions; guest received one-time approved reports.");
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
