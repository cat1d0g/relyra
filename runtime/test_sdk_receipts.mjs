// Pure offline mock of the unchanged official SDK adapter. No real makeClient.
import {main} from './dispatcher-sdk/dispatch.mjs';
import {Readable} from 'node:stream';
const a='lyra-qemu-a',b='lyra-qemu-b',key='abcdef0123456789',task='ab'.repeat(16),cwd='/home/ubuntu/projects/Fixture';
const create={op:'create',sourceVm:a,targetVm:b,sourceAgentId:'parent',projectKey:key,projectPath:cwd,taskId:task,provider:'codex/demo',sourceSubdir:'.',title:'Fixture',prompt:'Synthetic fixture'};
const read={op:'status',sourceVm:a,targetVm:b,sourceAgentId:'parent',projectKey:key,projectPath:cwd,taskId:task,sourceServerId:'sa',targetServerId:'sb',childId:'child'};
const directory=(vm,s)=>({metadata:{lyra_vm:vm},serverId:s,enabled:true,status:'online',targetDescription:'ssh://'+vm+' (daemon port 6767)'});
function mock({parentStatus='idle',childStatus='idle',summary='😀 synthetic report',before=false,lost=false}={}){
 const parent={id:'parent',cwd,status:parentStatus,provider:'codex',labels:{}};
 const child={id:'child',cwd,status:childStatus,labels:{'lyra.task-id':task,'lyra.project':key,'paseo.parent-agent-id':'parent','paseo.parent-server-id':'sa'}};
 if(before)parent.id='wrong';
 function remote(s){function ref(id){const value=id==='parent'?parent:child;return {id,address:{serverId:s,agentId:id},current:()=>value,refresh:async()=>({agent:value}),waitForFinish:async()=>({status:'idle',lastMessage:summary,final:value}),archive:async()=>({archivedAt:'now'}),send:async()=>{if(lost)throw new Error('mock lost ACK');}};}
 return {agents:{ref},workspaces:{open:async()=>({id:'root',projectId:'project',directory:cwd}),create:async opts=>({id:'dedicated',directory:cwd,projectId:'project',metadata:opts.metadata,agents:{create:async req=>{if(lost)throw new Error('mock lost ACK');child.id=req.agentId;child.workspaceId='dedicated';return ref(child.id);}}})},dispose:async()=>{}};}
 return async()=>({connect:async()=>{},hosts:{list:async()=>({self:{serverId:'local'},hosts:[directory(a,'sa'),directory(b,'sb')]}),client:async s=>remote(s)},close:async()=>{}});
}
const cases=[[create,{}],[create,{before:true}],[create,{lost:true}],[read,{}],[read,{summary:''}],[{...read,op:'cancel'},{}],[{...read,op:'notify'},{}],[{...read,op:'notify'},{parentStatus:'running'}],[{...read,op:'notify'},{lost:true}]];
const rows=[];for(const [q,options] of cases){let raw='';const exit=await main(Readable.from([JSON.stringify(q)]),{write:s=>raw+=s},mock(options));rows.push([q.op,exit,raw,q]);}
process.stdout.write(JSON.stringify(rows));
