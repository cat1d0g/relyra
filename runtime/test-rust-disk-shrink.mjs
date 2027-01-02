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
// Simulate the usual macOS Terminal launcher environment, not umask 077.
process.umask(0o022);
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";assert.equal(basename(image),fp);
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"relyra-shrink-proof-")),h=b+"/home",s=b+"/s",name="lyra-qemu-shrinkproof";
for(const p of [h,s])fs.mkdirSync(p,{mode:0o700});
let c,done,success=false;
async function open(){
 c=spawn(fs.realpathSync(dist)+"/Lyra.sh",["0"],{env:{HOME:h,LYRA_RUST_STATE:s,TMPDIR:b,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"},stdio:["ignore","pipe","inherit"]});done=once(c,"exit");
 const line=await Promise.race([once(createInterface({input:c.stdout}),"line").then(x=>x[0]),done.then(()=>""),delay(10000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner ready");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 return async(op,extra={},status=200)=>{const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key},body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(240000)});const o=await r.json();assert.equal(r.status,status,op+" "+r.status+" "+(o.error??""));return o;};
}
async function close(){if(!c)return;if(c.exitCode===null)c.kill("SIGTERM");const [code]=await done;c=null;assert.equal(code,0);assert(!fs.existsSync(s+"/.runtime-cleanup-required"));assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);}
try{
 let api=await open(); const row=async()=> (await api('qemu-catalog')).vms.find(v=>v.name===name);
 fs.mkdirSync(s+"/cache/images",{mode:0o700,recursive:true});execFileSync("/bin/cp",["-c",fs.realpathSync(image),s+"/cache/images/"+fp]);fs.chmodSync(s+"/cache/images/"+fp,0o600);
 await api("qemu-create",{name,projects:[],network:"offline",ssh:true,memory:4096,disk_gib:8});
 assert.equal((await api("catalog")).qemu.capabilities.vm_disk_shrink,true);
 const freshPath=join(s,"vms",name,"overlay.qcow2"), freshBefore=fs.statSync(freshPath);
 const fresh=await api("qemu-disk-shrink-assess",{name});
 assert.equal(fresh.minimum_gib,4);assert.equal(fresh.current_gib,8);
 assert.equal(fs.statSync(freshPath).ino,freshBefore.ino);assert.equal(fs.statSync(freshPath).size,freshBefore.size);
 console.log("fresh unbooted disk assessment",fresh);

 async function ready(){const end=Date.now()+180000;while(Date.now()<end){const info=(await api("qemu-ssh-info",{name,verify:true})).local_ssh;if(info.state==="ready")return info;await delay(1000);}throw Error("SSH not ready");}
 await api("qemu-action",{name,action:"start"});let info=await ready();
 const sentinel="relyra-shrink-proof-2027";
 execFileSync("/usr/bin/ssh",["-F",info.config_path,info.alias,`printf '%s' '${sentinel}' > ~/shrink-test.txt; sync`],{timeout:10000});
 await api("qemu-disk-shrink-assess",{name},409);
 await api("qemu-action",{name,action:"stop"});
 const assessment=await api("qemu-disk-shrink-assess",{name});console.log("assessment",assessment);
 assert(assessment.minimum_gib>=4&&assessment.minimum_gib<8);assert(assessment.free_at_min_bytes>=512*1024**2);
 const folder=join(s,"vms",name),oldStat=fs.statSync(join(folder,"overlay.qcow2"));
 await api("qemu-disk-shrink",{name,disk_gib:assessment.minimum_gib,confirm:false},400);
 await api("qemu-disk-shrink",{name,disk_gib:assessment.minimum_gib-1,confirm:true},409);
 assert.equal(fs.statSync(join(folder,"overlay.qcow2")).ino,oldStat.ino);assert.equal((await row()).disk_gib,8);
 const receipt=await api("qemu-disk-shrink",{name,disk_gib:assessment.minimum_gib,confirm:true});console.log("receipt",receipt);
 assert.equal(receipt.disk_gib,assessment.minimum_gib);assert(receipt.backup_retained&&receipt.free_bytes>=512*1024**2);assert.equal((await row()).disk_gib,assessment.minimum_gib);
 const retained=fs.readdirSync(folder).filter(n=>n.startsWith("disk-shrink-")).find(n=>fs.existsSync(join(folder,n,"original-image.json")));
 assert(retained);assert.equal(fs.statSync(join(folder,retained,"overlay.qcow2")).ino,oldStat.ino);
 await close();api=await open();assert.equal((await row()).disk_gib,assessment.minimum_gib);
 await api("qemu-action",{name,action:"start"});info=await ready();assert.equal(execFileSync("/usr/bin/ssh",["-F",info.config_path,info.alias,"cat ~/shrink-test.txt"],{encoding:"utf8",timeout:10000}),sentinel);
 await api("qemu-action",{name,action:"stop"});await api("qemu-remove",{name});await close();success=true;console.log("PASS real boot, file preserved after safe shrink, original backup retained, owner shutdown clean");
}finally{await close();if(success)fs.rmSync(b,{recursive:true});else console.error("retained private fixture",b);}
