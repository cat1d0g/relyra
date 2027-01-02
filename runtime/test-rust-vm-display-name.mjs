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
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";assert.equal(basename(image),fp);
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"relyra-vm-name-proof-")),h=b+"/home",s=b+"/s",name="lyra-qemu-nameproof";
for(const p of [h,s])fs.mkdirSync(p,{mode:0o700});
let c,done,success=false;
async function open(){
 c=spawn(fs.realpathSync(dist)+"/Lyra.sh",["0"],{env:{HOME:h,LYRA_RUST_STATE:s,TMPDIR:b,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"},stdio:["ignore","pipe","inherit"]});done=once(c,"exit");
 const line=await Promise.race([once(createInterface({input:c.stdout}),"line").then(x=>x[0]),done.then(()=>""),delay(10000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner ready");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 return async(op,extra={},status=200,ownerKey=key)=>{const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":ownerKey},body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(240000)});const o=await r.json();assert.equal(r.status,status,op+" "+r.status+" "+(o.error??""));return o;};
}
async function close(){if(!c)return;if(c.exitCode===null)c.kill("SIGTERM");const [code]=await done;c=null;assert.equal(code,0);assert(!fs.existsSync(s+"/.runtime-cleanup-required"));assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);}
try{
 let api=await open();
 const status=async()=> (await api('qemu-catalog')).vms.find(v=>v.name===name);
 fs.mkdirSync(s+"/cache/images",{mode:0o700,recursive:true});execFileSync("/bin/cp",["-c",fs.realpathSync(image),s+"/cache/images/"+fp]);fs.chmodSync(s+"/cache/images/"+fp,0o600);
 await api("qemu-create",{name,projects:[],network:"offline",ssh:true,memory:4096});
 const before=await status();assert.equal(before.state,"Stopped");assert.equal(before.preferences.display_name,null);
 const folder=join(s,"vms",name);
 function snapshot(dir){return fs.readdirSync(dir).sort().flatMap(leaf=>{const p=join(dir,leaf),st=fs.lstatSync(p);return st.isDirectory()?[[p,st.ino],...snapshot(p)]:[[p,st.ino,st.size,st.mtimeMs]];});}
 const files=snapshot(folder);
 const allocation=(fs.statSync(join(folder,"base.qcow2")).blocks+fs.statSync(join(folder,"overlay.qcow2")).blocks)*512;
 assert(allocation>0);assert.equal(before.disk_allocated_bytes,allocation);
 await api("qemu-disk-usage",{name},403,"0".repeat(64));
 assert.deepEqual(await api("qemu-disk-usage",{name}),{disk_gib:before.disk_gib,disk_allocated_bytes:allocation});
 assert.equal((await api("catalog")).qemu.capabilities.vm_display_name,true);
 await api("qemu-name-save",{name,display_name:"Тестовая VM"},403,"0".repeat(64));
 for(const invalid of ["","   ","x".repeat(81),"bad\nname"]){await api("qemu-name-save",{name,display_name:invalid},400);}
 await api("qemu-name-save",{name,display_name:"Новое имя"});
 const renamed=await status();assert.equal(renamed.name,name);assert.equal(renamed.preferences.display_name,"Новое имя");assert.equal(renamed.state,"Stopped");assert.deepEqual(snapshot(folder),files);
 await close();api=await open();assert.equal((await status()).preferences.display_name,"Новое имя");assert.deepEqual(snapshot(folder),files);
 await api("qemu-remove",{name});assert.deepEqual((await api("qemu-catalog")).vms,[]);
 await api("qemu-create",{name,projects:[],network:"offline",ssh:true,memory:4096});assert.equal((await status()).preferences.display_name,null);
 if((await api("catalog")).qemu.capabilities.vm_disk_usage===true){
   await api("qemu-action",{name,action:"start"});assert.equal((await status()).state,"Running");
   const live=await api("qemu-disk-usage",{name});assert(live.disk_allocated_bytes>0);assert.equal(live.disk_gib,before.disk_gib);
   assert((await status()).disk_allocated_bytes>0);
   console.log("PASS live allocated disk metric from pinned image files");
   const deadline=Date.now()+180000;let ssh;
   while(Date.now()<deadline){ssh=(await api("qemu-ssh-info",{name,verify:true})).local_ssh;if(ssh?.state==="ready")break;await delay(1000);}
   assert.equal(ssh?.state,"ready");await api("qemu-action",{name,action:"stop"});
 }
 await api("qemu-remove",{name});await close();success=true;
 console.log("PASS identity-bound VM display name, owner-only validation, unchanged VM files, restart persistence and no reuse after deletion");
}finally{await close();if(success)fs.rmSync(b,{recursive:true});else console.error("retained private fixture",b);}
