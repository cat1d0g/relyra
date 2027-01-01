// Trusted local daemon only. Read the one explicitly enabled dispatch endpoint.
import {request} from 'node:http';
import {constants,lstatSync,openSync,fstatSync,readSync,closeSync,realpathSync} from 'node:fs';
import {join,isAbsolute} from 'node:path';
const keys=(o,k)=>!!o&&typeof o==='object'&&!Array.isArray(o)&&Object.keys(o).length===k.length&&k.every(x=>Object.hasOwn(o,x));
const same=(a,b)=>a.dev===b.dev&&a.ino===b.ino&&a.uid===b.uid&&a.mode===b.mode;
const privateDir=(s,uid)=>s.isDirectory()&&s.uid===uid&&(s.mode&0o777)===0o700;
const privateFile=(s,uid)=>s.isFile()&&s.uid===uid&&(s.mode&0o777)===0o600&&s.nlink===1&&s.size>0&&s.size<=256;
const privateSocket=(s,uid)=>s.isSocket()&&s.uid===uid&&(s.mode&0o777)===0o600;
function endpoint(dir){
 let fd;
 try{
  const uid=process.getuid?.();
  if(uid===undefined||typeof dir!=='string'||!isAbsolute(dir)||dir==='/'||realpathSync(dir)!==dir)return null;
  const root=lstatSync(dir);
  if(!privateDir(root,uid))return null;
  const socket=join(dir,'dispatch.sock'),file=join(dir,'dispatch-capability.json');
  const sock=lstatSync(socket),before=lstatSync(file);
  if(!privateSocket(sock,uid)||!privateFile(before,uid))return null;
  fd=openSync(file,constants.O_RDONLY|constants.O_NOFOLLOW|constants.O_NONBLOCK);
  const st=fstatSync(fd);
  if(!same(st,before)||!privateFile(st,uid)||st.size!==before.size)return null;
  const buf=Buffer.alloc(257);
  const n=readSync(fd,buf,0,buf.length,0);
  const check=()=>same(root,lstatSync(dir))&&realpathSync(dir)===dir&&same(sock,lstatSync(socket))&&same(st,lstatSync(file))&&lstatSync(file).mtimeMs===st.mtimeMs&&lstatSync(file).size===st.size;
  if(n!==st.size||!check())return null;
  const data=JSON.parse(buf.subarray(0,n).toString('utf8'));buf.fill(0);
  return keys(data,['version','token'])&&data.version===1&&/^[a-f0-9]{64}$/.test(data.token)?{socket,token:data.token,check}:null;
 }catch{return null;}finally{if(fd!==undefined)closeSync(fd);}
}
export const hex=(v,n)=>typeof v==='string'&&v.length===n&&/^[a-f0-9]+$/.test(v);
const rev=n=>Number.isSafeInteger(n)&&n>=0;
const bounded=(s,n)=>typeof s==='string'&&Buffer.byteLength(s)<=n;
export function taskAllowed(t,scope){
 return keys(t,['id','scope','title','prompt','reasoning','state','created_revision','previous','reported_summary'])&&
   hex(t.id,32)&&t.scope===scope&&bounded(t.title,128)&&bounded(t.prompt,8192)&&['low','medium','high','max'].includes(t.reasoning)&&
   ['pending-handoff','handoff-claimed','completion-reported','cancelled','archived'].includes(t.state)&&rev(t.created_revision)&&
   (t.previous===null||hex(t.previous,32))&&(t.reported_summary===null||bounded(t.reported_summary,8192));
}
export function queueReply(q,r){
 if(!r||r.execution_supported!==false||r.handoff_only!==true||!rev(r.revision))return false;
 const s=r.parent_scope;
 if(!keys(s,['scope','project','parent','active_count','active_limit'])||s.scope!==q.scope||s.project!==q.project||
   !bounded(s.parent,128)||!rev(s.active_count)||s.active_limit!==4||s.active_count>s.active_limit)return false;
 const base=['revision','execution_supported','handoff_only','parent_scope'];
 if(q.op==='create'||q.op==='new-task'){
   const t=r.task;
   return keys(r,[...base,'task'])&&taskAllowed(t,q.scope)&&r.revision===q.expected_revision+1&&t.created_revision===r.revision&&
     t.title===q.title&&t.prompt===q.prompt&&t.reasoning===q.reasoning&&t.previous===(q.previous??null)&&t.state==='pending-handoff';
 }
 if(q.op==='list')return keys(r,[...base,'tasks'])&&Array.isArray(r.tasks)&&r.tasks.length<=256&&
     r.tasks.every(t=>taskAllowed(t,q.scope))&&new Set(r.tasks.map(t=>t.id)).size===r.tasks.length;
 return keys(r,[...base,'task',...(q.op==='claim'?['receipt']:[])])&&taskAllowed(r.task,q.scope)&&r.task.id===q.task&&
     (q.op!=='claim'||hex(r.receipt,64));
}
function inputAllowed(q){
 if(!q||!hex(q.project,16)||!hex(q.scope,32))return false;
 if(q.op==='list')return keys(q,['op','project','scope']);
 if(q.op==='create'||q.op==='new-task')return keys(q,['op','project','scope','expected_revision','title','prompt','reasoning',...(q.op==='new-task'?['previous']:[])])&&
   rev(q.expected_revision)&&bounded(q.title,128)&&bounded(q.prompt,8192)&&['low','medium','high','max'].includes(q.reasoning)&&
   (q.op==='create'||hex(q.previous,32));
 const base=['op','project','scope','task'];
 if(!hex(q.task,32))return false;
 if(q.op==='status')return keys(q,base);
 if(!rev(q.expected_revision))return false;
 if(['claim','cancel','archive'].includes(q.op))return keys(q,[...base,'expected_revision']);
 return q.op==='report'&&keys(q,[...base,'expected_revision','receipt','summary'])&&hex(q.receipt,64)&&bounded(q.summary,8192);
}
export function makeTransport({trustDir}={}){
 return async function call(input){
  if(!inputAllowed(input))throw Error('denied');
  const e=endpoint(trustDir);
  if(!e)throw Error('unavailable');
  const data=JSON.stringify(input);if(Buffer.byteLength(data)>131072)throw Error('denied');
  return new Promise((resolve,reject)=>{
   let settled=false;
   const fail=()=>{if(!settled){settled=true;reject(Error('unavailable'));}};
   try{
    if(!e.check())return fail();
    const req=request({socketPath:e.socket,path:'/api/dispatch-queue',method:'POST',agent:false,
     headers:{Host:'localhost','X-Lyra-Dispatch':e.token,'Content-Type':'application/json','Content-Length':Buffer.byteLength(data)},
     signal:AbortSignal.timeout(15000)},res=>{
      const chunks=[];let size=0;
      res.on('error',fail);res.on('aborted',fail);
      res.on('data',chunk=>{size+=chunk.length;if(size>1048576){fail();res.destroy();}else chunks.push(chunk);});
      res.on('end',()=>{
       if(settled)return;
       try{
        if(!e.check()||res.statusCode!==200)return fail();
        const value=JSON.parse(Buffer.concat(chunks).toString('utf8'));
        if(!queueReply(input,value))return fail();
        settled=true;resolve(value);
       }catch{fail();}
      });
    });
    req.on('error',fail);req.end(data);
   }catch{fail();}
  });
 };
}
