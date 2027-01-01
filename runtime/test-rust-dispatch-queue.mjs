// One private owner and same-user local handoff bridge. No VM, SDK or model.
import {spawn} from "node:child_process";
import fs from "node:fs";
import {once} from "node:events";
import {createInterface} from "node:readline";
import assert from "node:assert/strict";
import {setTimeout as delay} from "node:timers/promises";
import {tmpdir} from "node:os";
import {join} from "node:path";
import http from "node:http";
assert(process.argv.length===3,"pass a clean dist path");
const launcher=fs.realpathSync(process.argv[2]+"/Lyra.sh");
const base=fs.mkdtempSync(join(fs.realpathSync(tmpdir()),"lyra-dq-"));
const home=base+"/home",state=base+"/state",project=home+"/sample",trust=base+"/trust";
for(const path of [home,state,project,trust])fs.mkdirSync(path,{mode:0o700});
let child,exit,success=false,bridgeToken;
async function start(){
 child=spawn(launcher,["0"],{env:{HOME:home,LYRA_RUST_STATE:state,LYRA_RUST_DISPATCH_TRUST_DIR:trust,
 PATH:"/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin",TMPDIR:base},stdio:["ignore","pipe","inherit"]});
 exit=once(child,"exit");
 const line=await Promise.race([once(createInterface({input:child.stdout}),"line").then(x=>x[0]),exit.then(()=>""),delay(10000,"",{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([0-9a-f]{64})$/.exec(line);assert(m,"No clean owner ready");
 const url=m[1],key=m[2],token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())[1];
 const cap=trust+"/dispatch-capability.json";
 for(let i=0;i<100&&!fs.existsSync(cap);i++)await delay(50);
 const fresh=JSON.parse(fs.readFileSync(cap,"utf8")).token;
 assert(/^[a-f0-9]{64}$/.test(fresh));if(bridgeToken)assert.notEqual(bridgeToken,fresh);bridgeToken=fresh;
 return async(operation,extra={},expected=200)=>{
  const response=await fetch(url+"/api/project",{method:"POST",headers:{Origin:url,"X-Lyra-Token":token,"X-Lyra-Owner":key,"Content-Type":"application/json"},body:JSON.stringify({name:"",operation,...extra}),signal:AbortSignal.timeout(10000)});
  const body=await response.json();assert.equal(response.status,expected,operation+" "+body.error);return body;
 };
}
function bridge(body,expected=200,token=bridgeToken){
 return new Promise((resolve,reject)=>{
  const raw=JSON.stringify(body);
  const req=http.request({socketPath:trust+"/dispatch.sock",path:"/api/dispatch-queue",method:"POST",headers:{
   Host:"localhost","Content-Type":"application/json","Content-Length":Buffer.byteLength(raw),"X-Lyra-Dispatch":token},timeout:10000},res=>{
   let text="";res.on("data",b=>text+=b);
   res.on("end",()=>{try{const data=JSON.parse(text);assert.equal(res.statusCode,expected,body.op+" "+data.error);resolve(data);}catch(e){reject(e);}});
  });
  req.on("timeout",()=>req.destroy(new Error("bridge timed out")));req.on("error",reject);req.end(raw);
 });
}
async function stop(){
 if(!child)return;
 if(child.exitCode===null)child.kill("SIGTERM");
 const [code]=await exit;child=null;assert.equal(code,0);
 assert.deepEqual(fs.readdirSync(trust),[]);
 assert.deepEqual(fs.readdirSync(state+"/host-runtime"),[]);
 assert(!fs.existsSync(state+"/.runtime-cleanup-required"));
}
try{
 let api=await start();
 const {key}=await api("add",{path:project});await api("share-project",{project:key,shared:true});
 const owner=(request,expected=200)=>api("dispatch-queue",{request},expected);
 const bind={op:"bind-parent",project:key,parent:"leader",expected_revision:0};
 await bridge(bind,409);
 await bridge({op:"scopes",project:key},409);
 let r=await owner(bind), scope=r.parent_scope.scope, revision=r.revision;
 assert.equal(r.execution_supported,false);assert.equal(r.parent_scope.active_limit,4);
 const common={project:key,scope};
 const create=()=>bridge({op:"create",...common,expected_revision:revision,title:"Review",prompt:"Synthetic review only",reasoning:"medium"});
 const ids=[];
 for(let i=0;i<4;i++){r=await create();revision=r.revision;ids.push(r.task.id);assert.equal(r.task.state,"pending-handoff");}
 r=await bridge({op:"create",...common,expected_revision:revision,title:"Extra",prompt:"Synthetic",reasoning:"high"},409);
 assert.equal(r.active,4);assert.equal(r.limit,4);
 r=await owner({op:"archive",...common,expected_revision:revision,task:ids[0]});revision=r.revision;assert.equal(r.parent_scope.active_count,3);
 r=await create();revision=r.revision;assert.equal(r.parent_scope.active_count,4);
 await owner({op:"claim",...common,expected_revision:revision,task:ids[1]},409);
 r=await bridge({op:"claim",...common,expected_revision:revision,task:ids[1]});revision=r.revision;assert.equal(r.task.state,"handoff-claimed");const receipt=r.receipt;
 assert(/^[a-f0-9]{64}$/.test(receipt));assert(!fs.readFileSync(state+"/clean-dispatch.json","utf8").includes(receipt));
 await bridge({op:"report",...common,expected_revision:revision,task:ids[1],receipt:"0".repeat(64),summary:"not accepted"},409);
 r=await bridge({op:"report",...common,expected_revision:revision,task:ids[1],receipt,summary:"Synthetic adapter receipt"});revision=r.revision;assert.equal(r.task.state,"completion-reported");assert.equal(r.parent_scope.active_count,3);assert.equal(r.execution_supported,false);
 await bridge({op:"report",...common,expected_revision:revision,task:ids[1],receipt,summary:"duplicate"},409);
 r=await bridge({op:"new-task",...common,expected_revision:revision,previous:ids[1],title:"Next",prompt:"Another pending handoff",reasoning:"high"});revision=r.revision;assert.equal(r.task.previous,ids[1]);assert.equal(r.task.reasoning,"high");
 r=await bridge({op:"cancel",...common,expected_revision:revision,task:r.task.id});revision=r.revision;assert.equal(r.parent_scope.active_count,3);
 r=await owner({op:"bind-parent",project:key,parent:"other",expected_revision:revision});revision=r.revision;const other=r.parent_scope.scope;
 await bridge({op:"status",project:key,scope:other,task:ids[1]},409);
 await bridge({op:"list",...common},403,"0".repeat(64));
 const before=await owner({op:"list",...common});
 assert(!JSON.stringify(before).includes(receipt));
 await stop();api=await start();
 const after=await api("dispatch-queue",{request:{op:"list",...common}});assert.deepEqual(after,before);
 await stop();success=true;console.log("OK: owner-bound scope, trusted local handoff, active-only limit, one-use receipt, durable reopen, no execution");
}finally{
 if(child)await stop();
 if(success)fs.rmSync(base,{recursive:true});
 else console.error("Retained private dispatch fixture",base);
}
