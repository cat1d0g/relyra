import React, { useEffect, useMemo, useRef, useState } from "react";
import { ActivityIndicator, Pressable, ScrollView, Text, View } from "react-native";
import { getPaseoClient, useAgents, useHosts, openExternalUrl, type PluginSidebarViewProps } from "@getpaseo/plugin/client";
import { Icon, TextInput, Modal } from "@getpaseo/plugin/client/ui";
import { collectPages, groupProjects, isLyraHost, makeInventory, mergeLiveAgent, renameWorkspaceForChat ,catalogFromRpc,targetAvailable} from "./catalog.mjs";
import { projectTree,visibleRootChats,chatKey,clickAction,chatCaption,sidebarCaption,nativeRows,matchesTree } from "./agent-tree.mjs";
import {DelegationControls} from "./delegation-ui";
import { VmUsage,type UsageResult } from "./vm-usage";
import { ModeHistory } from "./mode-history.mjs";
import { archivedAgentUrl } from "../shared/delete-target.mjs";
import { hideNativeFullMode, bindChatContext, bindSafeTabClose, readHiddenTabs, saveHiddenTabs, hideNewAgentLaunchers, bindSidebarChrome, closeModelCatalog, closeExtensionsCatalog } from "./web";

type ChatRoute={hostId:string,agentId:string,vm:string,cwd:string,workspaceId:string};
type ChatOperation='archive'|'delete';
type ChatHost={hostId:string,vm:string,online:boolean};
type ChatOperationTarget={hostId:string,agentId:string,title:string};
type PreparedChat=ChatOperationTarget&{token:string,cwd:string,vm:string,status:string,archived:boolean,descendants:Array<ChatOperationTarget&{vm:string,archived:boolean}>};
type ChatJob={id:string,action:ChatOperation,title:string,targets:ChatOperationTarget[],state:'queued'|'running'|'complete'|'failed',affected?:number,error?:string};
export function NativeSidebar({theme,navigation,active}:PluginSidebarViewProps,{openCreate,openBlank,prepareDelete,confirmDelete,listChatOperations,renameChat,unlinkChat,readUsage,delegationCall,openModels,openExtensions,openToolchains}:{
  openCreate:(path?:string,origin?:Record<string,string>)=>void,openBlank:(hostId:string,workspaceId:string,projectPath:string)=>void,
  prepareDelete:(hostId:string,agentId:string,vm:string,hosts:ChatHost[],action:ChatOperation)=>Promise<PreparedChat>,
  confirmDelete:(token:string)=>Promise<{queued:true,id:string}>,listChatOperations:()=>Promise<{jobs:ChatJob[]}>,
  renameChat:(input:ChatRoute&{title:string})=>Promise<{title:string}>,unlinkChat:(input:ChatRoute&{parentHostId:string,parentAgentId:string})=>Promise<{unlinked:true}>,
  readUsage:(hostId:string,vm:string,refresh:boolean)=>Promise<UsageResult>,delegationCall:(input:any)=>Promise<any>,openModels:(params:Record<string,string>)=>void,openExtensions:()=>void,openToolchains:()=>void
}) {
  const c=theme.colors;
  const hosts=useHosts().filter(isLyraHost);
  const online=hosts.filter(h=>h.status==="online");
  const hostKey=online.map(h=>h.serverId+":"+h.label).sort().join("|");
  const refs=useAgents({hosts:online.map(h=>h.serverId)});
  const [inventory,setInventory]=useState<ReturnType<typeof makeInventory>>([]);
  const [error,setError]=useState("");
  const [notice,setNoticeState]=useState<{text:string,transient:boolean}|null>(null);
  function setNotice(text:string,transient=false){setNoticeState(text?{text,transient}:null);}
  useEffect(()=>{
    if(!notice?.transient)return;
    const timer=setTimeout(()=>setNoticeState(current=>current===notice?null:current),3000);
    return()=>clearTimeout(timer);
  },[notice]);
  const [loading,setLoading]=useState(true);
  const [revision,setRevision]=useState(0);
  const [search,setSearch]=useState("");
  const [collapsed,setCollapsed]=useState<Record<string,boolean>>({});
  const [expandedChats,setExpandedChats]=useState<Record<string,boolean>>({});
  const [nativeChildren,setNativeChildren]=useState<Map<string,ReturnType<typeof nativeRows>>>(new Map());
  const [archiveExpanded,setArchiveExpanded]=useState<Record<string,boolean>>({});
  const [menu,setMenu]=useState<{key:string,x:number,y:number}|null>(null);
  const [deletion,setDeletion]=useState<Awaited<ReturnType<typeof prepareDelete>>|null>(null);
  const [deleteBusy,setDeleteBusy]=useState(false);
  const [deleteError,setDeleteError]=useState("");
  const [deleteOpen,setDeleteOpen]=useState(false);
  const [manageAction,setManageAction]=useState<ChatOperation>('delete');
  const [jobs,setJobs]=useState<ChatJob[]>([]);
  const [optimisticJobs,setOptimisticJobs]=useState<ChatJob[]>([]);
  const sentTokens=useRef(new Set<string>());
  const reportedJobs=useRef(new Set<string>());
  const pollJobsRef=useRef<()=>void>(()=>{});
  const operationRows=useMemo(()=>{
    const byId=new Map([...optimisticJobs,...jobs].map(j=>[j.id,j]));
    const active=[...byId.values()].filter(j=>j.state==='queued'||j.state==='running');
    const byChat=new Map<string,ChatJob>();for(const j of active)for(const t of j.targets)byChat.set(t.hostId+':'+t.agentId,j);
    return {active,byChat};
  },[jobs,optimisticJobs]);
  useEffect(()=>{
    let live=true,busy=false,initial=true;
    async function poll(){
      if(!live||busy)return;busy=true;
      try{
        const result=await listChatOperations();if(!live)return;
        setJobs(old=>JSON.stringify(old)===JSON.stringify(result.jobs)?old:result.jobs);
        const ids=new Set(result.jobs.map(j=>j.id));setOptimisticJobs(old=>old.some(j=>ids.has(j.id))?old.filter(j=>!ids.has(j.id)):old);
        let refresh=false;
        for(const job of result.jobs){
          if(job.state!=='complete'&&job.state!=='failed'||reportedJobs.current.has(job.id))continue;
          reportedJobs.current.add(job.id);
          if(!initial||job.state==='failed'){
            setNotice(job.state==='failed'?`${job.title}: ${job.error??'Операция не подтверждена.'}`:job.action==='archive'?`Чатов архивировано: ${job.affected??0}.`:`Чатов удалено: ${job.affected??0}.`,job.state==='complete');refresh=true;
          }
        }
        if(refresh)setRevision(v=>v+1);initial=false;
      }catch{ /* Keep the last known queue; do not retry mutations. */ }
      finally{busy=false;}
    }
    pollJobsRef.current=()=>void poll();void poll();const timer=setInterval(()=>void poll(),1200);
    return()=>{live=false;clearInterval(timer);pollJobsRef.current=()=>{};};
  },[]);
  const [archiveBusy,setArchiveBusy]=useState(false);
  const [editTarget,setEditTarget]=useState<{chat:RowChat,action:'rename'|'unlink'}|null>(null);
  const [editTitle,setEditTitle]=useState('');
  const [editError,setEditError]=useState('');
  const [editBusy,setEditBusy]=useState(false);
  const editLock=useRef(false);
  const hidden=useRef(readHiddenTabs());
  const [,hiddenRevision]=useState(0);
  const latestRows=useRef<RowChat[]>([]);
  const reconcileInventory=useRef<()=>void>(()=>{});
  const inFlightUpdates=useRef<Map<string,{host:any,agent:any}>|null>(null);
  function updateLiveAgent(host:any,agent:any){
    inFlightUpdates.current?.set(host.serverId+":"+agent.id,{host,agent});
    setInventory(old=>mergeLiveAgent(old,host,agent));
  }
  const activeAgentRef=useRef(active.agent);activeAgentRef.current=active.agent;
  type RowChat=ReturnType<typeof makeInventory>[number]["chats"][number];

  const deleteLock=useRef(false);
  useEffect(()=>bindChatContext((key,x,y)=>setMenu({key,x,y})),[]);
  useEffect(()=>bindSidebarChrome(),[]);
  const rowKey=(a:{hostId:string,id:string})=>a.hostId+":"+a.id;

  const projects=useMemo(()=>groupProjects(inventory),[inventory]);
  latestRows.current=projects.flatMap(p=>[...p.chats,...p.archivedChats]);
  const keyFor=(hostId:string,id:string)=>hostId+":"+id;
  const watchKeys=latestRows.current.filter(a=>!a.archivedAt&&(a.status==='running'||expandedChats[rowKey(a)]||(active.agent?.id===a.id&&active.agent?.hostId===a.hostId)))
    .sort((a,b)=>Number(b.id===active.agent?.id)-Number(a.id===active.agent?.id)).slice(0,12).map(rowKey).sort().join('|');
  useEffect(()=>{
    let live=true,timer:ReturnType<typeof setTimeout>;
    const keys=watchKeys.split('|').filter(Boolean);
    async function read(){
      const rows=latestRows.current.filter(a=>keys.includes(rowKey(a)));
      const results=await Promise.all(rows.map(async a=>{
        try{const page=await getPaseoClient(a.hostId).agents.ref(a.id).timeline.refetch({direction:'tail',limit:80});return [rowKey(a),nativeRows(page.entries,a)] as const;}
        catch{return [rowKey(a),[]] as const;}
      }));
      if(!live)return;
      setNativeChildren(old=>{const next=new Map(old);for(const [key,children] of results)next.set(key,children);for(const key of next.keys())if(!latestRows.current.some(a=>rowKey(a)===key))next.delete(key);return next;});
      timer=setTimeout(read,5000);
    }
    if(keys.length)void read();return()=>{live=false;clearTimeout(timer);};
  },[watchKeys]);
  function changeHidden(hostId:string,id:string,hide:boolean){
    const key=keyFor(hostId,id);
    if(hide)hidden.current.add(key);else hidden.current.delete(key);
    saveHiddenTabs(hidden.current);hiddenRevision(v=>v+1);
  }
  useEffect(()=>{
    const w=active.workspace;
    if(!w||!online.some(h=>h.serverId===w.hostId))return;
    return bindSafeTabClose({
      hostId:w.hostId,workspaceId:w.id,
      isHidden:id=>hidden.current.has(keyFor(w.hostId,id)),
      isActive:id=>activeAgentRef.current?.hostId===w.hostId&&activeAgentRef.current?.id===id,
      onClose:id=>{
        const chat=latestRows.current.find(a=>a.hostId===w.hostId&&a.id===id&&a.workspaceId===w.id);
        if(!chat)return "block";
        if(chat.archivedAt)return "native";
        changeHidden(w.hostId,id,true);setNotice("Вкладка скрыта, агент сохранён.",true);
        return "hide";
      },
      onBlank:()=>{
        const chat=latestRows.current.find(a=>a.hostId===w.hostId&&a.workspaceId===w.id);
        openBlank(w.hostId,w.id,chat?.path??"");
      },
      onFault:()=>setNotice("Чат ещё не подтверждён. Повтори закрытие после загрузки списка.")
    });
  },[active.workspace?.hostId,active.workspace?.id,hostKey]);

  const hasWorkspaceAgent=!!active.workspace&&latestRows.current.some(a=>a.hostId===active.workspace?.hostId&&a.workspaceId===active.workspace?.id);
  useEffect(()=>{
    if(hasWorkspaceAgent&&active.workspace&&online.some(h=>h.serverId===active.workspace?.hostId))return hideNewAgentLaunchers(active.workspace.hostId,active.workspace.id);
  },[hasWorkspaceAgent,active.workspace?.hostId,active.workspace?.id,hostKey]);
  const modes=useRef(new ModeHistory());
  const modeAgents=useRef(new Map<string,any>());
  const [,modeRevision]=useState(0);
  const persisted=useRef(new Set<string>());
  function observeMode(hostId:string,agent:any){
    const key=hostId+":"+agent.id;
    modeAgents.current.set(key,agent);
    modes.current.restore(hostId,agent);
    if(modes.current.needsPersist(hostId,agent)&&!persisted.current.has(key)){
      persisted.current.add(key);
      void Promise.resolve().then(()=>getPaseoClient(hostId).agents.ref(agent.id).setMetadata({"lyra.mode-history":"varied"})).catch(()=>persisted.current.delete(key));
    }
  }
  useEffect(()=>{
    let live=true;
    const releases:Array<()=>void>=[];
    for(const h of online){
      let snapshots=0;
      void Promise.resolve().then(()=>getPaseoClient(h.serverId).agents.list({subscribe:{},page:{limit:100},filter:{includeArchived:false}})).then(result=>{
        if(!live){void result.subscription.release();return;}
        const off=result.subscription.subscribe({
          snapshot(snapshot){
            if(!live)return;
            if(snapshots++||snapshot.pageInfo.hasMore)modes.current.disconnect(h.serverId);
            if(!snapshot.pageInfo.hasMore)modes.current.online(h.serverId);
            for(const e of snapshot.entries)observeMode(h.serverId,e.agent);
            reconcileInventory.current();modeRevision(v=>v+1);
          },
          update(message){
            if(!live||message.type!=="agent_update")return;
            if(message.payload.kind==="upsert"){
              observeMode(h.serverId,message.payload.agent);updateLiveAgent(h,message.payload.agent);
            }else if(message.payload.kind==="remove"){
              modeAgents.current.delete(h.serverId+":"+message.payload.agentId);
              // Removal from the active list may mean archive, not deletion.
              reconcileInventory.current();
            }
            modeRevision(v=>v+1);
          },
          error(){modes.current.disconnect(h.serverId);if(live){reconcileInventory.current();modeRevision(v=>v+1);}}
        });
        releases.push(()=>{off();void result.subscription.release();});
      }).catch(()=>{modes.current.disconnect(h.serverId);if(live)modeRevision(v=>v+1);});
    }
    return()=>{live=false;for(const h of online)modes.current.disconnect(h.serverId);for(const release of releases)release();modeAgents.current.clear();};
  },[hostKey]);
  const activeMode=active.agent?modeAgents.current.get(active.agent.hostId+":"+active.agent.id):null;
  const modeLabel=activeMode?.availableModes?.find((m:any)=>m.id===activeMode.currentModeId)?.label;
  const hideMode=!!active.agent&&!!active.workspace&&!!activeMode&&activeMode.workspaceId===active.workspace.id&&active.agent.hostId===active.workspace.hostId&&online.some(h=>h.serverId===active.agent?.hostId)&&modes.current.hidden(active.agent.hostId,activeMode);
  useEffect(()=>{
    if(hideMode&&active.agent&&active.workspace&&modeLabel)return hideNativeFullMode(active.agent.hostId,active.workspace.id,modeLabel);
  },[hideMode,active.agent?.hostId,active.agent?.id,active.workspace?.id,modeLabel]);
  useEffect(()=>{
    let live=true,fetching=false,dirty=false,timer:ReturnType<typeof setTimeout>;
    const schedule=()=>{if(!live)return;if(fetching){dirty=true;return;}clearTimeout(timer);timer=setTimeout(refresh,150);};
    reconcileInventory.current=schedule;
    async function refresh(){
      if(!live||fetching)return;fetching=true;dirty=false;
      const updates=new Map<string,{host:any,agent:any}>();inFlightUpdates.current=updates;
      const catalog=await delegationCall({op:"project-catalog"}).then(catalogFromRpc).catch(()=>null);
      const results=await Promise.all(online.map(async h=>{
        try{
          const client=getPaseoClient(h.serverId);
          const [ws,agents]=await Promise.all([collectPages(o=>client.workspaces.list(o)),collectPages(o=>client.agents.list(o),{filter:{includeArchived:true}})]);
          return {rows:makeInventory(h,ws,agents.map(a=>a.agent),{includeArchived:true,catalog}),error:""};
        }catch{return {rows:[],error:h.label};}
      }));
      if(!live)return;
      let rows=results.flatMap(r=>r.rows);for(const {host,agent} of updates.values())rows=mergeLiveAgent(rows,host,agent);
      inFlightUpdates.current=null;fetching=false;
      setInventory(rows);setError(results.filter(r=>r.error).map(r=>r.error).join(", "));setLoading(false);
      timer=setTimeout(refresh,dirty?150:5000);
    }
    void refresh();return()=>{live=false;clearTimeout(timer);if(reconcileInventory.current===schedule)reconcileInventory.current=()=>{};inFlightUpdates.current=null;};
  },[hostKey,revision]);
  function action(label:string,icon:string,onPress:()=>void,disabled=false){
    return <Pressable accessibilityRole="button" accessibilityLabel={label} disabled={disabled} onPress={onPress} style={({pressed})=>({padding:6,borderRadius:6,backgroundColor:pressed?c.surface2:"transparent",opacity:disabled?.4:1})}><Icon name={icon} color={c.foregroundMuted} size={15}/></Pressable>;
  }
  function createFor(path?:string){
    const origin:Record<string,string>={};
    if(active.workspace&&online.some(h=>h.serverId===active.workspace?.hostId)){
      origin.returnHostId=active.workspace.hostId;origin.returnWorkspaceId=active.workspace.id;
      if(active.agent?.hostId===active.workspace.hostId)origin.returnAgentId=active.agent.id;
    }
    openCreate(path,origin);
  }
  const menuAgent=menu&&projects.flatMap(p=>[...p.chats,...p.archivedChats]).find(a=>rowKey(a)===menu.key);
  function askEdit(action:'rename'|'unlink'){
    if(!menuAgent||editLock.current||operationRows.byChat.has(rowKey(menuAgent)))return;
    if(action==='unlink'&&!menuAgent.labels?.['paseo.parent-agent-id'])return;
    setEditTarget({chat:menuAgent,action});setEditTitle(menuAgent.title??'');setEditError('');setMenu(null);
  }
  async function confirmEdit(){
    if(!editTarget||editLock.current)return;
    const {chat,action}=editTarget,title=editTitle.trim();
    if(action==='rename'&&(!title||title.length>100||/[\p{C}]/u.test(title)))return;
    const route={hostId:chat.hostId,agentId:chat.id,vm:chat.hostLabel,cwd:chat.cwd,workspaceId:chat.workspaceId};
    editLock.current=true;setEditBusy(true);setEditError('');
    try{
      if(action==='rename'){
        const result=await renameChat({...route,title});if(result.title!==title)throw Error('Название не подтверждено.');
        try{await renameWorkspaceForChat(getPaseoClient(route.hostId),route,title);}catch{throw Error('Чат переименован, но название workspace не подтверждено. Проверь список.');}
      }else{
        const parentAgentId=chat.labels?.['paseo.parent-agent-id'],parentHostId=chat.labels?.['paseo.parent-server-id']??chat.hostId;
        if(typeof parentAgentId!=='string'||typeof parentHostId!=='string')throw Error('Связь уже изменилась.');
        const result=await unlinkChat({...route,parentAgentId,parentHostId});if(!result.unlinked)throw Error('Отвязка не подтверждена.');
        if(chat.title)try{await renameWorkspaceForChat(getPaseoClient(route.hostId),route,chat.title);}catch{throw Error('Субагент отвязан, но название workspace не подтверждено.');}
      }
      setNotice(action==='rename'?'Чат переименован.':'Субагент стал самостоятельным чатом.',true);setEditTarget(null);setRevision(v=>v+1);
    }catch(e){setEditError(e instanceof Error?e.message:'Операция не подтверждена.');setRevision(v=>v+1);}
    finally{editLock.current=false;setEditBusy(false);}
  }
  async function showArchived(chat:RowChat){
    if(archiveBusy)return;
    setArchiveBusy(true);setNotice("");
    try{
      if(!online.some(h=>h.serverId===chat.hostId&&h.label===chat.hostLabel))throw Error("VM не подключена.");
      if(typeof openExternalUrl!=="function")throw Error("Эта версия Paseo не поддерживает открытие ссылки внутри приложения.");
      const url=archivedAgentUrl(chat);changeHidden(chat.hostId,chat.id,false);await openExternalUrl(url);
    }
    catch(e){setNotice(e instanceof Error?e.message:"Не удалось открыть архив.");}
    finally{setArchiveBusy(false);}
  }
  async function askManage(action:ChatOperation){
    if(!menuAgent||deleteLock.current||operationRows.byChat.has(rowKey(menuAgent))||action==='archive'&&menuAgent.archivedAt)return;
    setMenu(null);setDeletion(null);setDeleteError('');setManageAction(action);setDeleteOpen(true);setDeleteBusy(true);deleteLock.current=true;
    try{setDeletion(await prepareDelete(menuAgent.hostId,menuAgent.id,menuAgent.hostLabel,hosts.map(h=>({hostId:h.serverId,vm:h.label,online:h.status==='online'})),action));}
    catch(e){setDeleteError(e instanceof Error?e.message:'Не удалось проверить дерево чатов.');}
    finally{setDeleteBusy(false);deleteLock.current=false;}
  }
  async function deleteConfirmed(){
    if(!deletion||deleteLock.current||sentTokens.current.has(deletion.token))return;
    const prepared=deletion,action=manageAction;sentTokens.current.add(prepared.token);
    setOptimisticJobs(old=>[...old,{id:prepared.token,action,title:prepared.title,state:'queued',targets:[{hostId:prepared.hostId,agentId:prepared.agentId,title:prepared.title},...prepared.descendants]}]);
    // The user's explicit confirmation is now immutable; close immediately.
    setDeleteOpen(false);setDeletion(null);setDeleteError('');setDeleteBusy(false);
    try{const result=await confirmDelete(prepared.token);if(!result.queued||result.id!==prepared.token)throw Error('Постановка в очередь не подтверждена.');}
    catch(e){setOptimisticJobs(old=>old.filter(j=>j.id!==prepared.token));setNotice(e instanceof Error?e.message:'Постановка не подтверждена. Проверь список.');setRevision(v=>v+1);}
    finally{pollJobsRef.current();}
  }
  const q=search.trim().toLowerCase();
  function toggleChildren(key:string){setExpandedChats(v=>({...v,[key]:!v[key]}));}
  function openRow(a:RowChat){
    if(operationRows.byChat.has(rowKey(a)))return;
    if(a.archivedAt){void showArchived(a);return;}
    const ref=refs.find(r=>r.hostId===a.hostId&&r.id===a.id);
    if(ref){changeHidden(a.hostId,a.id,false);navigation.openAgent(ref);}
  }
  function branchConnector(marginLeft:number,last:boolean){
    const color=c.foregroundMuted;
    return <View pointerEvents="none" style={{position:'absolute',top:0,bottom:0,left:marginLeft-13,width:20,opacity:.32}}>
      {!last&&<View style={{position:'absolute',left:0,top:0,bottom:0,width:1,backgroundColor:color}}/>}
      <View style={{position:'absolute',left:0,top:0,width:20,height:19,borderBottomWidth:1,borderLeftWidth:last?1:0,borderBottomLeftRadius:last?4:0,borderColor:color}}/>
    </View>;
  }
  function renderChat(a:RowChat,children:ReturnType<typeof projectTree>["children"],depth=0,lastSibling=false,pinned=false){
    const key=chatKey(a),sub=children.get(key)??[],native=nativeChildren.get(key)??[];
    const hasChildren=!pinned&&sub.length+native.length>0;
    const selected=active.agent?.id===a.id&&active.agent?.hostId===a.hostId;
    const ref=refs.find(r=>r.hostId===a.hostId&&r.id===a.id);
    const expanded=hasChildren&&(!!expandedChats[key]||!!q);
    const waiting=!!a.pendingPermissions?.length;
    const running=!waiting&&(!!a.activeTurn||a.status==='running'||a.status==='initializing'||!!a.nextTurnPending);
    const operation=operationRows.byChat.get(key);
    const child=depth>0;
    const marginLeft=8+Math.min(depth,5)*20;
    const titleColor=selected||!child?c.foreground:c.foregroundMuted;
    const visibleSub=sub.filter(child=>!q||matchesTree(child,children,nativeChildren,q));
    const visibleNative=native.filter(n=>!q||(`${n.title} ${chatCaption(n)}`).toLowerCase().includes(q));
    const nativeMargin=8+Math.min(depth+1,5)*20;
    return <View key={key} style={{position:'relative'}}>
      {child&&branchConnector(marginLeft,lastSibling)}
      <Pressable testID={"lyra-chat-row-"+rowKey(a)} accessibilityRole="button" accessibilityLabel={a.title??"Новый чат"} accessibilityState={{selected,disabled:!!operation||!ref&&!a.archivedAt,...(hasChildren?{expanded}:{})}} disabled={!!operation||!ref&&!a.archivedAt}
          onPress={()=>clickAction(selected,hasChildren,hidden.current.has(key))==='toggle'?toggleChildren(key):openRow(a)} style={({pressed})=>({marginLeft,flexDirection:'row',alignItems:'center',borderRadius:6,backgroundColor:selected||pressed?c.surface2:'transparent',opacity:operation?.48:ref||a.archivedAt?1:.5})}>
        <View style={{width:depth?7:4}}/>
        <View style={{flex:1,minWidth:0,paddingHorizontal:5,paddingVertical:child?5:7,gap:2}}>
          <View style={{flexDirection:'row',alignItems:'center',gap:4}}>
            <Text numberOfLines={1} style={{flexShrink:1,minWidth:0,color:titleColor,fontSize:child?11:12,fontWeight:selected?'600':child?'400':'500'}}>{a.title??'Новый чат'}</Text>
            {!!a.archivedAt&&<Icon name="Archive" size={11} color={c.foregroundMuted}/>}
          </View>
          <Text numberOfLines={1} style={{color:c.foregroundMuted,fontSize:10,opacity:child&&!selected?.82:1}}>{sidebarCaption(a,child)}{operation?` • ${operation.state==='queued'?'В очереди':operation.action==='archive'?'Архивация…':'Удаление…'}`:''}</Text>
        </View>
        <View style={{paddingRight:6,alignItems:'center',justifyContent:'center'}}>{operation?(operation.state==='queued'?<Icon name="Clock" size={12} color={c.foregroundMuted}/>:<ActivityIndicator size={11} color={c.foregroundMuted} style={{width:11,height:11}}/>):waiting?<Icon name="CircleAlert" size={11} color={c.statusWarning}/>:a.status==='error'?<Icon name="CircleAlert" size={11} color={c.statusDanger}/>:running?<ActivityIndicator size={11} color={c.statusSuccess??'#36b37e'} style={{width:11,height:11}}/> :child&&!a.archivedAt&&a.lastUserMessageAt?<Icon name="Check" size={11} color={c.foregroundMuted}/>:null}</View>
        {hasChildren&&<View pointerEvents="none" style={{padding:6,marginRight:2,flexDirection:'row',alignItems:'center',gap:6}}>
          {!expanded&&<View style={{flexDirection:'row',alignItems:'center',gap:3}}><Icon name="Bot" size={12} color={c.foregroundMuted}/><Text style={{color:c.foregroundMuted,fontSize:10}}>{sub.length+native.length}</Text></View>}
          <Icon name={expanded?'ChevronDown':'ChevronRight'} size={12} color={c.foregroundMuted}/></View>}
      </Pressable>
      {expanded&&<View style={{marginTop:2,marginBottom:3,position:'relative'}}>
        {visibleSub.map((child,i)=>renderChat(child,children,depth+1,i===visibleSub.length-1&&!visibleNative.length))}
        {visibleNative.map((n,i)=><View key={key+':native:'+n.id} style={{position:'relative'}}>
          {branchConnector(nativeMargin,i===visibleNative.length-1)}
          <Pressable accessibilityRole="button" accessibilityLabel={'Native: '+n.title} onPress={()=>openRow(a)} style={({pressed})=>({marginLeft:nativeMargin,paddingVertical:5,paddingLeft:12,paddingRight:22,borderRadius:6,gap:2,backgroundColor:pressed?c.surface2:'transparent'})}>
          <View style={{flexDirection:'row',alignItems:'center',gap:5}}>
            <Text numberOfLines={1} style={{flex:1,color:c.foregroundMuted,fontSize:11}}>{n.title}</Text><Text style={{color:c.foregroundMuted,fontSize:9,backgroundColor:c.surface2,paddingHorizontal:4,borderRadius:3}}>Native</Text>
            </View>
          <View pointerEvents="none" style={{position:'absolute',right:6,top:0,bottom:0,justifyContent:'center'}}>{n.status==='running'&&running?<ActivityIndicator size={11} color={c.statusSuccess??'#36b37e'} style={{width:11,height:11}}/>:<Icon name={n.status==='error'?'CircleAlert':'Bot'} size={11} color={n.status==='error'?c.statusDanger:c.foregroundMuted}/>}</View>
          <Text numberOfLines={1} style={{color:c.foregroundMuted,fontSize:10}}>{chatCaption(n)}</Text>
          </Pressable></View>)}
      </View>}
    </View>;
  }
  return <View nativeID="lyra-native-sidebar" style={{flex:1,minHeight:0,position:"relative"}}>
    <View style={{padding:10,gap:8}}>
      <View style={{flexDirection:"row",alignItems:"center",gap:3}}>
        <Text style={{flex:1,fontSize:13,fontWeight:"600",color:c.foreground}}>relyra</Text>
        {action("Обновить список","RefreshCw",()=>setRevision(v=>v+1))}
      </View>
      <Pressable accessibilityRole="button" onPress={()=>createFor()} style={{flexDirection:"row",alignItems:"center",gap:7,padding:8,borderRadius:7,backgroundColor:c.surface2}}><Icon name="Plus" size={15} color={c.foreground}/><Text style={{fontSize:13,color:c.foreground}}>Новый чат</Text></Pressable>
      <View style={{flexDirection:"row",alignItems:"center",gap:5,paddingHorizontal:7,borderRadius:7,backgroundColor:c.surface2}}><Icon name="Search" size={14} color={c.foregroundMuted}/><TextInput value={search} onChangeText={setSearch} placeholder="Поиск чатов" accessibilityLabel="Поиск чатов relyra" style={{flex:1,minWidth:0,paddingVertical:7,color:c.foreground,fontSize:12}}/></View>
      <Text style={{color:c.foregroundMuted,fontSize:11}}>{online.length} онлайн · {hosts.length} VM</Text>
      {operationRows.active.length>0&&<View style={{flexDirection:'row',alignItems:'center',gap:5}}><ActivityIndicator size={10} color={c.foregroundMuted}/><Text style={{color:c.foregroundMuted,fontSize:10}}>Операций: {operationRows.active.length} · в очереди {operationRows.active.filter(j=>j.state==='queued').length}</Text></View>}
      {!!notice&&<Text style={{color:c.foregroundMuted,fontSize:11}}>{notice.text}</Text>}
      {!!error&&<Text style={{color:c.statusWarning,fontSize:11}}>Не удалось загрузить: {error}</Text>}
    </View>
    <ScrollView style={{flex:1,minHeight:0}} contentContainerStyle={{paddingHorizontal:6,paddingBottom:15,gap:5}}>
      {loading&&<ActivityIndicator color={c.accent}/>}
      {projects.map((p,index)=>{
        const tree=projectTree(p);
        const filter=(a:RowChat)=>!q||p.name.toLowerCase().includes(q)||matchesTree(a,tree.children,nativeChildren,q);
        const chats=tree.roots.filter(filter);
        const archived=tree.archivedRoots.filter(filter);
        if(q&&!chats.length&&!archived.length&&!p.name.toLowerCase().includes(q))return null;
        return <View key={p.path} style={{marginTop:index&&!q?8:0,paddingTop:index&&!q?7:0,paddingBottom:4,borderTopWidth:index&&!q?1:0,borderTopColor:c.border}}>
          <View style={{flexDirection:"row",alignItems:"center",marginBottom:3}}>
            <Pressable accessibilityRole="button" accessibilityState={{expanded:!collapsed[p.path]}} onPress={()=>setCollapsed(v=>({...v,[p.path]:!v[p.path]}))} style={{flex:1,flexDirection:"row",alignItems:"center",height:36,paddingHorizontal:7,gap:7}}>
              <Icon name={collapsed[p.path]?"ChevronRight":"ChevronDown"} size={15} color={c.foregroundMuted}/><Text numberOfLines={1} style={{flex:1,fontSize:14,fontWeight:"600",color:c.foreground}}>{p.name}</Text><View style={{flexDirection:'row',alignItems:'center',gap:3}}><Icon name="MessageSquare" size={12} color={c.foregroundMuted}/><Text style={{color:c.foregroundMuted,fontSize:11}}>{chats.length}</Text></View>
            </Pressable>
            {action("Новый чат в "+p.name,"Plus",()=>createFor(p.path),!p.targets.some(targetAvailable))}
          </View>
          {collapsed[p.path]?visibleRootChats([...chats,...archived],true,active.agent).map(a=>renderChat(a,tree.children,0,false,true)):chats.map(a=>renderChat(a,tree.children))}
          {!collapsed[p.path]&&archived.length>0&&<View style={{marginLeft:8}}>
            <Pressable accessibilityRole="button" accessibilityLabel={"Архивные чаты "+p.name+" ("+archived.length+")"} accessibilityState={{expanded:!!archiveExpanded[p.path]||!!q}} onPress={()=>setArchiveExpanded(v=>({...v,[p.path]:!v[p.path]}))} style={({pressed})=>({flexDirection:"row",alignItems:"center",gap:6,paddingHorizontal:7,paddingVertical:7,borderRadius:6,backgroundColor:pressed?c.surface2:"transparent"})}>
              <Icon name={archiveExpanded[p.path]||q?"ChevronDown":"ChevronRight"} size={13} color={c.foregroundMuted}/><Icon name="Archive" size={13} color={c.foregroundMuted}/><Text style={{flex:1,color:c.foregroundMuted,fontSize:11}}>Архив</Text><Text style={{color:c.foregroundMuted,fontSize:10}}>{archived.length}</Text>
            </Pressable>
            {visibleRootChats(archived,!archiveExpanded[p.path]&&!q,active.agent).map(a=>renderChat(a,tree.children,0,false,!archiveExpanded[p.path]&&!q))}
          </View>}
        </View>;
      })}
    </ScrollView>
    <DelegationControls chat={latestRows.current.find(a=>!a.archivedAt&&a.id===active.agent?.id&&a.hostId===active.agent?.hostId&&a.workspaceId===active.workspace?.id)} call={delegationCall} theme={theme} active={active} hosts={hosts} onOpen={r=>{
      const a=latestRows.current.find(a=>a.id===r.parent&&a.hostLabel===r.vm&&(!('hostId'in r)||a.hostId===r.hostId));if(a)openRow(a);
    }}/>
    <Pressable accessibilityRole="button" accessibilityLabel="Доступные модели" onPress={()=>{
      if(closeModelCatalog())return;
      const a=latestRows.current.find(a=>a.id===active.agent?.id&&a.hostId===active.agent?.hostId);
      openModels(a?{vm:a.hostLabel,parent:a.id,cwd:a.cwd}:{});
    }} style={({pressed})=>({flexDirection:'row',gap:6,alignItems:'center',paddingHorizontal:12,paddingVertical:8,backgroundColor:pressed?c.surface2:'transparent'})}>
      <Icon name="Layers" size={15} color={c.foregroundMuted}/><Text style={{flex:1,fontSize:12,color:c.foreground}}>Доступные модели</Text><Icon name="ChevronRight" size={13} color={c.foregroundMuted}/>
    </Pressable>
    <Pressable accessibilityRole="button" accessibilityLabel="Skills и MCP" onPress={()=>{if(!closeExtensionsCatalog())openExtensions();}} style={({pressed})=>({flexDirection:'row',gap:6,alignItems:'center',paddingHorizontal:12,paddingVertical:8,backgroundColor:pressed?c.surface2:'transparent'})}>
      <Icon name="Plug" size={15} color={c.foregroundMuted}/><Text style={{flex:1,fontSize:12,color:c.foreground}}>Skills и MCP</Text><Icon name="ChevronRight" size={13} color={c.foregroundMuted}/>
    </Pressable>
    <Pressable accessibilityRole="button" accessibilityLabel="Toolchain" onPress={openToolchains} style={({pressed})=>({flexDirection:'row',gap:6,alignItems:'center',paddingHorizontal:12,paddingVertical:8,backgroundColor:pressed?c.surface2:'transparent'})}><Icon name="Layers" size={15} color={c.foregroundMuted}/><Text style={{flex:1,fontSize:12,color:c.foreground}}>Toolchain · Host Shell</Text><Icon name="ChevronRight" size={13} color={c.foregroundMuted}/></Pressable>
    <VmUsage hosts={hosts} theme={theme} read={readUsage}/>
    {menu&&menuAgent&&!operationRows.byChat.has(rowKey(menuAgent))&&<>
      <Pressable accessibilityRole="button" accessibilityLabel="Закрыть контекстное меню" onPress={()=>setMenu(null)} style={{position:"absolute",top:0,bottom:0,left:0,right:0,zIndex:50}}/>
      <View style={{position:"absolute",left:menu.x,top:menu.y,zIndex:51,width:200,backgroundColor:c.surface0,borderColor:c.border,borderWidth:1,borderRadius:7,padding:4}}>
        <Pressable accessibilityRole="button" onPress={()=>askEdit('rename')} style={({pressed})=>({flexDirection:"row",alignItems:"center",gap:7,padding:9,borderRadius:5,backgroundColor:pressed?c.surface2:"transparent"})}>
          <Icon name="Pencil" size={15} color={c.foregroundMuted}/><Text style={{color:c.foreground,fontSize:12}}>Переименовать чат</Text>
        </Pressable>
        {!!menuAgent.labels?.['paseo.parent-agent-id']&&<Pressable accessibilityRole="button" onPress={()=>askEdit('unlink')} style={({pressed})=>({flexDirection:"row",alignItems:"center",gap:7,padding:9,borderRadius:5,backgroundColor:pressed?c.surface2:"transparent"})}>
          <Icon name="Unlink" size={15} color={c.foregroundMuted}/><Text style={{color:c.foreground,fontSize:12}}>Отвязать субагента</Text>
        </Pressable>}
        {!menuAgent.archivedAt&&<Pressable accessibilityRole="button" onPress={()=>void askManage('archive')} style={({pressed})=>({flexDirection:"row",alignItems:"center",gap:7,padding:9,borderRadius:5,backgroundColor:pressed?c.surface2:"transparent"})}>
          <Icon name="Archive" size={15} color={c.foregroundMuted}/><Text style={{color:c.foreground,fontSize:12}}>Архивировать</Text>
        </Pressable>}
        <Pressable accessibilityRole="button" onPress={()=>void askManage('delete')} style={({pressed})=>({flexDirection:"row",alignItems:"center",gap:7,padding:9,borderRadius:5,backgroundColor:pressed?c.surface2:"transparent"})}>
          <Icon name="Trash2" size={15} color={c.statusDanger}/><Text style={{color:c.statusDanger,fontSize:12}}>Удалить навсегда</Text>
        </Pressable>
      </View>
    </>}
    <Modal title={editTarget?.action==='unlink'?'Отвязать субагента?':'Переименовать чат'} open={!!editTarget} onOpenChange={open=>{if(!open&&!editBusy)setEditTarget(null);}}>
      <Modal.Content>
        {editTarget?.action==='rename'?<TextInput value={editTitle} onChangeText={setEditTitle} editable={!editBusy} maxLength={100} placeholder="Название чата" accessibilityLabel="Новое название чата" style={{padding:10,borderRadius:7,borderWidth:1,borderColor:c.border,color:c.foreground,backgroundColor:c.surface1}}/>:<View style={{gap:6}}><Text style={{color:c.foreground,fontWeight:'600'}}>{editTarget?.chat.title}</Text><Text style={{color:c.foregroundMuted,fontSize:12}}>Чат станет самостоятельным. Его история и работа сохранятся.</Text></View>}
        {!!editError&&<Text style={{color:c.statusWarning,fontSize:13}}>{editError}</Text>}
        <View style={{flexDirection:'row',justifyContent:'flex-end',gap:8,marginTop:8}}>
          <Pressable disabled={editBusy} onPress={()=>setEditTarget(null)} style={{padding:10}}><Text style={{color:c.foreground}}>Отмена</Text></Pressable>
          <Pressable accessibilityRole="button" disabled={editBusy||editTarget?.action==='rename'&&!editTitle.trim()} onPress={()=>void confirmEdit()} style={{padding:10,borderRadius:7,backgroundColor:c.accent,opacity:editBusy?.4:1}}><Text style={{color:c.accentForeground,fontWeight:'600'}}>{editTarget?.action==='unlink'?'Отвязать':'Сохранить'}</Text></Pressable>
        </View>
      </Modal.Content>
    </Modal>
    <Modal title={manageAction==='archive'?'Архивировать чат?':'Удалить чат навсегда?'} open={deleteOpen} onOpenChange={open=>{if(!deleteBusy){setDeleteOpen(open);if(!open)setDeletion(null);}}}>
      <Modal.Content>
        {deleteBusy&&<ActivityIndicator color={c.accent}/>}
        {deletion&&<View style={{gap:7}}>
          <Text style={{color:c.foreground,fontSize:15,fontWeight:"600"}}>{deletion.title}</Text>
          <Text style={{color:c.foregroundMuted,fontSize:12}}>{deletion.vm.replace(/^lyra-qemu-/,'')} · {deletion.cwd}</Text>
          {deletion.descendants.length>0&&<View style={{gap:4}}><Text style={{color:c.foreground,fontSize:13,fontWeight:'500'}}>Связанные субагенты: {deletion.descendants.length}</Text><ScrollView style={{maxHeight:180}}>{deletion.descendants.map(a=><Text key={a.hostId+':'+a.agentId} style={{color:c.foregroundMuted,fontSize:12,paddingVertical:3}}>{a.title} · {a.vm.replace(/^lyra-qemu-/,'')}{a.archived?' · архив':''}</Text>)}</ScrollView></View>}
          <Text style={{color:c.foreground,fontSize:13,lineHeight:19}}>{manageAction==='archive'?'Работа выбранного чата и связанных субагентов будет остановлена, история останется в архиве.':'История выбранного чата и связанных субагентов будет безвозвратно удалена из Paseo. Работа будет остановлена. Файлы проекта не удаляются.'}</Text>
        </View>}
        {!!deleteError&&<Text style={{color:c.statusWarning,fontSize:13}}>{deleteError}</Text>}
        <View style={{flexDirection:"row",justifyContent:"flex-end",gap:8}}>
          <Pressable disabled={deleteBusy} accessibilityRole="button" onPress={()=>{setDeleteOpen(false);setDeletion(null);}} style={{padding:10}}><Text style={{color:c.foreground}}>Отмена</Text></Pressable>
          <Pressable disabled={deleteBusy||!deletion} accessibilityRole="button" onPress={deleteConfirmed} style={{padding:10,borderRadius:7,backgroundColor:manageAction==='archive'?c.accent:c.statusDanger,opacity:deleteBusy||!deletion?.4:1}}><Text style={{fontWeight:"600",color:manageAction==='archive'?c.accentForeground:"#fff"}}>{manageAction==='archive'?'Архивировать':'Удалить навсегда'}</Text></Pressable>
        </View>
      </Modal.Content>
    </Modal>
  </View>;
}
