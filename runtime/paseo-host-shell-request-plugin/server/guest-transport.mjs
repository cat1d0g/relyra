// Linux guest-only, request and owner-status bridge. The host independently binds the
// VM generation and project; guest identity is never authority.
import {spawn} from 'node:child_process';
import {lstatSync,realpathSync} from 'node:fs';
import {createHash,randomBytes} from 'node:crypto';
import {hostShellProposal,proposalSteps} from '../shared/proposal.mjs';
const helper='/usr/local/sbin/lyra-mounts';
const status=(s,id)=>({status:s,...(id?{request_id:id}:{}),execution_supported:false});
const ascii=s=>typeof s==='string'&&/^[\x20-\x7e]*$/.test(s);
const own=(s,dir)=>s.uid===0&&(s.mode&0o022)===0&&(dir?s.isDirectory():s.isFile()&&(s.mode&0o111)!==0);
function startFixed(){
 if(process.platform!=='linux'||realpathSync(helper)!==helper||
    !['/','/usr','/usr/local','/usr/local/sbin'].every(p=>own(lstatSync(p),true))||
    !own(lstatSync(helper),false))throw Error('Guest helper unavailable');
 // No shell, PATH, credentials, command args or agent-selected executable.
 return spawn(helper,['--shell-proposal-session'],{cwd:'/',env:{},shell:false,stdio:['pipe','pipe','ignore']});
}
function specOnly(v){
 const p=hostShellProposal(v);
 if(!p||!proposalSteps(p.spec).every(s=>ascii(s.program)&&s.args.every(ascii)&&s.inputs.every(ascii)))return null;
 return p.spec;
}
export function makeGuestSubmitter({start=startFixed,timeoutMs=10000}={}){
 let child=null,retired=false,active=null,issued=0;
 const attempts=new Map(),origins=new Map();
 function finish(value){
  const a=active;if(!a)return;
  active=null;clearTimeout(a.timer);a.signal.removeEventListener('abort',a.abort);
  a.resolve(value);
 }
 function close(){
  retired=true;
  if(active)finish(status(active.read?'result-unresolved':'submission-unresolved',active.id));
  const c=child;child=null;
  if(!c)return;
  c.stdin?.destroy();c.stdout?.destroy();
  // This is the one fixed guest helper, not an arbitrary command or VM.
  if(c.exitCode===null&&c.signalCode===null){try{c.kill('SIGTERM');}catch{}}
 }
 function fail(){close();}
 function connect(){
  if(child)return true;
  if(retired)return false;
  try{
   const c=start();child=c;
   c.on('error',fail);c.on('exit',fail);c.stdin.on('error',fail);c.stdout.on('error',fail);c.stdout.on('end',fail);
   c.stdout.on('data',chunk=>{
    if(!active)return fail();
    const a=active;
    if(!Buffer.isBuffer(chunk)||a.buf.length+chunk.length>(a.read?9216:512))return fail();
    a.buf=Buffer.concat([a.buf,chunk]);
    const lf=a.buf.indexOf(10);
    if(lf<0)return;
    if(lf!==a.buf.length-1)return fail();
    const line=a.buf.subarray(0,lf).toString('utf8');
    // Rust helper's serde_json object has stable sorted fields. Reject extra
    // bytes, duplicate keys and any receipt not for this exact request.
    if(a.read){
     for(const state of ['awaiting-owner','unavailable']){
      if(line===JSON.stringify({execution_supported:false,request_id:a.id,status:state}))return finish(status(state,a.id));
     }
     let parsed;
     try{parsed=JSON.parse(line);}catch{return fail();}
     if(!parsed||!['succeeded','failed','cancelled','declined'].includes(parsed.outcome))return fail();
     const {outcome,owner_text}=parsed;
     if(owner_text!==undefined&&(typeof owner_text!=='string'||!owner_text.trim()||
       Buffer.byteLength(owner_text)>4096||/[^ -~А-Яа-яЁё\n\t]/u.test(owner_text)))return fail();
     const reply={execution_supported:false,outcome,owner_text,request_id:a.id,status:'owner-result'};
     if(line!==JSON.stringify(reply))return fail();
     return finish(parsed);
    }
    const expected=JSON.stringify({execution_supported:false,request_id:a.id,status:'queued-not-executed'});
    if(line!==expected)return fail();
    finish(status('queued-not-executed',a.id));
   });
   return true;
  }catch{close();return false;}
 }
 async function submit(proposal,signal){
  const spec=specOnly(proposal);
  if(!spec||signal.aborted)return {result:status('not-submitted'),duplicate:false};
  const source=sourceKey(proposal.source);
  const fingerprint=createHash('sha256').update(JSON.stringify(spec)).digest('hex');
  if(attempts.has(fingerprint)){
   const existing=attempts.get(fingerprint);
   return {result:origins.get(existing.request_id)===source?existing:status('not-submitted'),duplicate:true};
  }
  if(retired||active||issued>=16)return {result:status('not-submitted'),duplicate:false};
  const id=randomBytes(16).toString('hex'),raw=JSON.stringify({version:1,op:'submit',request_id:id,spec});
  if(Buffer.byteLength(raw)>32000||!connect()||signal.aborted)return {result:status('not-submitted'),duplicate:false};
  // Record before any IO; ambiguous results are never re-sent or copied to
  // a different transport. A second request waits for the first receipt.
  issued++;
  origins.set(id,source);
  attempts.set(fingerprint,status('submission-unresolved',id));
  const result=await new Promise(resolve=>{
   const abort=()=>fail();
   active={id,signal,resolve,abort,buf:Buffer.alloc(0),timer:setTimeout(fail,timeoutMs)};
   signal.addEventListener('abort',abort,{once:true});
   if(signal.aborted)return fail();
   try{child.stdin.write(raw+'\n',error=>{if(error)fail();});}catch{fail();}
  });
  attempts.set(fingerprint,result);
  return {result,duplicate:false};
 }
 function sourceKey(s){return JSON.stringify([s?.agent,s?.workspace,s?.cwd]);}
 const pulls=new Map();
 async function result(id,source,signal){
  if(retired||active||!child||signal.aborted||origins.get(id)!==sourceKey(source)||
    ![...attempts.values()].some(a=>a.request_id===id&&a.status==='queued-not-executed')||
    (pulls.get(id)??0)>=8)return status('unavailable');
  pulls.set(id,(pulls.get(id)??0)+1);
  const reply=await new Promise(resolve=>{
   const abort=()=>fail();
   active={id,signal,resolve,abort,read:true,buf:Buffer.alloc(0),timer:setTimeout(fail,timeoutMs)};
   signal.addEventListener('abort',abort,{once:true});
   if(signal.aborted)return fail();
   try{child.stdin.write(JSON.stringify({version:1,op:'result',request_id:id})+'\n',error=>{if(error)fail();});}catch{fail();}
  });
  if(reply.status==='owner-result'){
   // An exact terminal owner reply was read, so a later explicit request
   // of the same spec is a new operation, not a retry of an uncertain send.
   for(const [fingerprint,a] of attempts)if(a.request_id===id)attempts.delete(fingerprint);
  }
  if(reply.status!=='awaiting-owner')origins.delete(id);
  return reply;
 }
 return {submit,result,close};
}
