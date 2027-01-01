import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join} from "node:path";
// --combined uses one extra synthetic read-only project, loopback SSH
// and an ordinary restart while an approved tunnel is still active.
const [dist,image,option]=process.argv.slice(2);
const combined=option==="--combined";
assert(process.platform==="darwin" && process.arch==="arm64","requires Apple Silicon and local QEMU");
assert(dist && image && process.argv.length===(combined?5:4),"pass clean release and pinned Ubuntu image");
const runtime=fs.realpathSync(dist);
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert(basename(image)===fp && fs.lstatSync(image).isFile(),"wrong base image");
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-proxy-proof-")),h=b+"/home",s=b+"/s",name="lyra-qemu-proxyproof";
for(const p of [h,s])fs.mkdirSync(p,{mode:0o700});
const c=spawn(runtime+"/Lyra.sh",["0"],{env:{HOME:h,LYRA_RUST_STATE:s,TMPDIR:b,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"},stdio:["ignore","pipe","inherit"]});
const done=once(c,"exit");console.log("fixture",b);let success=false;
try{
 const l=createInterface({input:c.stdout});
 const line=await Promise.race([once(l,"line").then(x=>x[0]),done.then(()=>""),delay(10000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner ready");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 const api=async(op,extra={},status=200)=>{const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key},body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(120000)});const o=await r.json();assert.equal(r.status,status,op+" "+r.status+" "+(o.error??""));return o;};
 fs.mkdirSync(s+"/cache/images",{mode:0o700,recursive:true});execFileSync("/bin/cp",["-c",fs.realpathSync(image),s+"/cache/images/"+fp]);fs.chmodSync(s+"/cache/images/"+fp,0o600);
 function qemuArgs(){
 const pids=[c.pid];let qemu="";
 while(pids.length){let pid=pids.shift();try{const argv=execFileSync("/bin/ps",["-p",String(pid),"-o","command="],{encoding:"utf8"});if(argv.includes("qemu-system-aarch64")&&argv.includes(s)){qemu=argv;break;}}catch{}
 try{pids.push(...execFileSync("/usr/bin/pgrep",["-P",String(pid)],{encoding:"utf8"}).trim().split(/\s+/).filter(x=>/^\d+$/.test(x)).map(Number));}catch{}}
 return qemu;
 }
 const first='lyra-qemu-groups1',second='lyra-qemu-groups2';
 const cat=()=>api('catalog');
 const model=()=>cat().then(c=>c.project_groups);
 const group=(id)=>model().then(rows=>rows.find(p=>p.id===id));
 const paths=[h+'/main',h+'/extra'];for(const path of paths){fs.mkdirSync(path,{mode:0o700});fs.writeFileSync(path+'/proof.txt','owner-only fixture');}
 await api('project-groups-init');
 let created=await api('project-group-create',{title:'Alpha'});const id=created.project_groups[0].id;
 assert.equal(created.project_groups[0].enabled,false);assert.deepEqual(created.project_groups[0].folders,[]);
 await api('project-group-toggle',{id,enabled:true},409);
 await api('project-folder-add',{id,path:paths[0]+'/',mode:'read-only'});assert.equal((await group(id)).enabled,true);
 await api('project-group-toggle',{id,enabled:false});
 await api('project-folder-add',{id,path:paths[1],mode:'read-write'});assert.equal((await group(id)).enabled,false);
 let p=await group(id);assert.equal(p.folders[0].main,true);assert.equal(p.folders[1].main,false);const [one,two]=p.folders.map(f=>f.key);
 await api('project-group-toggle',{id,enabled:true});
 for(const name of [first,second])await api('qemu-create',{name,network:'offline',disk_gib:6});
 const verify=async(expected)=>{const v=(await api('qemu-catalog')).vms;assert(v.length===2);for(const row of v){assert.deepEqual(row.mounts.map(x=>[x.key,x.mode]),expected);const current=await cat();const commonKeys=new Set(current.common_folders.map(f=>f.key));assert(row.mounts.every(m=>(m.common===true)===commonKeys.has(m.key))); }};
 await verify([[one,'read-only'],[two,'read-write']]);
 await api('qemu-configure-shares',{name:first,projects:[]},409);
 await api('project-folder-mode',{id,key:two,mode:'read-only'});await verify([[one,'read-only'],[two,'read-only']]);
 await api('project-group-toggle',{id,enabled:false});await verify([]);
 await api('project-group-toggle',{id,enabled:true});await verify([[one,'read-only'],[two,'read-only']]);
 await api('project-group-rename',{id,title:'Renamed'});assert.equal((await group(id)).name,'Renamed');
 await api('project-folder-main',{id,key:two});assert.equal((await group(id)).folders[0].key,two);
 await verify([[two,'read-only'],[one,'read-only']]);
 const other=(await api('project-group-create',{title:'Other'})).project_groups.find(p=>p.name==='Other').id;
 const promoted=await api('project-folder-add',{id:other,path:paths[0],mode:'read-only'});
 assert.equal(promoted.common_folders[0].key,one);assert.equal(promoted.common_folders[0].target,'/home/ubuntu/common/main');assert.equal(promoted.project_groups.find(p=>p.id===id).folders.length,1);assert.deepEqual(promoted.project_groups.find(p=>p.id===other).folders,[]);
 await verify([[one,'read-only'],[two,'read-only']]);
 await api('project-group-toggle',{id,enabled:false});await verify([[one,'read-only']]);
 const downloads=h+'/downloads';fs.mkdirSync(downloads);const added=await api('project-common-add',{path:downloads+'/',mode:'read-write'});const commonKey=added.common_folders.find(f=>f.root===downloads).key;
 await verify([[one,'read-only'],[commonKey,'read-write']]);
 await api('project-common-mode',{key:commonKey,mode:'read-only'});await verify([[one,'read-only'],[commonKey,'read-only']]);
 await api('project-common-add',{path:downloads,mode:'read-only'});await verify([[one,'read-only'],[commonKey,'read-only']]);
 await api('qemu-action',{name:first,action:'start'});
 await api('project-group-toggle',{id,enabled:true},409);
 await api('project-group-rename',{id,title:'Renamed live'});assert.equal((await group(id)).name,'Renamed live');
 const {terminal}=await api('qemu-console-open',{name:first});let cursor=0,out='';const deadline=Date.now()+180000;
 while(Date.now()<deadline){const r=await api('qemu-console-output',{name:first,terminal,cursor});cursor=r.cursor;out=(out+Buffer.from(r.output,'base64').toString()).slice(-8192);if(/ubuntu@[^\r\n]*[$#]/.test(out))break;await delay(400);}
 assert(/ubuntu@[^\r\n]*[$#]/.test(out),'guest did not reach login');
 await api('qemu-console-input',{name:first,terminal,text:"mountpoint -q /home/ubuntu/common/main && mountpoint -q /home/ubuntu/common/downloads && ! mountpoint -q /home/ubuntu/projects/main && ! mountpoint -q /home/ubuntu/projects/extra && printf '\\nMOUNTS_%s\\n' OK\n"});
 const mountDeadline=Date.now()+15000;out='';while(Date.now()<mountDeadline){const r=await api('qemu-console-output',{name:first,terminal,cursor});cursor=r.cursor;out=(out+Buffer.from(r.output,'base64').toString()).slice(-8192);if(out.includes('\nMOUNTS_OK'))break;await delay(400);}
 assert(out.includes('\nMOUNTS_OK'),'guest mounts not ready');
 await api('qemu-action',{name:first,action:'stop'});
 await api('project-common-remove',{key:one});await verify([[commonKey,'read-only']]);assert(fs.existsSync(paths[0]+'/proof.txt'));assert(!(await cat()).projects.some(p=>p.key===one));
 await api('project-group-remove',{id});await api('project-group-remove',{id:other});await verify([[commonKey,'read-only']]);assert.deepEqual(await model(),[]);assert(fs.existsSync(paths[1]+'/proof.txt'));
 await api('project-common-remove',{key:commonKey});await verify([]);assert(fs.existsSync(downloads));assert.deepEqual((await cat()).projects,[]);
 for(const name of [first,second])await api('qemu-remove',{name});assert.deepEqual((await api('qemu-catalog')).vms,[]);
 console.log('PASS common folders: 2 VMs, duplicate promotion, independent access, direct add, no duplicate mounts, safe removal');
 success=true;
}catch(e){console.error(e);throw e;}finally{if(c.exitCode===null)c.kill("SIGTERM");const [code]=await done;assert.equal(code,0);assert(!fs.existsSync(s+"/.runtime-cleanup-required"));assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);if(success){fs.rmSync(b,{recursive:true});console.log("PASS project groups fixture removed and owner clean");}else console.log("retained private fixture",b);}
