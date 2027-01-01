import test from 'node:test';
import assert from 'node:assert/strict';
import {cascadeTargets,validateDeleteRoute,validateCascadeHosts,sameCascade,verifyCascadeProgress,cascadeKey} from './shared/delete-target.mjs';
const uuid=n=>`00000000-0000-4000-8000-${String(n).padStart(12,'0')}`;
const root={hostId:'srv_a',vm:'lyra-qemu-a',agentId:uuid(1),title:'Root',cwd:'/home/ubuntu/projects/project',status:'idle',archivedAt:null,workspaceId:'wks_r',background:false,parentAgentId:null,parentHostId:null};
const row=(n,overrides={})=>({...root,agentId:uuid(n),title:`Chat ${n}`,workspaceId:`wks_${n}`,...overrides});
const child=row(2,{hostId:'srv_b',vm:'lyra-qemu-b',parentHostId:'srv_a',parentAgentId:root.agentId});
const grand=row(3,{hostId:'srv_b',vm:'lyra-qemu-b',parentHostId:null,parentAgentId:child.agentId,archivedAt:'2026-12-24T00:00:00Z',status:'closed'});
const unrelated=row(4,{parentHostId:'srv_c',parentAgentId:root.agentId});
const detached=row(5,{parentHostId:null,parentAgentId:null});
const route=validateDeleteRoute(root.hostId,root.agentId,root.vm);
const rows=[detached,child,unrelated,grand,root];
test('exact recursive cross-VM postorder includes archived children, excludes unrelated/unlinked',()=>{
 const t=cascadeTargets(route,rows);assert.deepEqual(t.map(x=>x.agentId),[grand.agentId,child.agentId,root.agentId]);
 assert.equal(t[0].archivedAt,grand.archivedAt);assert.equal(t[1].vm,'lyra-qemu-b');
});
test('selected child only cascades its descendants, not parent or siblings',()=>{
 const t=cascadeTargets(validateDeleteRoute(child.hostId,child.agentId,child.vm),rows);assert.deepEqual(t.map(x=>x.agentId),[grand.agentId,child.agentId]);
});
test('linked foreign project/background or cyclic subtree and duplicate rows fail closed',()=>{
 for(const c of [{...child,cwd:'/home/ubuntu/projects/other'},{...child,background:true}])assert.throws(()=>cascadeTargets(route,[root,c]));
 assert.throws(()=>cascadeTargets(route,[{...root,parentHostId:'srv_b',parentAgentId:child.agentId},child]));
 assert.throws(()=>cascadeTargets(route,[root,root]));
});
test('host scope cannot omit selected host, duplicate addresses or contain offline VM',()=>{
 const a={hostId:root.hostId,vm:root.vm,online:true},b={hostId:child.hostId,vm:child.vm,online:true};assert.deepEqual(validateCascadeHosts(route,[a,b]),[a,b]);
 for(const hosts of [[b],[a,{...b,online:false}],[a,{...b,vm:a.vm}],[a,{...b,hostId:a.hostId}]])assert.throws(()=>validateCascadeHosts(route,hosts));
});
test('confirmation rejects additions, removals, rename, status, relink or workspace changes',()=>{
 const approved=cascadeTargets(route,rows);assert(sameCascade(approved,cascadeTargets(route,[...rows].reverse())));
 for(const change of [{title:'new title'},{status:'running'},{workspaceId:'wks_new'},{parentHostId:'srv_c'},{parentAgentId:null}])assert(!sameCascade(approved,cascadeTargets(route,[root,{...child,...change},grand])));
 assert(!sameCascade(approved,cascadeTargets(route,[...rows,row(6,{parentAgentId:root.agentId,parentHostId:root.hostId})])));
});
test('postorder progress checks completed delete/archive and stops on new descendant or changed target',()=>{
 const approved=cascadeTargets(route,rows),done=new Set([cascadeKey(grand)]);
 verifyCascadeProgress(approved,cascadeTargets(route,[root,child]),done,'delete');
 assert.throws(()=>verifyCascadeProgress(approved,cascadeTargets(route,[root,child,row(8,{parentAgentId:root.agentId})]),done,'delete'));
 assert.throws(()=>verifyCascadeProgress(approved,cascadeTargets(route,[root,{...child,status:'running'}]),done,'delete'));
 done.add(cascadeKey(child));const archivedChild={...child,status:'closed',archivedAt:'2026-12-25T00:00:00Z'};
 verifyCascadeProgress(approved,cascadeTargets(route,[root,archivedChild,grand]),done,'archive');
 assert.throws(()=>verifyCascadeProgress(approved,cascadeTargets(route,[root,child,grand]),done,'archive'));
});
