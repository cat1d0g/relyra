// Real disposable offline ARM64: one running VM and one stopped VM, same
// owner group policy. No actual user state or external network/provider.
import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join} from "node:path";
const [dist,image]=process.argv.slice(2);
assert(process.platform==="darwin"&&process.arch==="arm64"&&dist&&image);
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert.equal(basename(image),fp);assert(fs.lstatSync(image).isFile());
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-live-common-proof-")),h=b+"/home",s=b+"/s";
const first="lyra-qemu-livecommon1",second="lyra-qemu-livecommon2";
const base=h+"/base",common=h+"/Common Folder";
for(const p of [h,s,base,common])fs.mkdirSync(p,{mode:0o700});
fs.writeFileSync(base+"/proof","base proof\n");fs.writeFileSync(common+"/proof","common proof\n");
const c=spawn(fs.realpathSync(dist)+"/Lyra.sh",["0"],{env:{HOME:h,LYRA_RUST_STATE:s,TMPDIR:b,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin",LYRA_RUST_VM_SHELL_PROPOSALS:"1",LYRA_RUST_HOST_SHELL:"1"},stdio:["ignore","pipe","inherit"]});
const done=once(c,"exit");console.log("fixture",b);let success=false;
try{
 const l=createInterface({input:c.stdout});const line=await Promise.race([once(l,"line").then(x=>x[0]),done.then(()=>""),delay(10000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner ready");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 const api=async(op,extra={},status=200,extraHeaders={})=>{const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key,...extraHeaders},body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(120000)});const o=await r.json();assert.equal(r.status,status,op+" "+r.status+" "+(o.error??""));return o;};
 fs.mkdirSync(s+"/cache/images",{mode:0o700,recursive:true});execFileSync("/bin/cp",["-c",fs.realpathSync(image),s+"/cache/images/"+fp]);fs.chmodSync(s+"/cache/images/"+fp,0o600);
 await api("project-groups-init");const group=(await api("project-group-create",{title:"Base"})).project_groups[0].id;
 const baseKey=(await api("project-folder-add",{id:group,path:base,mode:"read-write"})).project_groups[0].folders[0].key;
 await api("project-group-toggle",{id:group,enabled:true});
 for(const name of [first,second])await api("qemu-create",{name,network:"offline",disk_gib:6});
 const started=await api("qemu-shell-proposal-start",{name:first,project:baseKey});const binding=started.vms.find(v=>v.name===first).shell_proposal;assert(binding&&Number.isSafeInteger(binding.generation));
 let {terminal}=await api("qemu-console-open",{name:first}),cursor=0,out="";
 async function read(){const r=await api("qemu-console-output",{name:first,terminal,cursor});cursor=r.cursor;out+=Buffer.from(r.output,"base64").toString();fs.writeFileSync(b+"/serial.log",out,{mode:0o600});}
 async function prompt(){const end=Date.now()+180000;while(Date.now()<end){await read();if(/ubuntu@[^\r\n]*[\$#]/.test(out))return;await delay(400);}assert.fail("guest login missing");}
 async function guest(cmd,label){await api("qemu-console-input",{name:first,terminal,text:`if ${cmd}; then printf '\\n${label}_%s\\n' OK; else printf '\\n${label}_%s\\n' FAIL; fi\n`});const end=Date.now()+20000;const pass=new RegExp(`(^|\\n)${label}_OK\\r?\\n`),fail=new RegExp(`(^|\\n)${label}_FAIL\\r?\\n`);while(Date.now()<end){await read();if(pass.test(out))return;if(fail.test(out))assert.fail(label+" failed");await delay(250);}assert.fail(label+" missing");}
 await prompt();assert.equal((await api("catalog")).live_common_folders.ready,true);await guest("mountpoint -q /home/ubuntu/projects/base && test \"$(cat /home/ubuntu/projects/base/proof)\" = 'base proof'","BASE");
 await api("qemu-shell-proposal-view",{name:first,generation:binding.generation});
 const beforeTerminal=terminal;
 await api("project-common-add",{path:common,mode:"read-write"},403,{"X-Lyra-Owner":"wrong"});
 const added=await api("project-common-add",{path:common,mode:"read-write"});const keyCommon=added.common_folders[0].key;
 assert.equal(added.project_groups_synced,true);assert.equal(added.live_common_folders.ready,true);assert.equal(added.common_folders[0].live_removable,true);assert.equal((await api("qemu-console-open",{name:first})).terminal,beforeTerminal);
 const verify=async(expected)=>{const v=(await api("qemu-catalog")).vms;assert.equal(v.length,2);for(const row of v)assert.deepEqual(row.mounts.map(x=>x.key),expected);assert.equal(v.find(x=>x.name===second).state,"Stopped");};
 await verify([keyCommon,baseKey]);await api("qemu-shell-proposal-view",{name:first,generation:binding.generation},409);
 await api("project-group-toggle",{id:group,enabled:false},409);await api("project-common-mode",{key:keyCommon,mode:"read-only"},409);
 const p="'/home/ubuntu/common/Common Folder'";
 await guest(`mountpoint -q ${p} && test \"$(cat ${p}/proof)\" = 'common proof' && echo guest > ${p}/write && exec 8<${p}/proof && exec 9</home/ubuntu/projects/base/proof`,"ADDED");
 assert.equal(fs.readFileSync(common+"/write","utf8"),"guest\n");console.log("PASS common add mounted live, written, both VM records updated; old proposal denied");
 const removed=await api("project-common-remove",{key:keyCommon});assert.equal(removed.project_groups_synced,true);assert.deepEqual(removed.common_folders,[]);assert.equal(removed.live_common_folders.ready,true);
 assert.equal((await api("qemu-console-open",{name:first})).terminal,beforeTerminal);await verify([baseKey]);
 await guest(`! mountpoint -q ${p} && ! cat <&8 >/dev/null 2>&1 && test \"$(cat <&9)\" = 'base proof' && test \"$(cat /home/ubuntu/projects/base/proof)\" = 'base proof'`,"REMOVED");
 assert.equal(fs.readFileSync(common+"/proof","utf8"),"common proof\n");assert.equal(fs.readFileSync(common+"/write","utf8"),"guest\n");
 // Same deterministic project key must not revive stale guest descriptors.
 await api("project-common-add",{path:common,mode:"read-write"},409);
 assert.equal((await api("catalog")).project_groups_synced,true);await verify([baseKey]);
 console.log("PASS common remove detached live; preopened revoked fd denied, retained fd valid, regrant refused, same terminal");
 await api("qemu-action",{name:first,action:"stop"});await api("qemu-action",{name:first,action:"start"});
 ({terminal}=await api("qemu-console-open",{name:first}));assert.notEqual(terminal,beforeTerminal);cursor=0;out="";
 await prompt();await guest(`! mountpoint -q ${p} && mountpoint -q /home/ubuntu/projects/base`,"RESTART");
 await api("qemu-action",{name:first,action:"stop"});for(const name of [first,second])await api("qemu-remove",{name});
 assert.deepEqual((await api("qemu-catalog")).vms,[]);console.log("PASS persistent restart and both VM cleanup");success=true;
}finally{
 if(c.exitCode===null)c.kill("SIGTERM");const [code]=await done;assert.equal(code,0);assert(!fs.existsSync(s+"/.runtime-cleanup-required"));assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);
 if(success){fs.rmSync(b,{recursive:true});console.log("PASS clean disposable live-common owner exit");}else console.log("retained private fixture",b);
}
