import {request} from 'node:http';
import {constants,lstatSync,openSync,fstatSync,readSync,closeSync,realpathSync} from 'node:fs';
import {join,isAbsolute} from 'node:path';
import {capability,inputAllowed,resultAllowed,keys} from '../shared/protocol.mjs';
const same=(a,b)=>a.dev===b.dev&&a.ino===b.ino&&a.uid===b.uid&&a.mode===b.mode;
const privateDir=(s,uid)=>s.isDirectory()&&s.uid===uid&&(s.mode&0o777)===0o700;
const privateFile=(s,uid)=>s.isFile()&&s.uid===uid&&(s.mode&0o777)===0o600&&s.nlink===1&&s.size>0&&s.size<=256;
const privateSocket=(s,uid)=>s.isSocket()&&s.uid===uid&&(s.mode&0o777)===0o600;
function endpoint(dir){
 let fd;
 try{
  const uid=process.getuid?.();
  if(uid===undefined||typeof dir!=="string"||!isAbsolute(dir)||dir==="/"||realpathSync(dir)!==dir)return null;
  const root=lstatSync(dir);
  if(!privateDir(root,uid))return null;
  const socket=join(dir,"skills.sock"),file=join(dir,"skills-capability.json");
  const sock=lstatSync(socket),before=lstatSync(file);
  if(!privateSocket(sock,uid)||!privateFile(before,uid))return null;
  fd=openSync(file,constants.O_RDONLY|constants.O_NOFOLLOW|constants.O_NONBLOCK);
  const st=fstatSync(fd);
  if(!same(st,before)||!privateFile(st,uid)||st.size!==before.size)return null;
  const buf=Buffer.alloc(257);let n=0;
  while(n<buf.length){const got=readSync(fd,buf,n,buf.length-n,null);if(!got)break;n+=got;}
  const after=fstatSync(fd);
  if(n!==st.size||!same(st,after)||after.size!==n||st.mtimeMs!==after.mtimeMs)return null;
  const check=()=>same(root,lstatSync(dir))&&realpathSync(dir)===dir&&same(sock,lstatSync(socket))&&same(st,lstatSync(file))&&lstatSync(file).mtimeMs===st.mtimeMs&&lstatSync(file).size===st.size;
  if(!check())return null;
  const data=JSON.parse(buf.subarray(0,n).toString('utf8'));buf.fill(0);
  return capability(data)?{socket,token:data.token,check}:null;
 }catch{return null;}finally{if(fd!==undefined)closeSync(fd);}
}
// The caller chooses this single directory explicitly in the daemon environment.
// It never consults HOME, the installed Runtime, a browser key or a TCP port.
export function makeTransport({trustDir}={}){
 return async function call(input){
  if(!inputAllowed(input))return {error:'denied'};
  const e=endpoint(trustDir);
  if(!e)return {error:'unavailable'};
  const wireOps={"skills-catalog":"catalog","save-skill":"save","set-skill-enabled":"set-enabled","remove-skill":"remove","import-skill-status":"import-status","pick-import-skill":"pick-import"};
  const data=JSON.stringify({...input,op:wireOps[input.op]});if(Buffer.byteLength(data)>131072)return {error:'denied'};
  return new Promise(resolve=>{
   let settled=false;
   const finish=v=>{if(settled)return;settled=true;resolve(v);};
   try{
    if(!e.check())return finish({error:'unavailable'});
    const req=request({socketPath:e.socket,path:'/api/skills',method:'POST',agent:false,
      headers:{Host:'localhost','X-Lyra-Skills':e.token,'Content-Type':'application/json','Content-Length':Buffer.byteLength(data)},
      signal:AbortSignal.timeout(input.op==='remove-skill'?610000:input.op==='pick-import-skill'?190000:15000)},res=>{
      const chunks=[];let size=0;
      res.on('error',()=>finish({error:'unavailable'}));
      res.on('aborted',()=>finish({error:'unavailable'}));
      res.on('data',chunk=>{
       size+=chunk.length;
       if(size>1048576){finish({error:'unavailable'});res.destroy();}
       else chunks.push(chunk);
      });
      res.on('end',()=>{
       try{
        if(!e.check())return finish({error:'unavailable'});
        // Cancellation/timeout are authoritative only for the exact picker
        // reply from Rust. A lost connection remains outcome unknown.
        if(input.op==='pick-import-skill'&&(res.statusCode===409||res.statusCode===408)){
         const body=JSON.parse(Buffer.concat(chunks).toString('utf8'));
         const expected=res.statusCode===409?'cancelled':'timeout';
         if(keys(body,['error'])&&body.error===expected)return finish({error:expected});
        }
        if(res.statusCode===403)return finish({error:'denied'});
        if(res.statusCode===409)return finish({error:'stale'});
        if(res.statusCode!==200)return finish({error:'unavailable'});
        const v=JSON.parse(Buffer.concat(chunks).toString('utf8'));
        finish(resultAllowed(input,v)?v:{error:'unavailable'});
       }catch{finish({error:'unavailable'});}
      });
    });
    req.on('error',()=>finish({error:'unavailable'}));req.end(data);
   }catch{finish({error:'unavailable'});}
  });
 };
}
