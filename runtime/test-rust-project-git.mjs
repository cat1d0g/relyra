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
 const legacy=home+'/legacy',legacyChild=legacy+'/child';mkdirSync(legacy);mkdirSync(legacyChild);const legacyKey=(await api('add',{path:legacy})).key,childKey=(await api('add',{path:legacyChild})).key;
 await api('project-groups-init');let legacyCatalog=await api('catalog');const legacyId=legacyCatalog.project_groups.find(p=>p.folders[0]?.key===legacyKey).id,childId=legacyCatalog.project_groups.find(p=>p.folders[0]?.key===childKey).id;
 assert.equal(legacyCatalog.project_groups.find(p=>p.id===childId).folders[0].overlapping_parent,legacy);assert.equal(legacyCatalog.project_groups.find(p=>p.id===childId).folders[0].overlapping_parent_mode,'read-only');await api('project-folder-mode',{id:childId,key:childKey,mode:'read-write'},409);await api('project-folder-main',{id:childId,key:childKey},409);await api('project-common-add',{path:legacy,mode:'read-only'},409);await api('project-folder-as-working',{id:childId,key:childKey});await api('project-common-add',{path:legacy,mode:'read-only'});await api('project-group-toggle',{id:childId,enabled:true});legacyCatalog=await api('catalog');assert.equal(legacyCatalog.project_groups.find(p=>p.id===childId).working_dir.target,'/home/ubuntu/common/legacy/child');assert(!legacyCatalog.projects.some(p=>p.key===childKey));await api('project-group-remove',{id:childId});await api('project-group-remove',{id:legacyId});await api('project-common-remove',{key:legacyKey});assert(existsSync(legacyChild));
 const repo=home+'/repo',sub=repo+'/src',plain=home+'/plain',nested=home+'/nest-parent',inner=nested+'/inner',second=home+'/second',sub2=second+'/part';
 for(const path of [repo,sub,plain,nested,inner,second,sub2])mkdirSync(path,{mode:0o700});
 for(const path of [repo,inner,second])assert.equal(spawnSync('/usr/bin/git',['-C',path,'init','--template=','--initial-branch=main'],{env:{...env,GIT_CONFIG_GLOBAL:'/dev/null',GIT_CONFIG_NOSYSTEM:'1'}}).status,0);
 const create=async title=>(await api('project-group-create',{title})).project_groups.find(p=>p.name===title).id;
 const get=async id=>(await api('catalog')).project_groups.find(p=>p.id===id);
 let selected=await api('project-folder-inspect',{path:sub2+'/'});assert.equal(selected.path,sub2);assert.equal(selected.git_root,second);assert.equal(selected.overlap,null);
 const only=await create('Partial');await api('project-folder-add',{id:only,path:sub2,mode:'read-write'},409);
 await api('project-folder-add',{id:only,path:sub2,mode:'read-write',allow_partial_git:true});await api('project-group-toggle',{id:only,enabled:true});assert.equal((await get(only)).git_state.reason,'root-outside');assert.equal((await get(only)).git_state.git,false);
 await api('project-group-remove',{id:only});assert(existsSync(sub2));
 const full=await create('Full');await api('project-folder-add',{id:full,path:second,mode:'read-write',working_path:sub2});await api('project-group-toggle',{id:full,enabled:true});let f=await get(full);assert.equal(f.working_dir.target,'/home/ubuntu/projects/second/part');assert.equal(f.git_state.git,true);assert.equal(f.git_state.root,second);assert.equal(f.git_state.owner_worktree,true);assert.equal(f.git_state.worktree,false);assert.equal(f.folders.length,1);
 await api('project-common-add',{path:repo,mode:'read-write'});
 selected=await api('project-folder-inspect',{path:sub});assert.equal(selected.overlap.kind,'parent');assert.equal(selected.overlap.root,repo);assert.equal(selected.overlap.mode,'read-write');assert.equal(selected.git_root,repo);
 const alias=await create('Alias');await api('project-folder-add',{id:alias,path:sub,mode:'read-only'},409);await api('project-working-dir',{id:alias,path:sub});await api('project-group-toggle',{id:alias,enabled:true});f=await get(alias);assert.equal(f.working_dir.target,'/home/ubuntu/common/repo/src');assert.equal(f.working_dir.mode,'read-write');assert.equal(f.git_state.git,true);assert.equal(f.git_state.owner_worktree,false);assert.equal(f.folders.length,0);assert.equal((await api('catalog')).common_folders.length,1);
 // No invisible grants: child mounts rejected both directions.
 await api('project-common-add',{path:home,mode:'read-only'},409);
 const ordinary=await create('Plain');await api('project-folder-add',{id:ordinary,path:plain,mode:'read-write'});await api('project-group-toggle',{id:ordinary,enabled:true});f=await get(ordinary);assert.equal(f.git_state.reason,'no-git');assert.equal(f.git_state.can_init,true);await api('project-git-init',{id:ordinary});assert(existsSync(plain+'/.git'));assert.equal((await get(ordinary)).git_state.git,true);await api('project-git-init',{id:ordinary},409);
 const conflict=await create('Nested');await api('project-folder-add',{id:conflict,path:nested,mode:'read-write'});await api('project-group-toggle',{id:conflict,enabled:true});await api('project-git-init',{id:conflict},409);assert(!existsSync(nested+'/.git'));assert(existsSync(inner+'/.git'));
 const capabilities=await (await import('node:fs/promises')).readFile(state+'/project-capabilities.json','utf8');assert(!capabilities.includes(home));const rows=JSON.parse(capabilities);assert.equal(rows.projects.find(p=>p.id===alias).cwd,'/home/ubuntu/common/repo/src');assert.equal(rows.projects.find(p=>p.id===alias).active,true);assert.equal(rows.projects.find(p=>p.id===ordinary).git,true);assert(rows.projects.every(p=>p.worktree===false));
 await stop();const next=await start();const reopened=await next('catalog');assert(reopened.project_groups.find(p=>p.id===alias).working_dir.alias);assert(reopened.project_groups.find(p=>p.id===ordinary).git_state.git);await stop();clean=true;
 console.log('PASS Git root inspection, partial mount, full repo cwd, parent alias, conflict-free Git init, private capability projection and restart');
} finally {
 if(child)await stop();
 if(clean || !existsSync(state+"/.runtime-cleanup-required"))rmSync(base,{recursive:true});
 else console.error("Cleanup fence retained",base);
}
