import React,{useEffect,useRef,useState} from 'react';
import {View,Text,Pressable,ScrollView,ActivityIndicator} from 'react-native';
import {Icon,ProviderIcon} from '@getpaseo/plugin/client/ui';
export type UsageResult={rows:{provider:string,label:string,manual:boolean,status:string,windows:{label:string,used:number|null}[]}[]};
type Host={serverId:string,label:string,status:string};
export function VmUsage({hosts,theme,read}:{hosts:Host[],theme:any,read:(hostId:string,vm:string,refresh:boolean)=>Promise<UsageResult>}){
 const c=theme.colors;
 const [data,setData]=useState<Record<string,UsageResult>>({}),[busy,setBusy]=useState<Record<string,boolean>>({}),[failed,setFailed]=useState<Record<string,boolean>>({});
 const inFlight=useRef(new Set<string>()),mounted=useRef(true);
 const key=hosts.map(h=>`${h.serverId}:${h.status}:${h.label}`).sort().join('|');
 useEffect(()=>{mounted.current=true;return()=>{mounted.current=false;};},[]);
 async function update(h:Host,refresh=false){
  if(h.status!=='online'||inFlight.current.has(h.serverId))return;
  inFlight.current.add(h.serverId);setBusy(v=>({...v,[h.serverId]:true}));
  try{const value=await read(h.serverId,h.label,refresh);if(mounted.current){setData(v=>({...v,[h.serverId]:value}));setFailed(v=>({...v,[h.serverId]:false}));}}
  catch{if(mounted.current){setFailed(v=>({...v,[h.serverId]:true}));setData(v=>{const next={...v};delete next[h.serverId];return next;});}}
  finally{inFlight.current.delete(h.serverId);if(mounted.current)setBusy(v=>({...v,[h.serverId]:false}));}
 }
 useEffect(()=>{let live=true;async function tick(){if(live)await Promise.all(hosts.filter(h=>h.status==='online').map(h=>update(h)));}
  void tick();const timer=setInterval(tick,120000);return()=>{live=false;clearInterval(timer);};},[key]);
 if(!hosts.length)return null;
 const label={color:c.foregroundMuted,fontSize:10};
 function window(w:UsageResult['rows'][number]['windows'][number],i:number){return <View key={i} style={{flex:1,minWidth:0,flexDirection:'row',alignItems:'center',gap:4}}>
  {w.used!==null&&<View style={{flex:1,minWidth:12,height:5,borderRadius:4,overflow:'hidden',backgroundColor:c.surface2}}><View style={{width:`${w.used}%`,height:5,borderRadius:4,backgroundColor:w.used>=95?c.statusDanger:w.used>=80?c.statusWarning:c.foregroundMuted,opacity:.8}}/></View>}
  <Text numberOfLines={1} style={{color:c.foreground,fontSize:11}}>{w.used===null?'?':`${Math.round(w.used)}%`}</Text><Text numberOfLines={1} style={{...label,flexShrink:1,maxWidth:46}}>{w.label}</Text></View>}
 return <View style={{borderTopWidth:1,borderColor:c.border,maxHeight:'36%',paddingVertical:5}}>
  <ScrollView contentContainerStyle={{paddingHorizontal:10,paddingBottom:3}}>
  {hosts.map((h,i)=><View key={h.serverId} style={{paddingVertical:6,gap:5,...(i?{borderTopWidth:1,borderColor:c.border}:{})}}>
   <View style={{flexDirection:'row',alignItems:'center',gap:6}}><View style={{backgroundColor:h.status==='online'?c.accent:c.foregroundMuted,width:5,height:5,borderRadius:3}}/><Text numberOfLines={1} style={{fontSize:12,fontWeight:'600',color:c.foreground,flex:1}}>{h.label.replace(/^lyra-qemu-/,'')}</Text>
    {busy[h.serverId]?<ActivityIndicator size="small" color={c.foregroundMuted} style={{width:15,height:15}}/>:<Pressable accessibilityRole="button" accessibilityLabel={'Обновить лимиты '+h.label.replace(/^lyra-qemu-/,'')} disabled={h.status!=='online'} onPress={()=>void update(h,true)} style={{padding:4,opacity:h.status==='online'?1:.45}}><Icon name="RefreshCw" size={13} color={c.foregroundMuted}/></Pressable>}
   </View>
   {h.status!=='online'?<Text style={label}>VM не подключена</Text>:failed[h.serverId]?<Text style={label}>Не удалось получить лимиты</Text>:!data[h.serverId]?<Text style={label}>Загрузка…</Text>:!data[h.serverId].rows.length?<Text style={label}>Нет данных о лимитах</Text>:data[h.serverId].rows.map((r,j)=><View key={r.provider+':'+j} style={{flexDirection:'row',alignItems:'center',gap:6,paddingVertical:2}} accessible accessibilityLabel={r.label+' '+(r.windows.map(w=>`${w.label}: ${w.used===null?'неизвестно':Math.round(w.used)+'% использовано'}`).join(', ')||'лимиты не получены')}>
    <ProviderIcon provider={r.provider} hostId={h.serverId} size={15} color={c.foregroundMuted}/>
    {r.windows.length&&r.status==='available'?<View style={{flex:1,minWidth:0,gap:4}}>{Array.from({length:Math.ceil(r.windows.length/2)},(_,i)=><View key={i} style={{flexDirection:'row',alignItems:'center',gap:7}}>{r.windows.slice(i*2,i*2+2).map(window)}</View>)}</View>:<Text numberOfLines={1} style={{...label,flex:1}}>{r.label} · {r.status==='not_fetched'&&r.manual?'не проверено':r.status==='error'?'ошибка':'нет данных'}</Text>}
   </View>)}
  </View>)}
  </ScrollView>
 </View>;
}
