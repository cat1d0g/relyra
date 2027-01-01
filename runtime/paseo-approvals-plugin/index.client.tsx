import React,{useEffect,useState} from "react";
import {Pressable,Text,View,ScrollView} from "react-native";
import {Modal,SidebarRow,TextInput,ComposerPill} from "@getpaseo/plugin/client/ui";
import type {RpcInput} from "@getpaseo/plugin";
import type {PluginClientContext,PluginSidebarItemProps,PluginComposerPillItemProps} from "@getpaseo/plugin/client";
import {commands,type Entry,type Review,type Scope} from "./shared/commands";
const literal=(x:unknown)=>JSON.stringify(x,null,2).replace(/[\u202a-\u202e\u2066-\u2069]/g,c=>"\\u"+c.charCodeAt(0).toString(16));
type Connection={key:string,scope:Scope,review?:Review};
export default function contribute(client:PluginClientContext){
 // Session tokens remain in the trusted local plugin client's memory, scoped
 // to the selected host. Never persist them, put them in a guest RPC or attach
 // them to agent context. Pair only against the Mac host.
 const connections=new Map<string,Connection>();
 const listeners=new Set<(id:string)=>void>(),running=new Set<string>();
 function Panel({theme,host,layout,placement}:PluginSidebarItemProps&{placement:"sidebar"|"composer"}){
  const colors=theme.colors,hostId=host.id;
  const [connection,setConnection]=useState<Connection|undefined>(connections.get(hostId));
  const [pending,setPending]=useState<Entry[]>([]),[code,setCode]=useState(""),[open,setOpen]=useState(false),[busy,setBusy]=useState(false);
  const [error,setError]=useState(""),[share,setShare]=useState(false),[receipt,setReceipt]=useState("");
  const review=connection?.review;
  function set(c:Connection|undefined){if(c)connections.set(hostId,c);else connections.delete(hostId);for(const l of listeners)l(hostId);}
  useEffect(()=>{
   const sync=(id:string)=>{if(id===hostId){setConnection(connections.get(id));setBusy(running.has(id));}};
   listeners.add(sync);sync(hostId);setPending([]);setError("");setCode("");setReceipt("");setShare(false);return()=>{listeners.delete(sync);};
  },[hostId]);
  useEffect(()=>{
   if(!connection||busy||layout.platform!=="web")return;
   let alive=true,timer:ReturnType<typeof setTimeout>;
   async function poll(){
    try{
     const r=await client.rpc(commands,{op:"list",key:connection!.key});
     if(!alive||connections.get(hostId)!==connection)return;
     if("error" in r){
      if(r.error!=="unavailable"){set(undefined);setPending([]);}
      setError(r.message??"Связка истекла, подключите локальный Mac заново.");
     }else if("requests" in r){
      setPending(r.requests);
      if(connection?.review&&!r.active){set({...connection,review:undefined});setError("Проверка устарела. Подготовьте запрос заново.");}
      else if(r.active&&!connection?.review)setError("Есть незавершённая проверка в другой панели. Отзовите связку в Runtime, если нужно.");
      else {
       setError("");
       if(r.auto_request&&!r.active&&!connection?.review&&!running.has(hostId)){
         // Runtime returns only exact candidates for explicitly saved command rules.
         // It repeats the native plan/rule validation before any execution.
         void invoke({op:"reuse",key:connection!.key,request_id:r.auto_request});
       }
      }
     }
    }catch{if(alive)setError("Runtime недоступен. Проверьте локальный Mac.");}
    if(alive)timer=setTimeout(poll,1500);
   }
   void poll();return()=>{alive=false;clearTimeout(timer);};
  },[connection,busy,layout.platform,hostId]);
  async function invoke(op:RpcInput<typeof commands>){
   if(busy||running.has(hostId))return;
   if(op.op!=="pair"&&connections.get(hostId)?.key!==op.key)return;
   running.add(hostId);for(const l of listeners)l(hostId);setBusy(true);setError("");
   try{
    const r=await client.rpc(commands,op);
    if("error" in r){
      if(r.error==="expired")set(undefined);
      else if(connection)set({...connection,review:undefined});
      setError(r.message??"Запрос не подтверждён. Проверьте Runtime.");return;
    }
    if("session" in r){set({key:r.session,scope:r.scope});setCode("");setReceipt("");}
    else if("ticket" in r&&connection){set({...connection,review:r});setShare(false);}
    else if("status" in r&&connection){
      set({...connection,review:undefined});setShare(false);
      setReceipt(r.status+("vm_delivery" in r&&r.vm_delivery==="ready"?" · ответ доступен VM":""));
    }
   }catch{if(connection)set({...connection,review:undefined});setError("Результат не подтверждён. Проверьте Runtime; не повторяйте команду.");}
   finally{running.delete(hostId);for(const l of listeners)l(hostId);setBusy(false);}
  }
  function button(label:string,press:()=>void,primary=false,disabled=false){
   return <Pressable accessibilityRole="button" disabled={busy||disabled} onPress={press}
    style={{paddingVertical:10,paddingHorizontal:12,borderRadius:8,opacity:busy||disabled?0.5:1,backgroundColor:primary?colors.accent:colors.surface2}}>
    <Text style={{color:primary?colors.accentForeground:colors.foreground,fontWeight:"600"}}>{label}</Text>
   </Pressable>;
  }
  if(layout.platform!=="web")return null;
  const muted={color:colors.foregroundMuted},codeStyle={color:colors.foreground,fontFamily:"Menlo",fontSize:12};
  const item=pending[0];
  return <>
   {placement==="sidebar"?<SidebarRow icon="Terminal" label={"Host Shell"+(pending.length?" · "+pending.length:"")} onPress={()=>setOpen(true)}/>:
    <ComposerPill icon="Shield" label={"Host Shell"+(pending.length?" · "+pending.length:"")} title="Подтверждения на локальном Mac" onPress={()=>setOpen(true)}/>}
   <Modal title="Host Shell · подтверждения" open={open} onOpenChange={setOpen}>
    <Modal.Content>
     {error?<Text style={{color:colors.statusWarning}}>{error}</Text>:null}
     {receipt?<Text style={muted}>{receipt}</Text>:null}
     {!connection?<View style={{gap:10}}>
      <Text style={{color:colors.foreground,fontWeight:"600"}}>Выбранный хост: {host.label}</Text>
      <Text style={muted}>Выбери локальный daemon на Mac. В Runtime, в карточке нужной VM, нажми «Подключить Paseo». Код передаёт ограниченное право подтверждения запросов именно этой VM; не вводи его в гостевом хосте.</Text>
      <TextInput value={code} onChangeText={setCode} secureTextEntry autoCapitalize="none" autoCorrect={false} placeholder="Одноразовый код Runtime" accessibilityLabel="Код Runtime"/>
      {button("Подключить",()=>void invoke({op:"pair",key:code.trim()}),true,!/^[0-9a-f]{32}$/.test(code.trim()))}
     </View>:<View style={{gap:10}}>
      <Text style={{color:colors.foreground,fontWeight:"600"}}>{connection.scope.vm} · поколение {connection.scope.generation}</Text>
      <Text style={muted}>Проект {connection.scope.project} · источник VM, не удостоверенный чат. Связка действует 30 минут. Точные ранее разрешённые команды повторяются автоматически. Отзыв в Runtime.</Text>
      {review?<View style={{gap:10}}>
       <Text style={{color:colors.foreground,fontWeight:"600"}}>{review.status==="access_needed"?"Требуется доступ Toolchain":"Разрешить команду на Mac?"}</Text>
       <ScrollView style={{maxHeight:280,backgroundColor:colors.surface2,borderRadius:8,padding:10}}>
        <Text selectable style={codeStyle}>{review.status==="access_needed"?literal({program:review.program,directory:review.directory,rights:review.rights}):literal(review.review)}</Text>
       </ScrollView>
       {review.status==="access_needed"?<>
        <Text style={muted}>Доступ к целому каталогу и вложенным файлам на чтение и выполнение, без записи. Не монтируется в VM. Сам запуск ещё не разрешён.</Text>
        <View style={{flexDirection:"row",gap:8,flexWrap:"wrap"}}>
         {button("Разрешить доступ один раз",()=>void invoke({op:"grant",key:connection.key,ticket:review.ticket,saved:false}),true)}
         {button("Разрешать всегда · Toolchain",()=>void invoke({op:"grant",key:connection.key,ticket:review.ticket,saved:true}))}
        </View>
       </>:<>
        <Pressable accessibilityRole="checkbox" accessibilityState={{checked:share}} disabled={busy} onPress={()=>setShare(!share)}>
         <Text style={{color:colors.foreground}}>{share?"☑":"☐"} Передавать ограниченный текст вывода в VM</Text>
        </Pressable>
        <Text style={muted}>{share?"Текст может содержать секреты.":"По умолчанию передаётся только статус."} Дочерние процессы наследуют песочницу.</Text>
        <View style={{flexDirection:"row",gap:8,flexWrap:"wrap"}}>
         {button("Разрешить один раз",()=>void invoke({op:"run",key:connection.key,ticket:review.ticket,approval:"once",delivery:share?"text":"status"}),true)}
         {review.rememberable?button("Разрешать всегда (этот запуск VM)",()=>void invoke({op:"run",key:connection.key,ticket:review.ticket,approval:"always",delivery:share?"text":"status"})):null}
        </View>
       </>}
       {button("Отменить проверку",()=>void invoke({op:"cancel",key:connection.key,ticket:review.ticket}))}
      </View>:item?<View style={{gap:10}}>
       <ScrollView style={{maxHeight:240,backgroundColor:colors.surface2,borderRadius:8,padding:10}}>
        <Text selectable style={codeStyle}>{literal(item.spec)}</Text>
       </ScrollView>
       <Text style={muted}>Запрос {item.request_id} · ожидают: {pending.length}</Text>
       <View style={{flexDirection:"row",gap:8,flexWrap:"wrap"}}>
        {button("Проверить команду",()=>void invoke({op:"prepare",key:connection.key,request_id:item.request_id}),true)}
        {button("Отклонить",()=>void invoke({op:"decline",key:connection.key,request_id:item.request_id}))}
       </View>
      </View>:<Text style={muted}>Нет запросов на подтверждение</Text>}
      {button("Отключиться от Paseo",()=>{set(undefined);setPending([]);setReceipt("");setError("");},false,!!review)}
     </View>}
    </Modal.Content>
   </Modal>
  </>;
 }
 const Sidebar=(props:PluginSidebarItemProps)=><Panel key={props.host.id} {...props} placement="sidebar"/>;
 // Only a supported local-host composer contribution. The VM-side submission
 // plugin remains an independent read-only indicator, never receives this token.
 const Composer=(props:PluginComposerPillItemProps)=>{
  const p=props as unknown as PluginSidebarItemProps;
  return p?.host?.id&&p.theme&&p.layout?<Panel key={p.host.id} {...p} placement="composer"/>:null;
 };
 const sidebar=client.addSidebarHeaderItem({id:"approvals",title:"Host Shell · подтверждения",Component:Sidebar});
 const composer=client.addComposerPillItem?.({id:"local-owner-approvals",title:"Host Shell · подтверждения",Component:Composer});
 return ()=>{sidebar();composer?.();connections.clear();listeners.clear();running.clear();};
}
