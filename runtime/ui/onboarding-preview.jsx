import React, { useEffect, useRef, useState } from 'react';
import { createRoot } from 'react-dom/client';
import { AnimatedCard, BrandBackdrop, Button, CheckCard, Choice, Disclosure, ExternalLink, FileField, Icon, InfoNote, PaseoBrand, Progress, RelyraBrand, SelectField, Slider, StatusRow, Title, Wordmark } from './relyra-design-system.jsx';

const steps=['Приветствие','Системные компоненты','Образ Ubuntu','Ресурсы VM','Языки и регионы','Харнессы','Paseo','Готово'];
const transferKeys={1:'deps',2:'image',4:'languages',5:'harnesses',6:'paseo'};
const languages=[['Русский','ru_RU'],['Deutsch','de_DE'],['Français','fr_FR'],['Español','es_ES'],['中文','zh_CN'],['日本語','ja_JP'],['ไทย','th_TH'],['Tiếng Việt','vi_VN'],['Português (Brasil)','pt_BR']];
const harnesses=[['Codex','OpenAI','codex-preview-icon.png'],['Gemini CLI','Google','gemini-preview-icon.svg']];
const initial=()=>({step:0,direction:null,welcomeCross:false,progress:{},depPhase:'new',depInfo:false,imageSource:'download',local:'',cpu:2,ram:2,disk:8,diskText:'8',languagePacks:['Русский'],language:'Русский',region:'Россия',zone:'Europe/Moscow',harnesses:[],paseo:'prepare',paseoPath:'',complete:false});
const active=(s,key)=>s.progress[key]>0&&s.progress[key]<100;
const finished=(s,key)=>s.progress[key]===100;
const transferLabel=(s,key,p)=>{
  const labels={deps:['Загрузка компонентов','Установка компонентов','Компоненты готовы'],image:s.imageSource==='local'?['Копирование образа','Проверка образа','Образ готов']:['Загрузка образа Ubuntu','Проверка образа','Образ готов'],languages:['Загрузка языковых пакетов','Проверка пакетов','Языковые пакеты готовы'],harnesses:['Загрузка выбранных харнессов','Проверка пакетов','Харнессы подготовлены'],paseo:['Загрузка компонентов Paseo','Подготовка интеграции','Paseo подготовлен']}[key];
  return labels[p===100?2:p>=82?1:0];
};
function Transfer({state,id}) {
  const value=state.progress[id]||0;
  return <Progress value={value} label={transferLabel(state,id,value)} id={id}/>;
}
function Welcome({onStart}){return <><Wordmark decorative/><Title description="Псевдоизолированная среда для ИИ-агентов с контролируемым доступом к вашим проектам и инструментам.">Добро пожаловать</Title><Button className="welcome-start" data-action="next" onClick={onStart}>Начать<Icon name="arrow"/></Button></>}
function Dependencies({s,update}){
  const checking=s.depPhase==='checking'||s.depPhase==='new', installing=s.depPhase==='installing', ready=s.depPhase==='ready', working=checking||installing;
  const rows=[['cpu','QEMU','Движок виртуализации',ready],['disk','qemu-img','Управление виртуальными дисками',ready],['terminal','SSH','Подключение к виртуальной машине',!checking],['terminal','curl','Скачивание образов и пакетов',!checking]];
  const label=checking?'Проверяем компоненты…':installing?'Устанавливаем компоненты…':ready?'Всё готово':'Нужно установить QEMU';
  const copy=checking?'Проверяем необходимые программы на компьютере.':installing?'Подготавливаем всё для запуска виртуальных машин.':ready?'Все необходимые программы доступны.':'Для виртуальных машин требуется QEMU и входящий в его состав qemu-img.';
  return <><Title description="Проверим, есть ли всё необходимое для запуска виртуальных машин.">Подготовим компьютер</Title>
    <div className="dep-body"><div className="dep-status" aria-live="polite"><div className={'dep-symbol '+(working?'working':ready?'ready':'missing')}>{working?<span className="spinner"/>:<Icon name={ready?'check':'cpu'}/>}</div><h2>{label}</h2><p>{copy}</p><Transfer state={s} id="deps"/></div>
    <Disclosure open={s.depInfo} onToggle={()=>update({depInfo:!s.depInfo})} label="Что мы проверяем?" id="dep-components"><div className="rows">{rows.map(([glyph,title,description,ok])=><StatusRow key={title} icon={glyph} title={title} description={description} ok={ok} status={checking?'Проверяется…':installing&&!ok?'Устанавливается…':ok?'Готово':'Не найден'}/>)}</div></Disclosure></div></>;
}
function ImageStep({s,update,change}){
  const busy=active(s,'image');
  return <><Title description={<>Ubuntu Minimal 24.04 LTS будет сохранён в хранилище <RelyraBrand/> и использован для создания новых виртуальных машин.</>}>Базовый образ</Title>
    <div className="choicegroup" aria-label="Источник образа"><Choice value="download" selected={s.imageSource==='download'} onSelect={()=>change('image',{imageSource:'download'})} title="Скачать автоматически" description="Официальный образ Ubuntu" disabled={busy}/><Choice value="local" selected={s.imageSource==='local'} onSelect={()=>change('image',{imageSource:'local'})} title="Использовать существующий файл" description="Скопировать образ в хранилище приложения" disabled={busy}/></div>
    {s.imageSource==='local'&&<FileField label="Путь к файлу" id="image-path" value={s.local} onChange={local=>change('image',{local})} placeholder="Выберите образ или введите путь" accept=".img,.qcow2,.raw,.vmdk,.iso" disabled={busy}><p className="helper" style={{marginTop:5}}>После успешной подготовки образ будет скопирован в хранилище приложения. Исходный файл можно будет удалить.</p></FileField>}
    <Transfer state={s} id="image"/></>;
}
function Resources({s,update}){
  return <><Title description="Сейчас мы не создаём виртуальную машину. Эти параметры будут предложены при создании новой VM. Их можно будет изменить.">Ресурсы по умолчанию</Title>
    <div className="settings resources-settings"><Slider id="cpu" label="Процессор" min={1} max={8} value={s.cpu} suffix=" CPU" onChange={cpu=>update({cpu})}/><Slider id="ram" label="Оперативная память" min={1} max={8} value={s.ram} suffix=" ГБ" onChange={ram=>update({ram})}/><div className="disk-setting"><Slider id="disk" label="Максимальный размер диска" min={3} max={1024} value={s.disk} onChange={disk=>update({disk,diskText:String(disk)})} suffix=" ГБ" endControl={<label className="disk-value"><input type="number" id="disk-number" aria-label="Размер диска в ГБ" min={3} max={1024} step={1} value={s.diskText} onChange={event=>{const disk=event.target.valueAsNumber;update({diskText:event.target.value,...(Number.isInteger(disk)&&disk>=3&&disk<=1024?{disk}:{})});}}/><span>ГБ</span></label>}/></div></div>
    <InfoNote title="Уменьшить размер диска после создания VM нельзя">В дальнейшем диск можно только увеличить. При этом он растёт по мере использования: выделение 500 ГБ не займёт сразу 500 ГБ на компьютере.</InfoNote></>;
}
function Languages({s,update,change}){
  const busy=active(s,'languages');
  function selectPack(name,selected){const languagePacks=selected?[...s.languagePacks,name]:s.languagePacks.filter(x=>x!==name);change('languages',{languagePacks,language:languagePacks.includes(s.language)||s.language==='English'?s.language:'English'});}
  return <><Title description="Выберите языковые пакеты для новых VM. Мы их подготовим.">Языки и регионы по умолчанию</Title>
    <section className="locale-section" aria-labelledby="language-packs-title"><div className="locale-section-header"><h2 id="language-packs-title">Языковые пакеты</h2><span>Загрузка заранее</span></div><div className="language-grid"><CheckCard title="English" description="Уже включён в образ" checked disabled/>{languages.map(([name,code])=><CheckCard key={name} title={name} description={code} checked={s.languagePacks.includes(name)} disabled={busy} onChange={selected=>selectPack(name,selected)} value={name}/>)}</div></section>
    <section className="locale-section" aria-labelledby="locale-defaults-title"><div className="locale-section-header"><h2 id="locale-defaults-title">Параметры по умолчанию</h2><span>Для новых VM</span></div><div className="fields locale-fields"><SelectField label="Язык по умолчанию" value={s.language} options={['English',...s.languagePacks]} disabled={busy} onChange={language=>update({language})}/><SelectField label="Региональные форматы" value={s.region} options={['Россия','United States','United Kingdom','UTC','Deutschland','France','España','中国','日本','Таиланд','Вьетнам','Бразилия']} disabled={busy} onChange={region=>update({region})}/><SelectField label="Часовой пояс" value={s.zone} options={['Europe/Moscow','Etc/UTC','Europe/Berlin','America/New_York','America/Los_Angeles','Asia/Tokyo','Asia/Shanghai','Asia/Bangkok','Asia/Ho_Chi_Minh','America/Sao_Paulo','America/Belem','America/Fortaleza','America/Recife','America/Araguaina','America/Maceio','America/Bahia','America/Santarem','America/Cuiaba','America/Campo_Grande','America/Manaus','America/Porto_Velho','America/Boa_Vista','America/Rio_Branco','America/Eirunepe','America/Noronha']} disabled={busy} onChange={zone=>update({zone})}/></div></section><p className="helper">Другие языковые пакеты можно будет добавить позже. Регион и часовой пояс не требуют отдельной загрузки.</p><Transfer state={s} id="languages"/></>;
}
function Harnesses({s,change}){
  const busy=active(s,'harnesses');
  return <><Title description="Выберите CLI-агенты, которые будут заранее подготовлены для новых виртуальных машин.">Харнессы</Title>
    <div className="language-grid harness-grid">{harnesses.map(([name,provider,asset])=><CheckCard key={name} title={name} description={provider} asset={asset} value={name} checked={s.harnesses.includes(name)} disabled={busy} onChange={selected=>change('harnesses',{harnesses:selected?[...s.harnesses,name]:s.harnesses.filter(x=>x!==name)})}/>)}</div>
    <InfoNote className="harness-note">Выбранные харнессы будут установлены только внутри новых виртуальных машин, а не на вашем компьютере. Войти в аккаунты и выбрать модели можно будет позже.</InfoNote><Transfer state={s} id="harnesses"/></>;
}
function Paseo({s,change}){
  const busy=active(s,'paseo');
  const choices=[['prepare',<>Установить новый <PaseoBrand/></>,'Скачать и настроить приложение'],['existing',<>Использовать установленный <PaseoBrand/></>,'Указать путь к приложению или CLI'],['skip',<>Без <PaseoBrand/></>,'Настроить интеграцию позже']];
  return <><Title description={<>Выберите, как подключить <PaseoBrand/> на своём компьютере. <ExternalLink href="https://paseo.sh/">paseo.sh</ExternalLink></>}>Подключите <PaseoBrand/></Title><div className="choicegroup" aria-label="Настройка Paseo">{choices.map(([value,title,description])=><Choice key={value} value={value} title={title} description={description} selected={s.paseo===value} disabled={busy} onSelect={()=>change('paseo',{paseo:value})}/>)}</div>
    {s.paseo==='existing'&&<FileField id="paseo-path" value={s.paseoPath} label={<>Путь к <PaseoBrand/></>} onChange={paseoPath=>change('paseo',{paseoPath})} placeholder="Например, /Applications/Paseo.app" buttonText="Выбрать…" disabled={busy}/>}
    {s.paseo!=='skip'&&<p className="helper">Установим или подключим настольное приложение <PaseoBrand/>, настроим интеграцию с <RelyraBrand/> и загрузим необходимые компоненты для Linux. После создания VM вы сможете запускать в ней агентов из настольного приложения.</p>}<Transfer state={s} id="paseo"/></>;
}
function Ready(){return <div className="ready-content"><div className="ready-orb" aria-hidden="true"><Icon name="check"/></div><Title description="Настройка завершена. Теперь вы можете создать первую виртуальную машину и подключить свои проекты.">Всё готово</Title></div>}
function App(){
  const [s,set]=useState(initial);
  const [leaving,setLeaving]=useState(false);
  const transitionTimer=useRef(null);
  useEffect(()=>()=>{if(transitionTimer.current!==null)clearTimeout(transitionTimer.current)},[]);
  const update=patch=>set(old=>({...old,...patch}));
  const change=(key,patch)=>set(old=>({...old,...patch,progress:{...old.progress,[key]:0}}));
  function move(step){
    if(transitionTimer.current!==null||step===s.step)return;
    const commit=()=>set(old=>({...old,step,direction:step>old.step?'forward':'backward',welcomeCross:old.step===0||step===0,depPhase:step===1&&old.depPhase==='new'?'checking':old.depPhase}));
    if((s.step===0||step===0)&&!matchMedia('(prefers-reduced-motion: reduce)').matches){
      setLeaving(true);
      transitionTimer.current=setTimeout(()=>{transitionTimer.current=null;commit();setLeaving(false);},165);
    }else commit();
  }
  const key=transferKeys[s.step];
  const running=Boolean(key&&active(s,key));
  useEffect(()=>{
    if(s.step!==1||s.depPhase!=='checking')return;
    const timer=setTimeout(()=>set(old=>({...old,depPhase:'missing'})),1250);
    return ()=>clearTimeout(timer);
  },[s.step,s.depPhase]);
  useEffect(()=>{
    if(!running)return;
    const timer=setInterval(()=>set(old=>{
      if(!active(old,key))return old;
      const n=Math.min(100,old.progress[key]+6);
      return {...old,progress:{...old.progress,[key]:n},depPhase:key==='deps'&&n===100?'ready':old.depPhase};
    }),125);
    return ()=>clearInterval(timer);
  },[key,running]);
  const start=key=>set(old=>({...old,progress:{...old.progress,[key]:old.progress[key]||1},depPhase:key==='deps'?'installing':old.depPhase}));
  const diskValid=Number.isInteger(Number(s.diskText))&&Number(s.diskText)>=3&&Number(s.diskText)<=1024;
  let next='Продолжить', disabled=running;
  switch(s.step){
    case 0:next='Начать';break;
    case 1:next=s.depPhase==='checking'?'Проверка…':s.depPhase==='installing'?'Установка…':s.depPhase==='ready'?'Продолжить':'Установить компоненты';disabled=s.depPhase==='checking'||s.depPhase==='installing';break;
    case 2:next=running?'Подготовка…':finished(s,'image')?'Продолжить':s.imageSource==='local'?'Подготовить образ':'Скачать образ';disabled=running||(s.imageSource==='local'&&!s.local.trim());break;
    case 3:disabled=!diskValid;break;
    case 4:next=running?'Загрузка…':s.languagePacks.length&&!finished(s,'languages')?'Подготовить языки':'Продолжить';break;
    case 5:next=running?'Загрузка…':s.harnesses.length?(finished(s,'harnesses')?'Продолжить':'Подготовить харнессы'):'Пропустить';break;
    case 6:next=running?'Подготовка…':s.paseo==='skip'?'Пропустить':finished(s,'paseo')?'Продолжить':'Подготовить Paseo';disabled=running||(s.paseo==='existing'&&!s.paseoPath.trim());break;
    case 7:next='Начать работу';break;
  }
  function advance(){
    if(disabled)return;
    if(s.step===1&&s.depPhase==='missing'){start('deps');return}
    if(s.step===2&&!finished(s,'image')){start('image');return}
    if(s.step===4&&s.languagePacks.length&&!finished(s,'languages')){start('languages');return}
    if(s.step===5&&s.harnesses.length&&!finished(s,'harnesses')){start('harnesses');return}
    if(s.step===6&&s.paseo!=='skip'&&!finished(s,'paseo')){start('paseo');return}
    if(s.step===7){update({complete:true});return}
    move(s.step+1)
  }
  const pages=[Welcome,Dependencies,ImageStep,Resources,Languages,Harnesses,Paseo,Ready],Page=pages[s.step];
  const layoutKey=[s.step,s.depPhase,s.imageSource,s.paseo,s.languagePacks.length,Boolean(s.progress[key]),finished(s,key)].join(':');
  if(s.complete)return <div className="complete-screen"><div><div className="check-big"><Icon name="check"/></div><h1 className="title">Настройка завершена</h1><p className="lede">В реальном приложении здесь откроется рабочее пространство. Сейчас это только макет, ваши настройки не изменены.</p><Button variant="secondary" onClick={()=>set(initial())}>Пройти ещё раз</Button></div></div>;
  return <AnimatedCard layoutKey={layoutKey} className={'sheet'+(s.step===0?' welcome':'')} aria-labelledby="step-title">
    <nav className="rail" aria-label="Этапы настройки" aria-hidden={s.step===0} inert={s.step===0}><div><Wordmark variant="rail"/><div className="steps">{steps.map((label,i)=><button type="button" className={'step '+(i===s.step?'current':i<s.step?'done':'')} key={label} disabled={i>s.step} aria-current={i===s.step?'step':undefined} onClick={()=>{if(i<s.step)move(i)}}><span className="circle" aria-hidden="true"><span className="step-number">{i+1}</span><span className="step-check"><Icon name="check"/></span></span><span className="step-label">{label}</span></button>)}</div></div><div className="note">Вы всегда сможете вернуться к настройкам.</div></nav>
    <div className={'content'+(leaving?' welcome-leaving':'')}><div key={s.step} className={'pane'+(s.direction?' enter-'+s.direction:'')+(s.welcomeCross?' welcome-cross':'')}><Page s={s} update={update} change={change} onStart={advance}/></div>{s.step!==0&&<div className="controls"><Button variant="textbtn" data-action="back" onClick={()=>move(Math.max(0,s.step-1))} style={s.step===0?{visibility:'hidden'}:undefined} tabIndex={s.step===0?-1:undefined}><Icon name="back"/>Назад</Button><Button data-action="next" disabled={disabled} onClick={advance}>{next}<Icon name="arrow"/></Button></div>}</div>
  </AnimatedCard>;
}
createRoot(document.getElementById('stage')).render(<><BrandBackdrop/><App/></>);
