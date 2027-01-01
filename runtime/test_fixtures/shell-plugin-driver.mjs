// Test driver only. Node runs with no network or child-process permission.
// The unchanged plugin's one fixed request is transported over private pipes;
// the Rust test forwards it only to its own ephemeral native HTTP listener.
import http from 'node:http';
import {EventEmitter} from 'node:events';
import {createInterface} from 'node:readline';
import {registerHooks,syncBuiltinESMExports} from 'node:module';
import {shellRows,inChat} from './shell-approval.mjs';
let where='start';
const check=(condition,step)=>{where=step;if(!condition)throw Error('fixture assertion');};
const lines=createInterface({input:process.stdin,terminal:false});
const it=lines[Symbol.asyncIterator]();
const next=async()=>{const {value,done}=await it.next();if(done||value.length>8192)throw Error('fixture frame');return JSON.parse(value);};
const send=x=>process.stdout.write(JSON.stringify(x)+'\n');
async function ask(x){send(x);return await next();}
try{
 check(process.permission?.has('net')===false && process.permission.has('child')===false,'node-denied-real-net-and-child');
 const init=await next();check(init.phase==='allow'||init.phase==='deny','mode');
 registerHooks({resolve(spec,ctx,res){
   if(spec==='@getpaseo/plugin')return{url:new URL('./paseo-rpc.mjs',import.meta.url).href,shortCircuit:true};
   if(spec==='../shared/delegation-ui'&&ctx.parentURL?.endsWith('/server/delegation-ui.ts'))
     return{url:new URL('./shared/delegation-ui.ts',import.meta.url).href,shortCircuit:true};
   return res(spec,ctx);
 }});
 let requests=0;
 http.request=(opts,cb)=>{
   check(opts.hostname==='127.0.0.1'&&opts.port===8765&&opts.path==='/api/paseo-command'&&opts.method==='POST'&&opts.agent===false,'plugin-fixed-route');
   const req=new EventEmitter();
   req.end=body=>{(async()=>{
     check(body.length<4096&&opts.headers['Content-Length']===Buffer.byteLength(body)&&opts.headers['Content-Type']==='application/json','content-length');
     requests++;
     const r=await ask({kind:'rpc',key:opts.headers['X-Lyra-Commands'],body});
     const res=new EventEmitter();res.statusCode=r.status;res.setEncoding=()=>{};res.destroy=()=>res.emit('error',Error('too large'));
     cb(res);res.emit('data',JSON.stringify(r.body));res.emit('end');
   })().catch(()=>req.emit('error',Error('fixture rpc')));};
   return req;
 };
 syncBuiltinESMExports();
 const{registerDelegationUi}=await import('./server/delegation-ui.ts');
 let contract,handler;
 registerDelegationUi({handle(def,fn){check(!handler&&def.name==='lyra.delegation-ui','rpc-name');contract=def;handler=fn;}});
 const call=async input=>contract.output.parseAsync(await handler(await contract.input.parseAsync(input)));
 where='poll-lyra';
 const hints=(await call({op:'poll'})).pending;
 check(hints?.length===1,'one-safe-hint');
 const h=hints[0];
 check(h.kind==='shell-link'&&!('command' in h)&&!('cwd' in h)&&!('requestId' in h)&&!('session' in h),'hint-has-no-details');
 const{code}=await ask({kind:'owner-issue'});
 where='explicit-pair';const key=(await call({op:'pair-shell',key:code})).session;check(typeof key==='string','paired');
 where='poll-shell';const rows=(await call({op:'poll-shell',key})).pending;check(rows?.length===1,'one-detail');
 const d=rows[0];check(d.kind==='shell'&&d.id!==h.id&&d.requestId===h.id&&d.command==='fixture: preview-only'&&d.cwd==='preview','bound-detail');
 const agent={id:h.parent,hostId:h.hostId},hosts=[{status:'online',serverId:h.hostId,label:h.vm}];
 check(shellRows(hints,rows)[0]===d&&inChat(d,agent,hosts)&&!inChat(d,{...agent,id:'other'},hosts),'composer-exact-chat');
 const base={op:'answer-shell',key,vm:d.vm,hostId:d.hostId,parent:d.parent,id:d.id};
 where='wrong-parent';check((await call({...base,parent:'another',choice:'allow'})).error==='stale','wrong-parent-stale');
 const before=requests;let rejected=false;try{await call({...base,choice:'always'});}catch{rejected=true;}
 check(rejected&&requests===before,'always-not-in-client-schema');
 where='one-shot';check((await call({...base,choice:init.phase})).accepted===true,'accepted');
 check((await call({...base,choice:init.phase})).error==='stale','replay');
 check((await call({op:'poll-shell',key})).pending.length===0,'no-repeat');
 send({kind:'done',requests});
}catch{
 // No raw input, credentials or runtime output in test diagnostics.
 process.stderr.write('plugin fixture failed at '+where+'\n');process.exitCode=1;
}finally{lines.close();process.stdin.destroy();}
