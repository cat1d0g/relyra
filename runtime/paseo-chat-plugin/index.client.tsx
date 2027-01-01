import React, { useEffect, useMemo, useRef, useState } from "react";
import { ActivityIndicator, Pressable, ScrollView, Text, View } from "react-native";
import { getPaseoClient, useHosts, type PluginClientContext, type PluginScreenProps } from "@getpaseo/plugin/client";
import { SidebarRow, TextInput, Icon, ProviderIcon } from "@getpaseo/plugin/client/ui";
import { collectPages, createChat, newChatId, groupModels, groupProjects, isLyraHost, makeInventory, selectableModels, lastLeaderPreference, preferredSelection,catalogFromRpc,uniqueCatalog,targetAvailable } from "./client/catalog.mjs";
import { NativeSidebar } from "./client/native-sidebar";
import {prepareDeleteChat,confirmDeleteChat,chatOperationsRpc} from "./shared/delete-chat";
import {renameChatRpc,unlinkChatRpc} from "./shared/chat-actions";
import {delegationUi} from "./shared/delegation-ui";
import {capabilityFromRpc,capabilityMessage} from "./shared/worktree-capability.mjs";
import {ModelCatalog,ToolchainSettings} from "./client/delegation-ui";
import {ExtensionsCatalog} from "./client/extensions";
import { vmUsageRpc } from "./shared/vm-usage";

type Row=ReturnType<typeof makeInventory>[number];
type Project=ReturnType<typeof groupProjects>[number];
type Model=ReturnType<typeof selectableModels>[number];
const vmName=(s:string)=>s.replace(/^lyra-qemu-/,"");

