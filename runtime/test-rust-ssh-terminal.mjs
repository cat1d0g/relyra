import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join} from "node:path";
// Opt-in real SSH terminal proof; one disposable offline VM, pinned base,
// harmless guest printf only. No installed state or actual user VM.
const [dist,image]=process.argv.slice(2);
assert(process.platform==="darwin" && process.arch==="arm64");
assert(dist && image && process.argv.length===4);
const fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert(basename(image)===fp && fs.lstatSync(image).isFile());
const b=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"relyra-ssh-terminal-proof-")),h=b+"/home",s=b+"/s",name="lyra-qemu-sshterminalproof";
for(const p of [h,s])fs.mkdirSync(p,{mode:0o700});
const c=spawn(fs.realpathSync(dist)+"/Lyra.sh",["0"],{env:{HOME:h,LYRA_RUST_STATE:s,TMPDIR:b,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin"},stdio:["ignore","pipe","inherit"]});
const done=once(c,"exit");let success=false;console.log("fixture",b);
try{
 const l=createInterface({input:c.stdout});
 const line=await Promise.race([once(l,"line").then(x=>x[0]),done.then(()=>""),delay(10000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m);
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 const api=async(op,extra={},status=200)=>{const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key},body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(120000)});const o=await r.json();assert.equal(r.status,status,op+" "+r.status+" "+(o.error??""));return o};
 fs.mkdirSync(s+"/cache/images",{mode:0o700,recursive:true});execFileSync("/bin/cp",["-c",fs.realpathSync(image),s+"/cache/images/"+fp]);fs.chmodSync(s+"/cache/images/"+fp,0o600);
 assert.equal((await api("qemu-catalog")).capabilities.ssh_terminal,true);
 await api("qemu-create",{name,projects:[],network:"offline",ssh:true});
 await api("qemu-action",{name,action:"start"});
 const serial=(await api("qemu-console-open",{name})).terminal;
 let info;const deadline=Date.now()+180000;
 while(Date.now()<deadline){
  info=(await api("qemu-ssh-info",{name,verify:true})).local_ssh;
  if(info.state==="ready")break;await delay(1000);
 }
 assert.equal(info?.state,"ready");
 const {terminal}=await api("qemu-ssh-terminal-open",{name});assert.notEqual(terminal,serial);
 let cursor=0,out="";
 const read=async()=>{const r=await api("qemu-console-output",{name,terminal,cursor});cursor=r.cursor;out=(out+Buffer.from(r.output,"base64").toString()).slice(-8192)};
 const promptDeadline=Date.now()+15000;
 while(Date.now()<promptDeadline){await read();if(/ubuntu@[^\r\n]*[$#]/.test(out))break;await delay(250)}
 assert(/ubuntu@[^\r\n]*[$#]/.test(out),"SSH did not reach an authenticated guest shell");
 assert(/ubuntu@sshterminalproof[:\s]/.test(out),"guest default hostname should be the short VM name");
 assert(!/(?:^|\r?\n)(?:[A-Za-z0-9._-]+ login:|Password:) *$/im.test(out),"unexpected login prompt");
 await api("qemu-console-input",{name,terminal,text:"printf '\\nRELYRA_SSH_TERMINAL_%s\\n' OK\r"});
 const inputDeadline=Date.now()+10000;
 while(Date.now()<inputDeadline){await read();if(out.includes("RELYRA_SSH_TERMINAL_OK"))break;await delay(250)}
 assert(out.includes("RELYRA_SSH_TERMINAL_OK"),"SSH terminal did not echo executed guest marker");
 console.log("authenticated shell, interactive bytes and guest output verified");
 await api("qemu-ssh-terminal-close",{name,terminal});
 await api("qemu-console-output",{name,terminal,cursor},409);
 await api("qemu-console-input",{name,terminal,text:"\r"},409);
 await api("qemu-console-output",{name,terminal:serial,cursor:0});
 await api("qemu-ssh-terminal-open",{name});
 // Deliberately leave SSH terminal open during VM shutdown.
 await api("qemu-action",{name,action:"stop"});
 await api("qemu-remove",{name});
 assert.deepEqual((await api("qemu-catalog")).vms,[]);
 console.log("stale ticket fenced, Paseo serial retained, open terminal shut down with VM");
 success=true;
}finally{
 if(c.exitCode===null)c.kill("SIGTERM");
 const [code]=await done;assert.equal(code,0);
 assert(!fs.existsSync(s+"/.runtime-cleanup-required"));
 assert.deepEqual(fs.readdirSync(s+"/host-runtime"),[]);
 if(success){fs.rmSync(b,{recursive:true});console.log("owner exit 0, clean fixture removed")}else console.log("retained private fixture",b);
}
