import React,{useEffect,useRef,useState} from 'react';
import {Text,View,Pressable,ScrollView,ActivityIndicator} from 'react-native';
import {Icon,TextInput} from '@getpaseo/plugin/client/ui';
import type {PluginScreenProps} from '@getpaseo/plugin/client';
import type {DelegationRequest} from '../shared/delegation-ui';
import {bindDelegationCard,bindShellPermissions} from './web';
import {inChat,shellRows,ordinaryShellApprovalAvailable} from './shell-approval.mjs';

type Call=(input:any)=>Promise<any>;
const vmName=(s:string)=>s.replace(/^lyra-qemu-/,'');
// Renderer RAM only, like the old paired shell plugin. Never in agent state or localStorage.
let shellSession='';
export function DelegationControls({call,theme,active,hosts,onOpen,chat}:{chat?:any,call:Call,theme:any,active:any,hosts:any[],onOpen:(r:DelegationRequest)=>void}){
 const c=theme.colors,[pending,setPending]=useState<DelegationRequest[]>([]),[mountedCard,setMountedCard]=useState(false),[busy,setBusy]=useState(''),[error,setError]=useState('');
 const [now,setNow]=useState(Date.now());
 useEffect(()=>{if(!pending.length)return;setNow(Date.now());const t=setInterval(()=>setNow(Date.now()),1000);return()=>clearInterval(t);},[!!pending.length]);
 const busyRef=useRef(false),polling=useRef(false),alive=useRef(true);useEffect(()=>{alive.current=true;return()=>{alive.current=false};},[]);
 async function poll(){if(polling.current)return;polling.current=true;try{
   const r=await call({op:'poll'}),key=shellSession;let details=[];
   if(key&&r.pending?.some((h:any)=>h.kind==='shell-link')){
     const shell=await call({op:'poll-shell',key});
     if(key!==shellSession)return;
     if(shell.error==='expired'){shellSession='';permissions.current?.reset();}else details=shell.pending??[];
   }
   if(alive.current)setPending(shellRows(r.pending??[],details));
  }catch{if(alive.current)setPending([]);}finally{polling.current=false;}}
 async function pair(code:string){
   if(busyRef.current||!/^[a-f0-9]{24}$/.test(code))return;busyRef.current=true;setBusy('pair');setError('');
   try{const r=await call({op:'pair-shell',key:code});if(!r.session)throw Error();shellSession=r.session;}
   catch{setError('Код недействителен. Создай новый код в панели владельца.');}
   finally{busyRef.current=false;setBusy('');void poll();}
 }
 useEffect(()=>{void poll();const t=setInterval(()=>void poll(),1200);return()=>clearInterval(t);},[]);
 async function decide(r:DelegationRequest,choice:'deny'|'allow'|'always'|'toolchain-once'|'toolchain-save'|'guest-build'){
  if(busyRef.current||r.kind==='shell-link'||(r.kind==='shell'&&(!shellSession||!inChat(r,active.agent,hosts)))||choice==='always'&&r.kind!=='mcp'||r.expiresAt<=Date.now())return;
  if(choice==='guest-build'&&(r.kind!=='shell'||!r.guestBuildReason)||r.kind==='shell'&&r.guestBuildReason&&choice!=='guest-build'&&choice!=='deny')return;
  if(r.kind==='shell'&&choice==='allow'&&!ordinaryShellApprovalAvailable(r))return;
  busyRef.current=true;setBusy(r.id);setError('');try{
    const args={vm:r.vm,parent:r.parent,id:r.id,choice};
    const ans=await call(r.kind==='shell'?{...args,op:'answer-shell',hostId:r.hostId,key:shellSession,
      ...(choice==='allow'&&r.activeToolchain?{toolchainActiveId:r.activeToolchain.id}:{}),
      ...((choice==='toolchain-once'||choice==='toolchain-save')&&r.toolchainPick?.state==='ready'?{toolchainToken:r.toolchainPick.token}:{})}:{...args,op:'answer'});
    if(!ans.accepted&&r.kind==='shell')permissions.current?.reset();
    if(!ans.accepted)setError(ans.error==='stale'?'Запрос устарел.':'Решение не подтверждено.');
  }catch{if(r.kind==='shell')permissions.current?.reset();setError('Решение не подтверждено. Не повторяй автоматически.');}finally{busyRef.current=false;setBusy('');void poll();}
 }
 async function pickToolchain(r:DelegationRequest){
  if(r.kind!=='shell'||r.guestBuildReason||busyRef.current||!shellSession||!inChat(r,active.agent,hosts)||r.expiresAt<=Date.now()||(r.toolchainPick&&!('executable' in r.toolchainPick)))return;
  busyRef.current=true;setBusy(r.id);setError('');try{
   const ans=await call({op:'pick-shell-toolchain',key:shellSession,vm:r.vm,parent:r.parent,hostId:r.hostId,id:r.id});
   if(!ans.accepted)setError('Не удалось открыть выбор каталога.');
  }catch{setError('Не удалось открыть выбор каталога.');}
  finally{busyRef.current=false;setBusy('');void poll();}
 }
 async function cancelToolchain(r:DelegationRequest){
  if(r.kind!=='shell'||busyRef.current||!shellSession||!inChat(r,active.agent,hosts)||r.expiresAt<=Date.now()||r.toolchainPick?.state!=='picking')return;
  busyRef.current=true;setBusy(r.id);setError('');try{
   const ans=await call({op:'cancel-shell-toolchain',key:shellSession,vm:r.vm,parent:r.parent,hostId:r.hostId,id:r.id,toolchainToken:r.toolchainPick.token});
   if(!ans.accepted)setError('Выбор каталога уже завершён или устарел.');
  }catch{setError('Не удалось отменить выбор.');}
  finally{busyRef.current=false;setBusy('');void poll();}
 }
 const permissions=useRef<ReturnType<typeof bindShellPermissions>>(null);
 const online=!!chat&&active.workspace?.hostId===chat.hostId&&hosts.some(h=>h.serverId===chat.hostId&&h.label===chat.hostLabel&&h.status==='online');
 useEffect(()=>{
  if(!online||!chat?.cwd?.startsWith('/home/ubuntu/projects/'))return;
  const menu=bindShellPermissions({hostId:chat.hostId,workspaceId:chat.workspaceId,agentId:chat.id,vm:chat.hostLabel,project:chat.cwd,theme:c,paired:()=>!!shellSession,pair});
  permissions.current=menu;
  return ()=>{permissions.current=null;menu?.dispose();};
 },[online,chat?.hostId,chat?.workspaceId,chat?.id,chat?.hostLabel,chat?.cwd]);
 useEffect(()=>{
  if(!online||!shellSession||busyRef.current)return;
  for(const row of pending){
   if(row.kind==='shell'&&!row.guestBuildReason&&!row.toolchainPick&&!row.activeToolchain&&ordinaryShellApprovalAvailable(row)&&inChat(row,active.agent,hosts)&&permissions.current?.take(row)){
    void decide(row,'allow');break;
   }
  }
 },[pending,online]);
 const item=pending.find(r=>inChat(r,active.agent,hosts));
 useEffect(()=>{
  setMountedCard(false);
  if(!item||!active.workspace||active.workspace.hostId!==active.agent?.hostId)return;
  return bindDelegationCard({hostId:active.workspace.hostId,workspaceId:active.workspace.id,agentId:item.parent,request:item,theme:c,busy:!!busy,onPair:pair,onPickToolchain:()=>void pickToolchain(item),onCancelToolchain:()=>void cancelToolchain(item),onDecision:choice=>void decide(item,choice),onMounted:setMountedCard});
 },[item?.kind,item?.id,active.agent?.id,active.agent?.hostId,active.workspace?.hostId,active.workspace?.id,busy,item?.kind==='shell'?JSON.stringify([item.activeToolchain,item.toolchainPick,item.toolchainPreflight]):'']);
 const remaining=pending.filter(r=>!mountedCard||r.id!==item?.id);
 if(!remaining.length&&!error)return null;
 return <View style={{paddingHorizontal:10,paddingBottom:5,gap:5}}>{!!error&&<Text style={{fontSize:11,color:c.statusWarning}}>{error}</Text>}{remaining.map(r=>r.kind==='shell'||r.kind==='shell-link'?<Pressable key={r.id} onPress={()=>onOpen(r)} style={{padding:8,backgroundColor:c.surface2,borderRadius:6}}><Text style={{fontSize:12,color:c.foreground}}>Host Shell · открыть исходный чат</Text></Pressable>:<View key={r.id} style={{padding:8,borderRadius:6,backgroundColor:c.surface2,gap:5}}>
  <Pressable onPress={()=>onOpen(r)} style={{flexDirection:'row',alignItems:'center',gap:5}}><Icon name="Shield" size={13} color={c.foregroundMuted}/><Text style={{fontSize:12,color:c.foreground,fontWeight:'600',flex:1}}>{r.title}</Text><Icon name="ChevronRight" size={12} color={c.foregroundMuted}/></Pressable>
  <Text style={{fontSize:11,color:c.foregroundMuted}}>{r.kind==='mcp'?`${vmName(r.vm)} · ${r.server} / ${r.tool}`:r.kind==='port'?`${vmName(r.vm)} · localhost`:r.kind==='apply'?`${vmName(r.vm)} · Git`:`${vmName(r.vm)} → ${vmName(r.target)} · ${r.provider}${r.thinkingOptionId ? ` · ${r.thinkingOptionId}` : ''}`}</Text><Text selectable style={{fontSize:12,color:c.foreground}}>{r.task}</Text>{(!r.kind||r.kind==='delegation')&&<Text style={{fontSize:11,color:c.foregroundMuted}}>{r.isolate?"Отдельный worktree от HEAD (без незакоммиченных изменений)":"Общая рабочая копия ведущего"}</Text>}{r.kind==='mcp'&&!!r.argumentsJson&&r.argumentsJson!==r.task&&<Text selectable style={{fontSize:11,color:c.foregroundMuted}}>{r.argumentsJson}</Text>}{r.kind==='mcp'&&<Text style={{fontSize:10,color:c.foregroundMuted}}>«Разрешать всегда» — для этого инструмента во всех проектах.</Text>}
  <View style={{flexDirection:'row',flexWrap:'wrap',justifyContent:'flex-end',alignItems:'center',gap:6}}><Text style={{fontSize:10,color:r.expiresAt-now<=10000?c.statusWarning:c.foregroundMuted,fontVariant:['tabular-nums']}}>{r.expiresAt<=now?'Истекло':`${Math.ceil((r.expiresAt-now)/1000)} с`}</Text>{(r.kind==='mcp'?(['deny','always','allow'] as const):(['deny','allow'] as const)).map(choice=><Pressable key={choice} disabled={!!busy||r.expiresAt<=now} onPress={()=>void decide(r,choice)} style={{padding:6,borderRadius:5,backgroundColor:choice==='allow'?c.accent:c.surface1,opacity:busy?.4:1}}><Text style={{fontSize:11,color:choice==='allow'?c.accentForeground:c.foreground}}>{choice==='allow'?'Разрешить':choice==='always'?'Разрешать всегда':'Отклонить'}</Text></Pressable>)}</View>
 </View>)}</View>;
}
export function ToolchainSettings({theme}:PluginScreenProps,{call}:{call:Call}){
 const c=theme.colors,[rows,setRows]=useState<{id:string,path:string}[]>([]),[active,setActive]=useState<string|null>(null),[code,setCode]=useState(''),[paired,setPaired]=useState(!!shellSession),[busy,setBusy]=useState(false),[error,setError]=useState('');
 async function apply(data:any){
  setBusy(true);setError('');try{
   const result=await call({...data,key:shellSession});
   if(result.error==='expired'){shellSession='';setPaired(false);setRows([]);return;}
   if(!Array.isArray(result.toolchains))throw Error();
   setRows(result.toolchains);setActive(result.active??null);
  }catch{setError('Не удалось получить или изменить toolchain.');}finally{setBusy(false);}
 }
 async function pairNow(){
  if(!/^[a-f0-9]{24}$/.test(code)||busy)return;setBusy(true);setError('');
  try{const r=await call({op:'pair-shell',key:code});if(!r.session)throw Error();shellSession=r.session;setPaired(true);setCode('');void apply({op:'toolchain-catalog'});}catch{setError('Код недействителен.');}finally{setBusy(false);}
 }
 useEffect(()=>{if(shellSession)void apply({op:'toolchain-catalog'});},[]);
 const button=(label:string,action:()=>void,primary=false)=><Pressable disabled={busy} onPress={action} style={{padding:9,borderRadius:6,backgroundColor:primary?c.accent:c.surface2,opacity:busy?.4:1}}><Text style={{color:primary?c.accentForeground:c.foreground,fontSize:12}}>{label}</Text></Pressable>;
 return <ScrollView style={{flex:1,backgroundColor:c.surface0}} contentContainerStyle={{padding:24,gap:12,maxWidth:850,width:'100%',alignSelf:'center'}}>
  <Text style={{fontSize:23,fontWeight:'600',color:c.foreground}}>Toolchain · Host Shell</Text>
  <Text style={{color:c.foregroundMuted}}>Маунты — файлы внутри VM. Toolchain — выбранный владельцем каталог инструментов, доступный только на чтение командам Host Shell на Mac. Это не разрешение на выполнение команд и не отключение песочницы. Сейчас активен максимум один дополнительный каталог.</Text>
  <Text style={{color:c.foregroundMuted}}>Чтобы добавить каталог, открой запрос Host Shell над компоузером, выбери каталог и явно подтверди добавление. Используй только каталог установленного инструмента без секретов.</Text>
  {!!error&&<Text style={{color:c.statusWarning}}>{error}</Text>}
  {!paired?<View style={{gap:8}}><Text style={{color:c.foreground}}>Подключить разрешения Shell</Text><TextInput value={code} onChangeText={setCode} secureTextEntry autoCapitalize="none" maxLength={24} placeholder="Одноразовый код с панели владельца" style={{padding:10,color:c.foreground,backgroundColor:c.surface1,borderRadius:6}}/>{button('Подключить',()=>void pairNow(),true)}</View>:<>
   <View style={{flexDirection:'row',gap:6}}>{button('Обновить',()=>void apply({op:'toolchain-catalog'}))}{button(active===null?'Без дополнительного toolchain ✓':'Без дополнительного toolchain',()=>void apply({op:'toolchain-select',id:null}),active===null)}</View>
   {rows.map(row=><View key={row.id} style={{padding:10,gap:8,borderRadius:8,borderWidth:1,borderColor:c.border}}><Text selectable style={{color:c.foreground}}>{row.path}</Text><View style={{flexDirection:'row',gap:6}}>{button(active===row.id?'Активен ✓':'Выбрать',()=>void apply({op:'toolchain-select',id:row.id}),active===row.id)}{button('Удалить разрешение',()=>void apply({op:'toolchain-remove',id:row.id}))}</View></View>)}
   {!rows.length&&<Text style={{color:c.foregroundMuted}}>Нет добавленных каталогов.</Text>}
  </>}
 </ScrollView>
}
function SchedulerSettings({call,c}:{call:Call,c:PluginScreenProps['theme']['colors']}){
 const [saved,setSaved]=useState<number|null>(null),[draft,setDraft]=useState(''),[active,setActive]=useState(0),[busy,setBusy]=useState(false),[error,setError]=useState('');
 const lock=useRef(false);
 async function request(save=false){
  if(lock.current)return;lock.current=true;setBusy(true);setError('');
  try{
   const r=await call(save?{op:'set-dispatch-scheduler',maxActive:Number(draft)}:{op:'dispatch-scheduler'});
   if(!Number.isInteger(r.maxActive)||!Number.isInteger(r.activeTasks))throw Error();
   setSaved(r.maxActive);setDraft(String(r.maxActive));setActive(r.activeTasks);
  }catch{setError('Не удалось подтвердить настройку Dispatch.');}finally{lock.current=false;setBusy(false);}
 }
 useEffect(()=>{void request();},[]);
 const valid=/^(?:[1-9]|1[0-6])$/.test(draft)&&Number(draft)!==saved;
 return <View style={{gap:7}}><Text style={{fontWeight:'600',color:c.foreground}}>Параллельные задачи Dispatch</Text>
  <Text style={{color:c.foregroundMuted}}>Общий лимит для всех проектов и VM: от 1 до 16. Уменьшение не остановит уже запущенные задачи. Квоты моделей не меняются.</Text>
  {saved!==null&&<Text style={{color:c.foregroundMuted}}>Активных на момент проверки: {active}. Текущий лимит: {saved}.</Text>}
  <View style={{flexDirection:'row',alignItems:'center',gap:10}}><TextInput accessibilityLabel="Лимит параллельных задач Dispatch" value={draft} onChangeText={setDraft} maxLength={2} style={{width:60,padding:7,color:c.foreground,backgroundColor:c.surface1}}/>
   <Pressable disabled={busy||saved===null||!valid} onPress={()=>void request(true)}><Text style={{color:c.foreground,opacity:(busy||saved===null||!valid)?0.45:1}}>Сохранить</Text></Pressable>
   <Pressable disabled={busy} onPress={()=>void request()}><Text style={{color:c.foregroundMuted}}>Обновить</Text></Pressable></View>
  {!!error&&<Text style={{color:c.statusWarning}}>{error}</Text>}</View>;
}