function NewChat({theme,host,params,navigation}:PluginScreenProps,{call}:{call:(input:any)=>Promise<any>}){
  const c=theme.colors;
  const online=useHosts().filter(h=>h.serverId!==host.id&&isLyraHost(h)&&h.status==="online");
  const hostKey=online.map(h=>h.serverId+":"+h.label).sort().join("|");
  const [inventory,setInventory]=useState<Row[]>([]);
  const [errors,setErrors]=useState<string[]>([]);
  const [loading,setLoading]=useState(true);
  const [project,setProject]=useState(params?.projectPath??"");
  const [vm,setVm]=useState("");
  const [models,setModels]=useState<Model[]>([]);
  const [model,setModel]=useState("");
  const [modelQuery,setModelQuery]=useState("");
  const [thinkingQuery,setThinkingQuery]=useState("");
  const [modelVendor,setModelVendor]=useState("");
  const [selector,setSelector]=useState<"model"|"thinking"|"">("");
  const [toolbarWidth,setToolbarWidth]=useState(0);
  const [anchors,setAnchors]=useState<Record<string,{x:number,y:number,width:number,height:number}>>({});
  const [thinking,setThinking]=useState("");
  const [title,setTitle]=useState("");
  const [isolate,setIsolate]=useState(false);
  const [worktree,setWorktree]=useState<{key:string,worktree:boolean,reason:string}|null>(null);
  const createId=useRef<string|null>(null);
  const [modelBusy,setModelBusy]=useState(false);
  const [formError,setFormError]=useState("");
  const [creating,setCreating]=useState(false);
  const [created,setCreated]=useState<{agentId:string,serverId:string}|null>(null);
  const lock=useRef(false);
  const projects=useMemo(()=>groupProjects(inventory),[inventory]);
  const chosen=projects.find(p=>p.path===project);
  const targets=chosen?.targets.filter(t=>targetAvailable(t)&&online.some(h=>h.serverId===t.hostId))??[];
  const target=targets.find(t=>t.hostId===vm);
  const picked=models.find(m=>m.key===model);
  const modelGroups=useMemo(()=>groupModels(models,modelQuery),[models,modelQuery]);
  const activeVendor=modelGroups.find(g=>g.id===modelVendor)??modelGroups[0];
  const modelKey=target?target.hostId+":"+target.workspaceId+":"+target.logicalProjectId+":"+target.path:"";

  const capability=worktree?.key===modelKey?worktree:{worktree:false,reason:"checking"};
  useEffect(()=>{
    let live=true,timer:ReturnType<typeof setTimeout>;
    if(!target||target.path==="/home/ubuntu"){setWorktree(null);setIsolate(false);return;}
    setWorktree(null);setIsolate(false);
    async function refresh(){
      let value;
      try{value=capabilityFromRpc(await call({op:"worktree-capability",cwd:target!.path}));}
      catch{value={worktree:false,reason:"unavailable"};}
      if(!live)return;
      setWorktree({key:modelKey,...value});
      timer=setTimeout(refresh,4000);
    }
    void refresh();return()=>{live=false;clearTimeout(timer);};
  },[modelKey]);

  useEffect(()=>{
    let live=true,timer:ReturnType<typeof setTimeout>;
    async function refresh(){
      const catalog=await call({op:"project-catalog"}).then(catalogFromRpc).catch(()=>null);
      const results=await Promise.all(online.map(async h=>{
        try{
          const api=getPaseoClient(h.serverId);
          const [ws,entries]=await Promise.all([collectPages(o=>api.workspaces.list(o)),collectPages(o=>api.agents.list(o),{filter:{includeArchived:true}})]);
          return {rows:makeInventory(h,ws,entries.map(e=>e.agent),{includeArchived:true,catalog}),error:""};
        }catch{return {rows:[],error:h.label};}
      }));
      if(!live)return;
      setInventory(results.flatMap(r=>r.rows));setErrors(results.filter(r=>r.error).map(r=>r.error));setLoading(false);
      timer=setTimeout(refresh,8000);
    }
    void refresh();return()=>{live=false;clearTimeout(timer);};
  },[hostKey]);
  useEffect(()=>{
    if(!project&&projects.length)setProject(projects.find(p=>p.targets.some(targetAvailable))?.path??"");
  },[project,inventory]);
  useEffect(()=>{
    if(!chosen)return;
    if(!targets.some(t=>t.hostId===vm))setVm(targets[0]?.hostId??"");
  },[project,targets.map(t=>t.hostId).join("|"),vm]);
  useEffect(()=>{
    let live=true;
    setModels([]);setModel("");setThinking("");setModelQuery("");setModelVendor("");setThinkingQuery("");setSelector("");setFormError("");
    if(!target){setModelBusy(false);return;}
    setModelBusy(true);
    Promise.resolve().then(()=>getPaseoClient(target.hostId).providers.waitForReady({cwd:target.path,timeoutMs:15000}))
      .then(s=>{if(!live)return;const options=selectableModels(s);setModels(options);
        const preferred=preferredSelection(options,lastLeaderPreference(inventory));
        if(preferred){setModel(preferred.key);setThinking(preferred.thinking);}
        if(!options.length)setFormError("В выбранной VM нет доступных моделей.");})
      .catch(()=>{if(live)setFormError("Не удалось загрузить каталог моделей. Проверь VM и авторизацию.");})
      .finally(()=>{if(live)setModelBusy(false);});
    return()=>{live=false;};
  },[modelKey]);
  function selectProject(p:Project){if(lock.current||created)return;setProject(p.path);setVm("");setIsolate(false);createId.current=null;setFormError("");}
  function selectModel(m:Model){if(lock.current||created)return;setModel(m.key);setThinking(m.defaultThinking??m.thinking.find(t=>t.isDefault)?.id??"");setSelector("");setModelQuery("");}
  function cancel(){
    if(lock.current||!navigation)return;
    const origin=projects.flatMap(p=>[...p.chats,...p.archivedChats]).find(a=>a.id===params?.returnAgentId&&a.hostId===params?.returnHostId);
    if(origin){navigation.openAgent({agentId:origin.id,serverId:origin.hostId});return;}
    const workspace=projects.flatMap(p=>p.targets).find(t=>t.workspaceId===params?.returnWorkspaceId&&t.hostId===params?.returnHostId)??target??projects.flatMap(p=>p.targets).find(t=>t.workspaceId);
    if(workspace?.workspaceId)navigation.openWorkspace({workspaceId:workspace.workspaceId,serverId:workspace.hostId});
    else setFormError("Закрой форму штатной кнопкой Paseo.");
  }
  async function submit(){
    if(lock.current||!navigation)return;
    if(created){try{navigation.openAgent(created);}catch{setFormError("Чат создан, открой его из списка relyra.");}return;}
    if(!target||!picked||!online.some(h=>h.serverId===vm)||!modelKey)return;
    lock.current=true;setCreating(true);setFormError("");
    try{
      const agentId=createId.current??(createId.current=newChatId());
      let checkout=null;
      if(isolate&&target.path!=="/home/ubuntu"){
        let current;
        try{current=capabilityFromRpc(await call({op:"worktree-capability",cwd:target.path}));}
        catch{current={worktree:false,reason:"unavailable"};}
        setWorktree({key:modelKey,...current});
        if(!current.worktree){setFormError(capabilityMessage(current)+" Отключи изоляцию, чтобы создать обычный чат.");return;}
        const token=agentId.replaceAll("-","");
        let result=await call({op:"create-worktree",vm:target.hostLabel,cwd:target.path,token});
        let job=result.worktreeJob;
        for(let i=0;i<120&&job&&["queued","running"].includes(job.state);i++){
          await new Promise(r=>setTimeout(r,1000));job=(await call({op:"worktree-status",token})).worktreeJob;
        }
        if(job?.state!=="complete"||typeof job.checkout!=="string")throw Error(job?.error??"Worktree не подтверждён.");
        checkout=job.checkout;
      }
      const authorize=async(id:string,cwd:string)=>{
        const catalog=catalogFromRpc(await call({op:"project-catalog"}));
        const row=uniqueCatalog(catalog,cwd);
        return row?.active===true&&row.id===id;
      };
      const agent=await createChat(getPaseoClient(target.hostId),target,picked,thinking,title,"lyra-chat-"+agentId,agentId,checkout,authorize);
      if(!agent?.id)throw Error("Нет ID сессии");
      const next={agentId:agent.id,serverId:target.hostId};
      setCreated(next);
      try{navigation.openAgent(next);}catch{setFormError("Чат создан, открой его из списка relyra.");}
    }catch(error){setFormError(isolate&&error instanceof Error&&error.message.includes("worktree")?error.message:"Paseo не подтвердил создание. Проверь список чатов перед повтором.");}
    finally{lock.current=false;setCreating(false);}
  }
  const muted={color:c.foregroundMuted,fontSize:theme.fontSize?.sm??12};
  const label={color:c.foregroundMuted,fontSize:theme.fontSize?.sm??12,fontWeight:"500" as const};
  const border={borderWidth:1,borderColor:c.border};
  const text=(s:string,style={})=><Text style={{color:c.foreground,...style}}>{s}</Text>;
  function button(s:string,action:()=>void,opts:{primary?:boolean,disabled?:boolean,quiet?:boolean}={}){
    return <Pressable accessibilityRole="button" disabled={opts.disabled||creating} onPress={action} style={({pressed})=>({paddingHorizontal:13,paddingVertical:9,borderRadius:10,alignItems:"center",justifyContent:"center",backgroundColor:opts.primary?c.accent:opts.quiet?"transparent":c.surface2,opacity:opts.disabled||creating?.45:pressed?.72:1})}><Text style={{color:opts.primary?c.accentForeground:c.foreground,fontSize:13,fontWeight:"600"}}>{s}</Text></Pressable>;
  }
  const section=(name:string,body:React.ReactNode,raised=false)=><View style={{gap:9,zIndex:raised?20:0}}><Text style={label}>{name}</Text>{body}</View>;
  const chip=(name:string,selected:boolean,action:()=>void,disabled=false)=><Pressable key={name} accessibilityRole="button" disabled={disabled||creating} onPress={action}
    style={({pressed})=>({borderRadius:9,paddingHorizontal:12,paddingVertical:9,backgroundColor:selected||pressed?c.surface2:c.surface1,borderWidth:1,borderColor:selected?c.border:"transparent",opacity:disabled?.5:1,flexDirection:"row",alignItems:"center",gap:7})}>
    {selected&&<Icon name="Check" size={14} color={c.accent}/>}<Text style={{fontSize:13,fontWeight:selected?"600":"400",color:c.foreground}}>{name}</Text>
  </Pressable>;
  const displayThinking=(value:string)=>value.toLowerCase()==="xhigh"?"Очень высокий":value?value[0].toUpperCase()+value.slice(1):"По умолчанию";
  const selectorButton=(kind:"model"|"thinking",name:string,icon:React.ReactNode,disabled=false)=><Pressable
      onLayout={({nativeEvent:{layout}})=>setAnchors(prev=>{const a=prev[kind];return a&&a.x===layout.x&&a.y===layout.y&&a.width===layout.width&&a.height===layout.height?prev:{...prev,[kind]:layout};})}
      accessibilityRole="button" accessibilityLabel={kind==="model"?"Выбрать модель: "+name:"Выбрать уровень рассуждений: "+name}
      accessibilityState={{expanded:selector===kind,disabled}} disabled={disabled||creating}
      onPress={()=>{if(kind==="model"){setModelQuery("");setModelVendor(picked?.provider??"");}else setThinkingQuery("");setSelector(v=>v===kind?"":kind);}}
      style={({pressed})=>({flexDirection:"row",alignItems:"center",gap:7,paddingHorizontal:9,paddingVertical:9,borderRadius:20,backgroundColor:selector===kind||pressed?c.surface2:"transparent",opacity:disabled?.5:1})}>
      {icon}<Text numberOfLines={1} style={{color:c.foregroundMuted,fontSize:14,maxWidth:260}}>{name}</Text><Icon name="ChevronDown" size={14} color={c.foregroundMuted}/>
    </Pressable>;
  function popupStyle(kind:"model"|"thinking",preferredWidth:number) {
    const a=anchors[kind];
    const available=toolbarWidth||preferredWidth;
    const w=Math.min(preferredWidth,available);
    return {position:"absolute" as const,top:(a?a.y+a.height:46)+8,left:Math.max(0,Math.min(a?.x??0,available-w)),width:w,zIndex:30};
  }
  const form=<>
    <ScrollView style={{flex:1,minHeight:0}} contentContainerStyle={{padding:28,alignItems:"center"}}>
      <View style={{width:"100%",maxWidth:680,gap:21,position:"relative"}}>
        {selector!==""&&<Pressable accessibilityRole="button" accessibilityLabel="Закрыть меню выбора" onPress={()=>setSelector("")} style={{position:"absolute",top:0,left:0,right:0,bottom:0,zIndex:10}}/>}
        <View style={{gap:5}}>{text("С чего начнём?",{fontSize:theme.fontSize?.["2xl"]??24,fontWeight:"600",letterSpacing:-.5})}<Text style={{color:c.foregroundMuted,fontSize:14,lineHeight:21}}>Выбери проект, виртуальную машину и модель.</Text></View>
        {section("Проект",<View style={{flexDirection:"row",flexWrap:"wrap",gap:8}}>{projects.map(p=>chip(p.name,p.path===project,()=>selectProject(p),!p.targets.some(targetAvailable)))}</View>)}
        {section("Виртуальная машина",<View style={{flexDirection:"row",flexWrap:"wrap",gap:8}}>{targets.map(t=>chip(vmName(t.hostLabel),t.hostId===vm,()=>{if(vm!==t.hostId){createId.current=null;setIsolate(false);}setVm(t.hostId);}))}{!targets.length&&text("Нет доступной VM или рабочая папка проекта отключена.",muted)}</View>)}
        {section("Модель",<View style={{position:"relative",zIndex:20}}>
          <View onLayout={({nativeEvent:{layout}})=>setToolbarWidth(layout.width)} style={{...border,borderRadius:14,padding:5,backgroundColor:c.surface1,flexDirection:"row",alignItems:"center",flexWrap:"wrap",gap:4}}>
            {selectorButton("model",modelBusy?"Загрузка…":picked?.label??"Выбрать модель",
              picked?<ProviderIcon provider={picked.provider} hostId={target?.hostId} size={17} color={c.foregroundMuted}/>:<Icon name="Bot" size={17} color={c.foregroundMuted}/>,!target||modelBusy)}
            {!!picked?.thinking.length&&selectorButton("thinking",displayThinking(picked.thinking.find(t=>t.id===thinking)?.label??thinking),<Icon name="Brain" size={17} color={c.foregroundMuted}/>)}
          </View>
          {selector==="model"&&<View style={{...popupStyle("model",560),...border,borderRadius:9,backgroundColor:c.surface0,overflow:"hidden"}}>
            <View style={{paddingHorizontal:13,paddingVertical:13,borderBottomWidth:1,borderColor:c.border,backgroundColor:c.surface1,flexDirection:"row",alignItems:"center",gap:9}}>
              <Icon name="Search" size={18} color={c.foregroundMuted}/>
              <TextInput value={modelQuery} onChangeText={setModelQuery} placeholder="Поиск моделей..." placeholderTextColor={c.foregroundMuted} accessibilityLabel="Найти модель" style={{flex:1,minWidth:0,color:c.foreground,fontSize:14}}/>
            </View>
            <View style={{flexDirection:"row",height:300,minHeight:0}}>
              <ScrollView style={{width:"34%",flexGrow:0,flexShrink:0,borderRightWidth:1,borderColor:c.border}}>
                {modelGroups.map(g=><Pressable key={g.id} accessibilityRole="button" accessibilityState={{selected:activeVendor?.id===g.id}} disabled={creating} onPress={()=>setModelVendor(g.id)} style={({pressed})=>({paddingHorizontal:12,paddingVertical:11,flexDirection:"row",alignItems:"center",gap:8,backgroundColor:activeVendor?.id===g.id||pressed?c.surface2:"transparent"})}>
                  <ProviderIcon provider={g.id} hostId={target?.hostId} size={17} color={c.foregroundMuted}/>
                  <Text numberOfLines={1} style={{flex:1,color:c.foreground,fontSize:14}}>{g.label}</Text>
                </Pressable>)}
              </ScrollView>
              <View style={{flex:1,minWidth:0,minHeight:0}}>
                {activeVendor?<><View style={{paddingHorizontal:12,paddingVertical:10}}><Text style={{color:c.foreground,fontWeight:"500",fontSize:13}}>{activeVendor.label}</Text></View>
                  <ScrollView nestedScrollEnabled style={{flex:1,minHeight:0}}>
                    {activeVendor.models.map(m=><Pressable key={m.key} accessibilityRole="button" accessibilityState={{selected:model===m.key}} disabled={creating} onPress={()=>selectModel(m)} style={({pressed})=>({paddingHorizontal:12,paddingVertical:10,backgroundColor:model===m.key||pressed?c.surface2:"transparent",flexDirection:"row",alignItems:"center",gap:9})}>
                      <ProviderIcon provider={m.provider} hostId={target?.hostId} size={16} color={c.foregroundMuted}/><Text numberOfLines={1} style={{color:c.foreground,fontSize:14,maxWidth:"72%"}}>{m.label}</Text>
                      <Text numberOfLines={1} style={{flex:1,minWidth:0,color:c.foregroundMuted,fontSize:12}}>{m.description}</Text>
                      {model===m.key&&<Icon name="Check" size={16} color={c.foregroundMuted}/>}
                    </Pressable>)}
                  </ScrollView></>:<Text style={{...muted,padding:12}}>Ничего не найдено.</Text>}
              </View>
            </View>
          </View>}
          {selector==="thinking"&&picked&&<View style={{...popupStyle("thinking",206),...border,borderRadius:9,backgroundColor:c.surface0,overflow:"hidden"}}>
            <View style={{paddingHorizontal:12,paddingVertical:11,borderBottomWidth:1,borderColor:c.border,backgroundColor:c.surface1,flexDirection:"row",alignItems:"center",gap:9}}>
              <Icon name="Search" size={17} color={c.foregroundMuted}/>
              <TextInput value={thinkingQuery} onChangeText={setThinkingQuery} placeholder="Поиск..." placeholderTextColor={c.foregroundMuted} accessibilityLabel="Найти уровень рассуждений" style={{flex:1,minWidth:0,color:c.foreground,fontSize:14}}/>
            </View>
            <ScrollView style={{maxHeight:280}}>
              {picked.thinking.filter(t=>(displayThinking(t.label)+" "+t.id).toLowerCase().includes(thinkingQuery.trim().toLowerCase())).map(t=><Pressable key={t.id} accessibilityRole="button" accessibilityState={{selected:thinking===t.id}} disabled={creating} onPress={()=>{setThinking(t.id);setSelector("");}} style={({pressed})=>({flexDirection:"row",alignItems:"center",gap:9,paddingHorizontal:12,paddingVertical:10,backgroundColor:thinking===t.id||pressed?c.surface2:"transparent"})}>
                <Icon name="Brain" size={16} color={c.foreground}/><Text style={{flex:1,color:c.foreground,fontSize:14}}>{displayThinking(t.label)}</Text>{thinking===t.id&&<Icon name="Check" size={16} color={c.foregroundMuted}/>}
              </Pressable>)}
              {!picked.thinking.some(t=>(displayThinking(t.label)+" "+t.id).toLowerCase().includes(thinkingQuery.trim().toLowerCase()))&&<Text style={{...muted,padding:12}}>Нет совпадений</Text>}
            </ScrollView>
          </View>}
        </View>,selector!=="")}
        {project!=="/home/ubuntu"&&!!project&&<Pressable accessibilityRole="switch" accessibilityState={{checked:isolate,disabled:!capability.worktree&&!isolate}} disabled={creating||!!created||(!capability.worktree&&!isolate)} onPress={()=>{setIsolate(v=>v?false:capability.worktree);createId.current=null;}} style={{flexDirection:"row",alignItems:"center",gap:12,padding:12,...border,borderRadius:9,backgroundColor:c.surface1}}><View style={{flex:1,gap:5}}><Text style={{color:c.foreground,fontSize:14,fontWeight:"500"}}>Изолировать изменения</Text><Text style={muted}>Создать отдельный Git worktree для параллельной работы над независимыми задачами, не затрагивая основной проект. База: последний commit, без незакоммиченных изменений.</Text>{!capability.worktree&&<Text style={muted}>{capabilityMessage(capability)}{isolate?" Отключи изоляцию, чтобы продолжить.":""}</Text>}</View><View style={{width:36,height:20,borderRadius:10,padding:2,alignItems:isolate?"flex-end":"flex-start",backgroundColor:isolate?c.accent:c.surface2}}><View style={{width:16,height:16,borderRadius:8,backgroundColor:isolate?c.accentForeground:c.foregroundMuted}}/></View></Pressable>}
        {section("Название (необязательно)",<View style={{...border,borderRadius:9,padding:12,backgroundColor:c.surface1}}><TextInput value={title} onChangeText={setTitle} editable={!creating} placeholder="Новый чат" placeholderTextColor={c.foregroundMuted} accessibilityLabel="Название чата" style={{color:c.foreground,fontSize:14}}/></View>)}
        {loading&&<ActivityIndicator color={c.accent}/>}
        {!loading&&!projects.length&&<Text style={muted}>Нет доступных рабочих пространств relyra. Проверь VM и подключение Paseo.</Text>}
        {errors.length>0&&<Text style={{...muted,color:c.statusWarning}}>Не удалось загрузить: {errors.map(vmName).join(", ")}</Text>}
        {formError&&<View style={{padding:12,borderRadius:9,backgroundColor:c.surface2}}><Text style={{color:c.statusWarning,fontSize:13,lineHeight:19}}>{formError}</Text></View>}
        <View style={{flexDirection:"row",justifyContent:"flex-end",gap:8,alignItems:"center"}}>{creating&&<ActivityIndicator color={c.accent}/>}
          {button("Отмена",cancel,{quiet:true})}
          {button(creating?"Создаём…":created?"Открыть чат":"Создать чат",submit,{primary:true,disabled:!created&&(!target||!picked||modelBusy||creating||(isolate&&!capability.worktree))})}
        </View>
      </View>
    </ScrollView>
  </>;
  return <View style={{flex:1,minHeight:0,backgroundColor:c.surface0}}>{form}</View>;
}

