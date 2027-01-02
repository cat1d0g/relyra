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
 assert.equal((await api("qemu-catalog")).capabilities.global_privacy,true);
 await api("global-filter-discover",{},403,{"X-Lyra-Owner":"wrong"});
 await api("global-filter-public-ip",{confirm:true,regions:["EU","RU"]},403,{"X-Lyra-Owner":"wrong"});
 await api("global-filter-public-ip",{confirm:true},400);
 await api("global-filter-public-ip",{confirm:true,regions:["EU","other"]},400);
 await api("global-filter-public-ip",{confirm:true,regions:["EU","RU"],url:"https://example.invalid"},400);
 await api("global-filter-public-ip",{},400);
 await api("global-filter-public-ip",{confirm:false},400);
 await api("global-filter-public-ip",{confirm:true,url:"https://example.invalid"},400);
 const globalDetected=await api("global-filter-discover");
 assert(globalDetected.values.includes(home));
 assert(globalDetected.items.some(r=>r.source===home&&r.tag==="PATH"));
 assert(globalDetected.items.every(r=>typeof r.local_ip==="boolean"&&(!r.local_ip||r.tag==="IP")));
 assert(globalDetected.items.some(r=>r.source===home&&r.local_ip===false));
 assert(globalDetected.items.some(r=>r.source==="home"&&r.tag==="USER"));
 assert(!existsSync(state+"/vm-preferences.json"));
 const globalFilter={auto_hide_other:false,rules:[{source:"private-fixture",action:"hide",replacement:""},{source:"203.0.113.42",action:"label",replacement:""},{source:"203.0.113.43",action:"replace",replacement:"192.0.2.43"}]};
 const globalSample="private-fixture 203.0.113.42 203.0.113.43 203.0.113.44";
 assert.deepEqual(await api("global-filter-preview",{filter:{rules:[{source:"10.1.2.3",action:"replace",replacement:"",tag:"IP"}],auto_hide_other:false},text:"10.1.2.3"}),{before:"10.1.2.3",after:"[LOCALIP4-1]"});
 assert.deepEqual(await api("global-filter-preview",{filter:{rules:[],auto_hide_other:false},text:globalSample}),{before:globalSample,after:globalSample});
 assert.deepEqual(await api("global-filter-preview",{filter:{rules:[],auto_hide_other:true},text:"203.0.113.42"}),{before:"203.0.113.42",after:"***"});
 const automatic={rules:[],auto_hide_other:true,auto_actions:{ipv4:"label",ipv6:"hide",mac:"label"}};
 const automaticSample="203.0.113.42 203.0.113.42:443 2001:db8::1 02:00:00:00:00:01";
 assert.deepEqual(await api("global-filter-preview",{filter:automatic,text:automaticSample}),{before:automaticSample,after:"[IPV4-1] [IPV4-1]:443 *** [MAC-1]"});
 await api("global-filter-preview",{filter:{...automatic,auto_actions:{ipv4:"replace"}},text:automaticSample},400);
 const equivalents="fe80::42 fe80::42%en0 192.168.0.1 ::ffff:192.168.0.1";
 assert.deepEqual(await api("global-filter-preview",{filter:{rules:[],auto_hide_other:true,auto_actions:{local_ip:"label"}},text:equivalents}),{before:equivalents,after:"[LOCALIP6-1] [LOCALIP6-1] [LOCALIP4-2] [LOCALIP6-2]"});
 const equivalentRules={rules:["fe80::42","fe80::42%en0","192.168.0.1","::ffff:c0a8:1"].map(source=>({source,tag:"IP",action:"label"})),auto_hide_other:false};
 const equivalentResults=await api("global-filter-results",{filter:equivalentRules});
 assert.deepEqual(equivalentResults.results.map(r=>r.result),["[LOCALIP6-1]","[LOCALIP6-1]","[LOCALIP4-2]","[LOCALIP6-2]"]);
 const keepSample="192.168.0.1:443 192.168.0.2";
 const keepPolicy={rules:[{source:"192.168.0.1",action:"keep",tag:"IP"}],auto_hide_other:true,auto_actions:{local_ip:"label"}};
 assert.deepEqual(await api("global-filter-preview",{filter:keepPolicy,text:keepSample}),{before:keepSample,after:"192.168.0.1:443 [LOCALIP4-1]"});
 assert.deepEqual((await api("global-filter-results",{filter:keepPolicy})).results,[{source:"192.168.0.1",result:"192.168.0.1"}]);
 const mixedIp="192.168.0.1 203.0.113.42 fe80::42";
 assert.deepEqual(await api("global-filter-preview",{filter:{rules:[],auto_hide_other:true,auto_actions:{ipv4:"off",ipv6:"off",local_ip:"label"}},text:mixedIp}),{before:mixedIp,after:"[LOCALIP4-1] 203.0.113.42 [LOCALIP6-2]"});
 assert.deepEqual(await api("global-filter-preview",{filter:{...automatic,auto_actions:{ipv4:"off",ipv6:"off",mac:"label"}},text:automaticSample}),{before:automaticSample,after:"203.0.113.42 203.0.113.42:443 2001:db8::1 [MAC-1]"});
 assert.deepEqual(await api("global-filter-preview",{filter:globalFilter,text:globalSample}),{before:globalSample,after:"*** [IPV4-1] 192.0.2.43 203.0.113.44"});
 await api("global-filter-save",{filter:{rules:[{source:"203.0.113.43",action:"replace",replacement:"8.8.8.8"}]}},409);
 await api("global-filter-save",{name:"unbound",filter:globalFilter},400);
 assert(!existsSync(state+"/vm-preferences.json"));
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
 const selectedPreview=await api("global-filter-preview",{name,filter:{rules:[],auto_hide_other:true},text:pathsBefore});
 assert.deepEqual(selectedPreview,{before:pathsBefore,after:"/home/ubuntu/projects/sample/src/a.rs:7\n/home/ubuntu/common/package/SKILL.md\n***/unshared"});
 const rowPreview=await api("global-filter-results",{name,filter:{rules:[{source:"10.1.2.3",action:"replace",replacement:"",tag:"IP"}],auto_hide_other:false}});
 assert.deepEqual(rowPreview,{results:[{source:"10.1.2.3",result:"[LOCALIP4-1]"}],local_ip_sources:["10.1.2.3"]});
 const mountPreview=await api("global-filter-preview",{name,filter:{rules:[],auto_hide_other:true},text:""});
 assert.deepEqual(mountPreview.mount_checks.sort((a,b)=>a.before.localeCompare(b.before)),[
  {before:source,after:"/home/ubuntu/common/package",status:"mapped"},
  {before:project,after:"/home/ubuntu/projects/sample",status:"mapped"}
 ].sort((a,b)=>a.before.localeCompare(b.before)));
 await api("global-filter-results",{name:"lyra-qemu-missing",filter:{rules:[],auto_hide_other:false}},409);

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
 // No connection is made. Two stopped VMs share the same automatic rules.
 const other="lyra-qemu-filtersecond";
 await api("qemu-create",{name:other,projects:[],network:"offline",disk_gib:6});
 const macRule={auto_hide_other:false,rules:[{source:"aa:bb:cc:dd:ee:01",tag:"MAC",action:"replace",replacement:""}]};
 const macResult=(request,vm)=>request("global-filter-results",{name:vm,filter:macRule});
 assert.equal((await macResult(api,name)).mac_status,"missing");
 await api("global-filter-probe-mac",{name,confirm:true},403,{"X-Lyra-Owner":"wrong"});
 await api("global-filter-probe-mac",{name},400);
 await api("global-filter-probe-mac",{name,confirm:false},400);
 await api("global-filter-probe-mac",{name,confirm:true,extra:true},400);
 const probed=await api("global-filter-probe-mac",{name,confirm:true});
 assert.match(probed.mac,/^(?:[0-9a-f]{2}:){5}[0-9a-f]{2}$/);
 const estimated=await macResult(api,name);
 assert.equal(estimated.mac_status,"estimated");
 assert.equal(estimated.results[0].result,probed.mac);
 assert.equal((await macResult(api,other)).mac_status,"missing");
 assert.equal((await api("qemu-catalog")).vms.find(v=>v.name===name).state,"Stopped");
 const dynamic={auto_hide_other:false,rules:[
  {source:"home",tag:"USER"},{source:"host-fixture",tag:"HOST"},{source:home,tag:"PATH"},
  {source:"10.1.2.3",tag:"IP"},{source:"fe80::42%en0",tag:"IP"},{source:"custom-fixture",tag:"DATA"},
 ].map(r=>({...r,action:"replace",replacement:""}))};
 const text=dynamic.rules.map(r=>r.source).join(" ");
 await api("global-filter-save",{filter:dynamic});
 const route=proxy_host=>({protocol:"http",policy:"upstream",proxy_host,proxy_port:8080,credentials:{username:"test-owner",password:"test-password"}});
 for(const [vm,ip] of [[name,"192.0.2.10"],[other,"198.51.100.11"],[name,"203.0.113.12"]]){
   await api("qemu-network-save",{name:vm,route:route(ip)});
   const expected=["ubuntu",vm,"/home/ubuntu",ip,"::ffff:"+ip,"custom-fixture"];
   const data=await api("global-filter-results",{name:vm,filter:dynamic});
   assert.deepEqual(data.results.map(r=>r.result),expected);
   assert.deepEqual(await api("global-filter-preview",{name:vm,filter:dynamic,text}),{before:text,after:expected.join(" ")});
 }
 await api("qemu-network-save",{name,route:null});
 assert.equal((await api("global-filter-results",{name,filter:dynamic})).results[3].result,"[LOCALIP4-1]");
 assert.equal((await api("global-filter-results",{name:other,filter:dynamic})).results[3].result,"198.51.100.11");
 assert.deepEqual((await api("qemu-catalog")).global_filter,dynamic);
 await api("qemu-remove",{name:other});
 const globalSaved=await api("global-filter-save",{filter:globalFilter});
 assert.deepEqual(globalSaved.global_filter,globalFilter);
 assert.deepEqual((await api("qemu-catalog")).global_filter,globalFilter);
 await api("qemu-filter-save",{name,filter},409);
 await stop();const reopened=await start();
 assert.deepEqual(await macResult(reopened,name),estimated);
 assert.deepEqual((await reopened("qemu-catalog")).global_filter,globalFilter);
 const globalPreview=await reopened("global-filter-preview",{filter:globalFilter,text:globalSample});
 assert.deepEqual(globalPreview,{before:globalSample,after:"*** [IPV4-1] 192.0.2.43 203.0.113.44"});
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
