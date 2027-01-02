// Explicit isolated ordinary VM and pinned SSH. No accounts, harnesses,
// synthetic agent binaries, external guest networking or production disks.
import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join} from "node:path";
const [dist,image,artifacts]=process.argv.slice(2);
assert(process.platform==="darwin" && process.arch==="arm64");
assert(dist && image && artifacts && process.argv.length===5);
const runtime=fs.realpathSync(dist);
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert(basename(image)===fp && fs.lstatSync(image).isFile());
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"relyra-first-boot-proof-"));
const h=join(b,"home"),s=join(b,"state"),name="lyra-qemu-firstboot";
for(const p of [h,s])fs.mkdirSync(p,{mode:0o700});
let child,done,success=false;
const cache=join(s,"cache"),hostBin=join(runtime,"bundle/native/lyra-runtime");
console.log("fixture",b);
async function open(){
 child=spawn(join(runtime,"Lyra.sh"),["0"],{env:{HOME:h,LYRA_RUST_STATE:s,TMPDIR:b,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"},stdio:["ignore","pipe","inherit"]});
 done=once(child,"exit");const l=createInterface({input:child.stdout});
 const line=await Promise.race([once(l,"line").then(x=>x[0]),done.then(()=>""),delay(15000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner ready");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 return async(op,extra={},expected=200,headers={})=>{
   const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key,...headers},body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(180000)});
   const o=await r.json();assert.equal(r.status,expected,op+" "+r.status+" "+(o.error??""));return o;
 };
}
async function close(){
 if(!child)return;
 if(child.exitCode===null)child.kill("SIGTERM");
 const [code]=await done;child=null;assert.equal(code,0);
 assert(!fs.existsSync(join(s,".runtime-cleanup-required")));
 assert.deepEqual(fs.readdirSync(join(s,"host-runtime")),[]);
}
const prep=(src=artifacts)=>execFileSync(hostBin,["guest-paseo-prepare",fs.realpathSync(src),cache],{encoding:"utf8",stdio:["ignore","pipe","pipe"]});
try{
 await open();
 fs.mkdirSync(join(cache,"images"),{mode:0o700,recursive:true});
 // Active supervisor and owner lock rejects concurrent cache imports.
 assert.throws(()=>prep());
 await close();
 const empty=join(b,"empty");fs.mkdirSync(empty,{mode:0o700});
 assert.throws(()=>prep(empty));
 assert.equal(JSON.parse(prep()).state,"verified-cache");
 const pack=join(cache,"paseo-0.22.4-arm64");
 const leaves=["paseo-arm64.tar.gz","node-layer-arm64.tar.gz"];
 const stamps=leaves.map(f=>fs.statSync(join(pack,f)));
 assert(stamps.every(st=>(st.mode&0o777)===0o400&&st.nlink===1));
 assert.equal(JSON.parse(prep()).state,"verified-cache");
 assert.deepEqual(leaves.map(f=>fs.statSync(join(pack,f)).ino),stamps.map(st=>st.ino));
 console.log("PASS immutable local cache, missing input and active Runtime refused");
 execFileSync("/bin/cp",["-c",fs.realpathSync(image),join(cache,"images",fp)]);
 fs.chmodSync(join(cache,"images",fp),0o600);
 let api=await open();
 await api("qemu-create",{name,projects:[],network:"offline",ssh:false,paseo_first_boot:true},409);
 assert.equal((await api("catalog")).qemu.capabilities.paseo_first_boot_auto,true);
 const skipped="lyra-qemu-autoskip";
 await api("qemu-create",{name:skipped,projects:[],network:"offline",ssh:false,paseo_first_boot:"auto"});
 assert.equal((await api("qemu-catalog")).vms.find(v=>v.name===skipped).preferences.paseo_first_boot,null);
 await api("qemu-remove",{name:skipped});
 console.log("PASS automatic preparation skips ineligible VM without blocking creation");
 await api("qemu-create",{name,projects:[],network:"offline",ssh:true,paseo_first_boot:"auto"});
 assert.deepEqual((await api("qemu-catalog")).vms.find(v=>v.name===name).preferences.paseo_first_boot,{state:"pending"});
 await close();api=await open();
 assert.deepEqual((await api("qemu-catalog")).vms.find(v=>v.name===name).preferences.paseo_first_boot,{state:"pending"});
 console.log("PASS pending opt-in preserved across Runtime reopen before first launch");
 await api("qemu-paseo-stage",{name,terminal:"stale"},409);
 await api("qemu-action",{name,action:"start"});
 const {terminal}=await api("qemu-console-open",{name});
 let info;
 const till=Date.now()+180000;
 while(Date.now()<till){info=(await api("qemu-ssh-info",{name,verify:true})).local_ssh;if(info.state==="ready")break;await delay(1000);}
 assert.equal(info?.state,"ready");
 await api("qemu-paseo-stage",{name,terminal},403,{"X-Lyra-Owner":"wrong"});
 await api("qemu-paseo-stage",{name,terminal:"wrong"},409);
 await api("qemu-paseo-stage",{name,terminal,command:"unexpected"},400);
 let first;
 const waitStage=Date.now()+180000;
 while(Date.now()<waitStage){
    first=(await api("qemu-catalog")).vms.find(v=>v.name===name).preferences.paseo_first_boot;
    if(first.state!=="pending") break;
    await delay(500);
 }
 assert.deepEqual(first,{state:"staged"});
 await api("qemu-paseo-stage",{name,terminal},409);
 // Independent read-only confirmation via the exact temporary owner SSH
 // config. No generic SSH command is added to the product API.
 assert.equal(info.config_path,join(s,"vms",name,"ssh","client.conf"));
 assert.equal(info.alias,name);
 const cmd='P="$HOME/.local/share/relyra/paseo-0.22.4"; test -x "$P/usr/local/bin/node" && test -f "$P/opt/paseo/packages/server/package.json" && test ! -f "$P/opt/paseo/packages/server/dist/server/server/test-utils/fake-agent-client.js" && "$P/usr/local/bin/node" -p \'require(process.argv[1]).version\' "$P/opt/paseo/packages/server/package.json"';
 assert.equal(execFileSync("/usr/bin/ssh",["-F",info.config_path,info.alias,cmd],{encoding:"utf8",timeout:10000}),"0.22.4\n");
 console.log("PASS first boot staged exact official package; manual replay denied");
 await api("qemu-action",{name,action:"restart"});
 const second=await api("qemu-console-open",{name});assert.notEqual(second.terminal,terminal);
 const readyAgain=Date.now()+180000;
 while(Date.now()<readyAgain){info=(await api("qemu-ssh-info",{name,verify:true})).local_ssh;if(info.state==="ready")break;await delay(1000);}
 assert.equal(info.state,"ready");
 assert.deepEqual((await api("qemu-catalog")).vms.find(v=>v.name===name).preferences.paseo_first_boot,{state:"staged"});
 assert.equal(execFileSync("/usr/bin/ssh",["-F",info.config_path,info.alias,cmd],{encoding:"utf8",timeout:10000}),"0.22.4\n");
 console.log("PASS restart preserves staged intent and package without automatic retry");
 await api("qemu-action",{name,action:"stop"});
 await api("qemu-remove",{name});
 assert.deepEqual((await api("qemu-catalog")).vms,[]);
 await close();success=true;
 console.log("PASS isolated stage, stop/remove, clean shutdown");
}finally{
 await close();
 if(success)fs.rmSync(b,{recursive:true});
 else console.error("retained private fixture",b);
}
