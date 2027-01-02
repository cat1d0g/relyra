import {useEffect,useId,useRef,useState} from "react";
import {Action,Glyph,MotionList,SmoothPanel,useRuntime,vmTitle} from "./components.jsx";

const categories=[
  ["proxy","Качество прокси"],
  ["external_ip","Внешний IP"],
  ["network","Сеть"],
  ["isolation","Сетевая изоляция"],
  ["environment","Окружение VM"],
];
const categoryIds=new Set(categories.map(([id])=>id));
const statusLabels={
  pass:"Пройдено", warn:"Предупреждение", fail:"Ошибка",
  unknown:"Не проверено", na:"Не применимо",
};
const statusMarks={pass:"✓",warn:"!",fail:"×",unknown:"?",na:"—"};
const sourceLabels={guest:"Внутри VM",runtime:"Runtime",external:"Внешний сервис"};
const checkedStatus=new Set(["pass","warn","fail"]);
const cleanText=(value,limit)=>typeof value==="string"?value.replace(/[\x00-\x1f\x7f]/g," ").trim().slice(0,limit):"";
const scoreValue=value=>Number.isInteger(value)&&value>=0&&value<=100?value:null;
const countValue=value=>Number.isInteger(value)&&value>=0&&value<=1024?value:null;
function counts(rows){
  const checked=rows.filter(row=>checkedStatus.has(row.status)).length;
  return {checked,total:rows.filter(row=>row.status!=="na").length};
}
function confirmedSummary(summary,rows){
  const observed=counts(rows);
  const score=scoreValue(summary?.score);
  const checked=countValue(summary?.checked), total=countValue(summary?.total);
  if(checked===null||total===null||checked>total||
     checked!==observed.checked||total!==observed.total)return {...observed,score:null,confirmed:false};
  const expected=checked===0?null:Math.round(rows.reduce((sum,row)=>sum+(row.status==="pass"?100:row.status==="warn"?50:0),0)/checked);
  return {...observed,score:score===expected?score:null,confirmed:true};
}
export function normalizeEnvironmentReport(raw){
  if(!raw||raw.version!==1||!["offline","proxy"].includes(raw.mode)||!Array.isArray(raw.checks)||raw.checks.length>1024)
    throw Error("Ответ Runtime не распознан.");
  const seen=new Set();
  const checks=raw.checks.map(row=>{
    if(!row||!categoryIds.has(row.category)||!Object.hasOwn(statusLabels,row.status))throw Error("Некорректная запись проверки.");
    const id=cleanText(row.id,150), label=cleanText(row.label,150);
    if(!id||seen.has(id)||!label)throw Error("Некорректная запись проверки.");
    seen.add(id);
    return {id,category:row.category,label,status:row.status,
      value:cleanText(row.value,260),detail:cleanText(row.detail,700),
      source:Object.hasOwn(sourceLabels,row.source)?row.source:null};
  });
  const summaries=Array.isArray(raw.categories)?raw.categories:[];
  const grouped=categories.map(([id,label])=>{
    const rows=checks.filter(row=>row.category===id);
    const summary=summaries.find(row=>row?.id===id);
    return {id,label,rows,...confirmedSummary(summary,rows)};
  });
  const externalStatus=(id,status)=>checks.some(row=>row.id===id&&row.status===status&&row.category==="external_ip"&&row.source==="external");
  const ipv6=raw.mode==="proxy"&&raw.ipv6==="not_observed"&&externalStatus("external_ipv4","pass")&&externalStatus("external_ipv6","na")?"not_observed":
    raw.mode==="proxy"&&raw.ipv6==="observed"&&externalStatus("external_ipv6","pass")?"observed":"not_checked";
  const ipnet=normalizeIpnet(raw.ipnet,raw.mode,externalStatus);
  return {mode:raw.mode,checks,categories:grouped,ipv6,ipnet,
    ...confirmedSummary({...raw.coverage,score:raw.score},checks)};
}
function normalizeIpnet(raw,mode,externalStatus){
  const empty={score:null,family:null,checks:[]};
  if(!raw||mode!=="proxy")return empty;
  try{
    const {checks}=normalizeIpIntelligence({version:1,mode,checks:raw.checks});
    const family=["IPv4","IPv6"].includes(raw.family)?raw.family:null;
    const id=family?.toLowerCase();
    const score=id&&externalStatus("external_"+id,"pass")&&checks.some(row=>row.id==="ipnet_"+id&&row.status==="pass")?scoreValue(raw.score):null;
    return {score,family:score!==null?family:null,checks};
  }catch{return empty;}
}
function reportTone(score,rows,checked,total){
  if(rows.some(row=>row.status==="fail"&&row.category==="isolation"))return "danger";
  if(score===null||checked===0)return "neutral";
  if(score<60)return "danger";
  if(score<90||checked!==total||rows.some(row=>row.status==="warn"||row.status==="fail"))return "warn";
  return "good";
}
function ResultStatus({row,evidenceOnly=false}){
  return <span className={"environment-status status-"+row.status}>
    <span className="environment-status-mark" aria-hidden="true">{statusMarks[row.status]}</span>{evidenceOnly&&row.status==="pass"?"Данные получены":statusLabels[row.status]}
  </span>;
}
function CheckRow({row,netroPrepare,evidenceOnly=false}){
  return <li className="environment-check-row">
    <div><strong>{row.label}</strong>{row.detail&&<small>{row.detail}</small>}
      {row.id==="netro_engine"&&row.status==="unknown"&&netroPrepare&&<div className="environment-netro-prepare">
        {netroPrepare.done?<small role="status">netRo подготовлен. Повторите проверку.</small>:
          <Action run={netroPrepare.run} disabled={netroPrepare.pending}>{netroPrepare.pending?"Подготовка netRo…":"Подготовить netRo"}</Action>}
        {netroPrepare.error&&<small role="alert" className="environment-netro-error">{netroPrepare.error}</small>}
      </div>}
    </div>
    <div className="environment-check-value">
      <ResultStatus row={row} evidenceOnly={evidenceOnly}/>
      {row.value&&<span>{row.value}</span>}
      {row.source&&<small>{sourceLabels[row.source]}</small>}
    </div>
  </li>;
}
function Category({category,netroPrepare,ipv6}){
  const {label,id,score,checked,total,rows,confirmed}=category;
  const tone=reportTone(score,rows,checked,total);
  const skipped=rows.filter(row=>row.status==="na"&&!(ipv6==="not_observed"&&row.id==="external_ipv6")).length;
  const unknown=rows.filter(row=>row.status==="unknown").length;
  return <details className="environment-category" data-category={id}>
    <summary className="environment-category-summary">
      <div className="environment-category-heading">
        <span className="environment-category-label">{label}</span>
        <span className="environment-category-coverage">{
          rows.length===0?"Нет данных":total===0?"Не применимо":confirmed?checked+"/"+total:"Покрытие не подтверждено"
        }{unknown>0&&<span> · {unknown} не проверено</span>}{skipped>0&&total>0&&<span> · {skipped} не применимо</span>}</span>
        <strong className={"environment-category-score tone-"+tone}>{score===null?"—":score}</strong>
      </div>
      {score===null?<span className="environment-meter unrated" aria-hidden="true"/>:
        <span className={"environment-meter tone-"+tone} role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={score}>
          <span style={{width:score+"%"}}/>
        </span>}
    </summary>
    {rows.length?<ul className="environment-category-rows">{rows.map(row=><CheckRow key={row.id} row={row} netroPrepare={netroPrepare}/>)}</ul>:
      <p className="environment-section-note">Runtime не вернул проверки этой категории.</p>}
  </details>;
}
// The short summary deliberately shows only the most useful positive observations.
const summaryPasses=new Map([
  ["proxy_https",["Прокси работает","HTTPS-запрос через прокси подтверждён."]],
  ["runtime_isolation",["Прямой выход ограничен конфигурацией QEMU",""]],
  ["guest_isolation_probe",["Прямое соединение с тестовым адресом хоста не прошло","Локальная активная проверка; не проверяет все внешние пути."]],
  ["external_reputation",["В проверенных DNS-списках совпадений нет",""]],
]);
function EnvironmentFacts({report,vm}){
  const confirmed=id=>report.checks.find(row=>row.id===id&&row.status==="pass")?.value;
  const endpoint=cleanText(vm.preferences?.proxy?.proxy_host,260);
  const ipv4=confirmed("external_ipv4"),ipv6=confirmed("external_ipv6");
  // An upstream endpoint and observed exit address are different concepts.
  // Show the actual observations side by side, not a geographical verdict.
  const entries=[
    ["Адрес прокси",endpoint],
    ["Внешний IPv4",ipv4],
    ["Внешний IPv6",ipv6],
    ["Страна внешнего IP",confirmed("external_country")],
    ["Язык и локаль VM",confirmed("guest-locale")],
    ["Часовой пояс VM",confirmed("guest-timezone")],
    ["Отклонение системного времени",confirmed("guest-clock")],
  ].filter(([,value])=>!!value);
  if(!entries.length)return null;
  const literal=value=>{
    if(!value||!(/^(?:[0-9]+\.){3}[0-9]+$/.test(value)||/^[0-9a-f:]+$/i.test(value)&&value.includes(":")))return null;
    try{return new URL(value.includes(":")?"http://["+value+"]/":"http://"+value+"/").hostname;}catch{return null;}
  };
  const proxyIp=literal(endpoint), observed=[literal(ipv4),literal(ipv6)].filter(Boolean);
  const different=proxyIp&&observed.length>0&&!observed.includes(proxyIp);
  return <section className="environment-facts" aria-label="Фактические данные окружения">
    <h4>Окружение VM</h4>
    <dl>{entries.map(([label,value])=>{
      const differs=different&&label==="Адрес прокси";
      return <div key={label}><dt>{label}</dt><dd className={differs?"tone-warn":undefined}
        title={differs?"Адрес отличается от наблюдаемого внешнего IP; промежуточный шлюз может быть нормальным.":undefined}>{value}</dd></div>;
    })}</dl>
  </section>;
}
function SummaryItem({status,title,detail,critical=false}){
  return <li className={"environment-summary-item status-"+status} role={critical?"alert":undefined}>
    <span className="environment-summary-mark" role="img" aria-label={statusLabels[status]}>{statusMarks[status]}</span>
    <div><strong>{title}</strong>{detail&&<small>{detail}</small>}</div>
  </li>;
}
function Findings({report}){
  const issues=report.checks.filter(row=>row.status==="warn"||row.status==="fail");
  const unknown=report.checks.filter(row=>row.status==="unknown");
  const skipped=report.checks.filter(row=>row.status==="na"&&!(report.ipv6==="not_observed"&&row.id==="external_ipv6"));
  const isolationFailed=issues.some(row=>row.category==="isolation"&&row.status==="fail");
  const confirmed=[...summaryPasses].flatMap(([id,[title,detail]])=>{
    const row=report.checks.find(item=>item.id===id&&item.status==="pass");
    if(!row||(id==="runtime_isolation"&&isolationFailed))return [];
    return [{id,title,detail:id==="runtime_isolation"&&!report.checks.some(item=>item.id==="guest_isolation_probe"&&item.status==="pass")?(report.checks.some(item=>item.id==="guest_isolation_probe")?"Результат активной проверки не подтверждён.":"Активная проверка пока не выполнена."):detail}];
  });
  return <div className="environment-findings">
    <h4>Сводка проверки</h4>
    <ul className="environment-summary-list">
      {confirmed.map(row=><SummaryItem key={row.id} status="pass" title={row.title} detail={row.detail}/>)}
      {issues.map(row=><SummaryItem key={row.id} status={row.status}
        critical={row.category==="isolation"&&row.status==="fail"}
        title={row.category==="isolation"&&row.status==="fail"?"Ошибка сетевой изоляции · "+row.label:row.label}
        detail={[row.value,row.detail].filter(Boolean).join(" · ")}/>)}
      {!confirmed.length&&!issues.length&&<SummaryItem status="unknown" title="Нет подтверждённых ключевых результатов"/>}
      {unknown.length>0&&<SummaryItem status="unknown" title={"Не проверено: "+unknown.length} detail="Эти проверки не входят в оценку."/>}
      {skipped.length>0&&<SummaryItem status="na" title={"Не применимо: "+skipped.length} detail="Эти проверки не требуются в текущем режиме."/>}
      {report.ipv6==="not_observed"&&<SummaryItem status="na" title="IPv6 не обнаружен; внешние проверки IPv6 не учитываются."/>}
    </ul>
  </div>;
}
function ScoreRing({score,label,caption,tone="neutral",external=false,expanded,controls,onToggle}){
  const rating=score===null?"—":String(score);
  const arc="M 15.84 68.16 A 37 37 0 1 1 68.16 68.16";
  return <button type="button" className={"environment-ring-button"+(external?" environment-ipnet-button":"")} onClick={onToggle} aria-expanded={expanded} aria-controls={controls} aria-label={label+": "+(score===null?"нет оценки":rating+" из 100")}>
    <span className={"environment-score-ring tone-"+tone}>
      <svg viewBox="0 0 84 76" aria-hidden="true"><path className="environment-ring-track" d={arc} pathLength="100"/>
        {score!==null&&score>0&&<path className="environment-ring-progress" d={arc} pathLength="100" strokeDasharray={score+" 100"}/>}</svg>
      <strong className={external?"environment-ipnet-score":"environment-score"} >{rating}</strong>
    </span>
    <span className="environment-ring-caption"><strong>{label}<i className="environment-ring-chevron" aria-hidden="true"/></strong><small>{caption}</small></span>
  </button>;
}
function EvidenceCategory({label,accessibleLabel,rows=[],score=null,statusText,children,pending=false}){
  const answered=rows.filter(row=>row.status==="pass"||row.status==="warn").length;
  const status= statusText||(rows.length?answered+" из "+rows.filter(row=>row.status!=="na").length+" · ответов":"Нет данных");
  return <details className="environment-category environment-evidence-category" aria-label={accessibleLabel} aria-busy={pending}>
    <summary className="environment-category-summary">
      <div className="environment-category-heading">
        <span className="environment-category-label">{label}</span>
        <span className={"environment-category-coverage"+(rows.some(row=>row.status==="warn")?" tone-warn":"")}>{status}</span>
        {score!==null&&<strong className="environment-category-score tone-neutral">{score}</strong>}
      </div>
      {score!==null&&<span className="environment-meter tone-neutral" role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={score}><span style={{width:score+"%"}}/></span>}
    </summary>
    {children}
    {rows.length>0&&<ul className="environment-category-rows">{rows.map(row=><CheckRow key={row.id} row={row} evidenceOnly/>)}</ul>}
  </details>;
}
function IpnetDetails({report}){
  const rows=report.ipnet.checks.filter(row=>!(row.id==="ipnet_ipv6"&&row.status==="na"&&report.ipv6==="not_observed"));
  return <EvidenceCategory label="ipnet.coffee" accessibleLabel="Сведения ipnet.coffee" rows={rows} score={report.ipnet.score}>
    {!rows.length&&<p className="environment-section-note">Нет дополнительных сведений.</p>}
  </EvidenceCategory>;
}
const ipIntelligenceStatuses=new Set(["pass","warn","unknown","na"]);
export function normalizeIpIntelligence(raw){
  if(!raw||raw.version!==1||!["proxy","offline"].includes(raw.mode)||!Array.isArray(raw.checks)||raw.checks.length>64)
    throw Error("Ответ о дополнительных сведениях IP не распознан.");
  const ids=new Set();
  const checks=raw.checks.map(row=>{
    const id=cleanText(row?.id,150),label=cleanText(row?.label,150);
    if(!id||ids.has(id)||!label||row.category!=="external_ip"||row.source!=="external"||!ipIntelligenceStatuses.has(row.status)||
       (raw.mode==="offline"&&row.status!=="na"))throw Error("Некорректная запись дополнительных сведений IP.");
    ids.add(id);
    return {id,label,category:"external_ip",source:"external",status:row.status,value:cleanText(row.value,260),detail:cleanText(row.detail,700)};
  });
  return {mode:raw.mode,checks};
}
function IpIntelligencePanel({result,pending,error}){
  const rows=result?.checks||[];
  const statusText=pending?"Проверяется…":error?"Не проверено":rows.some(row=>row.status==="warn")?"Есть замечания":rows.some(row=>row.status==="unknown")?"Часть данных недоступна":undefined;
  return <EvidenceCategory label="IPGuardian" accessibleLabel="Дополнительная проверка IPGuardian" rows={rows} statusText={statusText} pending={pending}>
    <p className="environment-section-note">Результаты не влияют на техническую оценку.</p>
    {error&&<p role="alert" className="environment-critical">Проверка IP не удалась: {error}</p>}
    {result&&!rows.length&&<p className="environment-section-note">Дополнительных сведений нет.</p>}
  </EvidenceCategory>;
}
export function EnvironmentCheck({vm,render}){
  const session=useRuntime();
  const reportId=useId();
  const [open,setOpen]=useState(false),[pending,setPending]=useState(false);
  const [report,setReport]=useState(null),[error,setError]=useState("");
  const [detail,setDetail]=useState(null);
  const toggleDetail=section=>setDetail(current=>current===section?null:section);
  const [preparing,setPreparing]=useState(false),[prepared,setPrepared]=useState(false),[prepareError,setPrepareError]=useState("");
  const [ipResult,setIpResult]=useState(null),[ipPending,setIpPending]=useState(false),[ipError,setIpError]=useState("");
  const active=useRef(true);
  useEffect(()=>{active.current=true;return()=>{active.current=false;};},[]);
  const supportsIpGuardian=session.catalog?.qemu?.capabilities?.vm_ip_intelligence_check===true;
  const start=async()=>{
    if(!await session.ask("Запустить диагностику? Возможны сетевые таймауты. В режиме прокси внешние сервисы получат публичный IP VM."))return;
    if(!active.current)return;
    setOpen(true);setPending(true);setDetail(null);setReport(null);setError("");setPrepared(false);setPrepareError("");setIpResult(null);setIpError("");
    try{
      const data=await session.api("qemu-environment-check",vm.name);
      const result=normalizeEnvironmentReport(data);
      if(active.current){
        setReport(result);
        setPending(false);
        if(supportsIpGuardian&&result.mode==="proxy"&&result.checks.some(row=>row.id==="external_ipv4"&&row.category==="external_ip"&&row.source==="external"&&row.status==="pass")){
          await runIpGuardian();
        }
      }
    }catch(e){if(active.current)setError(cleanText(e?.message,220)||"Запрос не выполнен.");}
    finally{if(active.current)setPending(false);}
  };
  const prepareNetro=async()=>{
    if(!await session.ask("Подготовить netRo? Runtime скачает проверенный архив с официального GitHub на компьютер и сверит его контрольную сумму. В VM ничего устанавливаться не будет."))return;
    setPreparing(true);setPrepareError("");
    try{
      await session.api("netro-cache-prepare","");
      if(active.current)setPrepared(true);
    }catch(e){if(active.current)setPrepareError(cleanText(e?.message,220)||"Не удалось подготовить netRo.");}
    finally{if(active.current)setPreparing(false);}
  };
  const runIpGuardian=async()=>{
    setIpPending(true);setIpResult(null);setIpError("");
    try{
      const result=normalizeIpIntelligence(await session.api("qemu-ip-intelligence-check",vm.name));
      if(active.current)setIpResult(result);
    }catch(e){if(active.current)setIpError(cleanText(e?.message,220)||"Запрос не выполнен.");}
    finally{if(active.current)setIpPending(false);}
  };
  const netroPrepare=session.catalog?.qemu?.capabilities?.vm_netro_prepare===true?{run:prepareNetro,pending:preparing,done:prepared,error:prepareError}:null;
  if(vm.state!=="Running")return render?.(null,null)??null;
  const known=report||error;
  const tone=report?reportTone(report.score,report.checks,report.checked,report.total):"neutral";
  const close=()=>setOpen(false);
  const label=open?"Свернуть проверку сети":known?"Показать отчёт":"Проверить сеть";
  const busy=pending||preparing||ipPending;
  const trigger=<Action className={"project-icon-button vm-header-icon vm-diagnostic-button"+(open?" enabled":"")}
    direct={open||!!known} run={open?close:known?()=>{setDetail(null);setOpen(true);}:start} disabled={busy}
    aria-label={label} title={known||open?label:"Проверить сеть. В режиме прокси ipnet.coffee и IPGuardian получат публичный IP выхода VM (бесплатно для личного некоммерческого использования)."} aria-expanded={open} aria-controls={open?reportId:undefined}><Glyph name="diagnostic"/></Action>;
  const panel=<SmoothPanel open={open} className="vm-environment-motion"><div className="vm-environment-check">
    <section id={reportId} className="environment-report" role="region" aria-label="Диагностика окружения" aria-busy={pending||preparing||ipPending}>
      <header className="environment-report-header">
        <span className={"environment-report-icon tone-"+tone}><Glyph name="diagnostic"/></span>
        <div className="environment-report-title"><h3>Environment Check</h3><small>{vmTitle(vm)} · {report?.mode==="offline"?"Без интернета":report?.mode==="proxy"?"Прокси":"Диагностика окружения"}</small></div>
        <div className="environment-header-actions">
          <Action className="project-icon-button environment-header-action" run={start} disabled={busy} aria-label="Повторить проверку" title="Повторить проверку. В режиме прокси внешние сервисы получат публичный IP VM; ipnet.coffee бесплатен для личного некоммерческого использования."><Glyph name="refresh"/></Action>
          <Action className="project-icon-button environment-header-action" direct run={close} disabled={busy} aria-label="Скрыть отчёт" title="Скрыть отчёт" aria-expanded={true} aria-controls={reportId}><Glyph name="×"/></Action>
        </div>
      </header>
      <MotionList className="environment-report-body" items={[
      ...(pending?[<p key="pending" data-motion-key="pending" className="environment-progress" role="status"><i aria-hidden="true"/>Проверяю сеть и окружение из VM…</p>]:[]),
      ...(ipPending?[<p key="ip-pending" data-motion-key="ip-pending" className="environment-progress" role="status"><i aria-hidden="true"/>Запрашиваю сведения IPGuardian…</p>]:[]),
      ...(error?[<p key="error" data-motion-key="error" role="alert" className="environment-critical">Проверка не удалась: {error}</p>]:[]),
      ...(report?[<div key="result" data-motion-key="result" className="environment-report-result">
        <div className="environment-score-rings">
          <ScoreRing label="Техническая оценка" score={report.score} tone={tone} caption={report.confirmed?"Проверено "+report.checked+" из "+report.total:"Покрытие не подтверждено"} expanded={detail==="technical"} controls={reportId+"-technical"} onToggle={()=>toggleDetail("technical")}/>
          <ScoreRing label="Оценка ipnet.coffee" score={report.ipnet.score} external caption={report.ipnet.family?"Общий балл · "+report.ipnet.family:"Нет подтверждённого балла"} expanded={detail==="ipnet"} controls={reportId+"-ipnet"} onToggle={()=>toggleDetail("ipnet")}/>
        </div>
        <MotionList className="environment-report-switch" items={[
          <div key="summary" data-motion-key="summary" className="environment-summary-layout" hidden={detail!==null}>
            <Findings report={report}/><EnvironmentFacts report={report} vm={vm}/>
          </div>,
          <section key="technical" data-motion-key="technical" id={reportId+"-technical"} className="environment-report-detail-content" aria-label="Подробности технической оценки" hidden={detail!=="technical"}>
            {report.checks.some(row=>row.category==="isolation"&&row.status==="fail")&&<p className="environment-critical" role="alert">Ошибка сетевой изоляции. См. подробности ниже.</p>}
            <div className="environment-categories">{report.categories.map(category=><Category key={category.id} category={category} netroPrepare={netroPrepare} ipv6={report.ipv6}/>)}</div>
          </section>,
          <section key="ipnet" data-motion-key="ipnet" id={reportId+"-ipnet"} className="environment-report-detail-content" aria-label="Подробности внешней оценки" hidden={detail!=="ipnet"}>
            {report.checks.some(row=>row.category==="isolation"&&row.status==="fail")&&<p className="environment-critical" role="alert">Ошибка сетевой изоляции. См. техническую оценку.</p>}
            <div className="environment-categories">
              {report.mode==="proxy"?<IpnetDetails report={report}/>:<p className="environment-section-note">В режиме без интернета внешний запрос не выполнялся.</p>}
              {report.mode==="proxy"&&supportsIpGuardian&&
                <IpIntelligencePanel result={ipResult} pending={ipPending} error={ipError}/>}
            </div>
          </section>
        ]}/>
      </div>]:[])]}/>
    </section>
  </div></SmoothPanel>;
  return render?render(trigger,panel):<>{trigger}{panel}</>;
}
