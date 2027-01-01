// Smoke-test only a just-built distribution in a fresh private directory.
import {spawn,spawnSync,execFileSync} from "node:child_process";
import {mkdtempSync,mkdirSync,writeFileSync,readdirSync,realpathSync,rmSync,existsSync,chmodSync,readFileSync,statSync} from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import {setTimeout as delay} from "node:timers/promises";
import assert from "node:assert/strict";
import {tmpdir} from "node:os";
const launcher=realpathSync(process.argv[2]+"/Lyra.sh");
const base=mkdtempSync(realpathSync(tmpdir())+"/lyra-rust-smoke-");
const home=base+"/home",state=base+"/state",project=home+"/sample",source=home+"/package";
for(const path of [home,state,project,source])mkdirSync(path,{mode:0o700});
writeFileSync(source+"/SKILL.md","---\nname: package\ndescription: Synthetic data\n---\n# Offline\n");
const env={HOME:home,LYRA_RUST_STATE:state,PATH:"/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",TMPDIR:base};
const rejected=dir=>{
 const other=spawnSync(launcher,["0"],{env:{...env,LYRA_RUST_STATE:dir},timeout:12000});
 assert(!other.error && other.status>0,"unexpected launcher admission");
};
let child,exit,clean=false;
async function start(){
 child=spawn(launcher,["0"],{env,stdio:["ignore","pipe","inherit"]});
 exit=once(child,"exit");
 const lines=createInterface({input:child.stdout});
 const line=await Promise.race([once(lines,"line").then(x=>x[0]),exit.then(()=>null),delay(20000,null,{ref:false})]);
 const match=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);
 assert(match,"no owner ready");
 const [,url,key]=match;
 const page=await (await fetch(url)).text();
 const token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(page)?.[1];
 assert(token);
 return async(operation,extra={},status=200,headers={},path="/api/project")=>{
  const r=await fetch(url+path,{method:"POST",headers:{"X-Lyra-Token":token,"X-Lyra-Owner":key,Origin:url,"Content-Type":"application/json",...headers},body:JSON.stringify({name:"",operation,...extra}),signal:AbortSignal.timeout(10000)});
  const body=await r.json();assert.equal(r.status,status,operation+" "+r.status+" "+(body.error??""));return body;
 };
}
async function stop(){
 if(child.exitCode===null)child.kill("SIGTERM");
 const [code]=await exit;child=null;assert.equal(code,0);
 assert(!existsSync(state+"/.runtime-cleanup-required"));
 assert.deepEqual(readdirSync(state+"/host-runtime"),[]);
}

