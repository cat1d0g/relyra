import React,{useEffect,useRef,useState} from 'react';
import {ActivityIndicator,Pressable,ScrollView,Text,View} from 'react-native';
import {Icon,TextInput} from '@getpaseo/plugin/client/ui';
import type {PluginScreenProps} from '@getpaseo/plugin/client';
import type {Skill,SkillInput,SkillResult,ImportJob} from '../shared/skills';
import {definition} from '../shared/protocol.mjs';
type Call=(input:SkillInput)=>Promise<SkillResult>;
type Draft={id:string,name:string,description:string,body:string,original:Skill|null};
const empty=():Draft=>({id:'',name:'',description:'',body:'',original:null});
export function SkillsCatalog({theme,call}:PluginScreenProps&{call:Call}){
 const c=theme.colors,[skills,setSkills]=useState<Skill[]>([]),[query,setQuery]=useState(''),[draft,setDraft]=useState<Draft|null>(null);
 const [loaded,setLoaded]=useState(false),[busy,setBusy]=useState(''),[error,setError]=useState(''),[notice,setNotice]=useState('');
 const [removeId,setRemoveId]=useState<string|null>(null),[job,setJob]=useState<ImportJob|null>(null);
 const lock=useRef(false),alive=useRef(false);
 const locked=!loaded||!!busy||job?.state==='running';
 useEffect(()=>{alive.current=true;void reload();return()=>{alive.current=false};},[]);
 function denied(result:SkillResult){
  if('error' in result)throw Error(result.error==='denied'?'Доступ к Skills не разрешён.':result.error==='stale'?'Состояние изменилось. Обнови каталог.':'Связь с нативным Runtime недоступна.');
 }
 async function fetchRows(){
  const result=await call({op:'skills-catalog'});denied(result);
  if(!('skills' in result))throw Error('Каталог не получен.');
  if(alive.current){setSkills(result.skills);setJob(result.importJob??null);setLoaded(true);}
 }
 async function reload(){
  if(lock.current)return;lock.current=true;setBusy('reload');setError('');setNotice('');
  try{await fetchRows();}catch(e){if(alive.current){setLoaded(false);setError(e instanceof Error?e.message:'Каталог не получен.');}}
  finally{lock.current=false;if(alive.current)setBusy('');}
 }
 async function mutate(input:SkillInput,after?:()=>void){
  if(lock.current||!loaded||job?.state==='running')return;
  lock.current=true;setBusy(input.op);setError('');setNotice('');
  try{
   const r=await call(input);denied(r);
   if(!('accepted' in r)||r.accepted!==true)throw Error('Нет подтверждения операции.');
   if(!alive.current)return;
   after?.();
   try{await fetchRows();if(alive.current)setNotice('Изменение принято. Каталог обновлён.');}
   catch{if(alive.current){setLoaded(false);setError('Изменение принято, но каталог не получен. Обнови список.');}}
  }catch(e){if(alive.current){setLoaded(false);setError((e instanceof Error?e.message:'Нет подтверждения операции.')+' Обнови каталог перед повтором.');}}
  finally{lock.current=false;if(alive.current)setBusy('');}
 }
 // A picker can only be opened by an explicit owner click. It is the
 // native Mac dialog that grants a local package; no path enters this RPC.
 async function pickImport(kind:'directory'|'zip'){
  if(locked||lock.current)return;
  lock.current=true;setBusy('picker');setError('');setNotice('');
  try{
   const r=await call({op:'pick-import-skill',kind});
   if(!alive.current)return;
   if('error' in r&&r.error==='cancelled'){setNotice('Выбор отменён на Mac.');return;}
   if('error' in r&&r.error==='timeout'){setError('Время выбора на Mac истекло.');return;}
   denied(r);
   if(!('importJob' in r)||!r.importJob?.id)throw Error('Подтверждение импорта не получено.');
   setJob(r.importJob);
   if(r.importJob.state==='running'){setNotice('Runtime начал импорт.');}
   else {
    try{await fetchRows();}
    catch{if(alive.current){setLoaded(false);setError('Импорт принят, но каталог недоступен. Обнови список.');}}
   }
  }catch{if(alive.current){setLoaded(false);setError('Не удалось подтвердить выбор или импорт. Проверь диалог на Mac и обнови каталог перед повтором.');}}
  finally{lock.current=false;if(alive.current)setBusy('');}
 }
 // Observe only the job accepted by Runtime (including after reopening).
 useEffect(()=>{
  if(!job||job.state!=='running')return;const id=job.id;let active=true,timer:ReturnType<typeof setTimeout>;
  const poll=async()=>{
   if(!active)return;
   if(lock.current){timer=setTimeout(poll,1200);return;}
   let finished=false;lock.current=true;
   try{const r=await call({op:'import-skill-status',id});denied(r);
    if(!('importJob' in r)||r.importJob?.id!==id)throw Error('Состояние импорта недоступно.');
    if(active&&alive.current){setJob(r.importJob);finished=r.importJob.state!=='running';}
   }catch{if(active&&alive.current)setError('Состояние импорта не получено. Попробуем обновить только статус.');}
   finally{lock.current=false;}
   if(active&&alive.current){if(finished)void reload();else timer=setTimeout(poll,1200);}
  };timer=setTimeout(poll,1000);return()=>{active=false;clearTimeout(timer);};
 },[job?.id,job?.state]);
 const muted={color:c.foregroundMuted,fontSize:12,lineHeight:18} as const,
 heading={color:c.foreground,fontSize:14,fontWeight:'600'} as const,
 panel={backgroundColor:c.surface1,borderRadius:10,borderWidth:1,borderColor:c.border,padding:12,gap:9},
 inputStyle={padding:10,borderRadius:7,borderWidth:1,borderColor:c.border,color:c.foreground,backgroundColor:c.surface0,fontSize:13};
 function button(label:string,press:()=>void,opts:{primary?:boolean,disabled?:boolean,refresh?:boolean,danger?:boolean}={}){
  const disabled=opts.disabled||(opts.refresh?!!busy:locked);
  return <Pressable accessibilityRole="button" accessibilityLabel={label} disabled={disabled} onPress={press} style={({pressed})=>({paddingHorizontal:10,paddingVertical:8,borderRadius:7,backgroundColor:opts.primary?c.accent:c.surface2,opacity:disabled?.5:pressed?.7:1})}><Text style={{fontWeight:'500',fontSize:12,color:opts.primary?c.accentForeground:opts.danger?c.statusDanger:c.foreground}}>{label}</Text></Pressable>;
 }
 function field(label:string,value:string,set:(v:string)=>void,opts:{disabled?:boolean,multiline?:boolean,maxLength?:number}={}){
  return <View style={{gap:4}}><Text style={muted}>{label}</Text><TextInput accessibilityLabel={label} value={value} onChangeText={set} editable={!locked&&!opts.disabled} autoCapitalize="none" autoCorrect={false} multiline={opts.multiline} maxLength={opts.maxLength} style={[inputStyle,opts.multiline?{minHeight:160,textAlignVertical:'top'}:null]}/></View>;
 }
 function edit(s:Skill){if(s.builtin||!('body' in s))return;setRemoveId(null);setDraft({id:s.id,name:s.name,description:s.description,body:s.body,original:s});}
 function save(){
  if(!draft||locked)return;
  const skill={id:draft.id.trim(),name:draft.name.trim(),description:draft.description.trim(),body:draft.body,...(draft.original?{providers:draft.original.providers}:{})};
  if(!definition(skill)){setError('Проверь ID, название, описание и Markdown (до 16 КиБ).');return;}
  if(!draft.original&&skills.some(s=>s.id===skill.id)){setError('Такой ID уже существует. Открой его для редактирования.');return;}
  void mutate({op:'save-skill',skill},()=>setDraft(null));
 }
 function change(key:'id'|'name'|'description'|'body',v:string){setDraft(d=>d?{...d,[key]:v}:null);}
 const rows=skills.filter(s=>(s.id+' '+s.name+' '+s.description).toLowerCase().includes(query.trim().toLowerCase()));
 return <ScrollView contentContainerStyle={{padding:18,gap:12,backgroundColor:c.surface0}}>
  <View style={{flexDirection:'row',alignItems:'center',gap:10}}><Icon name="BookOpen" size={22} color={c.accent}/><Text style={{...heading,fontSize:21,flex:1}}>Skills</Text>{button('Обновить',()=>void reload(),{refresh:true})}</View>
  <Text style={muted}>Каталог владельца. Тексты навыков хранятся в Runtime; разрешения MCP и запуск агентов не подключены. Не добавляй сюда пароли и токены.</Text>
  <View style={{flexDirection:'row',gap:8,flexWrap:'wrap'}}>{button('Новый навык',()=>{setDraft(empty());setRemoveId(null);},{primary:true})}{button('Импорт папки',()=>void pickImport('directory'))}{button('Импорт ZIP',()=>void pickImport('zip'))}</View>
  <Text style={muted}>Выбор откроется на Mac, где работает Runtime. Если пользуешься Paseo с телефона, нужен доступ к Mac, чтобы выбрать папку или ZIP. Выбирай только проверенный пакет с SKILL.md; импорт сохраняет его отключённым.</Text>
  {!!busy&&<ActivityIndicator color={c.accent}/>}
  {busy==='picker'&&<Text style={muted}>Ожидаем выбор или отмену в диалоге Mac (до 3 минут). Не запускай повторный импорт.</Text>}
  {!!error&&<Text accessibilityRole="alert" style={{color:c.statusDanger,fontSize:13}}>{error}</Text>}
  {!!notice&&<Text style={muted}>{notice}</Text>}
  {job&&<Text style={muted}>{job.state==='running'?'В Runtime выполняется импорт…':job.state==='complete'?'Импорт завершён.':'Импорт в Runtime завершился ошибкой.'}</Text>}
  {draft&&<View style={panel}>
   <Text style={heading}>{draft.original?'Изменить навык':'Новый навык'}</Text>
   {field('ID',draft.id,v=>change('id',v),{disabled:!!draft.original,maxLength:48})}
   {field('Название',draft.name,v=>change('name',v),{maxLength:80})}
   {field('Описание',draft.description,v=>change('description',v),{maxLength:300})}
   {field('Инструкция (Markdown)',draft.body,v=>change('body',v),{multiline:true,maxLength:16384})}
   <Text style={muted}>Новый или изменённый текстовый навык сохраняется отключённым.</Text>
   <View style={{flexDirection:'row',justifyContent:'flex-end',gap:8}}>{button('Отмена',()=>setDraft(null))}{button('Сохранить',save,{primary:true})}</View>
  </View>}
  {field('Поиск',query,setQuery)}
  {loaded&&rows.map(s=><View key={s.id} style={panel}>
   <View style={{flexDirection:'row',gap:8,alignItems:'center'}}><Icon name="BookOpen" size={16} color={c.foregroundMuted}/><Text style={{...heading,flex:1}}>{s.name}</Text>
    {!s.builtin&&<Pressable accessibilityRole="switch" accessibilityLabel={s.name} accessibilityState={{checked:s.enabled,disabled:locked}} disabled={locked} onPress={()=>void mutate({op:'set-skill-enabled',id:s.id,enabled:!s.enabled})} style={{width:34,height:19,borderRadius:11,padding:2,alignItems:s.enabled?'flex-end':'flex-start',backgroundColor:s.enabled?c.accent:c.surface2,opacity:locked?.5:1}}><View style={{width:13,height:13,borderRadius:7,backgroundColor:s.enabled?c.accentForeground:c.foregroundMuted}}/></Pressable>}
   </View>
   <Text style={muted}>{s.description}</Text>
   <Text style={muted}>{s.id} · {s.builtin?'Встроенная запись, инструменты Dispatch пока не подключены':s.enabled?'Включён в каталоге':'Выключен'}</Text>
   {'bundle' in s&&<Text style={muted}>Пакет: {s.bundle.main} · {s.bundle.files} файлов · {s.bundle.bytes} Б</Text>}
   {!s.builtin&&<View style={{gap:8}}>
    <View style={{flexDirection:'row',gap:8,flexWrap:'wrap'}}>{'body' in s&&button('Редактировать',()=>edit(s))}{button('Удалить',()=>setRemoveId(s.id),{danger:true})}</View>
    {removeId===s.id&&<View style={{gap:8}}><Text style={muted}>Удалить управляемую копию? Исходная папка или ZIP не удаляются.</Text><View style={{flexDirection:'row',gap:8}}>{button('Отмена',()=>setRemoveId(null))}{button('Подтвердить удаление',()=>void mutate({op:'remove-skill',id:s.id},()=>{setRemoveId(null);if(draft?.original?.id===s.id)setDraft(null);}),{danger:true})}</View></View>}
   </View>}
  </View>)}
  {loaded&&!rows.length&&<Text style={muted}>Нет подходящих навыков.</Text>}
 </ScrollView>;
}
