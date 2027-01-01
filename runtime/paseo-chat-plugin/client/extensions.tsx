import React,{useEffect,useRef,useState} from 'react';
import {ActivityIndicator,Pressable,ScrollView,Text,View} from 'react-native';
import {Icon,TextInput} from '@getpaseo/plugin/client/ui';
import type {PluginScreenProps} from '@getpaseo/plugin/client';
import type {ExtensionServer,ExtensionSkill,McpConfig,SkillImportJob,PortForward} from '../shared/delegation-ui';
import {isPublicHttps,isSkillImportPath,isSkillMainPath} from '../shared/extensions-config.mjs';

type Call=(input:any)=>Promise<any>;
type McpDraft={id:string,name:string,transport:'stdio'|'http',command:string,args:string,url:string,network:boolean,original:ExtensionServer|null};
type SkillDraft={id:string,name:string,description:string,body:string,original:ExtensionSkill|null};
type SkillImportDraft={path:string,main:string};
const slug=/^[a-z][a-z0-9_-]{0,63}$/;
const skillSlug=/^[a-z][a-z0-9-]{0,47}$/;
const workerTools=['command','list_tools','call_tool','forward_port'] as const;
const leaderTools=[...workerTools,'list_workers','delegate_task','wait_task','apply_changes','cancel_task'] as const;
const newMcp=():McpDraft=>({id:'',name:'',transport:'stdio',command:'',args:'[]',url:'',network:false,original:null});
const newSkill=():SkillDraft=>({id:'',name:'',description:'',body:'',original:null});

