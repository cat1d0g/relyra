import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join} from "node:path";
// Opt-in: only one synthetic offline ARM64 VM; no external traffic, shell
// commands or installed-state access. The runtime verifies the supplied pin.
// node test-rust-local-ssh.mjs /path/to/clean/release /path/to/pinned-base.img
const [dist,image]=process.argv.slice(2);
assert(process.platform==="darwin" && process.arch==="arm64","requires Apple Silicon and local QEMU");
assert(dist && image && process.argv.length===4,"pass clean release and pinned Ubuntu image");
const runtime=fs.realpathSync(dist);
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert(basename(image)===fp && fs.lstatSync(image).isFile(),"wrong base image");
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-local-ssh-proof-")),h=b+"/home",s=b+"/s",name="lyra-qemu-localsshproof";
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
 assert.equal((await api("qemu-catalog")).capabilities.local_ssh,true);
 await api("qemu-create",{name,projects:[],network:"offline",ssh:true});
 const vm=(await api("qemu-catalog")).vms.find(v=>v.name===name);assert.deepEqual(vm.local_ssh,{state:"stopped"});assert.equal(vm.ssh_port,null);console.log("create/stopped ok");
 const seed=fs.readFileSync(s+"/vms/"+name+"/seed-data/network-config","utf8");
 assert(seed.includes("dhcp4: false"));assert(!seed.includes("routes:"));assert(!seed.includes("nameservers:"));console.log("seed has no external route or DNS");
 const expectedPort=Number(fs.readFileSync(s+"/vms/"+name+"/ssh/port.json","utf8"));
 function qemuArgs(){
 const pids=[c.pid];let qemu="";
 while(pids.length){let pid=pids.shift();try{const argv=execFileSync("/bin/ps",["-p",String(pid),"-o","command="],{encoding:"utf8"});if(argv.includes("qemu-system-aarch64")&&argv.includes(s)){qemu=argv;break;}}catch{}
 try{pids.push(...execFileSync("/usr/bin/pgrep",["-P",String(pid)],{encoding:"utf8"}).trim().split(/\s+/).filter(x=>/^\d+$/.test(x)).map(Number));}catch{}}
 return qemu;
 }
 const status=async()=> (await api('qemu-catalog')).vms.find(v=>v.name===name);
 assert.equal(vm.ssh_change?.enabled,true,JSON.stringify({state:vm.state,change:vm.ssh_change}));
 const flip=(ticket,enabled,code=200)=>api('qemu-local-ssh',{name,enabled,ticket},code);
 await status();await flip(vm.ssh_change.ticket,false,409);
 const approved=(await status()).ssh_change;
 const pub=()=>fs.readFileSync(s+'/vms/'+name+'/ssh/guest-host.pub','utf8');
 const pinned=pub();
 await flip(approved.ticket,false);
 await flip(approved.ticket,false,409);
 const off=await status();assert.equal(off.local_ssh,null);assert.equal(off.ssh_change.enabled,false);
 await api("qemu-action",{name,action:"start"});
 const disabledArgs=qemuArgs();
 assert(disabledArgs.includes("qemu-system-aarch64")&&!disabledArgs.includes("hostfwd=")&&!disabledArgs.includes("guestfwd=")&&!disabledArgs.includes("user,id="));
 assert.equal((await api("qemu-ssh-info",{name,verify:true})).local_ssh,null);
 assert.equal((await status()).ssh_change,undefined);
 await flip(off.ssh_change.ticket,true,409);
 // QMP powerdown before the guest has booted can be lost. Observe the
 // disposable console without sending a command or retaining its contents.
 const {terminal}=await api("qemu-console-open",{name});
 let cursor=0,out="";
 const bootDeadline=Date.now()+180000;
 while(Date.now()<bootDeadline){
  const read=await api("qemu-console-output",{name,terminal,cursor});cursor=read.cursor;
  out=(out+Buffer.from(read.output,"base64").toString()).slice(-16384);
  if(/ubuntu@[^\r\n]*[$#]/.test(out))break;
  await delay(500);
 }
 assert(/ubuntu@[^\r\n]*[$#]/.test(out),"disabled guest never reached its console prompt");
 console.log("isolated guest boot confirmed before shutdown");
 await api("qemu-action",{name,action:"stop"});
 await flip((await status()).ssh_change.ticket,true);
 assert.equal(pub(),pinned);assert.equal((await status()).ssh_change.enabled,true);
 console.log('stale ticket and replay rejected, disabled guest isolated, keys preserved');
 await api("qemu-action",{name,action:"start"});console.log("start ok");
 const qemu=qemuArgs();
 assert(qemu.includes("restrict=on") && qemu.includes("ipv6=off") && qemu.includes("hostfwd=tcp:127.0.0.1:"+expectedPort+"-192.0.2.2:22"));assert.equal((qemu.match(/hostfwd=/g)??[]).length,1);assert(!qemu.includes("guestfwd="));console.log("QEMU exact restricted loopback-only plan");
 const till=Date.now()+180000;
 let info;
 while(Date.now()<till){info=(await api("qemu-ssh-info",{name,verify:true})).local_ssh;if(info.state==="ready")break;assert.deepEqual(info,{state:"pending"});await delay(1000);}
 assert.equal(info?.state,"ready");assert.equal(info.host,"127.0.0.1");assert.equal(info.port,expectedPort);assert.equal(info.user,"ubuntu");assert(/^SHA256:[A-Za-z0-9+/]{43}$/.test(info.fingerprint));assert.equal(info.alias,name);assert.equal(info.config_path,s+"/vms/"+name+"/ssh/client.conf");assert.equal(fs.realpathSync(info.config_path),info.config_path);
 const fingerprint=execFileSync("/usr/bin/ssh-keygen",["-lf",s+"/vms/"+name+"/ssh/guest-host.pub"],{encoding:"utf8"}).split(/\s+/)[1];assert.equal(fingerprint,info.fingerprint);console.log("actual pinned local SSH fixed read verified");
 await api("qemu-action",{name,action:"stop"});
 assert.deepEqual((await api("qemu-ssh-info",{name,verify:true})).local_ssh,{state:"stopped"});
 await api("qemu-remove",{name});assert.deepEqual((await api("qemu-catalog")).vms,[]);
 console.log("stop/remove ok");success=true;
}finally{if(c.exitCode===null)c.kill("SIGTERM");const [code]=await done;assert.equal(code,0);assert(!fs.existsSync(s+"/.runtime-cleanup-required"));assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);if(success){fs.rmSync(b,{recursive:true});console.log("owner exit 0, clean fixture removed");}else console.log("retained private fixture",b);}
