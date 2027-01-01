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
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-proxy-proof-")),h=b+"/home",s=b+"/s",name="lyra-qemu-proxyproof";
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
 const {createServer}=await import('node:net');
 const sockets=new Set();
 const service="service.example",target=service+":443";
 for(const protocol of (combined?["http"]:["http","socks5"])){
  const http=protocol==="http";
  let reject=false,stall=false,calls=0,unexpected=false;
  const server=createServer(socket=>{
   sockets.add(socket);socket.on("close",()=>sockets.delete(socket));socket.on("error",()=>{});
   calls++;if(stall){socket.resume();return;}let stage=0,buffer=Buffer.alloc(0);
   socket.on('data',d=>{
    buffer=Buffer.concat([buffer,d]);
    for(;;){
     const handshake=http?Buffer.from("CONNECT "+target+" HTTP/1.1\r\nHost: "+target+"\r\n\r\n"):
       stage===0?Buffer.from([5,1,0]):Buffer.from([5,1,0,3,service.length,...Buffer.from(service),1,187]);
     const expected=stage===2?Buffer.from("PING\n"):handshake;
     if(buffer.length<expected.length)return;
     if(!expected.equals(buffer.subarray(0,expected.length))){unexpected=true;socket.destroy();return;}
     buffer=buffer.subarray(expected.length);
     if(stage===2){socket.write("PONG\n");continue;}
     if(!http&&stage===0){socket.write(Buffer.from([5,0]));stage=1;continue;}
     if(reject){socket.end(http?"HTTP/1.1 403 Forbidden\r\n\r\n":Buffer.from([5,2,0,1,0,0,0,0,0,0]));return;}
     socket.write(http?"HTTP/1.1 200 OK\r\n\r\n":Buffer.from([5,0,0,1,0,0,0,0,0,0]));stage=2;
    }
   });
  });
  server.listen(0,"127.0.0.1");await once(server,"listening");
  try{
   const route={protocol,proxy_port:server.address().port,destination:service,port:443};
   const prep=()=>api('qemu-proxy-prepare',{name,route});
   assert.equal((await status()).proxy_supported,true);
   const unauthorized=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token},body:JSON.stringify({name,operation:"qemu-proxy-prepare",route})});
   assert(!unauthorized.ok);await unauthorized.text();
   const stale=await prep();await prep();
   await api('qemu-proxy-start',{name,ticket:stale.ticket},409);
   const {ticket,review}=await prep();assert.deepEqual(review.route,route);assert.equal(calls,0);
   await api("qemu-proxy-start",{name,ticket});
   const args=qemuArgs();
   if(combined){
    assert(args.includes("restrict=on")&&args.includes("hostfwd=tcp:127.0.0.1:")&&args.includes("org.lyra.files"));
    assert(!args.includes("guestfwd="));assert.equal((args.match(/hostfwd=/g)??[]).length,1);
   }else assert(args.includes("hubport,id=isolated")&&!/hostfwd=|guestfwd=|user,id=|stream,id=/.test(args));
   assert(args.includes("org.lyra.proxy0")&&args.includes("org.lyra.proxy1"));
   console.log(protocol,"started, exact grant, no direct network backend");
   const {terminal}=await api("qemu-console-open",{name});let cursor=0,out="";
   const read=async()=>{const r=await api("qemu-console-output",{name,terminal,cursor});cursor=r.cursor;out=(out+Buffer.from(r.output,"base64").toString()).slice(-8192)};
   const put=text=>api("qemu-console-input",{name,terminal,text:text+"\n"});
   const wait=async(f,ms=12000)=>{const end=Date.now()+ms;while(Date.now()<end){await read();if(await f())return;await delay(400)}throw Error("guest deadline "+JSON.stringify((await status()).approved_proxy)+" "+out.slice(-450))};
   await wait(()=>/ubuntu@[^\r\n]*[$#]/.test(out),180000);
   await wait(async()=> (await status()).approved_proxy.status==='listening',20000);
   const gen=(await status()).approved_proxy.generation;
   assert.equal(calls,0);console.log(protocol,"relay ready, no implicit traffic");
   const guest=async(dest,ok)=>{
    out="";
    const open="exec 3<>/dev/tcp/127.0.0.1/"+(http?3128:1080);
    const httpReq="printf 'CONNECT "+dest+":443 HTTP/1.1\\r\\nHost: "+dest+":443\\r\\n\\r\\n' >&3; IFS= read -rt 7 line <&3; IFS= read -rt 2 blank <&3; [[ $line == *' 200 '* ]]";
    const socksReq="printf '\\005\\001\\000' >&3; dd bs=1 count=2 status=none <&3 >/dev/null; printf '\\005\\001\\000\\003\\017"+dest+"\\001\\273' >&3; test \"$(dd bs=1 count=10 status=none <&3 | od -An -tx1 | tr -d ' \\n')\" = 05000001000000000000";
    const cmd=open+"; if "+(http?httpReq:socksReq)+"; then printf 'PING\\n' >&3; read -rt 6 answer <&3 && test \"$answer\" = PONG && printf '\\nTEST_%s\\n' OK; else printf '\\nTEST_%s\\n' BLOCK; fi";
    await put(cmd);await wait(()=>out.includes(ok?'\nTEST_OK':'\nTEST_BLOCK'));
   };
   await guest('blocked.example',false);assert.equal(calls,0);
   reject=true;await guest(service,false);assert.equal(calls,1);
   reject=false;await guest(service,true);
   const proof=(await status()).approved_proxy;
   assert.equal(proof.connected,1);assert.equal(proof.active,1);assert.equal(proof.denied,1);assert.equal(proof.failed,1);
   await api('qemu-proxy-revoke',{name,generation:gen+1},409);
   assert.equal((await status()).approved_proxy.active,1);
   if(combined){
    await put("p=/home/ubuntu/projects/example; mountpoint -q $p && test \"$(cat $p/proof)\" = local-only && ! (echo NO >$p/forbidden) 2>/dev/null && printf '\\nMOUNT_%s\\n' OK");
    await wait(()=>out.includes("\nMOUNT_OK"));
    assert(!fs.existsSync(h+"/example/forbidden"));
    await wait(async()=> (await api("qemu-ssh-info",{name,verify:true})).local_ssh.state==="ready",60000);
    await api("qemu-action",{name,action:"restart"});
    assert.equal((await status()).approved_proxy,null);
    assert(!qemuArgs().includes("org.lyra.proxy"));
    assert.equal(sockets.size,0);
    const fresh=(await api("qemu-console-open",{name})).terminal;
    assert.notEqual(fresh,terminal);
    let at=0,log="";const deadline=Date.now()+180000;
    while(Date.now()<deadline){
     const x=await api("qemu-console-output",{name,terminal:fresh,cursor:at});at=x.cursor;
     log=(log+Buffer.from(x.output,"base64").toString()).slice(-8192);
     if(/ubuntu@[^\r\n]*[$#]/.test(log))break;
     await delay(500);
    }
    assert(/ubuntu@[^\r\n]*[$#]/.test(log));assert.equal(calls,2);
    console.log("pinned SSH, RO FUSE and proxy coexisted, restart closed active tunnel and removed both ports");
    await api("qemu-action",{name,action:"stop"});
    continue;
   }
   // Simulate complete proxy-process loss, rather than only listener closure.
   // Established streams must terminate (EOF, not timeout); subsequent traffic
   // remains blocked without any fallback. Restore only our synthetic peer.
   const closed=once(server,"close");server.close();
   for(const socket of sockets)socket.destroy();
   await closed;
   await wait(()=>sockets.size===0);
   out="";
   await put("if IFS= read -rt 7 answer <&3; then printf '\\nLOSS_%s\\n' DATA; else rc=$?; if test \"$rc\" = 1; then printf '\\nLOSS_%s\\n' EOF; else printf '\\nLOSS_%s\\n' TIMEOUT; fi; fi");
   await wait(()=>/\nLOSS_(EOF|DATA|TIMEOUT)\r?\n/.test(out));
   assert.match(out,/\nLOSS_EOF\r?\n/,"guest must see EOF, not delayed timeout or unexpected payload");
   await wait(async()=> (await status()).approved_proxy.active===0);
   await guest(service,false);
   const lost=(await status()).approved_proxy;
   assert.equal(lost.connected,1);assert.equal(lost.active,0);assert.equal(lost.failed,2);
   assert.equal(calls,2);assert.equal(sockets.size,0);
   console.log(protocol,"established upstream destroyed; guest EOF and fresh tunnel refused, no fallback");
   // Reusing the same explicitly approved route is permitted when the local
   // upstream returns; it must not revive the old TCP session.
   server.listen(route.proxy_port,"127.0.0.1");await once(server,"listening");
   await guest(service,true);
   const restored=(await status()).approved_proxy;
   assert.equal(restored.active,1);assert.equal(restored.connected,2);assert.equal(calls,3);
   console.log(protocol,"same approved route recovered only via new mock connection");
   await put("exec 4<&3");
   if(http){
    server.close();
    await guest(service,false);
    const failed=(await status()).approved_proxy;
    assert.equal(failed.failed,3);assert.equal(failed.active,1);
    console.log("HTTP unavailable, second tunnel refused without fallback");
   }else{
    stall=true;
    await put("exec 5<>/dev/tcp/127.0.0.1/1080; printf '\\005\\001\\000\\005\\001\\000\\003\\017"+service+"\\001\\273' >&5");
    await wait(()=>sockets.size===2);
   }
   await api('qemu-proxy-revoke',{name,generation:gen});
   await wait(()=>sockets.size===0);
   await api('qemu-proxy-revoke',{name,generation:gen},409);
   assert.equal((await status()).approved_proxy,null);assert(!unexpected);assert.equal(calls,http?3:4);
   console.log(protocol,"denied wrong destination, upstream refusal, exact handshake and payload, stale rejection, revoke closed sockets");
   await api("qemu-action",{name,action:"stop"});
   await api('qemu-proxy-start',{name,ticket},409);
  } finally {for(const sock of sockets)sock.destroy();if(server.listening)server.close();}
 }
 await api("qemu-remove",{name});assert.deepEqual((await api("qemu-catalog")).vms,[]);
 success=true;
}finally{if(c.exitCode===null)c.kill("SIGTERM");const [code]=await done;assert.equal(code,0);assert(!fs.existsSync(s+"/.runtime-cleanup-required"));assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);if(success){fs.rmSync(b,{recursive:true});console.log("PASS proxy loss in both protocols, VM removed and owner clean");}else console.log("retained private fixture",b);}
