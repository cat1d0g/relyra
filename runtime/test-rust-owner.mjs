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
 if(!match && child.exitCode!==null){
  const code=child.exitCode;child=null;
  assert.fail("owner exited before ready, code "+code);
 }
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
async function smoke(){
 rejected(project+"/.."); // noncanonical
 rejected(source);assert.deepEqual(readdirSync(source),["SKILL.md"]);
 const api=await start();
 rejected(state);
 await api("catalog",{},403,{"X-Lyra-Owner":"wrong"});
 await api("catalog",{},403,{Origin:"null"});
 await api("catalog",{},403,{},"/api/project?x");
 await api("catalog",{},403,{},"/api/paseo-command");
 const empty=await api("catalog");
 assert.deepEqual(empty.projects,[]);
 if(process.argv[3]==="--catalog-only"){
  await stop();clean=true;
  console.log("OK: private owner, authorization, empty catalog, cleanup");
  return;
 }
 assert.equal(empty.qemu.capabilities.project_mounts,true);
 assert.equal(empty.qemu.write_ready,true);
 await api("worktree-create",{name:"lyra-qemu-test",project:"0".repeat(16),path:"/"},400);
 await api("qemu-console-input",{name:"lyra-qemu-test",terminal:"bad",text:""},400);
 await api("add",{path:state},409);
 const {key}=await api("add",{path:project});assert(key);
 const vm={name:"lyra-qemu-test",projects:[{key,mode:"read-only"}],network:"offline"};
 await api("qemu-create",vm,409);
 await api("share-project",{project:key,shared:true});
 await api("qemu-create",{...vm,host_bridge:true},409);
 await api("qemu-create",{...vm,network:"other"},409);
 await api("qemu-create",{...vm,projects:[{key,mode:"read-write",filters:{gitignore:true,lyraignore:true,private:false}}]},409);
 assert.deepEqual(readdirSync(state+"/vms"),[]);
 assert.deepEqual((await api("qemu-catalog")).vms,[]);
 await api("save-skill",{skill:{id:"example",name:"Example",description:"Offline example",body:"Test"}});
 await api("set-skill-enabled",{id:"example",enabled:true});
 await api("remove-skill",{id:"example"});
 const {importJob}=await api("import-skill",{path:source});
 await delay(700);
 const check=await api("import-skill-status",{id:importJob.id});
 assert.equal(check.importJob.state,"complete",check.importJob.error);
 await stop();
 const next=await start();
 assert((await next("catalog")).projects.some(p=>p.key===key && p.shared));
 assert((await next("skills-catalog")).skills.some(s=>s.id==="package" && !s.enabled));
 await next("remove-skill",{id:"package"});
 await next("share-project",{project:key,shared:false});
 await next("remove",{project:key});
 await stop();clean=true;
 console.log("OK: fresh root, single owner, authorization, project grants, failed VM admission, skills, restart, cleanup");
}
try { await smoke(); } finally {
 if(child)await stop();
 if(clean || !existsSync(state+"/.runtime-cleanup-required"))rmSync(base,{recursive:true});
 else console.error("Cleanup fence retained",base);
}
