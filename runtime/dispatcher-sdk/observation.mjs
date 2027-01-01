// Read-only, private SDK shim for reviewed owner artifacts. Never install,
// register hosts, acquire quota/model data, inspect messages or mutate chats.
import { pathToFileURL } from 'node:url';
import { TextDecoder } from 'node:util';

const VM=/^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/;
const ID=/^[A-Za-z0-9_-]{1,128}$/;
const KEY=/^[a-f0-9]{16}$/;
const PROVIDER=/^[A-Za-z0-9._-]{1,64}$/;
const HOST_STATES=new Set(['online','offline','connecting','disabled','error']);
const AGENT_STATES=new Set(['initializing','running','idle','error','closed']);
const ROOT='/home/ubuntu/projects/';
const MAX_INPUT=65536, MAX_OUTPUT=8192;
function match(v,p){return typeof v==='string'&&!/[\r\n]/.test(v)&&p.test(v);}
function yes(condition){if(!condition)throw Error('observation_denied');}
function exact(value,required,optional=[]){return value&&Object.getPrototypeOf(value)===Object.prototype&&required.every(k=>Object.hasOwn(value,k))&&Object.keys(value).every(k=>required.includes(k)||optional.includes(k));}
function part(s){return typeof s==='string'&&s.length>0&&s!=='.'&&s!=='..'&&Buffer.byteLength(s)<=255&&!/[\x00-\x1f\x7f\\/]/.test(s);}
function project(path){return typeof path==='string'&&path.startsWith(ROOT)&&part(path.slice(ROOT.length));}
function within(path,root){return path===root||(typeof path==='string'&&Buffer.byteLength(path)<=4096&&path.startsWith(root+'/')&&path.slice(root.length+1).split('/').every(part));}
function parse(q){
  yes(q&&typeof q.op==='string');
  if(q.op==='host-registration')yes(exact(q,['op','sourceVm'],['sourceServerId']));
  else yes(['shell-scope','agent-scope','chat-status'].includes(q.op)&&exact(q,['op','sourceVm','sourceAgentId','projectKey','projectPath'],['sourceServerId'])&&match(q.sourceAgentId,ID)&&match(q.projectKey,KEY)&&project(q.projectPath));
  yes(match(q.sourceVm,VM)&&(!Object.hasOwn(q,'sourceServerId')||match(q.sourceServerId,ID)));
  return q;
}
function hostReceipt(directory,q){
  yes(match(directory?.self?.serverId,ID)&&Array.isArray(directory.hosts)&&directory.hosts.length<=4096);
  const rows=directory.hosts.filter(h=>h?.metadata?.lyra_vm===q.sourceVm);
  yes(rows.length===1);const h=rows[0];
  yes(match(h.registrationId,ID)&&typeof h.enabled==='boolean'&&HOST_STATES.has(h.status)&&h.targetDescription==='ssh://'+q.sourceVm+' (daemon port 6767)');
  const registrationMatches=directory.hosts.filter(r=>r?.registrationId===h.registrationId).length;
  yes(registrationMatches===1);
  yes(h.serverId===null||match(h.serverId,ID));
  const serverMatches=h.serverId===null?0:directory.hosts.filter(r=>r?.serverId===h.serverId).length;
  yes(h.serverId===null?h.status!=='online':h.serverId!==directory.self.serverId&&serverMatches===1);
  yes(!Object.hasOwn(q,'sourceServerId')||h.serverId===q.sourceServerId);
  return {vm:q.sourceVm,registrationId:h.registrationId,serverId:h.serverId,localServerId:directory.self.serverId,targetDescription:h.targetDescription,enabled:h.enabled,status:h.status,aliasMatches:rows.length,registrationMatches,serverMatches};
}
function agentReceipt(snapshot,q,ref,host){
  yes(ref?.address?.serverId===host.serverId&&ref.address.agentId===q.sourceAgentId);
  yes(snapshot?.id===q.sourceAgentId&&within(snapshot.cwd,q.projectPath));
  // Only booleans derived from approved route/status metadata. Never expose
  // pending-permission data, labels, config, timeline, identity or messages.
  const rawStatus=AGENT_STATES.has(snapshot.status)?snapshot.status:'unknown';
  const archived=!!snapshot.archivedAt,background=!!snapshot.background;
  const permission=!!snapshot.pendingPermissions?.length||snapshot.attentionReason==='permission';
  const activeTurn=!!snapshot.activeTurn,nextTurnPending=!!snapshot.nextTurnPending;
  const workerLabel=Object.hasOwn(snapshot.labels??{},'lyra.task-id');
  const workerMetadata=snapshot.metadata?.['lyra.dispatch-role']==='worker';
  const out={routeServerId:ref.address.serverId,routeAgentId:ref.address.agentId,agent:snapshot.id,cwd:snapshot.cwd,rawStatus,archived,background,permission,activeTurn,nextTurnPending,workerLabel,workerMetadata};
  if(q.op!=='chat-status')yes(!archived&&!background&&['initializing','running','idle'].includes(rawStatus));
  if(q.op==='agent-scope'){yes(match(snapshot.provider,PROVIDER));out.provider=snapshot.provider;}
  return out;
}
export async function observe(input,makeClient=localClient){
  const q=parse(input);const local=await makeClient();let remote;
  try{
    await local.connect();const host=hostReceipt(await local.hosts.list(),q);
    if(q.op==='host-registration')return {ok:true,op:q.op,host};
    yes(host.enabled&&host.status==='online'&&host.serverId!==null);
    remote=await local.hosts.client(host.serverId);
    const ref=remote.agents.ref(q.sourceAgentId);
    // Do not call even refresh on a mismatched authenticated SDK route.
    yes(ref?.address?.serverId===host.serverId&&ref.address.agentId===q.sourceAgentId);
    const snapshot=(await ref.refresh())?.agent;
    return {ok:true,op:q.op,host,session:agentReceipt(snapshot,q,ref,host)};
  }finally{
    // If release fails, still close the exact local client. Errors carry no data.
    try{if(remote)await remote.dispose();}finally{await local.close();}
  }
}
async function localClient(){
  // Exact reviewed local package path; never resolve a fallback global SDK.
  const {createPaseoClient}=await import(new URL('./node_modules/@getpaseo/client/dist/index.js',import.meta.url));
  const noop=()=>{};
  return createPaseoClient({url:'ws://127.0.0.1:6767/ws',connectTimeoutMs:5000,reconnect:{enabled:false},logger:{debug:noop,info:noop,warn:noop,error:noop}});
}
export async function main(input,output,makeClient=localClient){
  try{
    const chunks=[];let size=0;
    for await(const chunk of input){const b=Buffer.from(chunk);size+=b.length;yes(size<=MAX_INPUT);chunks.push(b);}
    const text=new TextDecoder('utf-8',{fatal:true}).decode(Buffer.concat(chunks));
    const q=JSON.parse(text);
    // Private caller emits compact typed JSON; this rejects duplicate keys,
    // hidden trailing documents and ambiguous encodings before opening a client.
    yes(text===JSON.stringify(q));
    const result=JSON.stringify(await observe(q,makeClient));
    yes(Buffer.byteLength(result)+1<=MAX_OUTPUT);output.write(result+'\n');return 0;
  }catch{output.write('{"ok":false}\n');return 1;}
}
if(process.argv[1]&&import.meta.url===pathToFileURL(process.argv[1]).href)process.exitCode=await main(process.stdin,process.stdout);
