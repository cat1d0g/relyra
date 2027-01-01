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
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-pref-proof-")),h=b+"/home",s=b+"/s",name="lyra-qemu-prefproof";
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
 const status=async()=> (await api('qemu-catalog')).vms.find(v=>v.name===name);
 assert.equal((await api('qemu-catalog')).capabilities.approved_proxy,true);
 const projects=[];
 if(combined){
  const path=h+"/example";fs.mkdirSync(path,{mode:0o700});fs.writeFileSync(path+"/proof","local-only");
  const {key}=await api("add",{path});await api("share-project",{project:key,shared:true});projects.push({key,mode:"read-only"});
 }
 await api("qemu-create",{name,projects,network:"offline",ssh:combined});
 const sockets=new Set(), targets=[];
 const {createServer}=await import('node:net');
 const server=createServer(socket=>{
   sockets.add(socket);socket.on('close',()=>sockets.delete(socket));socket.on('error',()=>{});
   let buffer=Buffer.alloc(0),stage=0;
   socket.on('data',data=>{
     buffer=Buffer.concat([buffer,data]);
     for(;;){
       if(stage===0){if(buffer.length<3)return;assert.deepEqual(buffer.subarray(0,3),Buffer.from([5,1,2]));buffer=buffer.subarray(3);socket.write(Buffer.from([5,2]));stage++;}
       else if(stage===1){const auth=Buffer.from([1,4,...Buffer.from('user'),5,...Buffer.from('dummy')]);if(buffer.length<auth.length)return;assert.deepEqual(buffer.subarray(0,auth.length),auth);buffer=buffer.subarray(auth.length);socket.write(Buffer.from([1,0]));stage++;}
       else if(stage===2){if(buffer.length<5)return;const n=buffer[4];if(buffer.length<n+7)return;assert.deepEqual(buffer.subarray(0,4),Buffer.from([5,1,0,3]));const dest=buffer.subarray(5,5+n).toString()+':'+buffer.readUInt16BE(5+n);targets.push(dest);assert(['service.example:443','assets.example:8443'].includes(dest));buffer=buffer.subarray(n+7);socket.write(Buffer.from([5,0,0,1,0,0,0,0,0,0]));stage++;}
       else{if(buffer.length<5)return;assert.equal(buffer.subarray(0,5).toString(),'PING\n');buffer=buffer.subarray(5);socket.write('PONG\n');}
     }
   });
 });
 server.listen(0,'127.0.0.1');await once(server,'listening');
 try{
   const route={protocol:'socks5',proxy_port:server.address().port,policy:'upstream',credentials:{username:'user',password:'dummy'}};
   const before=await status();const disk=before.disk_gib;
   await api('qemu-resource-save',{name,cpus:3,memory:2048,disk_gib:disk});
   assert.equal((await status()).cpus,3);assert.equal((await status()).memory_mib,2048);assert.equal((await status()).preferences.resources,null);
   await api('qemu-resource-save',{name,cpus:9,memory:2048,disk_gib:disk},400);
   const configured=await api('qemu-network-save',{name,route});
   const publicRoute=configured.vms.find(v=>v.name===name).preferences.proxy;
   assert.equal(publicRoute.policy,'upstream');assert.equal(publicRoute.authenticated,true);
   assert(!JSON.stringify(configured).includes('dummy'));assert(!JSON.stringify(configured).includes('credentials'));
   assert.equal(fs.statSync(s+'/vm-preferences.json').mode&0o777,0o600);
   await api('qemu-action',{name,action:'start'});
   const args=qemuArgs();assert(args.includes('hubport,id=isolated')&&!/hostfwd=|guestfwd=|user,id=|stream,id=/.test(args));
   let {terminal}=await api('qemu-console-open',{name});let cursor=0,out='';
   const read=async()=>{const r=await api('qemu-console-output',{name,terminal,cursor});cursor=r.cursor;out=(out+Buffer.from(r.output,'base64').toString()).slice(-8192)};
   const put=text=>api('qemu-console-input',{name,terminal,text:text+'\n'});
   const wait=async(f,ms=12000)=>{const end=Date.now()+ms;while(Date.now()<end){await read();if(await f())return;await delay(400)}throw Error('guest deadline '+out.slice(-450))};
   await wait(()=>/ubuntu@[^\r\n]*[$#]/.test(out),180000);
   await wait(async()=> (await status()).approved_proxy.status==='listening',20000);
   const gen=(await status()).approved_proxy.generation;
   const guest=async(dest,port,ok)=>{
     out='';const bytes=[5,1,0,3,dest.length,...Buffer.from(dest),port>>8,port&255].map(n=>'\\'+n.toString(8).padStart(3,'0')).join('');
     await put("exec 3<>/dev/tcp/127.0.0.1/1080; printf '\\005\\001\\000' >&3; dd bs=1 count=2 status=none <&3 >/dev/null; printf '"+bytes+"' >&3; if test \"$(dd bs=1 count=10 status=none <&3 | od -An -tx1 | tr -d ' \\n')\" = 05000001000000000000; then printf 'PING\\n' >&3; read -rt 6 answer <&3 && test \"$answer\" = PONG && printf '\\nTEST_%s\\n' OK; else printf '\\nTEST_%s\\n' BLOCK; fi; exec 3>&-");
     await wait(()=>out.includes(ok?'\nTEST_OK':'\nTEST_BLOCK'));
   };
   await guest('blocked.local',443,false);assert.equal(targets.length,0);
   await guest('service.example',443,true);await guest('assets.example',8443,true);
   assert.deepEqual(targets,['service.example:443','assets.example:8443']);
   const proof=(await status()).approved_proxy;assert.equal(proof.connected,2);assert.equal(proof.denied,1);assert(!JSON.stringify(proof).includes('dummy'));
   await api('qemu-resource-save',{name,cpus:4,memory:4096,disk_gib:disk+1});
   let pending=await status();assert.equal(pending.cpus,3);assert.equal(pending.memory_mib,2048);assert.equal(pending.disk_gib,disk);
   assert.deepEqual(pending.preferences.resources,{cpus:4,memory:4096,disk_gib:disk+1});
   console.log('PASS running resource request saved without live change; authenticated upstream forwarded two external domains, local domain rejected');
   await api('qemu-action',{name,action:'restart'});
   ({terminal}=await api('qemu-console-open',{name}));cursor=0;out='';
   await wait(()=>/ubuntu@[^\r\n]*[$#]/.test(out),180000);
   await wait(async()=> (await status()).approved_proxy?.status==='listening',20000);
   const restarted=await status();assert.equal(restarted.cpus,4);assert.equal(restarted.memory_mib,4096);assert.equal(restarted.disk_gib,disk+1);assert.equal(restarted.preferences.resources,null);
   assert.notEqual(restarted.approved_proxy.generation,gen);
   await guest('service.example',443,true);assert.deepEqual(targets,['service.example:443','assets.example:8443','service.example:443']);
   await api('qemu-network-save',{name,route:null});assert.equal((await status()).approved_proxy,null);assert.equal((await status()).preferences.proxy,null);
   await wait(()=>sockets.size===0);
   await api('qemu-action',{name,action:'stop'});console.log('PASS resources and saved proxy after real restart, network off revokes active tunnel');
 }finally{for(const socket of sockets)socket.destroy();server.close();}
 await api("qemu-remove",{name});assert.deepEqual((await api("qemu-catalog")).vms,[]);assert.deepEqual(JSON.parse(fs.readFileSync(s+'/vm-preferences.json')).entries,{});
 success=true;
}finally{if(c.exitCode===null)c.kill("SIGTERM");const [code]=await done;assert.equal(code,0);assert(!fs.existsSync(s+"/.runtime-cleanup-required"));assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);if(success){fs.rmSync(b,{recursive:true});console.log("PASS proxy VM removed and owner clean");}else console.log("retained private fixture",b);}
