import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join} from "node:path";
import {createServer,connect} from "node:net";
import {createServer as tlsServer} from "node:tls";
const [dist,image]=process.argv.slice(2);
assert(process.platform==="darwin" && process.arch==="arm64");
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";assert.equal(basename(image),fp);
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-env-proof-")),h=b+"/home",s=b+"/s",name="lyra-qemu-envproof";
for(const p of [h,s])fs.mkdirSync(p,{mode:0o700});
const c=spawn(fs.realpathSync(dist)+"/Lyra.sh",["0"],{env:{HOME:h,LYRA_RUST_STATE:s,TMPDIR:b,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"},stdio:["ignore","pipe","inherit"]});
const done=once(c,"exit");let success=false;const sockets=new Set();let proxy,https,requests=0;
try{
 const l=createInterface({input:c.stdout});
 const line=await Promise.race([once(l,"line").then(x=>x[0]),done.then(()=>""),delay(10000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner ready");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 const api=async(op,extra={},status=200)=>{const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key},body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(120000)});const o=await r.json();assert.equal(r.status,status,op+" "+r.status+" "+(o.error??""));return o;};
 const status=async()=> (await api('qemu-catalog')).vms.find(v=>v.name===name);
 fs.mkdirSync(s+"/cache/images",{mode:0o700,recursive:true});execFileSync("/bin/cp",["-c",fs.realpathSync(image),s+"/cache/images/"+fp]);fs.chmodSync(s+"/cache/images/"+fp,0o600);
 await api("qemu-create",{name,projects:[],network:"offline",ssh:true});
 const environment={region:"utc",language:"utc",timezone:"tokyo"};
 await api("qemu-environment-save",{name,environment});assert.deepEqual((await status()).preferences.environment_pending,environment);
 await api("qemu-filter-save",{name,filter:{mode:"aliases",ip:true,mac:true,host:true,paths:true,literals:["synthetic-only"]}});
 assert.equal((await status()).preferences.filter.mode,"aliases");
 // Generate a test-only trust root for a fully local HTTPS fixture. No real
 // api.ipify.org request or private/production VM state is touched.
 const cnf=b+"/openssl.cnf",cert=b+"/cert.pem",keyfile=b+"/key.pem";
 fs.writeFileSync(cnf,"[req]\nprompt=no\ndistinguished_name=dn\nx509_extensions=ext\n[dn]\nCN=api.ipify.org\n[ext]\nsubjectAltName=DNS:api.ipify.org\nbasicConstraints=critical,CA:TRUE\nkeyUsage=critical,digitalSignature,keyEncipherment,keyCertSign\nextendedKeyUsage=serverAuth\n");
 execFileSync("/usr/bin/openssl",["req","-new","-x509","-newkey","rsa:2048","-nodes","-days","1","-config",cnf,"-keyout",keyfile,"-out",cert],{stdio:"ignore"});
 const track=socket=>{sockets.add(socket);socket.on("close",()=>sockets.delete(socket));socket.on("error",()=>{});};
 https=tlsServer({key:fs.readFileSync(keyfile),cert:fs.readFileSync(cert)},socket=>{
  track(socket);let text="";socket.on("data",data=>{text+=data.toString();if(text.includes("\r\n\r\n")){assert(text.startsWith("GET / HTTP/1.1"));requests++;socket.end("HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 12\r\nConnection: close\r\n\r\n203.0.113.42");}});
 });
 https.on("tlsClientError",()=>{});https.listen(0,"127.0.0.1");await once(https,"listening");
 proxy=createServer(socket=>{
  track(socket);let head=Buffer.alloc(0);
  const read=data=>{head=Buffer.concat([head,data]);const end=head.indexOf("\r\n\r\n");if(end<0)return;
   socket.off("data",read);assert(head.toString().startsWith("CONNECT api.ipify.org:443 HTTP/1.1\r\n"));
   const upstream=connect(https.address().port,"127.0.0.1",()=>{socket.write("HTTP/1.1 200 OK\r\n\r\n");if(head.length>end+4)upstream.write(head.subarray(end+4));socket.pipe(upstream);upstream.pipe(socket);});
   track(upstream);socket.on("close",()=>upstream.destroy());
  };socket.on("data",read);
 });
 proxy.listen(0,"127.0.0.1");await once(proxy,"listening");
 await api("qemu-network-save",{name,route:{protocol:"http",proxy_host:"127.0.0.1",proxy_port:proxy.address().port,policy:"upstream"}});
 await api("qemu-action",{name,action:"start"});
 const {terminal}=await api("qemu-console-open",{name});let cursor=0,out="";
 const read=async()=>{const r=await api("qemu-console-output",{name,terminal,cursor});cursor=r.cursor;out=(out+Buffer.from(r.output,"base64").toString()).slice(-8192)};
 const put=text=>api("qemu-console-input",{name,terminal,text:text+"\n"});
 const wait=async(f,ms=12000)=>{const end=Date.now()+ms;while(Date.now()<end){await read();if(await f())return;await delay(400)}throw Error("guest deadline "+out.slice(-300));};
 await wait(()=>/ubuntu@[^\r\n]*[$#]/.test(out),180000);
 const timezone=await status();console.log("Guest started, environment state",JSON.stringify({ready:timezone.ready,environment:timezone.preferences.environment,pending:timezone.preferences.environment_pending,error:timezone.preferences.environment_error}));
 await wait(async()=>{const v=await status();if(v.preferences.environment_error)throw Error(v.preferences.environment_error);return v.preferences.environment?.timezone==="tokyo";},90000);
 out="";await put("test \"$(timedatectl show -p Timezone --value)\" = Asia/Tokyo && printf '\\nENV_%s\\n' OK");
 await wait(()=>out.includes("\nENV_OK"));console.log("PASS saved stopped environment applied to running guest, timezone verified");
 out="";const ca=fs.readFileSync(cert).toString("base64");
 await put("printf '%s' '"+ca+"' | base64 -d | sudo tee /usr/local/share/ca-certificates/lyra-fixture.crt >/dev/null; sudo update-ca-certificates >/dev/null 2>&1; test -x /usr/bin/curl && printf '\\nCA_%s\\n' OK");
 await wait(()=>out.includes("\nCA_OK"),90000);
 await wait(async()=> (await status()).approved_proxy?.status==="listening",20000);
 const check=await api("qemu-network-check",{name});assert.deepEqual(check,{status:"online",ip:"203.0.113.42"});assert.equal(requests,1);
 await api("qemu-network-save",{name,route:null});assert.deepEqual(await api("qemu-network-check",{name}),{status:"offline",ip:null});
 await api("qemu-action",{name,action:"stop"});await api("qemu-remove",{name});success=true;
 console.log("PASS network external-IP check through real guest SSH and synthetic HTTPS proxy, offline check sends no network request");
}finally{
 for(const socket of sockets)socket.destroy();proxy?.close();https?.close();
 if(c.exitCode===null)c.kill("SIGTERM");const [code]=await done;assert.equal(code,0);assert(!fs.existsSync(s+"/.runtime-cleanup-required"));assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);
 if(success){fs.rmSync(b,{recursive:true});console.log("PASS disposable VM removed and owner clean");}
 else console.log("retained private test fixture",b);
}
