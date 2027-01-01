import { HOME,projectPath,logicalProjectPath,isLyraHost,isLogicalGuestPath } from "../shared/routing.mjs";
export { HOME,projectPath,isLyraHost };
const ROOT="/home/ubuntu/projects/";
export function projectName(path) {
  return path===HOME?"Без проекта":path.startsWith(ROOT)?path.slice(ROOT.length):path.split("/").at(-1);
}
export function isRootWorkspace(w) {
  const path = w?.workspaceDirectory;
  if (!path || (path!==HOME&&!path.startsWith(ROOT)) || projectPath(path) !== path || logicalProjectPath(path)!==path || w.metadata?.["lyra.chat-workspace"]===true || w.internal || w.background || w.archivingAt || w.workspaceKind === "worktree") return false;
  const expected = path === HOME ? "Home" : projectName(path);
  return w.title === expected || w.name === expected;
}
export function catalogFromRpc(result){
  return Array.isArray(result?.projectCatalog)?result.projectCatalog.filter(p=>p&&isLogicalGuestPath(p.cwd)&&typeof p.id==="string"&&/^[a-f0-9]{32}$/.test(p.id)&&typeof p.name==="string"&&typeof p.active==="boolean"):null;
}
export function uniqueCatalog(catalog,cwd){
  const found=catalog?.filter(p=>p.cwd===cwd)??[];
  return found.length===1?found[0]:null;
}
export function targetAvailable(target){return !!target&&(target.direct===true||!!target.workspaceId);}
export function makeInventory(host, workspaces, agents, {includeArchived=false,catalog=null}={}) {
  const groups = new Map();
  for (const w of workspaces.filter(isRootWorkspace)) {
    const path = w.workspaceDirectory;
    if (!groups.has(path)) groups.set(path, []);
    groups.get(path).push(w);
  }
  if(catalog)for(const p of catalog){
    if(uniqueCatalog(catalog,p.cwd)&&!groups.has(p.cwd))groups.set(p.cwd,[]);
  }
  // Existing sessions are shown, even if their registered root is unavailable.
  const chats = [];
  for (const a of agents) {
    if ((!includeArchived&&a.archivedAt) || a.internal || a.background) continue;
    const marked=a.metadata?.["lyra.logical-project"];
    const explicit=isLogicalGuestPath(a.cwd)&&marked===a.cwd;
    const configured=uniqueCatalog(catalog,a.cwd);
    const path=explicit||configured?a.cwd:typeof a.cwd==="string"&&a.cwd.startsWith(ROOT)||a.cwd===HOME?logicalProjectPath(a.cwd):null;
    if (!path) continue;
    if (!groups.has(path)) groups.set(path, []);
    chats.push({...a, hostId:host.serverId, hostLabel:host.label, path});
  }
  const projects = [...groups].map(([path, ws]) => {
    const configured=uniqueCatalog(catalog,path);
    const known=catalog?.some(p=>p.cwd===path);
    const available=!known||configured?.active===true;
    return {
    path,name:configured?.name??projectName(path),hostId:host.serverId,hostLabel:host.label,
    workspaceId:available&&ws.length===1?ws[0].id:null,
    direct:available&&!!configured&&ws.length===0,
    logicalProjectId:configured?.id??null,
    chats:chats.filter(a=>a.path===path&&!a.archivedAt).sort((a,b)=>(b.updatedAt??"").localeCompare(a.updatedAt??"")),
    archivedChats:chats.filter(a=>a.path===path&&a.archivedAt).sort((a,b)=>b.archivedAt.localeCompare(a.archivedAt)),
  };});
  return projects.sort((a,b)=>a.path===HOME?1:b.path===HOME?-1:a.name.localeCompare(b.name));
}
// Keep live updates scoped to the same host and mounted project.
export function mergeLiveAgent(rows, host, agent) {
  const matching=rows.find(r=>r.hostId===host.serverId&&r.path===agent.cwd&&r.logicalProjectId);
  const incoming=makeInventory(host,[],[agent],{includeArchived:true,catalog:matching?[{id:matching.logicalProjectId,cwd:matching.path,name:matching.name,active:false}]:null})[0];
  const old=rows.find(r=>r.hostId===host.serverId&&(r.chats.some(a=>a.id===agent.id)||r.archivedChats.some(a=>a.id===agent.id)));
  if(!old&&!incoming)return rows;
  const updated=rows.map(r=>{
    if(r.hostId!==host.serverId||r!==old&&r.path!==incoming?.path)return r;
    const chats=r.chats.filter(a=>a.id!==agent.id),archivedChats=r.archivedChats.filter(a=>a.id!==agent.id);
    if(r.path===incoming?.path){chats.push(...incoming.chats);archivedChats.push(...incoming.archivedChats);}
    return {...r,chats,archivedChats};
  });
  if(incoming&&!updated.some(r=>r.hostId===host.serverId&&r.path===incoming.path))updated.push(incoming);
  return updated;
}
export function groupProjects(rows) {
  const map = new Map();
  for (const row of rows) {
    let group = map.get(row.path);
    if (!group) { group={path:row.path,name:row.name,targets:[],chats:[],archivedChats:[]}; map.set(row.path,group); }
    group.targets.push(row);
    group.chats.push(...row.chats);
    group.archivedChats.push(...(row.archivedChats??[]));
  }
  return [...map.values()].sort((a,b)=>a.path===HOME?1:b.path===HOME?-1:a.name.localeCompare(b.name)).map(p=>({...p,chats:p.chats.sort((a,b)=>(b.updatedAt??"").localeCompare(a.updatedAt??"")),archivedChats:p.archivedChats.sort((a,b)=>b.archivedAt.localeCompare(a.archivedAt))}));
}
export async function collectPages(list, options={}) {
  const entries = [];
  let cursor;
  const seen = new Set();
  for (;;) {
    const page = await list({...options,page:{limit:100,...(cursor?{cursor}:{})}});
    entries.push(...page.entries);
    if (!page.pageInfo?.hasMore) return entries;
    cursor=page.pageInfo.nextCursor;
    if (!cursor || seen.has(cursor)) throw Error("Повтор курсора каталога");
    seen.add(cursor);
  }
}
export function selectableModels(snapshot) {
  return (snapshot.entries??[]).filter(p=>p.enabled && p.status==="ready").flatMap(p=>
    (p.models??[]).filter(m=>m.isSelectable!==false&&typeof m.id==="string"&&m.id.trim())
      .map(m=>({key:p.provider+"/"+m.id,provider:p.provider,providerLabel:p.label??p.provider,
        id:m.id,label:m.label??m.id,description:typeof m.description==="string"?m.description:"",thinking:m.thinkingOptions??[],defaultThinking:m.defaultThinkingOptionId,isDefault:!!m.isDefault})));
}
// Use the last real owner turn, not creation/update time or a worker's report.
export function lastLeaderPreference(rows) {
  const latest=rows.flatMap(r=>[...r.chats,...r.archivedChats]).filter(a=>
    !a.background&&!a.internal&&!a.labels?.['paseo.parent-agent-id']&&!a.labels?.['lyra.task-id']&&
    typeof a.provider==='string'&&typeof a.model==='string'&&a.model&&Number.isFinite(Date.parse(a.lastUserMessageAt)))
    .sort((a,b)=>Date.parse(b.lastUserMessageAt)-Date.parse(a.lastUserMessageAt))[0];
  return latest?{key:latest.provider+'/'+latest.model,thinking:latest.effectiveThinkingOptionId??latest.thinkingOptionId??''}:null;
}
export function preferredSelection(models,preference) {
  const chosen=models.find(m=>m.key===preference?.key);
  if(!chosen)return null;
  const thinking=chosen.thinking.some(t=>t.id===preference.thinking)?preference.thinking:
    chosen.defaultThinking??chosen.thinking.find(t=>t.isDefault)?.id??'';
  return {key:chosen.key,thinking};
}
// Keep each provider's model IDs and ordering intact while presenting a grouped catalog.
export function groupModels(models, query="") {
  const terms=query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  const groups=new Map();
  for(const model of models) {
    const haystack=(model.providerLabel+" "+model.provider+" "+model.label+" "+model.id).toLowerCase();
    if(!terms.every(term=>haystack.includes(term)))continue;
    if(!groups.has(model.provider))groups.set(model.provider,{id:model.provider,label:model.providerLabel,models:[]});
    groups.get(model.provider).models.push(model);
  }
  return [...groups.values()];
}
// A Lyra chat has a dedicated local Paseo workspace, sharing the
// registered project directory (no new worktree or copy of project files).
export function newChatId(){
  return "xxxxxxxx-xxxx-4xxx-yxxx-xxxxxxxxxxxx".replace(/[xy]/g,c=>{
    const r=Math.floor(Math.random()*16);return (c==="x"?r:(r&3)|8).toString(16);
  });
}
export async function createChat(api,target,model,thinking,title,idempotencyKey,agentId=newChatId(),checkout=null,authorize=null) {
  const direct=target.direct===true;
  if(!model?.key||!targetAvailable(target)||(!direct&&projectPath(target.path)!==target.path)|| (direct&&(!isLogicalGuestPath(target.path)||checkout||!target.logicalProjectId||!authorize)))throw Error("Нужен зарегистрированный проект и модель");
  let fresh=null;
  if(!direct){
    const workspace=api.workspaces.ref(target.workspaceId);
    fresh=await workspace.refresh();
    if (!isRootWorkspace(fresh)||fresh.id!==target.workspaceId||fresh.workspaceDirectory!==target.path) throw Error("Проект изменился. Обнови каталог.");
  }
  const catalog=selectableModels(await api.providers.snapshot({cwd:target.path}));
  const chosen=catalog.find(m=>m.key===model.key);
  if (!chosen) throw Error("Модель больше недоступна. Обнови список.");
  if (thinking&&!chosen.thinking.some(t=>t.id===thinking)) throw Error("Уровень рассуждений недоступен.");
  const manualTitle=title.trim();
  const cwd=checkout??target.path;
  if(!direct&&(projectPath(cwd)!==cwd||logicalProjectPath(cwd)!==target.path))throw Error("Некорректный worktree");
  if(target.logicalProjectId&&(!authorize||!await authorize(target.logicalProjectId,target.path)))throw Error("Проект отключён или изменился. Обнови каталог.");
  const created=await api.workspaces.create({
    source:{kind:"directory",path:cwd,...(fresh?.projectId?{projectId:fresh.projectId}:{})},
    ...(manualTitle?{title:manualTitle}:{}),
    metadata:{"lyra.chat-workspace":true,"lyra.root-agent":agentId},
    idempotencyKey,background:false,
    agent:{agentId,cwd,config:{provider:chosen.key,...(thinking?{thinkingOptionId:thinking}:{})},
      title:manualTitle||undefined,metadata:{"lyra.mode-history":"tracking",...(direct?{"lyra.logical-project":target.path}:{}),...(manualTitle?{}:{"lyra.workspace-first-title":true})}}
  });
  const w=created.current()??await created.refresh();
  if(!w||w.id===fresh?.id||w.workspaceDirectory!==cwd||w.metadata?.["lyra.root-agent"]!==agentId)
    throw Error("Paseo не подтвердил отдельный workspace чата.");
  const agent=api.agents.ref(agentId);
  const a=(await agent.refresh())?.agent;
  if(!a||a.id!==agentId||a.workspaceId!==w.id||a.cwd!==cwd)throw Error("Paseo не подтвердил агента нового чата.");
  return agent;
}

