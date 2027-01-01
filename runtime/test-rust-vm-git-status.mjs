// Real offline ARM64 VM fixture; no installed runtime, external provider or network.
import {spawn,execFileSync} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {basename,join} from "node:path";
const [dist,image]=process.argv.slice(2),fp="ubuntu-24.04-minimal-cloudimg-arm64-20261211.img";
assert(process.platform==="darwin"&&process.arch==="arm64"&&dist&&image&&process.argv.length===4);
assert.equal(basename(image),fp);assert(fs.lstatSync(image).isFile());
const base=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-git-proof-")),home=join(base,"home"),state=join(base,"state"),name="lyra-qemu-gitproof",repo=join(home,"project"),otherPath=join(home,"other");
for(const p of [home,state,repo,otherPath])fs.mkdirSync(p,{mode:0o700});
const git=(...args)=>execFileSync("/usr/bin/git",["-C",repo,...args],{env:{HOME:home,PATH:"/usr/bin:/bin",GIT_CONFIG_NOSYSTEM:"1",GIT_CONFIG_GLOBAL:"/dev/null",GIT_ALLOW_PROTOCOL:""},stdio:"ignore"});
git("init","-q","--template=");
for(const n of ["visible.txt",".env","ignored-private.txt","deleted-private.txt"])fs.writeFileSync(join(repo,n),"synthetic initial\n");
fs.writeFileSync(join(repo,".lyraignore"),"ignored-private.txt\n");
git("add","--","visible.txt",".env","ignored-private.txt","deleted-private.txt",".lyraignore");
git("-c","user.name=Local","-c","user.email=test@invalid","-c","commit.gpgsign=false","commit","-qm","fixture");
for(const n of ["visible.txt",".env","ignored-private.txt","synthetic-private"])fs.writeFileSync(join(repo,n),"sensitive-fixture-content\n");
fs.unlinkSync(join(repo,"deleted-private.txt"));
const index=join(repo,".git/index"),indexBefore=fs.readFileSync(index),indexStamp=fs.statSync(index);
let child,exit,success=false;
console.log("fixture",base);
try{
 child=spawn(join(fs.realpathSync(dist),"Lyra.sh"),["0"],{env:{HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,PATH:"/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin",LYRA_RUST_VM_SHELL_PROPOSALS:"1",LYRA_RUST_HOST_SHELL:"1"},stdio:["ignore","pipe","inherit"]});
 exit=once(child,"exit");
 const line=await Promise.race([once(createInterface({input:child.stdout}),"line").then(x=>x[0]),exit.then(()=>""),delay(20000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner");
 const host=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(host)).text())[1];
 const api=async(op,extra={},expected=200,headers={})=>{
  const r=await fetch(host+"/api/project",{method:"POST",headers:{Origin:host,"Content-Type":"application/json","X-Lyra-Token":token,"X-Lyra-Owner":key,...headers},body:JSON.stringify({name:"",operation:op,...extra}),signal:AbortSignal.timeout(120000)});
  const o=await r.json();assert([expected].flat().includes(r.status),op+" "+r.status+" "+(o.error??""));return {status:r.status,...o};
 };
 // Strict malformed route validation must precede VM state checks.
 await api("worktree-create",{name,project:"0".repeat(16),path:"/"},400);
 fs.mkdirSync(join(state,"cache/images"),{mode:0o700,recursive:true});execFileSync("/bin/cp",["-c",fs.realpathSync(image),join(state,"cache/images",fp)]);fs.chmodSync(join(state,"cache/images",fp),0o600);
 const project=(await api("add",{path:repo})).key,other=(await api("add",{path:otherPath})).key;
 await api("share-project",{project,shared:true});await api("share-project",{project:other,shared:true});
 await api("qemu-create",{name,projects:[{key:project,mode:"read-only"}],network:"offline"});
 await api("qemu-filter-save",{name,filter:{mode:"aliases",ip:true,mac:true,host:true,paths:true,literals:["synthetic-private"]}});
 const catalog=await api("qemu-shell-proposal-start",{name,project});const binding=catalog.vms.find(v=>v.name===name).shell_proposal;
 assert.equal(binding.project,project);const {generation}=binding;assert(Number.isSafeInteger(generation));
 const {terminal}=await api("qemu-console-open",{name});let cursor=0,out="";
 const read=async()=>{const r=await api("qemu-console-output",{name,terminal,cursor});cursor=r.cursor;out+=Buffer.from(r.output,"base64").toString();fs.writeFileSync(join(base,"serial.log"),out,{mode:0o600});};
 const put=text=>api("qemu-console-input",{name,terminal,text});
 const view=(expected=200)=>api("qemu-shell-proposal-view",{name,generation},expected);
 let ready=false;const deadline=Date.now()+180000;
 while(Date.now()<deadline){await read();if(/ubuntu@[^\r\n]*[\$#]/.test(out)&&(await view([200,409])).status===200){ready=true;break;}await delay(500);}
 assert(ready,"mount witness or guest not ready");
 // A mount ACK and shell prompt can precede the udev mode change on the
 // proposal-only character device. Wait for the ordinary guest user's exact
 // device to be readable/writable and stable. Never open it as a probe, use
 // sudo, reconnect, or retry a submit whose receipt might be ambiguous.
 const portProbe=`P=/dev/virtio-ports/org.lyra.shell-proposal; good=0; for ((i=0;i<30;i++)); do if test -r "$P" && test -w "$P" && test -c "$P" && L=$(readlink -f "$P") && test "$(stat -Lc '%u' "$L")" = 0 && test "$(cat "/sys/class/virtio-ports/\${L##*/}/name")" = org.lyra.shell-proposal && D=$(stat -Lc '%t:%T' "$L") && test "$(cat "/sys/class/virtio-ports/\${L##*/}/dev")" = "$((16#\${D%:*})):$((16#\${D#*:}))"; then good=$((good+1)); else good=0; fi; if test "$good" = 2; then break; fi; sleep 1; done; if test "$good" = 2; then printf '\\nPORT_%s\\n' OK; else ls -lL "$P" 2>/dev/null; printf '\\nPORT_%s\\n' FAIL; fi`;
 await put(portProbe+"\n");
 const portDeadline=Date.now()+45000;
 while(Date.now()<portDeadline){await read();if(/(^|\n)PORT_(OK|FAIL)\r?\n/.test(out))break;await delay(250);}
 assert(/(^|\n)PORT_OK\r?\n/.test(out),"ordinary guest proposal port not ready");
 assert.equal((await view()).requests.length,0,"proposal scope changed before submit");
 const req=n=>String(n).padStart(32,"0"),spec={program:"git",args:["status","--short"],inputs:[]};
 const request=n=>JSON.stringify({version:1,op:"submit",request_id:req(n),spec});
 const query=JSON.stringify({version:1,op:"result",request_id:req(1)});
 await put("{ printf '%s\\n' '"+request(1)+"' '"+request(2)+"' '"+query+"'; read -r gate && printf '%s\\n' '"+query+"' '"+query+"'; } | /usr/local/sbin/lyra-mounts --shell-proposal-session; printf '\\nCLIENT_%s\\n' \"$?\"\n");
 let seen;const requestDeadline=Date.now()+30000;
 while(Date.now()<requestDeadline){
  await read();
  assert(!/"status":"(?:channel-unavailable|outcome-unknown|invalid-request)"/.test(out),"guest proposal transport rejected first exchange; no retry");
  seen=await view([200,409]);if(seen.status===200&&seen.requests.length===2&&out.includes('"status":"awaiting-owner"'))break;await delay(250);
 }
 assert.equal(seen?.status,200,"proposal scope unavailable after submit");
 assert.equal(seen.requests.length,2,"owner did not receive both unique drafts");assert.equal(seen.requests[0].status,"draft-not-executed");assert.deepEqual(seen.requests[0].spec,spec);
 const origin={project,vm:name,generation,request_id:req(1)};
 await api("host-command-prepare-vm",{...origin,project:other},409);await api("host-command-prepare-vm",{...origin,generation:generation+1},409);await api("host-command-prepare-vm",origin,403,{"X-Lyra-Owner":"wrong"});
 const review=await api("host-command-prepare-vm",origin);assert.equal(review.status,"awaiting_owner");assert.equal(review.review.sandbox.status_only,true);assert.equal(review.rememberable,false);
 const run={project,ticket:review.ticket,approval:"once",delivery:"text"};
 await api("host-command-run-vm",{...run,project:other},409);await api("host-command-run-vm",run,403,{"X-Lyra-Owner":"wrong"});
 const executed=await api("host-command-run-vm",run);assert.equal(executed.status,"complete",JSON.stringify(executed));assert.equal(executed.vm_delivery,"ready");assert(!executed.receipt);assert(executed.stdout.includes("partial"));assert(executed.stdout.includes(" M visible.txt"));assert(executed.stdout.includes("?? synthetic-private"));
 for(const n of [".env","ignored-private.txt","deleted-private.txt","sensitive-fixture-content",repo])assert(!executed.stdout.includes(n),n);
 await api("host-command-run-vm",run,409);await api("host-command-prepare-vm",origin,409);
 assert.deepEqual(fs.readFileSync(index),indexBefore);const after=fs.statSync(index);assert.equal(after.ino,indexStamp.ino);assert.equal(after.mtimeMs,indexStamp.mtimeMs);
 const second=await api("host-command-prepare-vm",{...origin,request_id:req(2)});assert.equal(second.rememberable,false);
 await api("host-command-run-vm",{project,ticket:second.ticket,approval:"always",delivery:"text"},409);
 // No persistent authorization or automatic execution was created.
 assert.equal((await api("host-command-rules-list",{project})).rules.length,0);
 await put("read-status\n");const finish=Date.now()+15000;
 while(Date.now()<finish){await read();if(/(^|\n)CLIENT_0\r?\n/.test(out))break;await delay(200);}
 assert(/(^|\n)CLIENT_0\r?\n/.test(out));
 const receipts=out.replaceAll("\x1b[?2004l\r","").split(/\r?\n/).filter(l=>l.startsWith('{"execution_supported":')).map(l=>JSON.parse(l));
 const received=receipts.find(r=>r.status==="owner-result");assert(received);assert.equal(received.request_id,req(1));assert.equal(received.outcome,"succeeded");assert(received.owner_text.includes("visible.txt"));assert(received.owner_text.includes("[DATA_1]"));
 for(const n of [".env","ignored-private.txt","deleted-private.txt","synthetic-private","sensitive-fixture-content",repo])assert(!received.owner_text.includes(n),n);
 await api("qemu-shell-proposal-dismiss",{name,generation,request_id:req(2)});
 await api("qemu-shell-proposal-revoke",{name,generation});await api("qemu-action",{name,action:"stop"});await api("qemu-remove",{name});assert.deepEqual((await api("qemu-catalog")).vms,[]);
 console.log("PASS fixed Git status: read-only repo, exact one-use VM approval, no private/deleted paths or raw receipt, real Lyra Filter result, no index writes, invalid scope/replay/always denied");success=true;
}finally{
 if(child){if(child.exitCode===null)child.kill("SIGTERM");assert.equal((await exit)[0],0);assert(!fs.existsSync(join(state,".runtime-cleanup-required")));assert.deepEqual(fs.readdirSync(join(state,"host-runtime")),[]);}
 if(success)fs.rmSync(base,{recursive:true});else console.error("Retained private Git status fixture:",base);
}
