export const chatKey=a=>`${a.hostId}:${a.id}`;
// Only exact Paseo parent addresses create a relationship. Keep orphaned, cyclic,
// or cross-project rows accessible rather than hiding them under a guessed parent.
export function projectTree(project){
  const all=[...project.chats,...project.archivedChats];
  const byKey=new Map(all.map(a=>[chatKey(a),a]));
  const parentOf=new Map();
  for(const a of all){
    const id=a.labels?.['paseo.parent-agent-id'];
    const host=a.labels?.['paseo.parent-server-id']??a.hostId;
    if(typeof id!=='string'||!id||typeof host!=='string')continue;
    const key=chatKey(a),parent=`${host}:${id}`;
    if(parent!==key&&byKey.has(parent))parentOf.set(key,parent);
  }
  for(const key of byKey.keys()){
    const path=new Set([key]);let current=parentOf.get(key);
    while(current){if(path.has(current)){parentOf.delete(key);break;}path.add(current);current=parentOf.get(current);}
  }
  const children=new Map(),roots=[],archivedRoots=[];
  for(const a of all){
    const parent=parentOf.get(chatKey(a));
    if(parent){if(!children.has(parent))children.set(parent,[]);children.get(parent).push(a);}
    else (a.archivedAt?archivedRoots:roots).push(a);
  }
  return {roots,archivedRoots,children};
}
// A collapsed group keeps exactly its selected root, never a linked child.
export function visibleRootChats(roots,collapsed,active){
  if(!collapsed)return roots;
  if(!active?.id||!active?.hostId)return [];
  return roots.filter(a=>a.id===active.id&&a.hostId===active.hostId&&!a.labels?.['paseo.parent-agent-id']);
}
export function clickAction(selected,hasChildren,hidden=false){return selected&&hasChildren&&!hidden?'toggle':'open';}
function isolated(a){return typeof a.cwd==='string'&&/^\/home\/ubuntu\/projects\/lyra-wt-[a-f0-9]{32}-/.test(a.cwd)?'Worktree':'';}
function nonempty(s){return typeof s==='string'&&s.trim()?s.trim():'';}
export function chatCaption(a){
  const vm=nonempty(a.hostLabel).replace(/^lyra-qemu-/,'');
  const id=nonempty(a.effectiveThinkingOptionId)||nonempty(a.thinkingOptionId);
  const choice=(a.controls??[]).filter(c=>c.type==='select'&&/reasoning|thinking/i.test(c.key??'')).flatMap(c=>c.choices??[]).find(c=>c.value===id);
  const reasoning=id&&(nonempty(choice?.label)||id.replace(/^./,s=>s.toUpperCase()));
  return [vm,nonempty(a.model)||nonempty(a.provider),reasoning,isolated(a)].filter(Boolean).join(' • ');
}
export function sidebarCaption(a,isChild=false){
  return isChild||a.labels?.['paseo.parent-agent-id']?chatCaption(a):[nonempty(a.hostLabel).replace(/^lyra-qemu-/,''),isolated(a)].filter(Boolean).join(' • ');
}
export function nativeRows(entries,parent){
  const results=new Map();
  for(const {item} of entries??[]){
    if(item?.type!=='tool_call'||typeof item.callId!=='string')continue;
    const d=item.detail??{};
    const explicitAntigravity=parent.provider==='antigravity'&&item.name==='invoke_subagent';
    if(d.type!=='sub_agent'&&!explicitAntigravity)continue;
    const key=nonempty(d.childSessionId)||item.callId;
    const title=nonempty(d.description)||nonempty(d.subAgentType)||(explicitAntigravity?'Субагент Antigravity':'Субагент');
    // Tool completion is not necessarily child completion (e.g. background Task).
    // Show an observed native call, never manufacture a separate Paseo chat or model.
    results.set(key,{id:key,title:title.slice(0,120),hostLabel:parent.hostLabel,provider:parent.provider,
      status:item.status==='running'?'running':item.status==='failed'?'error':item.status==='canceled'?'canceled':'observed'});
  }
  return [...results.values()];
}
export function matchesTree(a,children,natives,query){
  if(!query)return true;
  if([a.title,chatCaption(a)].some(s=>typeof s==='string'&&s.toLowerCase().includes(query)))return true;
  return (natives.get(chatKey(a))??[]).some(n=>`${n.title} ${chatCaption(n)}`.toLowerCase().includes(query))||
    (children.get(chatKey(a))??[]).some(n=>matchesTree(n,children,natives,query));
}
