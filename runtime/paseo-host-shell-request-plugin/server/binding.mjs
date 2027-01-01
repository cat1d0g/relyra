// Configuration belongs only to a trusted local daemon. Agent input cannot
// select a binding, host, token, scope, project or alternative endpoint.
import {realpathSync,lstatSync} from 'node:fs';
import {hostShellProposal,proposalSteps} from '../shared/proposal.mjs';
const exact=(v,k)=>!!v&&typeof v==='object'&&!Array.isArray(v)&&Object.keys(v).length===k.length&&k.every(x=>Object.hasOwn(v,x));
const hex=(s,n)=>typeof s==='string'&&s.length===n&&/^[a-f0-9]+$/.test(s);
const identity=s=>typeof s==='string'&&/^[A-Za-z0-9_.-]{1,128}$/.test(s);
export const sameSource=(a,b)=>a?.agent===b?.agent&&a?.workspace===b?.workspace&&a?.cwd===b?.cwd;
export function parseBinding(raw){
 if(typeof raw!=='string'||raw.length>8192)return null;
 let v;try{v=JSON.parse(raw)}catch{return null;}
 if(!exact(v,['version','project','scope','serverId','source'])||v.version!==1||!hex(v.project,16)||!hex(v.scope,32)||!identity(v.serverId))return null;
 const p=hostShellProposal({version:1,type:'host-shell-proposal',status:'draft-not-executed',source:v.source,spec:{program:'/bin/cat',args:[],inputs:[]}});
 if(!p||!/^[\x20-\x7e]+$/.test(p.source.cwd))return null;
 return {version:1,project:v.project,scope:v.scope,serverId:v.serverId,source:p.source};
}
const ascii=s=>typeof s==='string'&&/^[\x20-\x7e]*$/.test(s);
export function queueProposal(v){
 const p=hostShellProposal(v);
 return p&&ascii(p.source.cwd)&&proposalSteps(p.spec).every(s=>s.args.every(ascii)&&s.inputs.every(ascii)&&ascii(s.program))?p:null;
}
export function localDirectory(source,trustDir){
 try{
  const cwd=source.cwd;
  if(typeof trustDir!=='string'||trustDir==='/'||!trustDir.startsWith('/'))return false;
  if(cwd===trustDir||cwd.startsWith(trustDir+'/')||trustDir.startsWith(cwd+'/'))return false;
  return realpathSync(cwd)===cwd&&lstatSync(cwd).isDirectory()&&realpathSync(trustDir)===trustDir;
 }catch{return false;}
}
export async function verifySdk(paseo,binding,source,signal){
 if(signal.aborted||!sameSource(source,binding.source))return false;
 let timer;
 const work=(async()=>{
  const serverId=(await paseo.hosts.list())?.self?.serverId;
  if(signal.aborted||serverId!==binding.serverId)return false;
  const agent=paseo.agents.ref(source.agent),workspace=paseo.workspaces.ref(source.workspace);
  if(agent.address?.serverId!==serverId||agent.address?.agentId!==source.agent||workspace.id!==source.workspace)return false;
  const [a,w]=await Promise.all([agent.refresh(),workspace.refresh()]).then(([a,w])=>[a?.agent,w]);
  return !signal.aborted&&agent.address?.serverId===serverId&&agent.address?.agentId===source.agent&&
    a?.id===source.agent&&a.workspaceId===source.workspace&&a.cwd===source.cwd&&
    !a.background&&!a.internal&&!a.archivedAt&&['initializing','running','idle'].includes(a.status)&&
    w?.id===source.workspace&&w.workspaceDirectory===source.cwd&&!w.background&&!w.internal&&!w.archivingAt&&!w.archivedAt;
 })().catch(()=>false);
 try{
  return await Promise.race([work,new Promise(resolve=>{timer=setTimeout(()=>resolve(false),5000);timer.unref?.();})]);
 }finally{clearTimeout(timer);}
}
