// Disposable combined launch acceptance. The only upstream is a synthetic
// loopback server, not a forward proxy. No provider, external destination,
// Host Shell execution, existing VM or installed Runtime is touched.
import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join} from "node:path";
import {createServer} from "node:net";
const [dist,image]=process.argv.slice(2);
assert(process.platform==="darwin" && process.arch==="arm64");
assert(dist && image && process.argv.length===4);
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert.equal(basename(image),fp);assert(fs.lstatSync(image).isFile());
const base=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-combined-proof-"));
const home=join(base,"home"),state=join(base,"state"),name="lyra-qemu-combinedtest";
for(const p of [home,state,join(home,"project"),join(home,"other")])fs.mkdirSync(p,{mode:0o700});
const proof=join(home,"project","proof.txt");
fs.writeFileSync(proof,"proposal-not-executed\n",{mode:0o600});
let child,exit,success=false,calls=0,unexpected=false;
console.log("fixture",base);
const sockets=new Set();
const server=createServer(socket=>{
 sockets.add(socket);calls++;
 socket.on("close",()=>sockets.delete(socket));socket.on("error",()=>{});
 let buffer=Buffer.alloc(0),phase=0;
 socket.on("data",data=>{
   buffer=Buffer.concat([buffer,data]);
   if(buffer.length>1024){unexpected=true;socket.destroy();return;}
   for(;;){
     const wanted=Buffer.from(phase===0?
       "CONNECT service.example:443 HTTP/1.1\r\nHost: service.example:443\r\n\r\n":"PING\n");
     if(buffer.length<wanted.length)return;
     if(!wanted.equals(buffer.subarray(0,wanted.length))){unexpected=true;socket.destroy();return;}
     buffer=buffer.subarray(wanted.length);
     if(phase===0){socket.write("HTTP/1.1 200 OK\r\n\r\n");phase=1;}
     else socket.write("PONG\n");
   }
 });
});
server.listen(0,"127.0.0.1");await once(server,"listening");
const route={protocol:"http",proxy_port:server.address().port,destination:"service.example",port:443};
async function open(enabled){
 child=spawn(join(fs.realpathSync(dist),"Lyra.sh"),["0"],{env:{
   HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,
   PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin",
   ...(enabled?{LYRA_RUST_VM_SHELL_PROPOSALS:"1"}:{})
 },stdio:["ignore","pipe","inherit"]});
 exit=once(child,"exit");
 const line=await Promise.race([once(createInterface({input:child.stdout}),"line").then(x=>x[0]),exit.then(()=>""),delay(20000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 return async(op,extra={},expected=200,headers={})=>{
   const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key,...headers},
     body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(120000)});
   const o=await r.json();assert([expected].flat().includes(r.status),op+" "+r.status+" "+(o.error??""));return {status:r.status,...o};
 };
}
async function close(){
 if(!child)return;
 if(child.exitCode===null)child.kill("SIGTERM");
 const [code]=await exit;child=null;assert.equal(code,0);
 assert(!fs.existsSync(join(state,".runtime-cleanup-required")));
 assert.deepEqual(fs.readdirSync(join(state,"host-runtime")),[]);
}
async function wait(action,ms=20000){
 const deadline=Date.now()+ms;
 while(Date.now()<deadline){if(await action())return;await delay(250);}
 throw Error("combined proof timeout");
}
try{
 let api=await open(false);
 assert.equal((await api("catalog")).qemu.capabilities.proxy_vm_shell_proposals,false);
 await api("qemu-proxy-shell-proposal-prepare",{name,route,project:"a".repeat(16)},409);
 await close();api=await open(true);
 assert.equal((await api("catalog")).qemu.capabilities.proxy_vm_shell_proposals,true);
 fs.mkdirSync(join(state,"cache/images"),{mode:0o700,recursive:true});
 execFileSync("/bin/cp",["-c",fs.realpathSync(image),join(state,"cache/images",fp)]);
 fs.chmodSync(join(state,"cache/images",fp),0o600);
 const project=(await api("add",{path:join(home,"project")})).key;
 const other=(await api("add",{path:join(home,"other")})).key;
 for(const p of [project,other])await api("share-project",{project:p,shared:true});
 await api("qemu-create",{name,projects:[{key:project,mode:"read-only"}],network:"offline"});
 const vm=async()=>(await api("qemu-catalog")).vms.find(v=>v.name===name);
 const prep=(extra={},expected=200,headers={})=>api("qemu-proxy-shell-proposal-prepare",{name,route,project,...extra},expected,headers);
 const start=(ticket,expected=200,extra={})=>api("qemu-proxy-shell-proposal-start",{name,ticket,...extra},expected);
 await prep({},403,{"X-Lyra-Owner":"wrong"});
 await prep({project:other},409);
 await prep({route:{...route,destination:"127.0.0.1"}},409);
 // Exact kind, replacement, one-use and unchanged launch record/revision.
 const ordinary=await api("qemu-proxy-prepare",{name,route});
 await start(ordinary.ticket,409);
 await api("qemu-proxy-start",{name,ticket:ordinary.ticket},409);
 const cross=await prep();
 await api("qemu-proxy-start",{name,ticket:cross.ticket},409);
 await start(cross.ticket,409);
 const stale=await prep();await prep();await start(stale.ticket,409);
 const changed=await prep();
 await api("qemu-configure-shares",{name,projects:[{key:project,mode:"read-write"}]});
 await start(changed.ticket,409);
 await api("qemu-configure-shares",{name,projects:[{key:project,mode:"read-only"}]});
 assert.equal((await vm()).state,"Stopped");assert.equal(calls,0);
 console.log("default-off and authenticated exact combined reviews; wrong kind, stale record, unmounted project rejected");
 const request=n=>JSON.stringify({version:1,op:"submit",request_id:n.toString(16).padStart(32,"0"),
   spec:{program:"/bin/cat",args:["input0"],inputs:["proof.txt"]}});
 let terminal,cursor,out;
 const read=async()=>{const r=await api("qemu-console-output",{name,terminal,cursor});cursor=r.cursor;out+=Buffer.from(r.output,"base64").toString();fs.writeFileSync(join(base,"serial.log"),out,{mode:0o600});};
 const put=text=>api("qemu-console-input",{name,terminal,text:text+"\n"});
 const consoleOpen=async()=>{({terminal}=await api("qemu-console-open",{name}));cursor=0;out="";};
 const ready=async generation=>{
   await consoleOpen();
   await wait(async()=>{
     await read();const v=await vm();
     if(!/ubuntu@[^\r\n]*[\$#]/.test(out)||v.approved_proxy?.status!=="listening")return false;
     return (await api("qemu-shell-proposal-view",{name,generation},[200,409])).status===200;
   },180000);
 };
 const proxyOpen=async()=>{
   await put("exec 3<>/dev/tcp/127.0.0.1/3128; printf 'CONNECT service.example:443 HTTP/1.1\\r\\nHost: service.example:443\\r\\n\\r\\n' >&3; IFS= read -rt 7 line <&3; IFS= read -rt 2 blank <&3; if [[ $line == *' 200 '* ]]; then printf 'PING\\n' >&3; read -rt 6 answer <&3 && test \"$answer\" = PONG && printf '\\nPROXY_%s\\n' OK; fi");
   await wait(async()=>{await read();return /(^|\n)PROXY_OK\r?\n/.test(out);});
 };
 const startCombined=async()=>{
   const p=await prep();
   assert.deepEqual(p.review.proxy.route,route);
   assert.deepEqual(p.review.proposal,{project,target:"/home/ubuntu/projects/project",source:"unverified-vm-workload",execution_supported:false,single_boot:true});
   const cat=await start(p.ticket);
   const v=cat.vms.find(v=>v.name===name);
   assert.equal(v.approved_proxy.generation,v.shell_proposal.generation);
   assert.equal(v.shell_proposal.project,project);assert.equal(v.shell_proposal.execution_supported,false);
   return v.shell_proposal.generation;
 };
 // First generation: revoke an active proxy tunnel while proposal session
 // stays open; second real guest CLI frame must still be accepted.
 let generation=await startCombined();await ready(generation);await proxyOpen();
 assert.equal(calls,1);assert.equal(sockets.size,1);
 await put("(printf '%s\\n' '"+request(1)+"'; sleep 12; printf '%s\\n' '"+request(2)+"') | /usr/local/sbin/lyra-mounts --shell-proposal-session; printf '\\nCLIENT_%s\\n' \"$?\"");
 const view=(expected=200)=>api("qemu-shell-proposal-view",{name,generation},expected);
 await wait(async()=>{await read();return (await view()).requests.length===1;});
 await api("qemu-proxy-revoke",{name,generation:generation+1},409);
 await api("qemu-proxy-revoke",{name,generation});
 await wait(()=>sockets.size===0);
 assert.equal((await vm()).approved_proxy,null);assert.equal((await vm()).shell_proposal.generation,generation);
 await wait(async()=>{await read();return (await view()).requests.length===2 && /(^|\n)CLIENT_0\r?\n/.test(out);},30000);
 assert.equal((await view()).execution_supported,false);
 await api("qemu-action",{name,action:"stop"});
 await view(409);assert.equal((await vm()).shell_proposal,null);
 console.log("proxy revoke closed its tunnel but second VM proposal accepted; stop retired proposal binding");
 // Second generation: proposal revoke leaves the already-approved tunnel.
 const oldGeneration=generation;generation=await startCombined();assert.notEqual(generation,oldGeneration);
 await ready(generation);await proxyOpen();assert.equal(calls,2);assert.equal(sockets.size,1);
 await put("printf '%s\\n' '"+request(3)+"' | /usr/local/sbin/lyra-mounts --shell-proposal-session; printf '\\nCLIENT_%s\\n' \"$?\"");
 await wait(async()=>{await read();return (await view()).requests.length===1 && /(^|\n)CLIENT_0\r?\n/.test(out);});
 await api("qemu-shell-proposal-revoke",{name,generation});
 await view(409);assert.equal((await vm()).shell_proposal,null);
 assert.equal((await vm()).approved_proxy.active,1);
 await put("printf 'PING\\n' >&3; read -rt 6 answer <&3 && test \"$answer\" = PONG && printf '\\nSTILL_%s\\n' OK");
 await wait(async()=>{await read();return /(^|\n)STILL_OK\r?\n/.test(out);});
 await api("qemu-action",{name,action:"restart"});
 await wait(()=>sockets.size===0);
 assert.equal((await vm()).approved_proxy,null);assert.equal((await vm()).shell_proposal,null);
 await view(409);
 await consoleOpen();
 await wait(async()=>{await read();return /ubuntu@[^\r\n]*[\$#]/.test(out);},180000);
 await put("if test ! -e /dev/virtio-ports/org.lyra.shell-proposal && test ! -e /dev/virtio-ports/org.lyra.proxy0 && test ! -e /dev/virtio-ports/org.lyra.proxy1; then printf '\\nDEFAULT_%s\\n' OK; fi");
 await wait(async()=>{await read();return /(^|\n)DEFAULT_OK\r?\n/.test(out);});
 assert.equal(calls,2);assert(!unexpected);assert.equal(fs.readFileSync(proof,"utf8"),"proposal-not-executed\n");
 await api("qemu-action",{name,action:"stop"});await api("qemu-remove",{name});
 assert.deepEqual((await api("qemu-catalog")).vms,[]);
 await close();success=true;
 console.log("PASS: combined exact single review, two isolated real VM generations, independent revoke, stop/restart closed both, local-only fake upstream, no host execution");
}finally{
 for(const socket of sockets)socket.destroy();server.close();
 await close();
 if(success)fs.rmSync(base,{recursive:true});
 else console.error("Retained private combined fixture:",base);
}
