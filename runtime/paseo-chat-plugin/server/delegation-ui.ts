import {request} from 'node:http';
import {constants,lstatSync,openSync,fstatSync,readFileSync,closeSync} from 'node:fs';
import {homedir} from 'node:os';
import {join} from 'node:path';
import type {PluginServerContext} from '@getpaseo/plugin/server';
import {delegationUi} from '../shared/delegation-ui';
import {readWorktreeCapability,readProjectCatalog} from './project-capabilities.mjs';
// Read only from the private Mac runtime directory, never expose the key to
// the renderer. Re-read per request so a Runtime restart reconnects automatically.
function localKey():string|null {
 let fd:number|undefined;
 try {
  const dir=join(homedir(),'Library','Application Support','LyraRuntime');
  const uid=process.getuid?.();const root=lstatSync(dir);
  if(uid===undefined||!root.isDirectory()||root.uid!==uid||(root.mode&0o077)!==0)return null;
  const file=join(dir,'desktop-lyra-capability.json');
  const before=lstatSync(file);
  if(!before.isFile()||before.uid!==uid||(before.mode&0o077)!==0||before.nlink!==1||before.size>256)return null;
  fd=openSync(file,constants.O_RDONLY|constants.O_NOFOLLOW|constants.O_NONBLOCK);
  const st=fstatSync(fd);
  if(!st.isFile()||st.dev!==before.dev||st.ino!==before.ino||st.uid!==uid||(st.mode&0o077)!==0||st.nlink!==1||st.size>256)return null;
  const data=JSON.parse(readFileSync(fd,'utf8'));
  return data.port===8765&&typeof data.key==='string'&&/^[a-f0-9]{64}$/.test(data.key)?data.key:null;
 }catch{return null;}finally{if(fd!==undefined)closeSync(fd);}
}
export function registerDelegationUi(server:PluginServerContext){
 function rpc(token:string,data:unknown):Promise<any>{return new Promise(resolve=>{
  const body=JSON.stringify(data);let finished=false;
  const finish=(value:any)=>{if(!finished){finished=true;resolve(value);}};
  const req=request({hostname:'127.0.0.1',port:8765,path:'/api/paseo-command',method:'POST',agent:false,
   headers:{'X-Lyra-Commands':token,'Content-Type':'application/json','Content-Length':Buffer.byteLength(body)},signal:AbortSignal.timeout((data as any).op==='models'?28000:7000)},res=>{
    let raw='';res.setEncoding('utf8');res.on('data',chunk=>{raw+=chunk;if(raw.length>((data as any).op==='extensions'?1500000:150000))res.destroy();});res.on('error',()=>finish({error:'unavailable'}));res.on('end',()=>{
      if(res.statusCode===403)return finish({error:'expired'});if(res.statusCode===409)return finish({error:'stale'});
      if(res.statusCode!==200)return finish({error:'unavailable'});try{finish(JSON.parse(raw));}catch{finish({error:'unavailable'});}
    });
   });req.on('error',()=>finish({error:'unavailable'}));req.end(body);
 });}
 server.handle(delegationUi,async input=>{
  if(input.op==='project-catalog'){const projectCatalog=readProjectCatalog();return projectCatalog===null?{error:'unavailable'}:{projectCatalog};}
  if(input.op==='worktree-capability')return {worktreeCapability:readWorktreeCapability(input.cwd)};
  if(input.op==='create-worktree'&&!readWorktreeCapability(input.cwd).worktree)return {error:'unavailable'};
  if(input.op==='pair-shell'||input.op==='poll-shell'||input.op==='answer-shell'||input.op==='pick-shell-toolchain'||input.op==='cancel-shell-toolchain'||input.op==='toolchain-catalog'||input.op==='toolchain-select'||input.op==='toolchain-remove'){
   // Only the user-entered pairing code/session, never the automatic local key.
   const {key,op,...fields}=input;
   const result=await rpc(key,{...fields,op:op==='pair-shell'?'pair':op==='poll-shell'?'poll-chat-shell':op==='answer-shell'?'answer-chat-shell':op==='pick-shell-toolchain'?'pick-chat-shell-toolchain':op==='cancel-shell-toolchain'?'cancel-chat-shell-toolchain':op});
   try{return delegationUi.output.parse(result);}catch{return {error:'unavailable'};}
  }
  const key=localKey();
  if(!key)return {error:'unavailable'};
  const {op,...rest}=input;
  const result=await rpc(key,{...rest,op:op==='poll'?'poll-lyra':op==='answer'?'answer-lyra':op});
  try{return delegationUi.output.parse(result);}catch{return {error:'unavailable'};}
 });
}
