// macOS only; install/launch a newly sealed distribution in a disposable home.
import assert from "node:assert/strict";
import {spawn,spawnSync} from "node:child_process";
import {once} from "node:events";
import {createHash} from "node:crypto";
import {chmodSync,existsSync,mkdirSync,mkdtempSync,readFileSync,readdirSync,realpathSync,renameSync,rmdirSync,rmSync,statSync,symlinkSync,unlinkSync,writeFileSync} from "node:fs";
import {tmpdir} from "node:os";
import path from "node:path";
import {createInterface} from "node:readline";
import {setTimeout as delay} from "node:timers/promises";
assert.equal(process.platform,"darwin");
const bundle=realpathSync(path.join(process.argv[2],"bundle"));
const exe=path.join(bundle,"native/lyra-runtime");
const pin=createHash("sha256").update(readFileSync(path.join(bundle,"bundle.json"))).digest("hex");
const base=mkdtempSync(path.join(realpathSync(tmpdir()),"relyra-install-test-"));
const root=path.join(base,"relyra installation"),launcher=path.join(root,"relyra.command"),home=path.join(base,"home"),state=path.join(root,"state");
mkdirSync(home,{mode:0o700});
const env={HOME:home,RELYRA_SHOW_OWNER_LINK:"1",TMPDIR:base,PATH:"/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin"};
let child,exit,clean=false;
const call=(app,args,more={})=>spawnSync(app,args,{env,timeout:30000,...more});
function install(dest,p=pin){return call(exe,["install-layout",bundle,p,dest]);}
function reject(result){assert(!result.error&&result.status>0,result.stderr?.toString());}
function perm(p){return statSync(p).mode&0o777;}
async function start(relative=false){
 child=spawn(relative?"./relyra.command":launcher,["0"],{env:{...env,LYRA_RUST_STATE:path.join(base,"wrong"),TMPDIR:path.join(base,"wrong")},cwd:relative?root:base,stdio:["ignore","pipe","inherit"]});
 exit=once(child,"exit");
 const lines=createInterface({input:child.stdout});
 const line=await Promise.race([once(lines,"line").then(x=>x[0]),exit.then(()=>null),delay(30000,null,{ref:false})]);
 const match=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);
 assert(match,"no owner ready");
 const [,url,key]=match,page=await (await fetch(url)).text();
 const token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(page)?.[1];assert(token);
 const api=async (operation,extra={},status=200)=>{
  const response=await fetch(url+"/api/project",{method:"POST",headers:{"X-Lyra-Token":token,"X-Lyra-Owner":key,Origin:url,"Content-Type":"application/json"},body:JSON.stringify({name:"",operation,...extra}),signal:AbortSignal.timeout(10000)});
  const body=await response.json();assert.equal(response.status,status,operation+":"+JSON.stringify(body));return body;
 };
 assert.deepEqual((await api("catalog")).projects,[]);return api;
}
async function stop(){
 if(child.exitCode===null)child.kill("SIGTERM");
 const [code]=await exit;child=null;assert.equal(code,0);
 assert(!existsSync(path.join(state,".runtime-cleanup-required")));
 assert.deepEqual(readdirSync(path.join(state,"host-runtime")),[]);
}
try {
 reject(install(root,"0".repeat(64)));assert(!existsSync(root));
 mkdirSync(path.join(base,"preexisting"),{mode:0o700});writeFileSync(path.join(base,"preexisting","sentinel"),"keep");
 reject(install(path.join(base,"preexisting")));assert.equal(readFileSync(path.join(base,"preexisting","sentinel"),"utf8"),"keep");
 symlinkSync(home,path.join(base,"alias")); reject(install(path.join(base,"alias","new")));assert(!existsSync(path.join(home,"new")));
 mkdirSync(path.join(base,"public"),{mode:0o777});chmodSync(path.join(base,"public"),0o777);reject(install(path.join(base,"public","new")));
 const result=install(root);assert.equal(result.status,0,result.stderr?.toString());
 assert.deepEqual(readdirSync(root).sort(),[".relyra-layout-v1","app","relyra.command","state","temp"]);
 for(const leaf of ["","app","state","temp","relyra.command"])assert.equal(perm(path.join(root,leaf)),0o700);
 assert.equal(perm(path.join(root,".relyra-layout-v1")),0o600);
 assert.deepEqual(readdirSync(state),[]);assert.deepEqual(readdirSync(path.join(root,"temp")),[]);
 reject(install(root));
 const temp=path.join(root,"temp"),old=temp+"-old";
 renameSync(temp,old);symlinkSync(home,temp);reject(call(launcher,["0"]));unlinkSync(temp);renameSync(old,temp);
 chmodSync(state,0o755);reject(call(launcher,["0"]));chmodSync(state,0o700);
 const marker=path.join(root,".relyra-layout-v1"),held=marker+"-old";
 renameSync(marker,held);reject(call(launcher,["0"]));renameSync(held,marker);
 const api=await start();
 const ordinary=path.join(home,"normal-project"),outside=path.join(home,"normal-tool");
 mkdirSync(ordinary,{mode:0o700});writeFileSync(outside,"fixture",{mode:0o600});
 const {key}=await api("add",{path:ordinary});assert(key);
 const dirs=["app","temp","updates","backup"].map(name=>path.join(root,name));
 for(const dir of dirs){if(!existsSync(dir))mkdirSync(dir,{mode:0o700});}
 for(const dir of dirs){
  await api("add",{path:dir},409);
  await api("toolchain-request",{project:key,path:dir,saved:false,rights:{read:true,write:false,execute:false}},409);
 }
 await api("toolchain-request",{project:key,path:launcher,saved:false,rights:{read:true,write:false,execute:false}},409);
 await api("toolchain-request",{project:key,path:outside,saved:false,rights:{read:true,write:false,execute:false}});
 await api("remove",{project:key});
 assert(existsSync(path.join(state,"vms")));assert(existsSync(path.join(state,"cache","images")));
 rmdirSync(path.join(root,"updates"));
 assert(!existsSync(path.join(base,"wrong")));reject(call(launcher,["0"]));
 const inode=statSync(path.join(state,".native-local-owner")).ino;
 await stop();await start(true);assert.equal(statSync(path.join(state,".native-local-owner")).ino,inode);await stop();
 clean=true;console.log("OK: fresh install, verified seal, no overwrite, unsafe roots rejected, private state, private-envelope selection guards, relative launch, restart and cleanup");
} finally {
 if(child)await stop();
 if(clean||!existsSync(path.join(state,".runtime-cleanup-required")))rmSync(base,{recursive:true});
 else console.error("Cleanup fence retained",base);
}