// A private owner screen. All mutations require a click; polling/refresh never
// enables a server, changes its configuration, or creates a permission grant.
export function ExtensionsCatalog({theme}:PluginScreenProps,{call}:{call:Call}){
 const c=theme.colors,[tab,setTab]=useState<'skills'|'mcp'>('skills');
 const [servers,setServers]=useState<ExtensionServer[]>([]),[skills,setSkills]=useState<ExtensionSkill[]>([]);
 const [forwards,setForwards]=useState<PortForward[]>([]);
 const [query,setQuery]=useState(''),[loading,setLoading]=useState(true),[loaded,setLoaded]=useState(false),[busy,setBusy]=useState('');
 const [error,setError]=useState(''),[notice,setNotice]=useState('');
 const [mcp,setMcp]=useState<McpDraft|null>(null),[skill,setSkill]=useState<SkillDraft|null>(null),[skillImport,setSkillImport]=useState<SkillImportDraft|null>(null);
 const [importJob,setImportJob]=useState<SkillImportJob|null>(null),[importReadError,setImportReadError]=useState(false);
 const [removeId,setRemoveId]=useState<string|null>(null);
 const importActive=importJob?.state==='queued'||importJob?.state==='running';
 const lock=useRef(false),alive=useRef(true);
 useEffect(()=>{alive.current=true;void reload();return()=>{alive.current=false};},[]);
 async function fetchRows(){const r=await call({op:'extensions'});if(r.error||!Array.isArray(r.servers)||!Array.isArray(r.skills))throw Error('relyra Runtime недоступен.');if(alive.current){setServers(r.servers);setSkills(r.skills);setForwards(r.forwards??[]);setLoaded(true);setImportJob(current=>{const job=r.importJob??null;return current&&job&&current.id===job.id&&(current.state==='complete'||current.state==='failed')?current:job;});setImportReadError(false);}}
 async function reload(){if(lock.current)return;lock.current=true;setLoading(true);setError('');setNotice('');try{await fetchRows();}catch{if(alive.current){setLoaded(false);setError('Не удалось получить настройки Skills и MCP.');}}finally{lock.current=false;if(alive.current)setLoading(false);}}
 async function mutate(key:string,input:any,descrip:string,after?:()=>void){
  if(lock.current||!loaded)return;lock.current=true;setBusy(key);setError('');setNotice('');
  try{const r=await call(input);if(r.accepted!==true)throw Error('Не подтверждено');if(!alive.current)return;after?.();try{await fetchRows();if(alive.current)setNotice(descrip);}catch{if(alive.current){setLoaded(false);setError('Изменение принято. Обнови список, чтобы получить его состояние.');}}}
  catch{if(alive.current){setLoaded(false);setError('Изменение не подтверждено. Обнови список перед повтором.');}}finally{lock.current=false;if(alive.current)setBusy('');}
 }
 // Poll only the exact accepted job. Screen closure does not cancel the host's
 // import; initial catalog reload reconnects to its latest job. Never resubmit
 // an import if its acceptance response was lost.
 useEffect(()=>{
  if(!importJob?.id||!importActive)return;
  const jobId=importJob.id;let live=true,timer:ReturnType<typeof setTimeout>;
  async function check(){
   if(lock.current){if(live)timer=setTimeout(check,1100);return;}
   let finished=false;lock.current=true;
   try{const r=await call({op:'import-skill-status',id:jobId});if(!live||!alive.current)return;
    if(!r.importJob||r.importJob.id!==jobId)throw Error('Status unavailable');
    const job:SkillImportJob=r.importJob;setImportReadError(false);
    setImportJob(current=>current?.id===jobId&&current.state!=='complete'&&current.state!=='failed'?job:current);
    finished=job.state==='complete'||job.state==='failed';
   }catch{if(live&&alive.current)setImportReadError(true);}
   finally{lock.current=false;}
   if(!live||!alive.current)return;
   if(finished){void reload();return;}
   timer=setTimeout(check,1100);
  }
  timer=setTimeout(check,900);return()=>{live=false;clearTimeout(timer);};
 },[importJob?.id,importActive]);
 const locked=loading||!!busy||!loaded||importActive;
 const muted={color:c.foregroundMuted,fontSize:12,lineHeight:18} as const;
 const heading={fontSize:14,color:c.foreground,fontWeight:'600'} as const;
 const panel={backgroundColor:c.surface1,borderRadius:10,borderWidth:1,borderColor:c.border,padding:12,gap:9};
 const inputStyle={padding:10,borderRadius:7,borderWidth:1,borderColor:c.border,color:c.foreground,backgroundColor:c.surface0,fontSize:13};
 function button(label:string,onPress:()=>void,opts:{primary?:boolean,disabled?:boolean,quiet?:boolean,icon?:string,danger?:boolean}={}){return <Pressable accessibilityRole="button" accessibilityLabel={label} disabled={opts.disabled||locked} onPress={onPress} style={({pressed})=>({flexDirection:'row',alignItems:'center',gap:6,paddingHorizontal:9,paddingVertical:7,borderRadius:7,backgroundColor:opts.primary?c.accent:opts.quiet?'transparent':c.surface2,opacity:locked||opts.disabled?.5:pressed?.7:1})}>{!!opts.icon&&<Icon name={opts.icon as any} size={13} color={opts.danger?c.statusDanger:opts.primary?c.accentForeground:c.foregroundMuted}/>}<Text style={{fontSize:12,fontWeight:opts.primary?'600':'500',color:opts.danger?c.statusDanger:opts.primary?c.accentForeground:c.foreground}}>{label}</Text></Pressable>;}
 function toggle(label:string,enabled:boolean,onPress:()=>void,disabled=false){return <Pressable accessibilityRole="switch" accessibilityLabel={label} accessibilityState={{checked:enabled,disabled:locked||disabled}} disabled={locked||disabled} onPress={onPress} style={{width:34,height:19,borderRadius:11,padding:2,justifyContent:'center',alignItems:enabled?'flex-end':'flex-start',backgroundColor:enabled?c.accent:c.surface2,borderWidth:1,borderColor:enabled?c.accent:c.border,opacity:locked||disabled?.5:1}}><View style={{width:13,height:13,borderRadius:7,backgroundColor:enabled?c.accentForeground:c.foregroundMuted}}/></Pressable>;}
 function field(label:string,value:string,set:(v:string)=>void,opts:{placeholder?:string,disabled?:boolean,multiline?:boolean,maxLength?:number,minHeight?:number}={}){return <View style={{gap:4}}><Text style={muted}>{label}</Text><TextInput accessibilityLabel={label} value={value} onChangeText={set} editable={!locked&&!opts.disabled} autoCapitalize="none" autoCorrect={false} multiline={opts.multiline} maxLength={opts.maxLength} placeholder={opts.placeholder} placeholderTextColor={c.foregroundMuted} style={{...inputStyle,minHeight:opts.minHeight,opacity:opts.disabled?.6:1}}/></View>}
 function editServer(row:ExtensionServer){if((row.envKeys?.length??0)>0)return;setError('');setMcp({id:row.id,name:row.name,transport:row.transport,command:row.command??'',args:'',url:row.url??'',network:!!row.network,original:row});}
 function editSkill(row:ExtensionSkill){if(row.builtin||row.bundle||!('body' in row)||typeof row.body!=='string')return;setError('');setRemoveId(null);setSkillImport(null);setSkill({id:row.id,name:row.name,description:row.description,body:row.body,original:row});}
 function saveMcp(){if(!mcp||locked)return;const id=mcp.id.trim(),name=mcp.name.trim();
  if(!slug.test(id)||!name||new TextEncoder().encode(name).length>160||/[\x00-\x1f\x7f]/.test(name)){setError('Нужны ID (a–z, 0–9, _, -) и название до 160 байт.');return;}
  if(!mcp.original&&servers.some(s=>s.id===id)){setError('Такой ID уже зарегистрирован. Выбери его для изменения.');return;}
  let config:McpConfig;
  if(mcp.transport==='http'){
   const url=mcp.url.trim();if(!isPublicHttps(url)){setError('Нужен публичный HTTPS URL без логина, query, fragment и нестандартного порта.');return;}
   config={id,name,transport:'http',url,enabled:false};
  }else{
   const command=mcp.command.trim();let argv:unknown;try{argv=JSON.parse(mcp.args);}catch{setError('Введи аргументы заново: JSON-массив строк, например [].');return;}
   if(!/^\/[^\x00-\x1f\x7f]+$/.test(command)||new TextEncoder().encode(command).length>2048||!Array.isArray(argv)||argv.length>64||!argv.every(x=>typeof x==='string'&&new TextEncoder().encode(x).length<=4096&&!x.includes('\0'))||new TextEncoder().encode(JSON.stringify(argv)).length>16384){setError('Нужны абсолютный путь и JSON-массив до 64 аргументов, общий размер до 16 КБ.');return;}
   config={id,name,command,args:argv as string[],transport:'stdio',network:mcp.network,enabled:false};
  }
  void mutate('mcp:'+id,{op:'save-mcp',config},'Конфигурация сохранена. Проверь её перед включением.',()=>setMcp(null));
 }
 async function importSkill(){if(!skillImport||locked||lock.current)return;const path=skillImport.path.trim(),main=skillImport.main.trim();
  if(!isSkillImportPath(path)){setError('Вставь абсолютный путь к локальной папке или ZIP на Mac (начинается с /).');return;}
  if(main&&!isSkillMainPath(main)){setError('Укажи относительный путь к .md-файлу без .., например docs/SKILL.md.');return;}
  lock.current=true;setBusy('skill-import');setError('');setNotice('');
  try{const r=await call({op:'import-skill',path,...(main?{main}:{})});if(!r.importJob||!r.importJob.id)throw Error('Import acceptance unavailable');if(!alive.current)return;setImportJob(r.importJob);setImportReadError(false);setSkillImport(null);
   if(r.importJob.state==='complete'||r.importJob.state==='failed'){await fetchRows();}
  }catch{if(alive.current){setLoaded(false);setError('Запуск импорта не подтверждён. Обнови список, прежде чем повторять.');}}
  finally{lock.current=false;if(alive.current)setBusy('');}
 }
 function saveSkill(){if(!skill||locked)return;const id=skill.id.trim(),name=skill.name.trim(),description=skill.description.trim(),body=skill.body;
  if(!skillSlug.test(id)||['dispatch','dispatch-leader','dispatch-worker'].includes(id)||!name||name.length>80||!description||description.length>300||/[\x00-\x1f\x7f]/.test(name+description)||!body.trim()||new TextEncoder().encode(body).length>16384||/[\x00-\x08\x0b\x0c\x0e-\x1f\x7f]/.test(body)){setError('Нужны ID (a–z, 0–9, -), название, описание (одна строка) и инструкция до 16 КБ.');return;}
  if(!skill.original&&skills.some(s=>s.id===id)){setError('Такой ID уже зарегистрирован. Выбери его для изменения.');return;}
  void mutate('skill:'+id,{op:'save-skill',skill:{id,name,description,body,...(skill.original?.providers?{providers:skill.original.providers}:{})}},'Навык сохранён. Проверь его перед включением.',()=>setSkill(null));
 }
 function removeSkill(row:ExtensionSkill){if(row.builtin||locked||removeId!==row.id)return;void mutate('remove-skill:'+row.id,{op:'remove-skill',id:row.id},'Управляемая копия навыка удалена.',()=>{setRemoveId(null);if(skill?.original?.id===row.id)setSkill(null);});}
 function formatBytes(n:number){return n<1024?`${n} Б`:n<1048576?`${Math.round(n/1024*10)/10} КБ`:`${Math.round(n/1048576*10)/10} МБ`;}
 const q=query.trim().toLowerCase();const foundServers=servers.filter(s=>`${s.id} ${s.name}`.toLowerCase().includes(q)),foundSkills=skills.filter(s=>`${s.id} ${s.name} ${s.description}`.toLowerCase().includes(q));
 const toolbar=<View style={{flexDirection:'row',flexWrap:'wrap',alignItems:'center',gap:8}}><TextInput editable={!loading&&!busy} value={query} onChangeText={setQuery} accessibilityLabel="Поиск расширений" placeholder={tab==='skills'?'Поиск навыков…':'Поиск внешних MCP…'} placeholderTextColor={c.foregroundMuted} style={{...inputStyle,flex:1,minWidth:160}}/>{tab==='skills'?<>{button('Текстовый навык',()=>{setError('');setRemoveId(null);setSkillImport(null);setSkill(newSkill());},{icon:'Plus'})}{button('Импорт папки / ZIP',()=>{setError('');setRemoveId(null);setSkill(null);setSkillImport({path:'',main:''});},{primary:true,icon:'FolderPlus'})}</>:button('Добавить сервер',()=>{setError('');setMcp(newMcp());},{primary:true,icon:'Plus'})}</View>;
 function toolBadges(tools:readonly string[]){return <View style={{flexDirection:'row',flexWrap:'wrap',gap:5}}>{tools.map(tool=><View key={tool} style={{paddingHorizontal:6,paddingVertical:4,borderRadius:5,backgroundColor:c.surface2}}><Text style={{fontFamily:'monospace',fontSize:11,color:c.foreground}}>{tool}</Text></View>)}</View>;}
 return <ScrollView style={{flex:1,backgroundColor:c.surface0}} contentContainerStyle={{width:'100%',maxWidth:820,alignSelf:'center',padding:24,gap:15}}>
   <View style={{gap:5}}><Text style={{fontSize:23,fontWeight:'600',color:c.foreground}}>Skills и MCP</Text><Text style={{...muted,fontSize:13}}>Глобальная конфигурация relyra. Расширения доступны только после явного включения владельцем.</Text></View>
   <View style={{flexDirection:'row',alignItems:'center',gap:6}}>{(['skills','mcp'] as const).map(t=><Pressable accessibilityRole="tab" accessibilityState={{selected:tab===t}} key={t} onPress={()=>{if(!busy){setTab(t);setQuery('');setError('');setNotice('');}}} style={{paddingHorizontal:13,paddingVertical:8,borderRadius:7,borderWidth:1,borderColor:tab===t?c.border:'transparent',backgroundColor:tab===t?c.surface2:'transparent'}}><Text style={{fontWeight:tab===t?'600':'400',fontSize:13,color:tab===t?c.foreground:c.foregroundMuted}}>{t==='skills'?'Skills':'MCP-серверы'}</Text></Pressable>)}<View style={{flex:1}}/>
    <Pressable accessibilityRole="button" accessibilityLabel="Обновить расширения" onPress={()=>void reload()} disabled={loading||!!busy} style={{padding:8,opacity:loading||busy?.45:1}}><Icon name="RefreshCw" size={17} color={c.foregroundMuted}/></Pressable></View>
   {!!error&&<Text accessibilityRole="alert" style={{fontSize:12,color:c.statusWarning}}>{error}</Text>}{!!notice&&<Text style={{fontSize:12,color:c.accent}}>{notice}</Text>}
   {loading&&<ActivityIndicator color={c.accent}/>}
   {tab==='skills'?<>
     {toolbar}
     {importJob&&<View style={{...panel,gap:5}}><View style={{flexDirection:'row',alignItems:'center',gap:8}}>{importActive?<ActivityIndicator size="small" color={c.accent}/>:<Icon name={importJob.state==='complete'?'Check':'CircleAlert'} size={15} color={importJob.state==='complete'?c.accent:c.statusWarning}/>}<Text style={{...heading,flex:1}}>{importJob.state==='queued'?'Импорт в очереди':importJob.state==='running'?'Импортируем пакет…':importJob.state==='complete'?'Пакет импортирован':'Не удалось импортировать пакет'}</Text></View><Text style={muted}>{importReadError?'Не удалось получить состояние. Проверка продолжится; не запускай повторный импорт.':importActive?'relyra проверяет и копирует файлы на хосте. Можно закрыть экран — продолжим импорт.':importJob.state==='complete'?'Пакет сохранён отключённым. Включи его в списке, когда понадобится.':(importJob.error??'Проверь путь и содержимое пакета.').slice(0,400)}</Text></View>}
     <Text style={muted}>Навыки relyra доступны из общего монтирования только для чтения. Отключённые пакеты не монтируются. В контекст не загружаются все файлы сразу: агент читает инструкции и нужные материалы по мере необходимости. Встроенные навыки провайдеров не изменяются.</Text>
     {skillImport&&<View style={panel}>
       <View style={{flexDirection:'row',alignItems:'center',gap:8}}><Icon name="FolderPlus" size={17} color={c.foregroundMuted}/><Text style={heading}>Импорт пакета навыка</Text></View>
       <Text style={muted}>Выбери папку или ZIP в Finder, скопируй полный путь (⌥⌘C) и вставь его сюда. relyra проверит и скопирует выбранный пакет на хосте. Файлы не загружаются в интерфейс или внешний сервис.</Text>
       {field('Полный путь на Mac',skillImport.path,v=>setSkillImport(d=>d&&({...d,path:v})),{placeholder:'/Users/…/skill-folder или /Users/…/skill.zip',maxLength:2048})}
       {field('Основная инструкция (необязательно)',skillImport.main,v=>setSkillImport(d=>d&&({...d,main:v})),{placeholder:'SKILL.md',maxLength:1024})}
       <Text style={muted}>По умолчанию используется SKILL.md в корне пакета. Введи другой относительный Markdown-путь только при необходимости. Все файлы сохраняются как единый пакет. Не импортируй папки с секретами.</Text>
       {!!busy&&busy==='skill-import'&&<View style={{flexDirection:'row',alignItems:'center',gap:7}}><ActivityIndicator size="small" color={c.accent}/><Text style={muted}>Запускаем импорт…</Text></View>}
       <View style={{flexDirection:'row',justifyContent:'flex-end',gap:8}}>{button('Отмена',()=>{setSkillImport(null);setError('');},{quiet:true})}{button('Импортировать',()=>void importSkill(),{primary:true,disabled:!skillImport.path.trim()})}</View>
     </View>}
     {skill&&<View style={panel}><Text style={heading}>{skill.original?'Изменить навык':'Новый навык'}</Text>
      {field('ID',skill.id,v=>setSkill(d=>d&&({...d,id:v})),{disabled:!!skill.original,placeholder:'my-skill',maxLength:48})}
      {field('Название',skill.name,v=>setSkill(d=>d&&({...d,name:v})),{maxLength:80})}
      {field('Описание',skill.description,v=>setSkill(d=>d&&({...d,description:v})),{maxLength:300})}
      {field('Инструкция (Markdown)',skill.body,v=>setSkill(d=>d&&({...d,body:v})),{multiline:true,maxLength:16384,minHeight:170})}
      <Text style={muted}>Новый или изменённый навык сохраняется отключённым. Не добавляй токены и пароли.</Text>
      <View style={{flexDirection:'row',justifyContent:'flex-end',gap:8}}>{button('Отмена',()=>{setSkill(null);setError('');},{quiet:true})}{button('Сохранить',saveSkill,{primary:true})}</View>
     </View>}
     <View style={{borderRadius:9,borderWidth:1,borderColor:c.border,overflow:'hidden'}}>{foundSkills.map((s,i)=><View key={s.id} style={{padding:12,gap:6,borderBottomWidth:i===foundSkills.length-1?0:1,borderColor:c.border}}><View style={{flexDirection:'row',alignItems:'center',gap:8}}><Icon name="BookOpen" size={15} color={c.foregroundMuted}/><Text style={{...heading,flex:1,color:s.enabled?c.foreground:c.foregroundMuted}}>{s.name}</Text>{!!s.builtin&&<Text style={{...muted,fontSize:11}}>Встроенный · обязателен</Text>}{toggle(`Навык ${s.name}`,s.enabled,()=>void mutate('skill:'+s.id,{op:'set-skill-enabled',id:s.id,enabled:!s.enabled},s.enabled?'Навык отключён.':'Навык включён.'),!!s.builtin)}</View><Text style={muted}>{s.description||s.id}</Text>{s.bundle&&<View style={{flexDirection:'row',alignItems:'center',flexWrap:'wrap',gap:6}}><Icon name="Folder" size={13} color={c.foregroundMuted}/><Text selectable style={{...muted,fontSize:11}}>{s.bundle.main} · {s.bundle.files} файлов · {formatBytes(s.bundle.bytes)}</Text><Text style={{...muted,fontSize:11}}>Пакет · только чтение</Text></View>}<View style={{flexDirection:'row',alignItems:'center',gap:8}}><Text style={{...muted,flex:1,fontSize:11}}>{s.id}</Text>{!s.builtin&&!s.bundle&&'body' in s&&typeof s.body==='string'&&button('Изменить',()=>editSkill(s),{quiet:true,icon:'Pencil'})}{!s.builtin&&button('Удалить',()=>{setError('');setRemoveId(s.id);},{quiet:true,icon:'Trash2',danger:true})}</View>{!s.builtin&&removeId===s.id&&<View style={{padding:9,gap:6,borderRadius:6,backgroundColor:c.surface2}}><Text style={heading}>Удалить «{s.name}» из relyra?</Text><Text style={muted}>{s.bundle?'Будет удалена только управляемая копия пакета. Исходная папка или ZIP на Mac останутся на месте.':'Текстовое определение будет удалено из relyra. Файлы проектов и какие-либо исходные файлы на Mac не затрагиваются.'}</Text><View style={{flexDirection:'row',justifyContent:'flex-end',gap:6}}>{button('Отмена',()=>setRemoveId(null),{quiet:true})}{button('Удалить копию',()=>removeSkill(s),{danger:true})}</View></View>}</View>)}{!foundSkills.length&&<Text style={{...muted,padding:14}}>{loaded?'Навыки не найдены.':'Загрузка списка…'}</Text>}</View>
   </>:<>
     <Text style={{...heading,fontSize:15}}>Внутренние MCP</Text>
     <View style={panel}>
       <View style={{flexDirection:'row',alignItems:'center',gap:8}}><Icon name="Shield" size={17} color={c.foregroundMuted}/><Text style={{...heading,flex:1}}>Dispatch</Text><Text style={{...muted,fontSize:11}}>Встроенный · обязательный</Text></View>
       <Text style={muted}>Прямые инструменты, доступные агентам. Это инфраструктура relyra: её нельзя отключить или выдать ей постоянное разрешение. Команды хоста и делегирование подтверждаются отдельно.</Text>
       <View style={{gap:5}}><Text style={{...heading,fontSize:12}}>Ведущий агент · {leaderTools.length}</Text>{toolBadges(leaderTools)}</View>
       <View style={{gap:5}}><Text style={{...heading,fontSize:12}}>Субагент · {workerTools.length}</Text>{toolBadges(workerTools)}</View>
     </View>
     <View style={panel}><Text style={heading}>Активные пробросы портов</Text><Text style={muted}>HTTP с фильтром или явно разрешённый сырой TCP. Только localhost, срок один час.</Text>{forwards.length?forwards.map(f=><View key={f.id} style={{flexDirection:'row',alignItems:'center',gap:8}}><View style={{flex:1}}><Text style={heading}>{f.vm.replace(/^lyra-qemu-/,'')}</Text><Text style={muted}>{f.protocol.toUpperCase()} · {f.direction==='host_to_vm'?'Хост':'VM'} :{f.source_port} → {f.direction==='host_to_vm'?'VM':'Хост'} :{f.listen_port}</Text></View>{button('Закрыть',()=>void mutate('forward:'+f.id,{op:'close-forward',vm:f.vm,id:f.id},'Проброс закрыт.'),{quiet:true})}</View>):<Text style={muted}>Нет активных пробросов</Text>}</View>
     <Text style={{...heading,fontSize:15,marginTop:4}}>Внешние MCP</Text>
     <Text style={muted}>Зарегистрированные серверы доступны через dispatch.list_tools и dispatch.call_tool, а не как прямые инструменты харнесса. Локальные stdio запускаются на хосте, HTTPS передаёт данные удалённой службе. Постоянные разрешения относятся только к конкретному внешнему инструменту во всех проектах.</Text>
     {toolbar}
     {mcp&&<View style={panel}><Text style={heading}>{mcp.original?'Изменить MCP-сервер':'Новый MCP-сервер'}</Text>
      {field('ID',mcp.id,v=>setMcp(d=>d&&({...d,id:v})),{disabled:!!mcp.original,placeholder:'my-mcp',maxLength:64})}
      {field('Название',mcp.name,v=>setMcp(d=>d&&({...d,name:v})),{maxLength:160})}
      <View style={{gap:5}}><Text style={muted}>Транспорт</Text><View style={{flexDirection:'row',gap:6}}>{(['stdio','http'] as const).map(t=><Pressable key={t} accessibilityRole="button" accessibilityState={{selected:mcp.transport===t,disabled:locked}} disabled={locked} onPress={()=>setMcp(d=>d&&({...d,transport:t}))} style={{padding:8,borderRadius:6,backgroundColor:mcp.transport===t?c.surface2:'transparent',borderWidth:1,borderColor:mcp.transport===t?c.border:'transparent'}}><Text style={{color:mcp.transport===t?c.foreground:c.foregroundMuted,fontSize:12}}>{t==='stdio'?'stdio · локальный':'HTTPS · удалённый'}</Text></Pressable>)}</View></View>
      {mcp.transport==='http'?<>{field('Публичный HTTPS URL',mcp.url,v=>setMcp(d=>d&&({...d,url:v})),{placeholder:'https://example.com/mcp',maxLength:2048})}<Text style={muted}>Данные аргументов вызова передаются этому внешнему сервису. Пути хоста недоступны и не преобразуются. Поддерживаются публичные HTTPS URL без учётных данных, параметров и фрагмента.</Text></>:<>
      {field('Абсолютный путь к программе',mcp.command,v=>setMcp(d=>d&&({...d,command:v})),{placeholder:'/opt/homebrew/bin/my-mcp',maxLength:2048})}
      {field('Аргументы (JSON-массив строк)',mcp.args,v=>setMcp(d=>d&&({...d,args:v})),{multiline:true,minHeight:65,maxLength:65536,placeholder:'["--option", "value"]'})}
      {mcp.original?.transport==='stdio'&&<Text style={muted}>Существующие аргументы скрыты. Введи полный список заново даже при смене одного параметра. [] означает удалить все {mcp.original.argc??0} аргументов.</Text>}
      <View style={{flexDirection:'row',alignItems:'center',gap:10}}><View style={{flex:1,gap:3}}><Text style={heading}>Доступ к сети</Text><Text style={muted}>Сервер сможет обращаться к внешним сервисам. Включай только для доверенного сервера.</Text></View>{toggle('Сетевой доступ MCP',mcp.network,()=>setMcp(d=>d&&({...d,network:!d.network})))}</View></>}
      <Text style={muted}>Не добавляй секреты в аргументы. Конфигурация сохраняется отключённой, старые разрешения сбрасываются. После проверки можно отдельно включить сервер.</Text>
      <View style={{flexDirection:'row',justifyContent:'flex-end',gap:8}}>{button('Отмена',()=>{setMcp(null);setError('');},{quiet:true})}{button('Сохранить',saveMcp,{primary:true})}</View>
     </View>}
     <View style={{borderRadius:9,borderWidth:1,borderColor:c.border,overflow:'hidden'}}>{foundServers.map((s,i)=><View key={s.id} style={{padding:12,gap:8,borderBottomWidth:i===foundServers.length-1?0:1,borderColor:c.border}}><View style={{flexDirection:'row',alignItems:'center',gap:8}}><Icon name="Plug" size={15} color={c.foregroundMuted}/><Text style={{...heading,flex:1,color:s.enabled?c.foreground:c.foregroundMuted}}>{s.name}</Text><Text style={muted}>{s.transport}</Text>{toggle(`MCP-сервер ${s.name}`,s.enabled,()=>void mutate('mcp:'+s.id,{op:'set-mcp-enabled',id:s.id,enabled:!s.enabled},s.enabled?'MCP отключён.':'MCP включён.'))}</View>
      <Text selectable style={muted}>{s.command??s.url??s.id}</Text><Text style={{...muted,fontSize:11}}>{s.id} · {s.transport==='http'?'Удалённый сервис':`${s.argc??0} арг. · ${s.network?'Сеть разрешена':'Без сети'}`}</Text>
      {!!s.envKeys?.length&&<Text style={muted}>Переменные окружения: {s.envKeys.join(', ')}. Значения защищены; изменение конфигурации с ними здесь недоступно.</Text>}
      <View style={{flexDirection:'row',alignItems:'center',gap:8}}><Text style={{...muted,flex:1}}>Постоянные разрешения (все проекты): {s.always?.length??0}</Text>{!s.envKeys?.length&&button('Изменить',()=>editServer(s),{quiet:true,icon:'Pencil'})}{!!s.always?.length&&button('Отозвать все',()=>void mutate('grant:'+s.id,{op:'revoke-mcp',id:s.id},'Все постоянные разрешения отозваны.'),{quiet:true})}</View>
      {!!s.always?.length&&<View style={{gap:4}}>{s.always.map(tool=><View key={tool} style={{flexDirection:'row',alignItems:'center',gap:7,padding:6,borderRadius:6,backgroundColor:c.surface2}}><Text style={{...muted,flex:1}}>{tool}</Text>{button('Отозвать',()=>void mutate('grant:'+s.id+':'+tool,{op:'revoke-mcp',id:s.id,tool},'Постоянное разрешение отозвано.'),{quiet:true})}</View>)}</View>}
     </View>)}{!foundServers.length&&<Text style={{...muted,padding:14}}>{loaded?'Внешние MCP-серверы не найдены.':'Загрузка списка…'}</Text>}</View>
   </>}
 </ScrollView>
}
