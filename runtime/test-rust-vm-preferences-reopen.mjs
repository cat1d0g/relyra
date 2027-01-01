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
 await api('qemu-create',{name,projects:[],network:'offline',disk_gib:6});
 const route={protocol:'http',proxy_host:'127.0.0.1',proxy_port:3128,policy:'upstream',credentials:{username:'synthetic',password:'synthetic-secret'}};
 await api('qemu-network-save',{name,route});
 let row=(await api('qemu-catalog')).vms.find(v=>v.name===name);
 assert.equal(row.preferences.proxy.authenticated,true);assert(!JSON.stringify(row).includes('synthetic-secret'));
 const secretPath=state+'/vm-preferences.json';assert.equal(statSync(secretPath).mode&0o777,0o600);
 await stop();const reopened=await start();row=(await reopened('qemu-catalog')).vms.find(v=>v.name===name);
 assert.equal(row.preferences.proxy.policy,'upstream');assert.equal(row.preferences.proxy.proxy_port,3128);assert.equal(row.preferences.proxy.authenticated,true);assert(!JSON.stringify(row).includes('synthetic-secret'));
 await reopened('qemu-remove',{name});assert.deepEqual((await reopened('qemu-catalog')).vms,[]);assert.deepEqual(JSON.parse(readFileSync(secretPath)).entries,{});
 await stop();clean=true;console.log('PASS persistent proxy survives owner restart and is removed with VM; catalog redacts credentials');
} finally {
 if(child)await stop();
 if(clean || !existsSync(state+"/.runtime-cleanup-required"))rmSync(base,{recursive:true});
 else console.error("Cleanup fence retained",base);
}