function EmptyWorkspace({theme,params,navigation,openScreen}:PluginScreenProps){
  return <View style={{flex:1,minHeight:0,alignItems:"center",justifyContent:"center",gap:12,padding:24,backgroundColor:theme.colors.surface0}}>
    <Icon name="MessageSquare" size={28} color={theme.colors.foregroundMuted}/>
    <Text style={{color:theme.colors.foreground,fontSize:20,fontWeight:"600"}}>Нет открытых вкладок</Text>
    <Text style={{color:theme.colors.foregroundMuted,textAlign:"center",fontSize:13}}>Чаты продолжают работать. Открой любой чат из списка relyra.</Text>
    <Pressable accessibilityRole="button" onPress={()=>openScreen?.({screenId:"chat",params:{...(params?.projectPath?{projectPath:params.projectPath}:{})}})} style={{padding:10,borderRadius:7,backgroundColor:theme.colors.surface2}}><Text style={{color:theme.colors.foreground}}>Новый чат</Text></Pressable>
    {params?.hostId&&params?.workspaceId&&<Pressable accessibilityRole="button" onPress={()=>navigation?.openWorkspace({workspaceId:params.workspaceId,serverId:params.hostId})} style={{padding:8}}><Text style={{color:theme.colors.foregroundMuted}}>Вернуться в workspace</Text></Pressable>}
  </View>;
}

