import React,{useEffect,useRef,useState} from 'react';
import {ActivityIndicator,Pressable,ScrollView,Text,View} from 'react-native';
import {Icon,TextInput} from '@getpaseo/plugin/client/ui';
import type {PluginScreenProps} from '@getpaseo/plugin/client';
import type {Catalog,CatalogInput,CatalogResult,EndpointStatus} from '../shared/catalog';
import {endpointStatusLabel} from './endpoint-status.mjs';
type Call=(input:CatalogInput)=>Promise<CatalogResult>;
export function McpCatalog({theme,call}:PluginScreenProps&{call:Call}){
 const c=theme.colors,[catalog,setCatalog]=useState<Catalog|null>(null),[busy,setBusy]=useState(''),[error,setError]=useState(''),[notice,setNotice]=useState(''),[query,setQuery]=useState('');
 const [endpointStatus,setEndpointStatus]=useState<Record<string,{status:EndpointStatus['endpoint_status'];receivedAt:string}>>({});
 const [removeId,setRemoveId]=useState<string|null>(null),[openTools,setOpenTools]=useState<Set<string>>(new Set());
 const lock=useRef(false),alive=useRef(false);
 useEffect(()=>{alive.current=true;void reload();return()=>{alive.current=false};},[]);
 function denied(result:CatalogResult){
  if('error' in result)throw Error(result.error==='denied'?'Доступ к каталогу MCP не разрешён.':result.error==='stale'?'Каталог изменился. Обнови список.':'Связь с нативным Runtime недоступна.');
 }
 async function reload(){
  if(lock.current)return;lock.current=true;setBusy('catalog');setError('');setNotice('');setEndpointStatus({});
  try{
   const r=await call({op:'catalog'});denied(r);
   if(!('servers' in r))throw Error('Каталог не получен.');
   if(alive.current){setCatalog(r);setRemoveId(null);}
  }catch(e){if(alive.current){setCatalog(null);setError(e instanceof Error?e.message:'Каталог не получен.');}}
  finally{lock.current=false;if(alive.current)setBusy('');}
 }
 async function mutate(input:CatalogInput){
  if(lock.current||!catalog||input.op==='catalog'||input.op==='endpoint-status'||input.expected_revision!==catalog.revision)return;
  lock.current=true;setBusy(input.op);setError('');setNotice('');setEndpointStatus({});
  try{
   const r=await call(input);if(!alive.current)return;
   if(input.op==='pick-register'&&'error' in r){
    if(r.error==='cancelled'){setNotice('Выбор отменён на Mac.');return;}
    if(r.error==='timeout'){setError('Время выбора на Mac истекло.');return;}
   }
   denied(r);if(!('servers' in r))throw Error('Изменение не подтверждено.');
   setCatalog(r);setRemoveId(null);setNotice('Каталог обновлён.');
  }catch(e){if(alive.current){setCatalog(null);setError((e instanceof Error?e.message:'Изменение не подтверждено.')+' Обнови каталог перед повтором.');}}
  finally{lock.current=false;if(alive.current)setBusy('');}
 }
 async function inspectEndpoint(server:string){
  if(lock.current||!catalog)return;
  const expected=catalog.revision;
  lock.current=true;setBusy('endpoint-status');setError('');setNotice('');
  setEndpointStatus(old=>{const next={...old};delete next[server];return next;});
  try{
   const r=await call({op:'endpoint-status',server,expected_revision:expected});if(!alive.current)return;
   if('error' in r&&r.error==='stale'){setCatalog(null);setEndpointStatus({});}
   denied(r);
   if(!('endpoint_status' in r)||r.server!==server||r.revision!==expected)throw Error('Состояние локального endpoint не подтверждено.');
   const receivedAt=new Date().toLocaleString('ru-RU');
   setEndpointStatus(old=>({...old,[server]:{status:r.endpoint_status,receivedAt}}));
  }catch(e){if(alive.current){setEndpointStatus({});setError(e instanceof Error?e.message:'Состояние endpoint не подтверждено.');}}
  finally{lock.current=false;if(alive.current)setBusy('');}
 }
 const locked=!!busy||!catalog;
 const muted={color:c.foregroundMuted,fontSize:12,lineHeight:18} as const,
 heading={color:c.foreground,fontSize:14,fontWeight:'600'} as const,
 panel={backgroundColor:c.surface1,borderRadius:10,borderWidth:1,borderColor:c.border,padding:12,gap:9},
 inputStyle={padding:10,borderRadius:7,borderWidth:1,borderColor:c.border,color:c.foreground,backgroundColor:c.surface0,fontSize:13};
 function button(label:string,press:()=>void,opts:{primary?:boolean,disabled?:boolean,refresh?:boolean,danger?:boolean}={}){
  const disabled=opts.disabled||(opts.refresh?!!busy:locked);
  return <Pressable accessibilityRole="button" accessibilityLabel={label} disabled={disabled} onPress={press} style={({pressed})=>({paddingHorizontal:10,paddingVertical:8,borderRadius:7,backgroundColor:opts.primary?c.accent:c.surface2,opacity:disabled?.5:pressed?.7:1})}><Text style={{fontWeight:'500',fontSize:12,color:opts.primary?c.accentForeground:opts.danger?c.statusDanger:c.foreground}}>{label}</Text></Pressable>;
 }
 function schemaToggle(key:string){setOpenTools(old=>{const next=new Set(old);next.has(key)?next.delete(key):next.add(key);return next;});}
 const find=query.trim().toLowerCase(),rows=catalog?.servers.filter(s=>(s.id+' '+s.name+' '+s.description+' '+s.tools.map(t=>t.name).join(' ')).toLowerCase().includes(find))??[];
 return <ScrollView contentContainerStyle={{padding:18,gap:12,backgroundColor:c.surface0}}>
  <View style={{flexDirection:'row',alignItems:'center',gap:10}}><Icon name="BookOpen" size={22} color={c.accent}/><Text style={{...heading,fontSize:21,flex:1}}>MCP</Text>{button('Обновить',()=>void reload(),{refresh:true})}</View>
  <View style={panel}>
   <Text style={heading}>Каталог деклараций MCP</Text>
   <Text style={muted}>Имена, описания и схемы взяты из выбранных владельцем JSON-манифестов. Это не результат подключения к серверам. Paseo не вызывает инструменты. Одноразовый вызов возможен только отдельно в Runtime после проверки и подтверждения владельцем.</Text>
   {button('Выбрать JSON-манифест',()=>{if(catalog)void mutate({op:'pick-register',expected_revision:catalog.revision});},{primary:true})}
   <Text style={muted}>Диалог откроется на Mac, где запущен Runtime. С телефона тоже потребуется доступ к Mac для выбора или отмены. Приложение не передаёт путь к файлу.</Text>
  </View>
  {!!busy&&<ActivityIndicator color={c.accent}/>}
  {busy==='pick-register'&&<Text style={muted}>Ожидаем выбор или отмену на Mac (до 3 минут). Не отправляй запрос повторно.</Text>}
  {!!error&&<Text accessibilityRole="alert" style={{color:c.statusDanger,fontSize:13}}>{error}</Text>}
  {!!notice&&<Text style={muted}>{notice}</Text>}
  <TextInput accessibilityLabel="Поиск по каталогу" placeholder="Поиск" value={query} onChangeText={setQuery} autoCorrect={false} autoCapitalize="none" style={inputStyle}/>
  {catalog&&rows.map(s=><View key={s.id} style={panel}>
   <View style={{flexDirection:'row',gap:8,alignItems:'center'}}><Icon name="BookOpen" size={16} color={c.foregroundMuted}/><Text style={{...heading,flex:1}}>{s.name}</Text>
    <Pressable accessibilityRole="switch" accessibilityLabel={'Намерение включить '+s.id} accessibilityState={{checked:s.enabled_intent,disabled:locked}} disabled={locked} onPress={()=>void mutate({op:'set-enabled',server:s.id,enabled:!s.enabled_intent,expected_revision:catalog.revision})} style={{width:34,height:19,borderRadius:11,padding:2,alignItems:s.enabled_intent?'flex-end':'flex-start',backgroundColor:s.enabled_intent?c.accent:c.surface2,opacity:locked?.5:1}}><View style={{width:13,height:13,borderRadius:7,backgroundColor:s.enabled_intent?c.accentForeground:c.foregroundMuted}}/></Pressable>
   </View>
   <Text style={muted}>{s.description}</Text>
   <Text style={muted}>{s.id} · JSON-манифест · {s.tools.length} заявленных инструментов</Text>
   <Text style={muted}>{s.enabled_intent?'Намерение включить сохранено':'Намерение включить выключено'} · вызовы из Paseo недоступны</Text>
   <Text style={muted}>{endpointStatusLabel(endpointStatus[s.id])}</Text>
   {button('Проверить локальный endpoint',()=>void inspectEndpoint(s.id))}
   <Text style={muted}>Выключение отзывает все разрешения инструментов. Повторное включение не выдаёт разрешений и не подключает сервер.</Text>
   <Text selectable style={muted}>SHA-256 манифеста: {s.manifest_sha256}</Text>
   {s.tools.map(t=>{
    const key=s.id+':'+t.name;
    return <View key={key} style={{padding:10,gap:6,borderRadius:7,borderWidth:1,borderColor:c.border,backgroundColor:c.surface0}}>
     <Text style={heading}>{t.name}</Text>
     <Text style={muted}>{t.description}</Text>
     <Text style={muted}>{t.permission==='revoked'?'Разрешение отозвано':'Разрешение не подтверждено'} · недоступен для вызова</Text>
     <View style={{flexDirection:'row',gap:8,flexWrap:'wrap'}}>
      {button(openTools.has(key)?'Скрыть схему':'Схема из манифеста',()=>schemaToggle(key),{refresh:true})}
      {button('Отозвать разрешение',()=>void mutate({op:'revoke-tool',server:s.id,tool:t.name,expected_revision:catalog.revision}),{disabled:t.permission==='revoked',danger:true})}
     </View>
     {openTools.has(key)&&<View style={{gap:6}}><Text selectable style={muted}>SHA-256 декларации: {t.declaration_sha256}</Text><Text selectable style={{...muted,fontFamily:'monospace'}}>{JSON.stringify(t.inputSchema,null,2)}</Text></View>}
    </View>;
   })}
   {button('Удалить регистрацию',()=>setRemoveId(s.id),{danger:true})}
   {removeId===s.id&&<View style={{gap:8}}><Text style={muted}>Удалить регистрацию {s.id} из каталога? Исходный JSON и файлы хоста не удаляются.</Text><View style={{flexDirection:'row',gap:8}}>{button('Отмена',()=>setRemoveId(null))}{button('Подтвердить удаление',()=>void mutate({op:'remove',server:s.id,expected_revision:catalog.revision}),{danger:true})}</View></View>}
  </View>)}
  {catalog&&!rows.length&&<Text style={muted}>Нет подходящих зарегистрированных манифестов.</Text>}
 </ScrollView>;
}
