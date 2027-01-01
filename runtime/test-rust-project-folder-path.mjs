// Smoke-test only a just-built distribution in a fresh private directory.
import {spawn,spawnSync} from "node:child_process";
import {mkdtempSync,mkdirSync,writeFileSync,readdirSync,realpathSync,rmSync,existsSync} from "node:fs";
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
 const created=await api("project-group-create",{title:"Path test"});const id=created.project_groups[0].id;
 const result=await api("project-folder-add",{id,path:project+"/",mode:"read-write"});
 assert.equal(result.project_groups[0].folders[0].root,project);
 assert.equal(result.project_groups[0].enabled,true);
 const extra=home+"/extra";mkdirSync(extra,{mode:0o700});
 await api("project-group-toggle",{id,enabled:false});
 const extended=await api("project-folder-add",{id,path:extra,mode:"read-only"});
 assert.equal(extended.project_groups[0].enabled,false);
 await api("project-folder-remove",{id,key:extended.project_groups[0].folders.find(f=>f.root===extra).key});
 await api("project-group-toggle",{id,enabled:true});
 const promoted=await api("project-folder-add",{id,path:project,mode:"read-only"});assert.equal(promoted.common_folders[0].root,project);assert.deepEqual(promoted.project_groups[0].folders,[]);assert.equal(promoted.common_folders[0].mode,"read-write");
 const lowered=await api("project-common-mode",{key:promoted.common_folders[0].key,mode:"read-only"});assert.equal(lowered.common_folders[0].mode,"read-only");
 await api("project-folder-add",{id,path:project+"/../package/",mode:"read-only"},409);
 await api("project-folder-add",{id,path:state+"/",mode:"read-only"},409);
 await stop();const next=await start();const reopened=await next("catalog");assert.equal(reopened.common_folders[0].key,promoted.common_folders[0].key);assert.equal(reopened.project_groups[0].id,id);assert(reopened.project_groups_synced);
 await next("project-group-remove",{id});await next("project-common-remove",{key:promoted.common_folders[0].key});assert(existsSync(project));
 await stop();clean=true;console.log("PASS trailing slash accepted, traversal/protected paths rejected, duplicate promoted, groups persisted across owner restart");
} finally {
 if(child)await stop();
 if(clean || !existsSync(state+"/.runtime-cleanup-required"))rmSync(base,{recursive:true});
 else console.error("Cleanup fence retained",base);
}