export function ModelCatalog({theme,params}:PluginScreenProps,{call}:{call:Call}){
 const c=theme.colors,[models,setModels]=useState<any[]>([]),[guidance,setGuidance]=useState(''),[saved,setSaved]=useState(''),[busy,setBusy]=useState(false),[error,setError]=useState(''),[offline,setOffline]=useState(false),[query,setQuery]=useState('');
 const [switching,setSwitching]=useState(''),switchLock=useRef(false);
 const canPreview=!!params?.vm&&!!params?.parent&&!!params?.cwd;
 async function load(){setBusy(true);setError('');try{const r=await call({op:'guidance'});if(r.error){setOffline(true);return;}if(typeof r.guidance==='string'){setGuidance(r.guidance);setSaved(r.guidance);setOffline(false);}if(!canPreview){setModels([]);setError('Открой ведущий чат в смонтированном проекте, чтобы увидеть его каталог.');return;}const result=await call({op:'models',vm:params.vm,parent:params.parent,cwd:params.cwd});if(result.error){setError('Не удалось получить каталог. Проверь выбранный чат.');return;}setModels(result.models??[]);setGuidance(result.ownerGuidance??r.guidance??'');setSaved(result.ownerGuidance??r.guidance??'');}catch{setError('relyra недоступна.');}finally{setBusy(false);}}
 useEffect(()=>{void load();},[params?.parent,params?.vm,params?.cwd]);
 async function save(){setBusy(true);setError('');try{const r=await call({op:'save-guidance',guidance});if(typeof r.guidance==='string')setSaved(r.guidance);else setError('Не удалось сохранить инструкцию.');}catch{setError('relyra недоступна.');}finally{setBusy(false);}}
 async function toggle(m:any){
  if(switchLock.current||busy)return;switchLock.current=true;setSwitching(m.policyKey);setError('');
  try{const r=await call({op:'set-model-enabled',policyKey:m.policyKey,enabled:!m.enabled});if(r.policyKey!==m.policyKey||typeof r.enabled!=='boolean')throw Error();setModels(old=>old.map(row=>row.policyKey===m.policyKey?{...row,enabled:r.enabled}:row));}
  catch{setError('Не удалось подтвердить настройку. Обнови каталог.');}finally{switchLock.current=false;setSwitching('');}
 }
 return <ScrollView style={{flex:1,backgroundColor:c.surface0}} contentContainerStyle={{padding:24,gap:16,maxWidth:850,width:'100%',alignSelf:'center'}}>
  <Text style={{fontSize:23,fontWeight:'600',color:c.foreground}}>Доступные модели</Text><Text style={{color:c.foregroundMuted,fontSize:13}}>Ведущий видит только включённые модели, в этом порядке и с этими лимитами. Настройка сохраняется для каждого экземпляра модели. Проценты – остаток квоты. Общие лимиты через MCP передаются один раз.</Text>
  {offline?<View style={{gap:8}}><Text style={{color:c.foregroundMuted}}>relyra Runtime недоступен.</Text><Pressable onPress={()=>void load()} disabled={busy}><Text style={{color:c.foreground}}>Повторить подключение</Text></Pressable></View>:<>
   <SchedulerSettings call={call} c={c}/>
   <View style={{gap:7}}><Text style={{fontWeight:'600',fontSize:13,color:c.foreground}}>Инструкция по выбору модели</Text><Text style={{color:c.foregroundMuted,fontSize:11}}>Ведущий получит её вместе с каталогом. Не добавляй сюда секреты; инструкция не изменяет разрешения.</Text>
    <TextInput value={guidance} onChangeText={setGuidance} multiline maxLength={2000} placeholder="Например: для простых задач предпочитай дешёвые модели…" style={{minHeight:80,padding:10,borderRadius:8,borderWidth:1,borderColor:c.border,color:c.foreground,backgroundColor:c.surface1}}/>
    <Pressable disabled={busy||!!switching||guidance===saved} onPress={()=>void save()} style={{alignSelf:'flex-end',padding:9,borderRadius:6,opacity:busy||guidance===saved?.5:1,backgroundColor:c.accent}}><Text style={{color:c.accentForeground,fontSize:12}}>Сохранить</Text></Pressable>
   </View>
   <View style={{flexDirection:'row',alignItems:'center',gap:8}}><TextInput value={query} onChangeText={setQuery} placeholder="Поиск моделей…" style={{flex:1,padding:10,borderRadius:7,backgroundColor:c.surface1,color:c.foreground}}/><Pressable disabled={busy||!!switching} onPress={()=>void load()} style={{padding:10}}><Icon name="RefreshCw" size={17} color={c.foregroundMuted}/></Pressable></View>
   {busy&&<ActivityIndicator color={c.accent}/>}{!!error&&<Text style={{color:c.statusWarning,fontSize:12}}>{error}</Text>}
   <View style={{borderRadius:8,borderWidth:1,borderColor:c.border,overflow:'hidden'}}>{models.filter(m=>`${m.model} ${m.vendor}`.toLowerCase().includes(query.trim().toLowerCase())).map(m=><View key={m.policyKey} style={{padding:11,gap:4,borderBottomWidth:1,borderColor:c.border}}><View style={{flexDirection:'row',gap:8,alignItems:'center'}}><Text style={{flex:1,fontSize:13,color:m.enabled?c.foreground:c.foregroundMuted,fontWeight:'500'}}>{m.model}</Text><Text style={{fontSize:11,color:c.foregroundMuted}}>{m.vendor}</Text><Pressable accessibilityRole="switch" accessibilityLabel={`Доступность ${m.model} для субагентов`} accessibilityState={{checked:m.enabled,disabled:busy||!!switching}} disabled={busy||!!switching} onPress={()=>void toggle(m)} style={{width:32,height:18,borderRadius:10,padding:2,justifyContent:'center',alignItems:m.enabled?'flex-end':'flex-start',backgroundColor:m.enabled?c.accent:c.surface2,borderWidth:1,borderColor:m.enabled?c.accent:c.border,opacity:switching===m.policyKey?.55:1}}><View style={{width:12,height:12,borderRadius:6,backgroundColor:m.enabled?c.accentForeground:c.foregroundMuted}}/></Pressable></View><Text style={{fontSize:11,color:c.foregroundMuted}}>{m.limits?.length?m.limits.map((w:any)=>`${w.label??(w.seconds===18000?'5ч':w.seconds===604800?'Неделя':'Квота')}: ${w.remaining===null?'неизвестно':Math.round(w.remaining)+'%'}`).join('  ·  '):'Квота неизвестна'} · {m.access==='read-write'?'Чтение и запись':'Только чтение'}</Text></View>)}</View>
  </>}
 </ScrollView>;
}
