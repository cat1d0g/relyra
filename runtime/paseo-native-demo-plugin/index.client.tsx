import React,{useState} from "react";
import {Pressable,Text,View} from "react-native";
import {getPaseoClient,useAgent,useComposer,type PluginClientContext,type PluginChatFooterItemProps} from "@getpaseo/plugin/client";
import {Action,Icon} from "@getpaseo/plugin/client/ui";
const key="lyra.native-demo";
function DemoControl(){
  const composer=useComposer();
  if(composer.context!=="agent")return null;
  return <Action title="Демо карточки relyra" icon="Shield" onPress={()=>composer.setMetadata({[key]:composer.agent.metadata[key]===true?null:true})}/>;
}
function DemoFooter({theme,host,agentId}:PluginChatFooterItemProps){
  const enabled=useAgent(agentId,a=>a.metadata?.[key]===true);
  const c=theme.colors;
  const [expanded,setExpanded]=useState(false);
  const [pending,setPending]=useState(false);
  const [error,setError]=useState("");
  if(!enabled)return null;
  async function dismiss(){
    if(pending)return;
    setPending(true);setError("");
    try{await getPaseoClient(host.id).agents.ref(agentId).setMetadata({[key]:null});}
    catch{setError("Не удалось закрыть демо.");}
    finally{setPending(false);}
  }
  function button(label:string,p:()=>void,primary=false){
    return <Pressable accessibilityRole="button" disabled={pending} onPress={p} style={({pressed})=>({paddingHorizontal:10,paddingVertical:7,borderRadius:6,backgroundColor:primary?c.accent:pressed?c.surface2:"transparent"})}><Text style={{fontWeight:"500",fontSize:12,color:primary?c.accentForeground:c.foreground}}>{label}</Text></Pressable>;
  }
  return <View style={{marginHorizontal:12,marginVertical:6,padding:10,borderRadius:10,borderColor:c.border,borderWidth:1,backgroundColor:c.surface1,gap:8}}>
    <View style={{flexDirection:"row",alignItems:"center",gap:6,flexWrap:"wrap"}}>
      <Icon name="ShieldCheck" size={16} color={c.foregroundMuted}/>
      <Text style={{flex:1,minWidth:100,fontSize:13,fontWeight:"600",color:c.foreground}}>relyra · ДЕМО</Text>
      {button(expanded?"Свернуть":"Раскрыть",()=>setExpanded(v=>!v))}
      {button("Отклонить",dismiss)}
      {button("Разрешить",dismiss,true)}
    </View>
    {expanded&&<View style={{gap:5}}><Text style={{fontSize:12,color:c.foregroundMuted}}>Тестовое подтверждение · команды не выполняются</Text>
      <Text selectable style={{fontFamily:"monospace",fontSize:12,color:c.foreground,backgroundColor:c.surface0,padding:9,borderRadius:6}}>pwd</Text>
    </View>}
    {!!error&&<Text style={{color:c.statusWarning,fontSize:12}}>{error}</Text>}
  </View>;
}
export default function contribute(client:PluginClientContext){
  const footer=client.addChatFooterItem?.({id:"demo-footer",Component:DemoFooter});
  const composer=client.addComposerItem?.({id:"demo-composer",Component:DemoControl});
  return()=>{footer?.();composer?.();};
}
