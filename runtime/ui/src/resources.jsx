import {useEffect,useId,useState} from "react";
import {EnvironmentCheck} from "./environment-check.jsx";
import {
  Glyph,
  MotionList,
  Field,
  Action,
  present,
  action,
  control,
  slot,
  input,
  options,
  number,
  segmentedField,
  useRuntime,
} from "./components.jsx";

// Flags refer to the selected locale, not the physical location or proxy IP.
const flag = (r) => {
  const country = /_([A-Z]{2})(?:[.@]|$)/.exec(r?.locale || "")?.[1];
  return country ? String.fromCodePoint(...[...country].map(c => 0x1f1e6 + c.charCodeAt(0) - 65)) : "🌐";
};
const languageName = (r) => {
  if(!r)return "Не задан";
  if(r.locale==="C")return "Английский";
  const name = new Intl.DisplayNames(["ru"], {type:"language",languageDisplay:"standard"}).of(r.locale.split("_")[0]);
  return name[0].toLocaleUpperCase("ru") + name.slice(1);
};
function IsolationEditor({vm,kind,onCancel}) {
  const session=useRuntime();
  const [settings]=useState(()=>kind==="network"?session.networkSettings(vm,onCancel):session.environmentSettings(vm,onCancel));
  return present(settings);
}
function EnvironmentMetric({icon,regionFlag,label,value,title,network=false}) {
  return <div className={"machine-resource machine-environment-item"+(network?" machine-network-item":"")} title={value+". "+title}>
    <span className="machine-resource-icon" aria-hidden="true">{regionFlag?<span className="machine-region-flag">{regionFlag}</span>:<Glyph name={icon}/>}</span>
    <span className="machine-resource-text"><small>{label}</small><strong>{value}</strong></span>
  </div>;
}
export function IsolationDashboard({vm,diagnosticPanel}) {
  const session=useRuntime(),[opened,setOpened]=useState(null),networkId=useId(),environmentId=useId();
  const pref=vm.preferences||{}, running=vm.state==="Running", editable=vm.state==="Stopped";
  useEffect(()=>{if(!editable)setOpened(null);},[editable]);
  const environment=pref.environment_pending||pref.environment, regions=session.catalog.qemu.regions||{};
  const region=regions[environment?.region], language=regions[environment?.language], zone=regions[environment?.timezone];
  const pending=!!pref.environment_pending;
  const proxy=pref.proxy, active=vm.approved_proxy;
  // This is the configured proxy endpoint, never an inferred external IP.
  const networkLabel=proxy?("IP прокси · "+(proxy.protocol||"").toUpperCase()):"Сеть";
  const networkValue=proxy?.proxy_host||(running&&active?"Прокси":"Без интернета");
  const networkTitle=proxy?("Сохранённый адрес прокси"+(proxy.proxy_port?":"+proxy.proxy_port:"")+". "+(running?(active?.status==="listening"?"Прокси активен; адрес задаёт конфигурация.":"Сохранённый прокси; подключение не подтверждено."):"VM остановлена.")):"Прямой интернет отключён.";
  const envTitle=pending?"Сохранено, ожидает применения в Ubuntu.":environment?"Последние подтверждённые настройки Ubuntu.":"Настройки ещё не подтверждены.";
  const toggle=kind=>{if(editable&&!session.busy)setOpened(current=>current===kind?null:kind);};
  const cancel=()=>{if(!session.busy)setOpened(null);};
  const gear=(kind,label,id,enabled)=><Action className={"project-icon-button resource-gear environment-gear"+(opened===kind?" active":"")} direct run={()=>{if(enabled)toggle(kind);}} title={enabled?label:!editable?"Выключите VM, чтобы изменить настройки":"Настройки недоступны"} aria-label={label} aria-disabled={!enabled} aria-expanded={editable&&opened===kind} aria-controls={id}><Glyph name="adjust"/></Action>;
  const envAvailable=editable&&session.catalog.qemu.capabilities?.vm_environment===true;
  return <section className="machine-resource-dashboard machine-isolation-dashboard">
    <div className="machine-isolation-grid">
      <div className="machine-isolation-group network-dashboard-group">
        <EnvironmentMetric icon="network" label={networkLabel} value={networkValue} title={networkTitle} network/>
        {gear("network","Настройки прокси",networkId,editable)}
      </div>
      <div className="machine-isolation-group environment-dashboard-group">
        <div className="machine-environment-summary">
          <EnvironmentMetric regionFlag={flag(region)} label="Регион" value={region?(region.locale==="C"?"Стандартный":region.country):"Не задан"} title={envTitle}/>
          <EnvironmentMetric icon="language" label="Язык системы" value={languageName(language)} title={envTitle}/>
          <EnvironmentMetric icon="clock" label="Часовой пояс" value={zone?.zone==="Etc/UTC"?"UTC":zone?.city||"Не задан"} title={(zone?.zone?zone.zone+". ":"")+envTitle}/>
        </div>
        {gear("environment","Настройки окружения",environmentId,envAvailable)}
      </div>
    </div>
    {pending&&<small className="environment-pending-status">{pref.environment_error?"Не удалось применить настройки окружения":"Настройки применятся при следующем запуске VM"}</small>}
    {diagnosticPanel}
    {/* Keep independent drafts; neither editor's visual ghost may retain credentials. */}
    <MotionList resize items={[
      <div key="network-settings" data-motion-key="network-settings" id={networkId} className="machine-resource-editor machine-network-editor" hidden={!editable||opened!=="network"}>{editable&&opened==="network"&&<IsolationEditor vm={vm} kind="network" onCancel={cancel}/>}</div>,
      <div key="environment-settings" data-motion-key="environment-settings" id={environmentId} className="machine-resource-editor machine-environment-editor" hidden={!editable||opened!=="environment"}>{editable&&opened==="environment"&&<IsolationEditor vm={vm} kind="environment" onCancel={cancel}/>}</div>,
    ]}/>
  </section>;
}
export function resourcesFeatures(session) {
  const { notice, api, apply, ask } = session;
  function environmentFields(desired) {
    const entries = Object.entries(session.catalog.qemu.regions || {});
    if (!entries.length) return null;
    const unique = (property, label) => {
      const seen = new Set();
      return entries
        .filter(([, x]) => {
          if (seen.has(x[property])) return false;
          seen.add(x[property]);
          return true;
        })
        .map(([id, x]) => [id, label(x)]);
    };
    const selectPreset = (property, label, key) => {
      const selected = entries.find(([id]) => id === key)?.[1]?.[property];
      const opts = unique(property, label);
      const id =
        opts.find(([id]) => entries.find(([k]) => k === id)?.[1]?.[property] === selected)?.[0] || "utc";
      return options(opts, id);
    };
    const region = selectPreset(
      "locale",
      (r) => flag(r) + "  " + (r.locale === "C" ? "Стандартный (C.UTF-8)" : r.country),
      desired.region,
    );
    const language = selectPreset(
      "locale",
      (r) => flag(r) + "  " + (r.locale === "C" ? "Английский (C.UTF-8)" : languageName(r) + " · " + r.country),
      desired.language,
    );
    const timezone = selectPreset("zone", (r) => flag(r) + "  " + (r.zone === "Etc/UTC" ? "UTC" : r.city + " · " + r.zone), desired.timezone);
    return {
      view: (
        <div className="vm-network-grid">
          <Field label="Региональные форматы" model={region} />
          <Field label="Язык системы" model={language} />
          <Field label="Часовой пояс" model={timezone} />
        </div>
      ),
      get: () => ({
        region: region.value,
        language: language.value,
        timezone: timezone.value,
      }),
    };
  }
  function environmentSettings(vm,onCancel) {
    if (session.catalog.qemu.capabilities?.vm_environment !== true) return null;
    const pref = vm.preferences || {},
      desired = pref.environment_pending ||
        pref.environment || {
          region: "utc",
          language: "utc",
          timezone: "utc",
        };
    const fields = environmentFields(desired);
    if (!fields)
      return (
        <div className="vm-isolation-section">
          <h3>Регион, язык и время</h3>
          <p>Список локалей недоступен.</p>
          <div className="resource-editor-actions"><Action direct run={onCancel}>Отмена</Action></div>
        </div>
      );
    const editable = vm.state === "Stopped";
    return (
      <div className="vm-isolation-section">
        <h3>Регион, язык и время</h3>
        {fields.view}
        {pref.environment_error&&<p className="environment-pending-status">Не применено: {pref.environment_error}</p>}
        <div className="resource-editor-actions">
        <Action
          run={() =>
            apply(
              "qemu-environment-save",
              vm.name,
              {
                environment: fields.get(),
              },
              "Сохранить настройки локали и часового пояса для следующего запуска этой VM?",
            )
          }
          disabled={!editable}
          primary={true}
        >
          Сохранить окружение
        </Action>
        <Action direct run={onCancel} disabled={session.busy}>Отмена</Action>
        </div>
      </div>
    );
  }
  function networkCheck(vm, render) {
    if (vm.state !== "Running") return render(null,null);
    if (session.catalog.qemu.capabilities?.vm_environment_check === true) return <EnvironmentCheck vm={vm} render={render}/>;
    if (session.catalog.qemu.capabilities?.vm_network_check !== true) return render(null,null);
    const result = slot("span", {
      className: "vm-network-result",
    });
    const trigger=<Action className="project-icon-button vm-header-icon vm-diagnostic-button" title="Проверить сеть" aria-label="Проверить сеть"
          run={async () => {
            result.set("Проверяю из VM…");
            try {
              const r = await api("qemu-network-check", vm.name);
              if (
                r.status === "online" &&
                typeof r.ip === "string" &&
                /^[0-9a-f:.]+$/i.test(r.ip) &&
                r.ip.length <= 45
              )
                result.set("Внешний IP: ", <code>{r.ip}</code>);
              else if (r.status === "offline") result.set("Без интернета");
              else result.set("Нет ответа от сервиса проверки IP.");
            } catch (e) {
              result.set("Проверка не удалась: " + e.message);
            }
          }}
        >
          <Glyph name="diagnostic"/>
        </Action>;
    return render(trigger,<div className="vm-network-check">{present(result)}</div>);
  }
  function proxyFieldsFor(saved=null,{segmented=false,onModeChange=()=>{}}={}) {
    const modes=[["offline","Без интернета"],["proxy","Прокси"]];
    const change=()=>{ proxyFields.hidden=mode.value!=="proxy";onModeChange(); };
    const mode=segmented?segmentedField("Режим сети",modes,saved?"proxy":"offline",change):options(modes,saved?"proxy":"offline"),
      protocol=options([["http","HTTP"],["socks5","SOCKS5"]],saved?.protocol||"socks5"),
      host=control("input",{type:"text",placeholder:"IP-адрес прокси",value:saved?.proxy_host||"127.0.0.1",onPaste:pasteProxy}),
      port=number(1,65535,saved?.proxy_port||1080),
      username=control("input",{type:"text",className:"proxy-username",autoComplete:"off",spellCheck:false,autoCapitalize:"none",placeholder:saved?.authenticated?"Логин сохранён (введите заново)":"Необязательно",value:""}),
      // Proxy credentials are not a website login. Use a visually masked
      // text control where masking is supported, otherwise native password.
      password=control("input",{type:globalThis.CSS?.supports?.("-webkit-text-security","disc")?"text":"password",className:"proxy-secret",autoComplete:"off",spellCheck:false,autoCapitalize:"none",placeholder:saved?.authenticated?"Пароль сохранён (введите заново)":"Необязательно",value:""});
    const proxyFields=slot("div",{className:"vm-network-grid"},
      <Field label="Тип" model={protocol}/>,<Field label="IP" model={host}/>,<Field label="Порт" model={port}/>,
      <Field label="Логин" model={username}/>,<Field label="Пароль" model={password}/>);
    proxyFields.hidden=mode.value!=="proxy";
    if(!segmented)mode.on("change",change);
    function validatedRoute(address,p,user,secret){
      if(!/^\d{1,3}(?:\.\d{1,3}){3}$/.test(address)||address.split(".").some(x=>Number(x)>255||String(Number(x))!==x)||!Number.isInteger(p)||p<1||p>65535)throw Error("Укажите корректные IPv4-адрес и порт прокси.");
      const [a,b]=address.split(".").map(Number),loopback=a===127;
      if((loopback&&p<1024)||(!loopback&&(a===0||a===10||a===169&&b===254||a===172&&b>=16&&b<=31||a===192&&b===168||a===100&&b>=64&&b<=127||a>=224)))throw Error("Этот адрес или порт прокси не разрешён Runtime.");
      const route={protocol:protocol.value,proxy_host:address,proxy_port:p,policy:"upstream"};
      if(user||secret){
        if(!user||!secret)throw Error("Укажите логин и пароль вместе.");
        if(protocol.value==="http"&&user.includes(":")||[user,secret].some(s=>new TextEncoder().encode(s).length>255||/[\x00-\x1f\x7f]/.test(s)))throw Error("Некорректные реквизиты прокси.");
        route.credentials={username:user,password:secret};
      }
      return route;
    }
    function pasteProxy(event){
      const text=event.clipboardData?.getData("text/plain") || "";
      if(!text.includes(":"))return; // ordinary IPv4 paste remains native
      event.preventDefault(); // never render pasted credentials in the IP field
      const match=/^([^:\r\n]+):([0-9]{1,5}):([^:\r\n]+):([^\r\n]+)$/.exec(text.replace(/\r?\n$/, ""));
      if(!match){notice("Вставьте прокси в формате IP:порт:логин:пароль.",true);return;}
      const [,address,rawPort,user,secret]=match;
      try{validatedRoute(address,Number(rawPort),user,secret);}catch(error){notice(error.message,true);return;}
      host.value=address;port.value=Number(rawPort);username.value=user;password.value=secret;
    }
    function get(){
      if(mode.value!=="proxy")return null;
      return validatedRoute(host.value.trim(),port.valueAsNumber,username.value,password.value);
    }
    function clear(){username.value="";password.value="";}
    return {mode,get,clear,view:<>{segmented?present(mode):<Field label="Режим" model={mode}/>} {present(proxyFields)}</>};
  }
  function networkSettings(vm,onCancel) {
    const saved=vm.preferences?.proxy;
    const fields=proxyFieldsFor(saved);
    const canEdit = vm.state === "Stopped";
    const save = action(
      "Сохранить сеть",
      async () => {
        const route=fields.get();
        if(route&&saved?.authenticated&&!route.credentials&&!(await ask("Сохранить без ранее сохранённых логина и пароля?")))return;
        const accepted = await ask(
          route
            ? "Сохранить этот прокси для всех последующих запусков VM? Прямой интернет останется отключён. Используйте доверенный прокси, ограничивающий доступ к своей локальной сети."+(route.credentials?" HTTP и SOCKS5 не шифруют реквизиты до прокси; на компьютере они хранятся без шифрования.":"")
            : "Отключить прокси для этой VM?",
        );
        if (!accepted) return;
        fields.clear();
        await apply("qemu-network-save", vm.name, {
          route,
        });
        notice(
          vm.state === "Running" && route
            ? "Сеть сохранена. Новый прокси подключится после перезапуска."
            : "Настройки сети сохранены.",
        );
      },
      !canEdit,
      true,
    );
    return <div className="vm-isolation-section">
      <h3>Сеть</h3>
      {fields.view}
      {saved?.authenticated&&<small>Для изменения прокси введите логин и пароль заново.</small>}
      <div className="resource-editor-actions">
        {present(save)}
        <Action direct run={onCancel} disabled={session.busy}>Отмена</Action>
      </div>
    </div>;
  }
  return { environmentFields, environmentSettings, networkCheck, networkSettings, proxyFieldsFor };
}
