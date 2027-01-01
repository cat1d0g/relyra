// Disposable sealed launcher, direct-child grants and exact argument binding.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {mkdtempSync,mkdirSync,realpathSync,existsSync,readdirSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
const launcher=join(realpathSync(process.argv[2]),'Lyra.sh');
const base=mkdtempSync(join(realpathSync('/tmp'),'lyra-member-grant-'));
const home=join(base,'home'),state=join(base,'state'),mcp=join(base,'mcp'),project=join(home,'project');
for(const p of [home,state,mcp,project])mkdirSync(p,{mode:0o700});
let child,exit,passed=false;
async function start(enabled){
 child=spawn(launcher,['0'],{env:{HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,PATH:join(home,'approved tools')+':/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin',...(enabled?{LYRA_RUST_HOST_SHELL:'1',LYRA_RUST_MCP_TRUST_DIR:mcp}:{})},stdio:['ignore','pipe','inherit']});
 exit=once(child,'exit');const line=await Promise.race([once(createInterface({input:child.stdout}),'line').then(v=>v[0]),exit.then(()=>''),delay(20000,'',{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line);assert(m);
 const [,url,key]=m,token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())?.[1];assert(token);
 return async(operation,extra={},ok=true,headers={})=>{const response=await fetch(url+'/api/project',{method:'POST',headers:{Origin:url,'X-Lyra-Token':token,'X-Lyra-Owner':key,'Content-Type':'application/json',...headers},body:JSON.stringify({name:'',operation,...extra}),signal:AbortSignal.timeout(10000)});const body=await response.json();
 if(ok==='race'){
   assert([200,409].includes(response.status),operation+' '+response.status);
   return {code:response.status,body};
 }
 assert.equal(response.ok,ok,operation+' '+response.status+' '+(body.error??''));return body;};
}
async function stop(){if(child.exitCode===null)child.kill('SIGTERM');const [code]=await exit;child=null;assert.equal(code,0);assert(!existsSync(join(state,'.runtime-cleanup-required')));assert.deepEqual(readdirSync(mcp),[]);}
import {writeFileSync,symlinkSync,linkSync,chmodSync} from "node:fs";

import {execFileSync} from "node:child_process";

try{
 const api=await start(true);
 const p=(await api('add',{path:project})).key;
 const call=(op,data,ok=true)=>api('host-command-'+op,{project:p,...data},ok);
 const prepare=(program,args=[],inputs=[],ok=true)=>call('prepare',{spec:{program,args,inputs}},ok);
 const run=async(program,args=[],inputs=[])=>{
   const {ticket,review}=await prepare(program,args,inputs);const r=await call('run',{ticket});
   await call('run',{ticket},false);return {r,review};
 };
 const dir=join(home,'approved tools'),bin=join(dir,'bin'),data=join(dir,'nested'),outside=join(home,'outside.txt');
 for(const d of [dir,bin,data])mkdirSync(d,{mode:0o700});
 writeFileSync(outside,'OUTSIDE',{mode:0o600});writeFileSync(join(data,'value.txt'),'tree-data',{mode:0o600});
 writeFileSync(join(data,'.env'),'PRIVATE',{mode:0o600});writeFileSync(join(data,'private.key'),'PRIVATE',{mode:0o600});
 symlinkSync(outside,join(data,'outside-link'));
 const parent=join(bin,'parent'),helper=join(bin,'helper');
 execFileSync('/usr/bin/cc',['-x','c','-','-o',parent],{input:`
 #include <unistd.h>
 #include <stdio.h>
 #include <sys/wait.h>
 int main(int argc,char **argv){
   if(argc!=2)return 4;
   pid_t child=fork();if(child==0){execlp("helper","helper",argv[1],(char*)0);_exit(5);}
   int status=0;
   if(child<0||waitpid(child,&status,0)<0||!WIFEXITED(status))return 6;
   return WEXITSTATUS(status);
 }
 `});
 execFileSync('/usr/bin/cc',['-x','c','-','-o',helper],{input:`
 #include <stdio.h>
 int main(int argc,char **argv){if(argc!=2)return 4;FILE *f=fopen(argv[1],"r");if(!f)return 5;int c;while((c=fgetc(f))!=EOF)putchar(c);return 0;}
 `});
 for(const executable of [parent,helper])chmodSync(executable,0o700);
 const req={project:p,path:dir,rights:{read:true,write:false,execute:true},saved:true};
 const legacy=await api('toolchain-request',{...req,directory_members:true});await api('toolchain-approve',{project:p,id:legacy.request.id});
 await prepare(parent,[join(data,'value.txt')],[],false);
 const before=await run('/bin/cat',[join(data,'value.txt')]);assert.equal(before.r.status,'failed');
 assert(!before.review.sandbox.toolchain_roots);
 console.log('OK old direct-member grant does not expose a recursive scope or real executable');
 for(const path of [home,project,state,mcp,join(data,'.env')])await api('toolchain-request',{...req,path,directory_tree:true},false);
 await api('toolchain-request',{...req,rights:{...req.rights,write:true},directory_tree:true},false);
 const pending=await api('toolchain-request',{...req,directory_tree:true,reuse:true});
 assert.equal(pending.status,'awaiting_owner');assert.equal(pending.request.directory_tree,true);
 await prepare(parent,[join(data,'value.txt')],[],false);
 await api('toolchain-approve',{project:p,id:pending.request.id});
 const g=pending.request.id;
 const good=await run(parent,[join(data,'value.txt')]);
 assert.equal(good.r.stdout,'tree-data',JSON.stringify(good.r));
 assert.equal(good.review.program.path,parent);
 assert.equal(good.review.sandbox.toolchain_roots.length,1);
 assert.equal(good.review.sandbox.toolchain_roots[0].grant,g);
 assert.equal(good.review.sandbox.toolchain_roots[0].path,dir);
 assert(good.review.sandbox.path.split(':').includes(bin));
 for(const f of [outside,join(data,'outside-link'),join(data,'.env'),join(data,'private.key')]){
   const bad=await run(parent,[f]);assert.equal(bad.r.status,'failed',JSON.stringify(bad.r));assert.equal(bad.r.stdout,'');
 }
 const badWrite=await run('/bin/sh',['-c','printf bad > "$1"','fixture',join(data,'value.txt')]);
 assert.equal(badWrite.r.status,'failed');
 assert.equal((await run(parent,[join(data,'value.txt')])).r.stdout,'tree-data');
 console.log('OK actual original program and child helper via filtered PATH; private names, outside, symlink escape and writes denied');
 const pendingPlan=await prepare(parent,[join(data,'value.txt')]);
 await api('toolchain-revoke',{project:p,id:g});
 await call('run',{ticket:pendingPlan.ticket},false);
 await prepare(parent,[join(data,'value.txt')],[],false);
 console.log('OK revoke invalidates exact prepared plan and subsequent direct executable');
 const once=await api('toolchain-request',{...req,saved:false,directory_tree:true});await api('toolchain-approve',{project:p,id:once.request.id});
 const sequence={steps:[{program:parent,args:[join(data,'value.txt')],inputs:[]},{program:parent,args:[join(data,'value.txt')],inputs:[]}]};
 const plan=await call('prepare',{spec:sequence});const both=await call('run',{ticket:plan.ticket});assert.equal(both.status,'complete',JSON.stringify(both));assert.equal(both.stdout,'tree-data');
 await prepare(parent,[join(data,'value.txt')],[],false);
 console.log('OK one-time recursive approval applies to one exact multi-step plan, then expires');
 await stop();passed=true;
}finally{if(child)await stop();if(passed||!existsSync(join(state,'.runtime-cleanup-required')))rmSync(base,{recursive:true});}