try {
 const api=await start();
 const name='lyra-qemu-preferencesreopen',filename='ubuntu-24.04-minimal-cloudimg-arm64-20261211.img';
 mkdirSync(state+'/cache/images',{recursive:true,mode:0o700});
 execFileSync('/bin/cp',['-c',realpathSync(process.argv[3]),state+'/cache/images/'+filename]);chmodSync(state+'/cache/images/'+filename,0o600);
 const projectKey=(await api("add",{path:project})).key;
 const commonKey=(await api("add",{path:source})).key;
 await api("share-project",{project:projectKey,shared:true});
 await api("share-project",{project:commonKey,shared:true});
 await api('qemu-create',{name,projects:[{key:projectKey,mode:"read-only"},{key:commonKey,mode:"read-only",common:true}],network:'offline',disk_gib:6});
 const paths={mode:"hide",scope:"all",ip:true,mac:true,host:true,paths:true,literals:[],templates:{},rules:[]};
 const pathsBefore=project+"/src/a.rs:7\n"+source+"/SKILL.md\n"+home+"/unshared";
 const pathsAfter=await api("qemu-filter-preview",{name,filter:paths,text:pathsBefore});
 assert.deepEqual(pathsAfter,{before:pathsBefore,after:"/home/ubuntu/projects/sample/src/a.rs:7\n/home/ubuntu/common/package/SKILL.md\n***/unshared"});

 await api("qemu-filter-discover",{name},403,{"X-Lyra-Owner":"wrong"});
 await api("qemu-filter-discover",{name,extra:true},400);
 const detected=await api("qemu-filter-discover",{name});
 assert(Array.isArray(detected.values));assert(detected.values.includes(home));assert(detected.values.includes("home"));
 assert(detected.values.length<=32);assert.equal(new Set(detected.values).size,detected.values.length);
 assert(!existsSync(state+"/vm-preferences.json"));
 const discoveryFilter={mode:"hide",scope:"listed",ip:true,mac:true,host:true,paths:true,literals:[],templates:{},rules:[{source:home,alias:"",synthetic:""}]};
 const discoveryResult=await api("qemu-filter-preview",{name,filter:discoveryFilter,text:home+"/unshared"});
 assert.equal(discoveryResult.after,"***/unshared");
 const filter={mode:"aliases",scope:"all",ip:true,mac:true,host:true,paths:true,literals:[],templates:{IP:"Адрес"},rules:[{source:"synthetic-private",alias:"MY_DATA",synthetic:""}]};
 const sample="synthetic-private 203.0.113.42 203.0.113.42";
 const before=await api("qemu-filter-preview",{name,filter,text:sample});
 assert.deepEqual(before,{before:sample,after:"[MY_DATA] [Адрес_1] [Адрес_1]"});
 const row=(await api("qemu-catalog")).vms.find(v=>v.name===name);
 assert.equal(row.preferences.filter_configured,false);assert.equal(row.preferences.filter.mode,"hide");assert.equal(row.preferences.filter.rules.length,0);
 assert(!existsSync(state+"/vm-preferences.json"));
 const invalid={...filter,rules:[{source:"synthetic-private",alias:"203.0.113.42",synthetic:""}]};
 await api("qemu-filter-preview",{name,filter:invalid,text:sample},409);
 const selected={...filter,scope:"listed",mode:"synthetic",rules:[{source:"10.1.2.3",alias:"MY_IP",synthetic:"192.0.2.42"}]};
 const pointed=await api("qemu-filter-preview",{name,filter:selected,text:"10.1.2.3 10.1.2.30 10.2.3.4"});
 assert.deepEqual(pointed,{before:"10.1.2.3 10.1.2.30 10.2.3.4",after:"192.0.2.42 10.1.2.30 10.2.3.4"});
 await api("qemu-filter-preview",{name,filter:{...selected,rules:[{source:"10.1.2.3",alias:"",synthetic:"8.8.8.8"}]},text:"10.1.2.3"},409);
 await api("qemu-filter-save",{name,filter});
 const saved=(await api("qemu-catalog")).vms.find(v=>v.name===name);assert.equal(saved.preferences.filter_configured,true);assert.deepEqual(saved.preferences.filter,filter);
 await stop();const reopened=await start();
 const preview=await reopened("qemu-filter-preview",{name,filter,text:sample});assert.deepEqual(preview,before);
 const reopenedRow=(await reopened("qemu-catalog")).vms.find(v=>v.name===name);assert.equal(reopenedRow.preferences.filter_configured,true);assert.deepEqual(reopenedRow.preferences.filter,filter);
 const secretPath=state+"/vm-preferences.json";assert.equal(statSync(secretPath).mode&0o777,0o600);
 await reopened('qemu-remove',{name});assert.deepEqual((await reopened('qemu-catalog')).vms,[]);assert.deepEqual(JSON.parse(readFileSync(secretPath)).entries,{});
 await stop();clean=true;console.log('PASS owner-only preview uses exact filter; preview does not save rules; custom labels persist on restart and malformed misleading address labels denied');
} finally {
 if(child)await stop();
 if(clean || !existsSync(state+"/.runtime-cleanup-required"))rmSync(base,{recursive:true});
 else console.error("Cleanup fence retained",base);
}
