// Test only: call the unmodified dispatch adapter with a fixed in-memory SDK.
// There is no operation for creation/cancel/send/catalog or real SDK fallback.
import {dispatch} from './dispatch.mjs';
import {Buffer} from 'node:buffer';
if (!process.permission || process.permission.has('net') || process.permission.has('child') || process.permission.has('fs.write')) process.exit(9);
const chunks=[];let size=0;
for await(const chunk of process.stdin){size+=chunk.length;if(size>4096)process.exit(8);chunks.push(chunk);}
const {scenario,query}=JSON.parse(Buffer.concat(chunks).toString('utf8'));
const TASK='acacacacacacacacacacacacacacacac',K='aabbccddeeff1234',WT='aabbccddeeff5678',P='fixture-parent',C='fixture-child',A='lyra-qemu-a',B='lyra-qemu-b',S='source-server',T='target-server';
const project='/home/ubuntu/projects/project', target='/home/ubuntu/projects/checkout';
if (query?.op!=='status'||query?.taskId!==TASK||query?.projectKey!==K||query?.targetProjectKey!==WT||query?.sourceVm!==A||query?.targetVm!==B||query?.sourceAgentId!==P||query?.childId!==C||query?.sourceServerId!==S||query?.targetServerId!==T||query?.projectPath!==project||query?.targetProjectPath!==target||Object.keys(query).length!==12) process.exit(7);
const allowed=['good','working','permission','empty-final','unicode','wrong-parent','wrong-parent-server','wrong-project','wrong-task','wrong-child','wrong-cwd','wrong-final','wrong-host','wrong-remote'];
if(!allowed.includes(scenario))process.exit(6);
const child={id:C,cwd:target,status:'idle',labels:{'lyra.task-id':TASK,'lyra.project':K,'paseo.parent-agent-id':P,'paseo.parent-server-id':S}};
if(scenario==='wrong-parent')child.labels['paseo.parent-agent-id']='other';
if(scenario==='wrong-parent-server')child.labels['paseo.parent-server-id']='other';
if(scenario==='wrong-project')child.labels['lyra.project']='0000000000000000';
if(scenario==='wrong-task')child.labels['lyra.task-id']='0'.repeat(32);
if(scenario==='wrong-child')child.id='other';
if(scenario==='wrong-cwd')child.cwd=project;
if(scenario==='permission')child.pendingPermissions=[{}];
if(scenario==='working')child.status='running';
const final=structuredClone(child);
if(scenario==='wrong-final')final.labels['paseo.parent-agent-id']='other';
const report=scenario==='empty-final'?'':scenario==='unicode'?'😀'.repeat(1500)+'end':'  fixture terminal report\u0000 repeated\n  ';
const host=(vm,serverId)=>({metadata:{lyra_vm:vm},targetDescription:'ssh://'+vm+' (daemon port 6767)',serverId,enabled:true,status:'online'});
let refreshed=0, finished=0;
const factory=async()=>({
 connect:async()=>{},
 hosts:{
  list:async()=>({self:{serverId:'local'},hosts:[host(A,S),host(B,scenario==='wrong-host'?'different-server':T)]}),
  client:async server=>{
   if(server!==T)throw new Error('test route');
   return {agents:{ref(agent){
    if(agent!==P && agent!==C)throw new Error('unexpected ref');
    return {address:{serverId:scenario==='wrong-remote'?'other':T,agentId:agent},
      refresh:async()=>{if(agent!==C||++refreshed!==1)throw new Error('bad refresh');return {agent:child};},
      waitForFinish:async ms=>{if(agent!==C||ms!==1000||++finished!==1)throw new Error('wrong finish');return {status:'idle',final,lastMessage:report};}
    };
   }},dispose:async()=>{}};
  }
 },
 close:async()=>{}
});
try{
 const result=await dispatch(query,factory);
 if(scenario.startsWith('wrong-'))process.exit(4);
 if(refreshed!==1||finished!==(['permission','working'].includes(scenario)?0:1))process.exit(5);
 process.stdout.write(JSON.stringify(result));
 }catch(e){
 const expected=scenario==='wrong-host'?'host_identity_mismatch':scenario==='wrong-remote'?'route_identity_mismatch':scenario.startsWith('wrong-')?'not_owned':null;
 if(!expected||e?.code!==expected)process.exit(4);
 if(scenario==='wrong-final'&&(refreshed!==1||finished!==1))process.exit(4);
 if(!['wrong-host','wrong-remote','wrong-final'].includes(scenario)&&refreshed!==1)process.exit(4);
 process.stdout.write('{"ok":false}');
}
