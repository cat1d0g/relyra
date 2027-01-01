import React,{useEffect,useRef,useState} from 'react';
import {Pressable,ScrollView,Text,View,ActivityIndicator} from 'react-native';
import {TextInput} from '@getpaseo/plugin/client/ui';
import type {PluginScreenProps} from '@getpaseo/plugin/client';
import type {HandoffInput,HandoffResult} from '../shared/handoff';
type Queue=Extract<HandoffResult,{kind:'queue'}>;
type Review=Extract<HandoffResult,{kind:'review'}>;
type Handoff=Extract<HandoffResult,{kind:'handoff'}>;
type Call=(q:HandoffInput)=>Promise<HandoffResult>;
const messages={denied:'Область или операция не разрешена.',stale:'Задача или выбранная среда изменилась. Обнови список.', 'unsupported-reasoning':'У текущей модели родителя нет запрошенного режима рассуждений. Передай задачу вручную.',unavailable:'Локальная очередь или SDK недоступны. Проверь подключение.', 'manual-stop':'Останови текущий ответ вручную в Paseo. Отзыв записи не останавливает агента.',unresolved:'Исход передачи не подтверждён. Проверь нативный чат; повторного запуска не будет.'};
export function DispatchQueue({theme,layout,call}:PluginScreenProps&{call:Call}){
 const c=theme.colors,[project,setProject]=useState(''),[scope,setScope]=useState(''),[queue,setQueue]=useState<Queue|null>(null);
 const [review,setReview]=useState<Review|null>(null),[handoff,setHandoff]=useState<Handoff|null>(null),[summary,setSummary]=useState('');
 const [busy,setBusy]=useState(false),[notice,setNotice]=useState(''),[err,setErr]=useState('');
 const [draft,setDraft]=useState<{previous:string|null,title:string,prompt:string,reasoning:'low'|'medium'|'high'|'max'}|null>(null);
 const lock=useRef(false),alive=useRef(true);
 useEffect(()=>{alive.current=true;return()=>{alive.current=false};},[]);
 const valid=/^[a-f0-9]{16}$/.test(project)&&/^[a-f0-9]{32}$/.test(scope);
 const base={project,scope};
 const reset=()=>{setDraft(null);setQueue(null);setReview(null);setHandoff(null);setSummary('');setErr('');setNotice('');};
 const action=async(q:HandoffInput)=>{
  if(lock.current)return;lock.current=true;setBusy(true);setErr('');setNotice('');
  try{
   const r=await call(q);if(!alive.current)return;
   if(r.kind==='queued'){reset();setNotice('Задача '+r.task.id+' в очереди. Обнови список для отдельного подтверждения передачи.');return;}
   if(r.kind==='error'){setErr(messages[r.error]);return;}
   if(r.kind==='queue'){setQueue(r);setReview(null);if(!r.tasks.some(t=>t.id===handoff?.task&&t.state==='handoff-claimed')){setHandoff(null);setSummary('');}}
   if(r.kind==='review'){setSummary('');setReview(r);setHandoff(null);}
   if(r.kind==='handoff'){if(handoff?.task!==r.task)setSummary('');setQueue(null);setReview(null);setHandoff(r);setNotice(r.phase==='submitted'?'Запрос передан Paseo. Это не подтверждение завершения.':r.phase==='not-submitted'?'Paseo вернул новый чат, но его состояние или фактический режим рассуждений не подтверждены. Задача в чат не отправлялась.':'Исход передачи не подтверждён. Не повторяй запуск.');}
   if(r.kind==='done'){reset();setNotice(r.state==='archived'?'Запись очереди в архиве. Чат не изменён.':r.state==='cancelled'?'Запись очереди отозвана.':'Результат записан после подтверждения владельцем.');}
  }catch{if(alive.current)setErr('Ответ не получен. Не повторяй действие вслепую; обнови список.');}
  finally{lock.current=false;if(alive.current)setBusy(false);}
 };
 const muted={color:c.foregroundMuted,fontSize:13};const title={color:c.foreground,fontSize:16,fontWeight:'600' as const};
 const button=(label:string,fn:()=>void,disabled=false)=><Pressable accessibilityRole="button" disabled={busy||disabled} onPress={fn}
 style={{padding:10,borderWidth:1,borderColor:c.border,borderRadius:6,backgroundColor:c.surface1,opacity:(busy||disabled)?0.4:1}}><Text style={{color:c.foreground}}>{label}</Text></Pressable>;
 return <ScrollView style={{flex:1,backgroundColor:c.surface0}} contentContainerStyle={{padding:layout.compact?12:20,gap:12}}>
  <Text style={{...title,fontSize:20}}>Локальная очередь Dispatch</Text>
  <Text style={muted}>Вставь ключ проекта и scope, выданный владельцем Runtime для конкретного родительского чата. Внешние хосты, смена аккаунта и автоматические запуски не используются.</Text>
  <TextInput value={project} editable={!busy} placeholder="Project key" onChangeText={v=>{setProject(v);reset();}}/>
  <TextInput value={scope} editable={!busy} placeholder="Owner-approved scope" onChangeText={v=>{setScope(v);reset();}}/>
  {button('Обновить очередь',()=>void action({op:'list',...base}),!valid)}
  {busy&&<ActivityIndicator color={c.foreground}/>}
  {!!err&&<Text style={muted}>{err}</Text>}{!!notice&&<Text style={muted}>{notice}</Text>}
  {queue&&<View style={{gap:8}}>
   <Text style={title}>Родитель: {queue.parent_scope.parent}</Text>
   <Text style={muted}>Активных передач: {queue.parent_scope.active_count}/{queue.parent_scope.active_limit}</Text>
   {button('Новая дочерняя задача',()=>{setReview(null);setDraft({previous:null,title:'',prompt:'',reasoning:'medium'});},!!draft)}
   {draft&&<View style={{gap:6}}>
    <Text style={muted}>{draft.previous?'Следующая задача после '+draft.previous:'Новая задача'} · Создание записи не запускает агента.</Text>
    <TextInput value={draft.title} placeholder="Название" editable={!busy} onChangeText={title=>setDraft({...draft,title})}/>
    <TextInput value={draft.prompt} placeholder="Задание" editable={!busy} onChangeText={prompt=>setDraft({...draft,prompt})}/>
    <View style={{flexDirection:'row',flexWrap:'wrap'}}>{(['low','medium','high','max'] as const).map(level=><View key={level}>{button((draft.reasoning===level?'✓ ':'')+level,()=>setDraft({...draft,reasoning:level}))}</View>)}</View>
    {button('Добавить без запуска',()=>void action({op:'enqueue',...base,...draft,revision:queue.revision}),!draft.title.trim()||!draft.prompt.trim()||queue.parent_scope.active_count>=queue.parent_scope.active_limit)}
    {button('Закрыть черновик',()=>setDraft(null))}
   </View>}
   {queue.tasks.map(t=><View key={t.id} style={{padding:10,gap:6,borderColor:c.border,borderWidth:1,borderRadius:6}}>
    <Text style={title}>{t.title}</Text><Text selectable style={muted}>{t.prompt}</Text>
    <Text style={muted}>{t.state} · Запрошено {t.reasoning}</Text>
    {!draft&&t.state==='pending-handoff'&&<View style={{gap:6}}>
     {button('Проверить выбранный родительский чат',()=>void action({op:'prepare',...base,task:t.id}))}
     {button('Отозвать ожидающую задачу',()=>void action({op:'cancel-pending',...base,task:t.id}))}
    </View>}
    {!draft&&t.state==='handoff-claimed'&&button('Проверить состояние агента',()=>void action({op:'observe',...base,task:t.id}))}
    {t.previous&&<Text selectable style={muted}>После задачи {t.previous}</Text>}
    {t.state==='completion-reported'&&button('Следующая задача',()=>{setReview(null);setDraft({previous:t.id,title:'',prompt:'',reasoning:t.reasoning});},!!draft)}
    {(t.state==='completion-reported'||t.state==='cancelled')&&button('В архив очереди',()=>void action({op:'archive',...base,task:t.id,revision:queue.revision}),!!draft)}
    {t.reported_summary&&<Text selectable style={muted}>{t.reported_summary}</Text>}
   </View>)}
  </View>}
  {review&&<View style={{gap:8,borderColor:c.border,borderWidth:1,borderRadius:8,padding:12}}>
   <Text style={title}>Подтвердить точное место передачи</Text>
   <Text selectable style={muted}>Проект: {review.project} · Scope: {review.scope} · Задача: {review.task.id}</Text>
   <Text selectable style={muted}>Локальный daemon: {review.route.serverId} · Родитель: {review.route.parentId}</Text>
   <Text selectable style={muted}>Workspace: {review.route.workspaceId} · {review.route.directory}</Text>
   <Text style={title}>{review.route.provider}/{review.route.model} · {review.route.reasoning}</Text>
   <Text selectable style={muted}>{review.task.prompt}</Text>
   <Text style={muted}>Будет создан новый обычный дочерний чат в этом workspace с настройками разрешений по умолчанию. После проверки принадлежности prompt будет отправлен один раз. Подтверждение действует 2 минуты.</Text>
   {button('Подтвердить создание и отправку',()=>void action({op:'confirm',...base,task:review.task.id,confirmation:review.confirmation}))}
   {button('Закрыть без запуска',()=>setReview(null))}
  </View>}
  {handoff&&<View style={{gap:8,borderColor:c.border,borderWidth:1,borderRadius:8,padding:12}}>
   <Text style={title}>Состояние передачи</Text>
   <Text selectable style={muted}>Запрошено {handoff.requested} · Фактически {handoff.effective??'не подтверждено'}</Text>
   <Text selectable style={muted}>Agent: {handoff.childId} · {handoff.phase} · {handoff.status??'не подтверждено'}</Text>
   {button('Проверить текущее состояние',()=>void action({op:'observe',...base,task:handoff.task}))}
   <Text style={muted}>Для остановки используй штатную кнопку Stop в нативном чате Paseo. У публичного SDK нет interrupt; отзыв очереди сам по себе не останавливает агент.</Text>
   {button('Отозвать запись после остановки',()=>void action({op:'withdraw',...base,task:handoff.task}),!handoff.canWithdraw)}
   <TextInput value={summary} placeholder="Результат, который ты проверил в нативном чате" onChangeText={setSummary} editable={!busy}/>
   {button('Подтвердить и записать результат',()=>void action({op:'report',...base,task:handoff.task,summary}),!handoff.canReport||!summary.trim())}
  </View>}
 </ScrollView>;
}
