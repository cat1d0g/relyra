// Real owner and actual sandbox. All inputs are disposable and local.
import assert from 'node:assert/strict';
import {spawn} from 'node:child_process';
import {once} from 'node:events';
import {createInterface} from 'node:readline';
import {mkdtempSync,mkdirSync,realpathSync,existsSync,readdirSync,rmSync} from 'node:fs';
import {join} from 'node:path';
import {setTimeout as delay} from 'node:timers/promises';
const launcher=join(realpathSync(process.argv[2]),'Lyra.sh');
const base=mkdtempSync(join(realpathSync('/tmp'),'lyra-owner-plans-'));
const home=join(base,'home'),state=join(base,'state'),mcp=join(base,'mcp'),project=join(home,'project');
for(const p of [home,state,mcp,project])mkdirSync(p,{mode:0o700});
let child,exit,passed=false;
async function start(enabled){
 child=spawn(launcher,['0'],{env:{HOME:home,LYRA_RUST_STATE:state,TMPDIR:base,PATH:'/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin',...(enabled?{LYRA_RUST_HOST_SHELL:'1',LYRA_RUST_MCP_TRUST_DIR:mcp}:{})},stdio:['ignore','pipe','inherit']});
 exit=once(child,'exit');const line=await Promise.race([once(createInterface({input:child.stdout}),'line').then(v=>v[0]),exit.then(()=>''),delay(20000,'',{ref:false})]);
 const m=/^Lyra Runtime: (http:\/\/127\.0\.0\.1:\d+)#owner=([a-f0-9]{64})$/.exec(line);assert(m);
 const [,url,key]=m,token=/name="lyra-token" content="([a-f0-9]{64})"/.exec(await(await fetch(url)).text())?.[1];assert(token);
 return async(operation,extra={},ok=true,headers={})=>{const response=await fetch(url+'/api/project',{method:'POST',headers:{Origin:url,'X-Lyra-Token':token,'X-Lyra-Owner':key,'Content-Type':'application/json',...headers},body:JSON.stringify({name:'',operation,...extra}),signal:AbortSignal.timeout(65000)});const body=await response.json();
 if(ok==='race'){
   assert([200,409].includes(response.status),operation+' '+response.status);
   return {code:response.status,body};
 }
 assert.equal(response.ok,ok,operation+' '+response.status+' '+(body.error??''));return body;};
}
async function stop(){if(child.exitCode===null)child.kill('SIGTERM');const [code]=await exit;child=null;assert.equal(code,0);assert(!existsSync(join(state,'.runtime-cleanup-required')));assert.deepEqual(readdirSync(mcp),[]);}
import {writeFileSync} from 'node:fs';
try {
 const api = await start(true);
 const p = (await api('add',{path:project})).key;
 const call = (op,data,ok=true,h)=>api('host-command-'+op,{project:p,...data},ok,h);
 const prepare = (steps,ok=true)=>call('prepare',{spec:{steps}},ok);
 const execute = async steps=>{
   const {ticket}=await prepare(steps);
   const result=await call('run',{ticket});
   assert.equal(result.retry,false);
   await call('run',{ticket},false);
   return result;
 };
 const step = (program,args=[],inputs=[])=>({program,args,inputs});
 const cat = (...inputs)=>step('/bin/cat',inputs.map((_,i)=>'input'+i),inputs);
 const file=join(project,'visible.txt');
 const outside=join(home,'restricted');
 writeFileSync(file,'a\na\nb\n');
 writeFileSync(outside,'secret',{mode:0o600});
 const original=cat('visible.txt');
 const combine=[original,step('/usr/bin/uniq',['input0'],['step:1']),cat('step:2','step:1')];
 for(const invalid of [[original],Array(7).fill(original),[cat('step:1'),original],
   [original,cat('step:2')],[original,cat('step:0')],[original,cat('step:01')],
   [original,step('step:1')],[original,cat('.env')]]) await prepare(invalid,false);
 await call('prepare',{spec:{steps:combine,...original}},false);
 let {ticket,review}=await prepare(combine);
 assert.deepEqual(review.steps[1].inputs,[{source:'step stdout',step:1,alias:'input0'}]);
 assert.deepEqual(review.limits,{seconds_per_step:8,bytes_per_step:65536});
 assert.equal(review.steps[2].program.path,'/bin/cat');
 await call('run',{ticket},false,{'X-Lyra-Owner':'wrong'});
 assert.equal((await call('cancel',{ticket})).status,'cancelled');
 await call('run',{ticket},false);
 const success=await execute(combine);
 assert.equal(success.stdout,'a\nb\na\na\nb\n');
 assert.equal(success.total_steps,3);
 assert.deepEqual(success.steps.map(s=>s.status),Array(3).fill('complete'));
 assert(success.receipt);
 const receipt='stdout:'+success.receipt;
 await prepare([cat(receipt),cat(receipt)],false);
 assert.equal((await execute([cat(receipt),cat('step:1')])).stdout,success.stdout);
 await prepare([cat(receipt),cat('step:1')],false);
 const empty=await execute([step('/bin/cat'),cat('step:1','visible.txt')]);
 assert.equal(empty.stdout,'a\na\nb\n');
 console.log('OK review, explicit edges, empty bytes, receipt, no replay');
 const grant=async saved=>{
   const {request:{id}}=await api('toolchain-request',{project:p,path:outside,saved,rights:{read:true,write:false,execute:false}});
   await api('toolchain-approve',{project:p,id});
   return 'grant:'+id;
 };
 const onceGrant=await grant(false);
 await prepare([cat(onceGrant),cat(onceGrant)],false);
 ({ticket}=await prepare([cat(onceGrant),original]));
 writeFileSync(file,'changed');
 await call('run',{ticket},false);
 const denied=await execute([cat(onceGrant),step('/bin/cat',['input0']),original]);
 assert.equal(denied.status,'failed');
 assert.equal(denied.steps.length,2);
 assert(!JSON.stringify(denied).includes('secret'));
 assert(!denied.receipt);
 await prepare([cat(onceGrant),original],false);
 const saved=await grant(true);
 const twice=[cat(saved),cat('step:1',saved)];
 assert.equal((await execute(twice)).stdout,'secretsecret');
 ({ticket}=await prepare([original,cat(saved)]));
 await api('toolchain-revoke',{project:p,id:saved.slice(6)});
 await call('run',{ticket},false);
 const deniedPath=await execute([original,step('/bin/cat',[outside]),original]);
 assert.equal(deniedPath.status,'failed');
 assert.equal(deniedPath.steps.length,2);
 assert(!JSON.stringify(deniedPath).includes('secret'));
 console.log('OK stale final input invalidates whole plan, grants, no ambient inputs, no advance after failure');
 const sleeping=[original,step('/bin/sleep',['12']),original];
 ({ticket}=await prepare(sleeping));
 const pending=call('run',{ticket});
 await delay(750);
 await call('stop',{ticket:'wrong'},false);
 assert.equal((await call('stop',{ticket})).status,'cancelled');
 const cancelled=await pending;
 assert.equal(cancelled.status,'cancelled');
 assert.equal(cancelled.steps.length,2);
 assert(!cancelled.receipt);
 await call('stop',{ticket},false);
 await call('run',{ticket},false);
 for(const [status,steps] of [['output_limit',[original,step('/usr/bin/yes'),original]],['timeout',sleeping]]){
   const stopped=await execute(steps);
   assert.equal(stopped.status,status);
   assert.equal(stopped.steps.length,2);
   assert(!stopped.receipt);
   assert(stopped.stdout.length<=65536);
 }
 assert.equal((await execute([original,cat('step:1')])).stdout,'changed');
 await stop();
 passed=true;
 console.log('OK exact stop, timeout, output limit and fresh launch');
} finally {
 if(child)await stop();
 if(passed||!existsSync(join(state,'.runtime-cleanup-required')))rmSync(base,{recursive:true});
}
