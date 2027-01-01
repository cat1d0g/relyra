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
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-create-env-proof-")),h=b+"/home",s=b+"/s",name="lyra-qemu-newenv";
for(const p of [h,s])fs.mkdirSync(p,{mode:0o700});
let c,done,success=false;
async function open(){
 c=spawn(fs.realpathSync(dist)+"/Lyra.sh",["0"],{env:{HOME:h,LYRA_RUST_STATE:s,TMPDIR:b,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin",...(process.env.LYRA_LOCALE_DIAGNOSTIC==="1"?{LYRA_LOCALE_DIAGNOSTIC:"1"}:{})},stdio:["ignore","pipe","inherit"]});done=once(c,"exit");
 const line=await Promise.race([once(createInterface({input:c.stdout}),"line").then(x=>x[0]),done.then(()=>""),delay(10000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner ready");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 return async(op,extra={},status=200)=>{const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key},body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(240000)});const o=await r.json();assert.equal(r.status,status,op+" "+r.status+" "+(o.error??""));return o;};
}
async function close(){if(!c)return;if(c.exitCode===null)c.kill("SIGTERM");const [code]=await done;c=null;assert.equal(code,0);assert(!fs.existsSync(s+"/.runtime-cleanup-required"));assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);}
try{
 let api=await open();
 const status=async()=> (await api('qemu-catalog')).vms.find(v=>v.name===name);
 fs.mkdirSync(s+"/cache/images",{mode:0o700,recursive:true});execFileSync("/bin/cp",["-c",fs.realpathSync(image),s+"/cache/images/"+fp]);fs.chmodSync(s+"/cache/images/"+fp,0o600);
 const language=process.env.LYRA_TEST_LOCALE||"utc";
 const tokyo={region:language,language,timezone:"tokyo"},berlin={region:language,language,timezone:"berlin"};
 await api("qemu-create-configured",{name,projects:[],network:"offline",ssh:false,environment:tokyo},409);
 await api("qemu-create-configured",{name,projects:[],network:"offline",ssh:true,memory:2048,environment:tokyo});
 let row=await status();assert.equal(row.state,"Stopped");assert.deepEqual(row.preferences.environment_pending,tokyo);assert.equal(row.preferences.environment_armed,false);
 await close();api=await open();row=await status();assert.deepEqual(row.preferences.environment_pending,tokyo);
 await api("qemu-action",{name,action:"start"});
 let {terminal}=await api("qemu-console-open",{name});let cursor=0,out="";
 const read=async()=>{const r=await api("qemu-console-output",{name,terminal,cursor});cursor=r.cursor;out=(out+Buffer.from(r.output,"base64").toString()).slice(-8192)};
 const put=text=>api("qemu-console-input",{name,terminal,text:text+"\n"});
 const wait=async(f,ms=12000)=>{const end=Date.now()+ms;while(Date.now()<end){await read();if(await f())return;await delay(400)}throw Error("guest deadline "+out.slice(-300));};
 await wait(()=>/ubuntu@[^\r\n]*[$#]/.test(out),180000);
 await wait(async()=>{const v=await status();if(v.preferences.environment_error)throw Error(v.preferences.environment_error);return v.preferences.environment?.timezone==="tokyo"&&v.ready===true;},90000);
 out="";await put("test \"$(timedatectl show -p Timezone --value)\" = Asia/Tokyo && printf '\\nENV_%s\\n' TOKYO");await wait(()=>out.includes("\nENV_TOKYO"));
 if(language==="moscow"){
   out="";await put("locale -a | grep -Fxiq ru_RU.utf8 && localectl status | grep -Fq LANG=ru_RU.UTF-8 && printf '\\nLANG_%s\\n' OK");
   await wait(()=>out.includes("\nLANG_OK"),30000);
 }
 console.log("PASS selected creation environment preserved across Runtime reopen and applied on first guest boot",language);
 if(process.env.LYRA_TEST_FIRST_BOOT_ONLY==="1"){
   assert.equal((await status()).approved_proxy,null);
   const cache=s+"/cache/locale-packages";const packages=fs.readdirSync(cache).filter(n=>n.endsWith(".deb"));
   assert(packages.some(n=>n.includes("locales_")));assert(packages.some(n=>n.includes("language-pack-ru_")));assert(packages.some(n=>n.includes("language-pack-ru-base_")));
   assert(packages.every(n=>(fs.statSync(cache+"/"+n).mode&0o777)===0o600));assert(!packages.some(n=>n.includes("libc6_")||n.includes("libc-bin_")));
   console.log("PASS official package cache contains locale and Russian translations, no core libc update, offline guest");
   await api("qemu-action",{name,action:"stop"});await api("qemu-remove",{name});success=true;
 }else{
 await api("qemu-environment-save",{name,environment:berlin});
 row=await status();assert.deepEqual(row.preferences.environment_pending,berlin);assert.equal(row.preferences.environment_armed,false);assert.deepEqual(row.preferences.environment,tokyo);
 await delay(10000);row=await status();assert.equal(row.preferences.environment_armed,false);assert.deepEqual(row.preferences.environment,tokyo);
 out="";await put("test \"$(timedatectl show -p Timezone --value)\" = Asia/Tokyo && printf '\\nENV_%s\\n' STILL");await wait(()=>out.includes("\nENV_STILL"));
 await api("qemu-action",{name,action:"restart"});({terminal}=await api("qemu-console-open",{name}));cursor=0;out="";
 await wait(()=>/ubuntu@[^\r\n]*[$#]/.test(out),180000);
 await wait(async()=>{const v=await status();if(v.preferences.environment_error)throw Error(v.preferences.environment_error);return v.preferences.environment?.timezone==="berlin"&&v.ready===true;},90000);
 out="";await put("test \"$(timedatectl show -p Timezone --value)\" = Europe/Berlin && printf '\\nENV_%s\\n' BERLIN");await wait(()=>out.includes("\nENV_BERLIN"));
 assert.equal((await status()).approved_proxy,null);
 await api("qemu-action",{name,action:"stop"});await api("qemu-remove",{name});success=true;
 console.log("PASS live save did not change guest before restart, new timezone applied only after next boot, offline network stayed disabled");
 }
}finally{
 await close();
 if(success){fs.rmSync(b,{recursive:true});console.log("PASS disposable VM removed and owner cleaned");}
 else console.log("retained private test fixture",b);
}