export default function contribute(client:PluginClientContext) {
  const removeEmpty=client.addScreen({id:"empty-workspace",title:"relyra",Component:EmptyWorkspace});
  const call=(input:any)=>client.rpc(delegationUi,input);
  const removeModels=client.addScreen({id:"model-catalog",title:"Доступные модели",Component:props=>ModelCatalog(props,{call})});
  const removeExtensions=client.addScreen({id:"extensions",title:"Skills и MCP",Component:props=>ExtensionsCatalog(props,{call})});
  const removeToolchains=client.addScreen({id:"toolchains",title:"Toolchain",Component:props=>ToolchainSettings(props,{call})});
  const removeScreen=client.addScreen({id:"chat",title:"Новый чат relyra",Component:props=>NewChat(props,{call})});
  const removeNative=client.addSidebarView({id:"native-preview",title:"relyra",Component:props=>NativeSidebar(props,{
    openCreate:(path,origin)=>client.openScreen({screenId:"chat",params:{...(path?{projectPath:path}:{}),...origin}}),
    openBlank:(hostId,workspaceId,projectPath)=>client.openScreen({screenId:"empty-workspace",params:{hostId,workspaceId,projectPath}}),
    prepareDelete:(hostId,agentId,vm,hosts,action)=>client.rpc(prepareDeleteChat,{hostId,agentId,vm,hosts,action}),
    confirmDelete:token=>client.rpc(confirmDeleteChat,{token}),
    listChatOperations:()=>client.rpc(chatOperationsRpc,{}),
    renameChat:input=>client.rpc(renameChatRpc,input),
    unlinkChat:input=>client.rpc(unlinkChatRpc,input),
    readUsage:(hostId,vm,refresh)=>client.rpc(vmUsageRpc,{hostId,vm,refresh}),
    delegationCall:call,openModels:params=>client.openScreen({screenId:"model-catalog",params}),openExtensions:()=>client.openScreen({screenId:"extensions"}),openToolchains:()=>client.openScreen({screenId:"toolchains"})
  })});
  const removeToggle=client.addSidebarHeaderItem({id:"native-toggle",title:"relyra",Component:()=>(
    <SidebarRow icon="MessageSquare" label="relyra" onPress={()=>void client.sidebarView.toggle("native-preview")}/>
  )});
  return()=>{removeToggle();removeModels();removeExtensions();removeToolchains();removeNative();removeScreen();removeEmpty();};
}
