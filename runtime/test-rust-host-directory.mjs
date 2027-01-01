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
 const call=(op,data,ok=true,h)=>api('host-command-'+op,{project:p,...data},ok,h);
 const prepare=(program,args=[],inputs=[],ok=true)=>call('prepare',{spec:{program,args,inputs}},ok);
 const run=async(...spec)=>{const {ticket}=await prepare(...spec);assert(ticket);const r=await call("run",{ticket});await call("run",{ticket},false);assert.equal(r.retry,false);return r};
 const grant=async(path,read,write=false,execute=false,saved=false,directory_members=read)=>{
  const {request:{id}}=await api("toolchain-request",{project:p,path,saved,directory_members,rights:{read,write,execute}});
  await api("toolchain-approve",{project:p,id});return id;
 };
 const dir=join(home,'approved tools');
 mkdirSync(dir,{mode:0o700});
 const a=join(dir,'a file'),b=join(dir,'b'),tool=join(dir,'printer');
 const write=(path,data)=>writeFileSync(path,data,{mode:0o600});
 write(a,'A');write(b,'B');write(join(dir,'private.key'),'not approved');
 write(join(dir,'.env'),'not approved');
 write(join(dir,'linked'),'not approved');
 linkSync(join(dir,'linked'),join(dir,'other'));
 symlinkSync(b,join(dir,'symlink'));
 mkdirSync(join(dir,'nested'),{mode:0o700});
 write(join(dir,'nested','file'),'not approved');
 execFileSync('/usr/bin/cc',['-x','c','-','-o',tool],{input:`
 #include <stdio.h>
 int main(int argc,char **argv){
   if(argc!=5)return 4;
   if(fopen(argv[4],"r"))return 5;
   FILE *f=fopen(argv[1],"r");
   if(!f)return 6;
   printf("%c|%s|%s",fgetc(f),argv[2],argv[3]);
   return 0;
 }`});
 chmodSync(tool,0o700);
 const resolve={project:p,program:'printer'};
 await api('toolchain-resolve',resolve,false,{'X-Lyra-Owner':'wrong'});
 await api('toolchain-resolve',{...resolve,program:'../printer'},false);
 const proposed=await api('toolchain-resolve',resolve);
 assert.equal(proposed.path,tool);assert.equal(proposed.status,'suggested');
 assert.deepEqual((await api('toolchain-list',{project:p})).grants,[]);
 await prepare(tool,[],[],false);
 console.log('PASS custom launcher PATH, proposal only, no implicit grants');
 const key=id=>'grant:'+id+'/';
 const cat='/bin/cat';
 const legacy=key(await grant(dir,true,false,false,false,false));await prepare(cat,['input0'],[legacy+'b'],false);
 const read=key(await grant(dir,true));
 await prepare(read+'printer',[],[],false);
 for(const bad of ['','.', '..', '../b', '/b', 'nested', 'nested/file','.env','private.key','linked','symlink']){
   await prepare(cat,['input0'],[read+bad],false);
 }
 const w=key(await grant(dir,false,true));
 await prepare(cat,['input0'],[w+'b'],false);
 const both=[read+'a file',read+'b'];
 const plan=await prepare(cat,[a,b,a],both);
 assert.deepEqual(plan.review.args,['input0','input1','input0']);
 assert.deepEqual(plan.review.inputs.map(row=>row.path),[a,b]);
 const result=await call('run',{ticket:plan.ticket});
 assert.equal(result.stdout,'ABA',JSON.stringify(result));
 await prepare(cat,[a],both,false);
 const permit=key(await grant(dir,true,false,true));
 const external=await run(permit+'printer',[a,'','--literal='+a,b],[permit+'a file']);
 assert.equal(external.stdout,'A||--literal='+a,JSON.stringify(external));
 await prepare(permit+'printer',[],[],false);
 const saved=await grant(dir,true,false,false,true);
 const input=[key(saved)+'b'];
 const stale=await prepare(cat,[b],input);
 write(b,'C');
 await call('run',{ticket:stale.ticket},false);
 assert.equal((await run(cat,[b],input)).stdout,'C');
 const revoked=await prepare(cat,[b],input);
 await api('toolchain-revoke',{project:p,id:saved});
 await call('run',{ticket:revoked.ticket},false);
 await prepare(cat,[b],input,false);
 await stop();passed=true;
 console.log('OK directory member grants, exact argv, isolated siblings, denied paths/rights, mutation, once and revoke');
}finally{if(child)await stop();if(passed||!existsSync(join(state,'.runtime-cleanup-required')))rmSync(base,{recursive:true});}
