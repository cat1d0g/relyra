// Submit-only socket. No other request path, transport, credential or method.
import {request} from 'node:http';
import {constants,lstatSync,openSync,fstatSync,readSync,closeSync,realpathSync} from 'node:fs';
import {join,isAbsolute} from 'node:path';
import {createHash,randomBytes} from 'node:crypto';
import {localDirectory,queueProposal,sameSource,verifySdk} from './binding.mjs';
const exact=(v,k)=>!!v&&typeof v==='object'&&!Array.isArray(v)&&Object.keys(v).length===k.length&&k.every(x=>Object.hasOwn(v,x));
const mode=(s,m,uid)=>s.uid===uid&&(s.mode&0o7777n)===m;
const pin=(a,b)=>['dev','ino','uid','mode','nlink','size','mtimeNs','ctimeNs'].every(k=>a[k]===b[k]);
const stat=p=>lstatSync(p,{bigint:true});
const receipt=(v,id)=>exact(v,['status','request_id','execution_supported'])&&v.status==='queued-not-executed'&&v.request_id===id&&v.execution_supported===false;
function endpoint(dir){
 let fd;
 try{
  const uid=process.getuid?.();
  if(uid===undefined||typeof dir!=='string'||!isAbsolute(dir)||dir==='/'||realpathSync(dir)!==dir)return null;
  const owner=BigInt(uid),root=stat(dir);
  if(!root.isDirectory()||!mode(root,0o700n,owner))return null;
  const socket=join(dir,'shell-proposal.sock'),file=join(dir,'shell-proposal-capability.json');
  const sock=stat(socket),before=stat(file);
  if(!sock.isSocket()||!mode(sock,0o600n,owner)||sock.nlink!==1n||
     !before.isFile()||!mode(before,0o600n,owner)||before.nlink!==1n||before.size<=0n||before.size>256n)return null;
  fd=openSync(file,constants.O_RDONLY|constants.O_NOFOLLOW|constants.O_NONBLOCK);
  const held=fstatSync(fd,{bigint:true});if(!pin(before,held))return null;
  const buf=Buffer.alloc(257);
  const n=readSync(fd,buf,0,buf.length,0);
  const check=()=>realpathSync(dir)===dir&&pin(root,stat(dir))&&pin(sock,stat(socket))&&pin(held,stat(file));
  try{
   if(BigInt(n)!==held.size||!check())return null;
   const data=JSON.parse(buf.subarray(0,n).toString('utf8'));
   return exact(data,['version','token'])&&data.version===1&&typeof data.token==='string'&&/^[a-f0-9]{64}$/.test(data.token)?{socket,token:data.token,check}:null;
  }finally{buf.fill(0);}
 }catch{return null;}finally{if(fd!==undefined)closeSync(fd);}
}
function status(s,id){return {status:s,...(id?{request_id:id}:{}),execution_supported:false};}
export async function submitOnce(trustDir,binding,proposal,id,signal){
 if(signal.aborted||!queueProposal(proposal)||!sameSource(proposal.source,binding.source)||
    !localDirectory(proposal.source,trustDir)||!(/^[a-f0-9]{32}$/.test(id)))return status('not-submitted',id);
 const ep=endpoint(trustDir);
 if(!ep)return status('not-submitted',id);
 const raw=JSON.stringify({op:'submit',project:binding.project,scope:binding.scope,request_id:id,proposal});
 if(Buffer.byteLength(raw)>40960)return status('not-submitted',id);
 return new Promise(resolve=>{
  let settled=false,attempted=false;
  const done=v=>{if(!settled){settled=true;resolve(v);}};
  const fail=()=>done(status(attempted?'submission-unresolved':'not-submitted',id));
  try{
   if(signal.aborted||!ep.check())return fail();
   // A throw or lost response after constructing request is conservatively
   // uncertain. Never re-send or fall back to another address.
   attempted=true;
   const req=request({socketPath:ep.socket,path:'/api/shell-proposals',method:'POST',agent:false,
    headers:{Host:'localhost','X-Lyra-Shell-Proposal':ep.token,'Content-Type':'application/json','Content-Length':Buffer.byteLength(raw)},
    signal:AbortSignal.any([signal,AbortSignal.timeout(15000)])},res=>{
     const chunks=[];let size=0;
     res.on('error',fail);res.on('aborted',fail);
     res.on('data',chunk=>{size+=chunk.length;if(size>4096){fail();res.destroy();}else chunks.push(chunk);});
     res.on('end',()=>{
      if(settled)return;
      try{
       if(signal.aborted||!ep.check()||res.statusCode!==200)return fail();
       const v=JSON.parse(Buffer.concat(chunks).toString('utf8'));
       if(!receipt(v,id))return fail();done(status('queued-not-executed',id));
      }catch{fail();}
     });
    });
   req.on('error',fail);req.end(raw);
  }catch{fail();}
 });
}
export function makeSubmitter({binding,trustDir}){
 const attempts=new Map();
 return async function submit(proposal,paseo,signal){
  if(!queueProposal(proposal)||!sameSource(proposal.source,binding.source)||!localDirectory(proposal.source,trustDir)||signal.aborted)
    return {result:status('not-submitted'),duplicate:false};
  const fingerprint=createHash('sha256').update(JSON.stringify(proposal)).digest('hex');
  if(!await verifySdk(paseo,binding,proposal.source,signal)||signal.aborted)
    return {result:status('not-submitted'),duplicate:false};
  // Even a historical receipt requires the current SDK identity. Check the
  // attempts only after those asynchronous reads, before a single send.
  if(attempts.has(fingerprint))return {result:attempts.get(fingerprint),duplicate:true};
  if(attempts.size>=16)return {result:status('not-submitted'),duplicate:false};
  const id=randomBytes(16).toString('hex');
  attempts.set(fingerprint,status('submission-unresolved',id));
  let result;
  try{result=await submitOnce(trustDir,binding,proposal,id,signal);}
  catch{result=status('submission-unresolved',id);}
  attempts.set(fingerprint,result);
  return {result,duplicate:false};
 };
}
