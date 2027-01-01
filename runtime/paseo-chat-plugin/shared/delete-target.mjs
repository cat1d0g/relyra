import { projectPath,logicalProjectPath,isLyraHost } from "./routing.mjs";
const uuid=/^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const host=/^srv_[A-Za-z0-9_-]{1,80}$/;
const key=a=>`${a.hostId}:${a.agentId}`;
export function validateDeleteRoute(hostId,agentId,vm){
  if(typeof agentId!=="string"||!uuid.test(agentId)||typeof hostId!=="string"||!host.test(hostId)||!isLyraHost({label:vm}))throw Error("Некорректная цель удаления.");
  return {hostId,agentId,vm};
}
export function validateCascadeHosts(route,hosts){
  if(!Array.isArray(hosts)||!hosts.length||hosts.length>64)throw Error("Не удалось подтвердить список VM.");
  const ids=new Set(),vms=new Set();
  for(const h of hosts){
    if(!h||typeof h.hostId!=="string"||!host.test(h.hostId)||!isLyraHost({label:h.vm})||ids.has(h.hostId)||vms.has(h.vm))throw Error("Некорректный список VM.");
    if(h.online!==true)throw Error("Подключи все VM relyra, чтобы проверить связанные чаты.");
    ids.add(h.hostId);vms.add(h.vm);
  }
  if(!hosts.some(h=>h.hostId===route.hostId&&h.vm===route.vm))throw Error("VM выбранного чата не подтверждена.");
  return hosts.map(h=>({hostId:h.hostId,vm:h.vm,online:true}));
}
export function validateDeleteTarget(route,agent){
  if(!agent||agent.agentId!==route.agentId||agent.hostId!==route.hostId||agent.vm!==route.vm||!projectPath(agent.cwd)||agent.background!==false||
     typeof agent.title!=="string"||!["idle","closed","running","error","initializing"].includes(agent.status)||
     (agent.archivedAt!=null&&typeof agent.archivedAt!=="string")||
     typeof agent.workspaceId!=="string"||!agent.workspaceId||
     (agent.parentAgentId!=null&&(typeof agent.parentAgentId!=="string"||!uuid.test(agent.parentAgentId)))||
     (agent.parentHostId!=null&&(typeof agent.parentHostId!=="string"||!host.test(agent.parentHostId))))throw Error("Чат не найден в выбранной VM.");
  return {...route,cwd:agent.cwd,title:agent.title,status:agent.status,archivedAt:agent.archivedAt??null,workspaceId:agent.workspaceId,parentAgentId:agent.parentAgentId??null,parentHostId:agent.parentHostId??null};
}
export function sameDeletionTarget(a,b){
  return a.hostId===b.hostId&&a.agentId===b.agentId&&a.vm===b.vm&&a.cwd===b.cwd&&a.status===b.status&&a.archivedAt===b.archivedAt&&a.title===b.title&&a.workspaceId===b.workspaceId&&a.parentAgentId===b.parentAgentId&&a.parentHostId===b.parentHostId;
}
// Exact parent host + agent labels; absent host means same local VM, as in the
// Paseo tree. No task journal inference: unlink removes the actual relationship.
// A linked foreign-project/background descendant is an error, not silently deleted.
export function cascadeTargets(rootRoute,rows){
  const byKey=new Map(),children=new Map();
  for(const r of rows){
    if(!r||typeof r.agentId!=="string"||typeof r.hostId!=="string"||byKey.has(key(r)))throw Error("Не удалось однозначно проверить список чатов.");
    byKey.set(key(r),r);
    if(r.parentAgentId!=null){
      const p=`${r.parentHostId??r.hostId}:${r.parentAgentId}`;
      if(!children.has(p))children.set(p,[]);
      children.get(p).push(r);
    }
  }
  const root=validateDeleteTarget(rootRoute,byKey.get(key(rootRoute))),rootProject=logicalProjectPath(root.cwd);
  const path=new Set(),seen=new Set(),result=[];
  function walk(target){
    const k=key(target);
    if(path.has(k)||seen.has(k)||seen.size>=100)throw Error("Невозможно безопасно обработать дерево связанных чатов.");
    if(logicalProjectPath(target.cwd)!==rootProject)throw Error("Связанный чат находится вне проекта. Сначала отвяжи его.");
    path.add(k);seen.add(k);
    for(const child of (children.get(k)??[]).sort((a,b)=>key(a).localeCompare(key(b)))){
      walk(validateDeleteTarget(validateDeleteRoute(child.hostId,child.agentId,child.vm),child));
    }
    path.delete(k);result.push(target);
  }
  walk(root);return result;
}
export function sameCascade(a,b){return a.length===b.length&&a.every((target,i)=>sameDeletionTarget(target,b[i]));}
// After a confirmed postorder operation, unexpected additions, removals or
// reparenting are stale. A completed archive remains linked and archived.
export function verifyCascadeProgress(initial,current,completed,action){
  const expected=action==="delete"?initial.filter(t=>!completed.has(key(t))):initial;
  if(expected.length!==current.length)throw Error("Дерево связанных чатов изменилось. Подтверди заново.");
  for(let i=0;i<expected.length;i++){
    const a=expected[i],b=current[i];
    if(completed.has(key(a))&&action==="archive"){
      if(!b.archivedAt||!sameDeletionTarget({...a,archivedAt:b.archivedAt,status:b.status},b))throw Error("Архивация связанного чата не подтверждена.");
    }else if(!sameDeletionTarget(a,b))throw Error("Связанный чат изменился. Подтверди заново.");
  }
}
export const cascadeKey=key;

// Official in-app deep link; no subprocess or external browser is needed.
export function archivedAgentUrl(chat){
  if(!chat?.archivedAt||!projectPath(chat.cwd))throw Error("Архивный чат не найден.");
  const {hostId,agentId}=validateDeleteRoute(chat.hostId,chat.id,chat.hostLabel);
  return `paseo://h/${hostId}/agent/${agentId}`;
}