// Synchronize a manual chat rename only for a verified one-chat Lyra workspace.
export async function renameWorkspaceForChat(api,route,title) {
  const agent=api.agents.ref(route.agentId),workspace=api.workspaces.ref(route.workspaceId);
  const [a,w]=await Promise.all([agent.refresh().then(r=>r?.agent),workspace.refresh()]);
  if(!a||a.id!==route.agentId||a.workspaceId!==route.workspaceId||a.cwd!==route.cwd||a.title!==title||!w||w.id!==route.workspaceId)throw Error('Чат изменился. Проверь название workspace.');
  if(w.metadata?.['lyra.chat-workspace']!==true||w.metadata?.['lyra.root-agent']!==a.id||w.workspaceDirectory!==route.cwd)return false;
  const rows=await collectPages(o=>api.agents.list(o),{filter:{includeArchived:true}});
  if(rows.some(r=>r.agent.workspaceId===route.workspaceId&&r.agent.id!==a.id))return false;
  if(a.metadata?.['lyra.workspace-first-title']===true)await agent.setMetadata({'lyra.workspace-first-title':false});
  const desired=(a.labels?.['paseo.parent-agent-id']?'Subagent: ':'')+title;
  const fresh=(await agent.refresh())?.agent,latest=await workspace.refresh();
  if(!fresh||fresh.id!==a.id||fresh.title!==title||fresh.workspaceId!==w.id||latest?.metadata?.['lyra.root-agent']!==a.id||latest?.workspaceDirectory!==route.cwd)throw Error('Чат изменился. Проверь название workspace.');
  await workspace.setTitle(desired);
  if((await workspace.refresh())?.title!==desired)throw Error('Название workspace не подтверждено.');
  return true;
}
