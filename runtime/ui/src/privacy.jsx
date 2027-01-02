import { useState, useRef, useEffect } from "react";
import { createPortal } from "react-dom";
import { refreshExternal, regionalTags, regions } from "./privacy-addresses.js";
import {
  Field,
  Action,
  DataTable,
  present,
  labelled,
  action,
  control,
  feedbackText,
  slot,
  input,
  options,
  area,
  projectIcon,
  useRuntime,
  Card,
  Glyph,
} from "./components.jsx";
export function privacyFeatures(session) {
  const { api, apply } = session;
  function lyraFilterSettings(vm,showHeading=true) {
    if (session.catalog.qemu.capabilities?.lyra_filter !== true) return null;
    const isNew = vm.preferences?.filter_configured === false || !vm.preferences?.filter;
    const saved = isNew
      ? {
          mode: "synthetic",
          scope: "listed",
          ip: true,
          mac: true,
          host: true,
          paths: true,
          literals: [],
          rules: [],
          templates: {},
        }
      : vm.preferences.filter;
    const mode = options(
      [
        ["hide", "Скрывать"],
        ["aliases", "Заменять метками"],
        ["synthetic", "Заменять тестовыми данными"],
      ],
      saved.mode,
    );
    const scope = options(
      [
        ["all", "Все данные выбранных категорий"],
        ["listed", "Только следующие значения"],
      ],
      saved.scope || "all",
    );
    const checks = [
      {
        key: "ip",
        label: "IP-адреса",
        types: [["IP", "IP"]],
      },
      {
        key: "mac",
        label: "MAC-адреса",
        types: [["MAC", "MAC"]],
      },
      {
        key: "host",
        label: "Имя пользователя и компьютера",
        types: [
          ["USER", "Имя пользователя"],
          ["HOST", "Имя компьютера"],
        ],
      },
      {
        key: "paths",
        label: "Домашний каталог",
        types: [["PATH", "Путь"]],
      },
    ].map(({ key, label, types }) => ({
      key,
      label,
      control: control("input", {
        type: "checkbox",
        checked: saved[key] === true,
      }),
      labels: types.map(([kind, title]) => {
        const control = input(kind, saved.templates?.[kind] || "");
        return {
          kind,
          title,
          control,
          field: labelled(title + " · ваша метка", control),
        };
      }),
    }));
    const table = slot("div", {
      className: "vm-filter-rules",
    });
    const rows = [],
      detectedSources = new Set();
    function fillTestExamples() {
      if (mode.value !== "synthetic") return 0;
      const home = [...detectedSources].find((x) => x.startsWith("/"));
      const username = home?.split("/").filter(Boolean).at(-1);
      const oldGeneratedName = /^example-value-\d+$/;
      const oldGeneratedPath = /^\/example\/home\/user-\d+$/;
      const candidates = rows.filter((r) => {
        const source = r.source.value.trim(),
          target = r.synthetic.value.trim();
        return (
          detectedSources.has(source) &&
          (!target ||
            (source.startsWith("/") && oldGeneratedPath.test(target)) ||
            (!source.startsWith("/") && oldGeneratedName.test(target)))
        );
      });
      const used = new Set(
        rows
          .filter((r) => !candidates.includes(r))
          .map((r) => r.synthetic.value.trim())
          .filter(Boolean),
      );
      let filled = 0;
      const counters = {
        mac: 0,
        ip4: 0,
        ip6: 0,
        host: 0,
        other: 0,
      };
      for (const row of candidates) {
        const source = row.source.value.trim();
        let example, kind;
        if (source === home) example = "/example/home/example-user";
        else if (source === username) example = "example-user";
        else if (
          /^(?:[0-9a-f]{2}:){5}[0-9a-f]{2}$/i.test(source) ||
          /^(?:[0-9a-f]{2}-){5}[0-9a-f]{2}$/i.test(source)
        )
          kind = "mac";
        else if (/^\d{1,3}(?:\.\d{1,3}){3}$/.test(source) && source.split(".").every((x) => Number(x) <= 255))
          kind = "ip4";
        else if (source.includes(":") && /^[0-9a-f:.]+(?:%[0-9a-z_.-]+)?$/i.test(source)) kind = "ip6";
        else if (!source.startsWith("/") && !source.includes(":")) kind = "host";
        else kind = "other";
        if (kind) {
          do {
            const n = ++counters[kind];
            if (kind === "mac") example = "02:00:00:00:00:" + n.toString(16).padStart(2, "0");
            else if (kind === "ip4") example = "192.0.2." + n;
            else if (kind === "ip6") example = "2001:db8::" + n.toString(16);
            else if (kind === "host") example = "example-host" + (n === 1 ? "" : "-" + n) + ".invalid";
            else example = "example-value-" + n;
          } while (used.has(example));
        }
        if (row.synthetic.value !== example) {
          row.synthetic.value = example;
          filled++;
        }
        used.add(example);
      }
      return filled;
    }
    const previewInput = area({
      placeholder: "Оставьте пустым для примера с вашими настройками",
      value: "",
      maxLength: 4096,
    });
    const before = slot(
        "pre",
        {
          className: "vm-filter-preview-text",
        },
        "",
      ),
      after = slot(
        "pre",
        {
          className: "vm-filter-preview-text",
        },
        "",
      );
    const previewStatus = feedbackText("Нажмите «Предпросмотр», чтобы увидеть результат.");
    const modeHint = feedbackText(""),
      scopeHint = feedbackText("");
    const discoverStatus = feedbackText("");
    let discovering = false;
    const discoverButton = action("Обнаружить мои данные", async () => {
      if (discovering) return;
      discovering = true;
      discoverButton.disabled = true;
      discoverStatus.set("Собираю локальные значения…");
      try {
        const result = await api("qemu-filter-discover", vm.name);
        if (revision !== session.renderRevision) return;
        if (
          !Array.isArray(result.values) ||
          result.values.length > 32 ||
          result.values.some(
            (v) =>
              typeof v !== "string" ||
              v.length < 3 ||
              v.length > 256 ||
              v.trim() !== v ||
              /[\u0000-\u001f\u007f]/.test(v),
          )
        )
          throw Error("Некорректный ответ.");
        let added = 0,
          skipped = 0;
        for (const value of new Set(result.values)) {
          detectedSources.add(value);
          if (rows.some((r) => r.source.value.trim() === value)) continue;
          const empty = rows.find(
            (r) => !r.source.value.trim() && !r.alias.value.trim() && !r.synthetic.value.trim(),
          );
          if (empty) {
            empty.source.value = value;
            added++;
            continue;
          }
          if (rows.length >= 32) {
            skipped++;
            continue;
          }
          addRow(value);
          added++;
        }
        const examples = fillTestExamples();
        renderRows();
        changed();
        discoverStatus.set(
          "Добавлено: " +
            added +
            (examples ? ". Тестовых замен: " + examples : "") +
            (skipped ? ". Не поместилось: " + skipped : "") +
            ". Проверьте список и сохраните фильтр.",
        );
      } catch (e) {
        if (revision === session.renderRevision) discoverStatus.set(e.message);
      } finally {
        discovering = false;
        discoverButton.disabled = false;
      }
    });
    const discovery = slot(
      "div",
      {
        className: "vm-filter-discovery",
      },
      discoverButton,
      <p>
        Только локальные данные компьютера, без запросов в интернет.
      </p>,
      discoverStatus,
    );
    let previewActive = false,
      previewSeq = 0,
      timer = 0;
    const revision = session.renderRevision;
    const config = () => ({
      mode: mode.value,
      scope: scope.value,
      ...Object.fromEntries(checks.map(({ key, control }) => [key, control.checked])),
      literals: [],
      templates: Object.fromEntries(
        checks
          .flatMap((c) => c.labels)
          .filter((x) => x.control.value.trim())
          .map((x) => [x.kind, x.control.value.trim()]),
      ),
      rules: rows
        .filter((r) => r.source.value.trim())
        .map((r) => ({
          source: r.source.value.trim(),
          alias: r.alias.value.trim(),
          synthetic: r.synthetic.value.trim(),
        })),
    });
    async function preview() {
      if (revision !== session.renderRevision) return;
      previewActive = true;
      clearTimeout(timer);
      const seq = ++previewSeq;
      previewStatus.set("Обрабатываю…");
      try {
        const r = await api("qemu-filter-preview", vm.name, {
          filter: config(),
          text: previewInput.value,
        });
        if (seq !== previewSeq || revision !== session.renderRevision) return;
        if (typeof r.before !== "string" || typeof r.after !== "string")
          throw Error("Некорректный ответ фильтра.");
        before.set(r.before);
        after.set(r.after);
        previewStatus.set("Такой текст будет доступен агенту.");
      } catch (e) {
        if (seq === previewSeq && revision === session.renderRevision) {
          before.set();
          after.set();
          previewStatus.set(e.message);
        }
      }
    }
    function changed() {
      if (previewActive) {
        previewSeq++;
        clearTimeout(timer);
        timer = setTimeout(preview, 220);
      }
    }
    const renderRows = () => {
      if (!rows.length) {
        table.set(<p className="vm-filter-empty">Правил пока нет.</p>);
        return;
      }
      const targetTitle =
        mode.value === "aliases" ? "Метка" : mode.value === "synthetic" ? "Тестовое значение" : null;
      const header = (
        <thead>
          <tr>
            <th scope="col">Исходное значение</th>
            {targetTitle && <th scope="col">{targetTitle}</th>}
            <th scope="col" className="vm-filter-delete-col">
              <span className="sr">Удаление</span>
            </th>
          </tr>
        </thead>
      );
      const body = (
        <tbody>
          {rows.map((r, i) => {
            const target =
              mode.value === "aliases" ? r.alias : mode.value === "synthetic" ? r.synthetic : null;
            return (
              <tr key={r.source.id}>
                <td>{present(r.source)}</td>
                {target && <td>{present(target)}</td>}
                <td className="vm-filter-delete-col">
                  {projectIcon(
                    "trash",
                    "Удалить правило " + (i + 1),
                    () => {
                      rows.splice(i, 1);
                      renderRows();
                      changed();
                    },
                    false,
                    "danger",
                  )}
                </td>
              </tr>
            );
          })}
        </tbody>
      );
      table.set(
        <DataTable className="vm-filter-table">
          {header}
          {body}
        </DataTable>,
      );
    };
    const categories = slot(
      "div",
      {
        className: "vm-filter-grid",
      },
      ...checks.map(({ label, control, labels }) => (
        <div className="vm-filter-category">
          <label className="vm-filter-option">
            {present(control)}
            {present(label)}
          </label>
          {present(labels.map((x) => x.field))}
        </div>
      )),
    );
    function syncMode() {
      const labels = mode.value === "aliases" && scope.value === "all";
      categories.hidden = scope.value === "listed";
      discovery.hidden = scope.value !== "listed";
      for (const row of checks) {
        for (const x of row.labels) {
          x.field.hidden = !labels;
          x.control.disabled = !labels || !row.control.checked;
        }
      }
      modeHint.set(
        mode.value === "synthetic"
          ? "Подстановка тестовых значений, не настоящих системных данных."
          : mode.value === "aliases"
            ? "Одинаковые значения заменяются одинаковыми метками, например [IP_1]."
            : "Выбранные данные заменяются на ***.",
      );
      scopeHint.set(
        scope.value === "listed"
          ? "Только точные значения из списка правил."
          : "Автоматически по выбранным категориям и отдельным правилам.",
      );
      fillTestExamples();
      renderRows();
      changed();
    }
    function addRow(source = "", alias = "", synthetic = "") {
      if (rows.length >= 32) return;
      const r = {
        source: input("Исходное значение", source),
        alias: input("Метка", alias),
        synthetic: input("Тестовое значение (или автоматически)", synthetic),
      };
      r.source["aria-label"] = "Исходное значение";
      r.alias["aria-label"] = "Метка замены";
      r.synthetic["aria-label"] = "Тестовое значение";
      for (const node of Object.values(r)) node.on("input", changed);
      rows.push(r);
      renderRows();
      changed();
    }
    for (const r of saved.rules || []) addRow(r.source, r.alias, r.synthetic || "");
    for (const source of saved.literals || [])
      if (!rows.some((r) => r.source.value === source)) addRow(source, "", "");
    mode.on("change", syncMode);
    scope.on("change", syncMode);
    for (const row of checks) {
      row.control.on("change", syncMode);
      for (const x of row.labels) x.control.on("input", changed);
    }
    previewInput.on("input", changed);
    const examples = (
      <div className="vm-filter-preview">
        <div>
          <small>До фильтра</small>
          {present(before)}
        </div>
        <div>
          <small>После фильтра</small>
          {present(after)}
        </div>
      </div>
    );
    syncMode();
    return (
      <div className="vm-isolation-section vm-privacy">
        {showHeading&&<h3>Приватность</h3>}
        <div className="vm-privacy-caption">Фильтрация чувствительных данных в ответах Host Shell. Не меняет системные адреса, имена и права доступа.</div>
        <div className="vm-privacy-options">
          <div className="vm-privacy-setting">
            <Field label="Обработка данных" model={mode} />
            {present(modeHint)}
          </div>
          <div className="vm-privacy-setting">
            <Field label="Что обрабатывать" model={scope} />
            {present(scopeHint)}
          </div>
        </div>
        {isNew&&<small>До сохранения действует стандартное скрытие приватных данных.</small>}
        {present(categories)}
        <section className="vm-privacy-section">
          <div className="project-row">
            <h3>Свои правила</h3>
            <span className="project-spacer" />
            {projectIcon("+", "Добавить правило", () => addRow())}
          </div>
          {present(discovery)}
          {present(table)}
        </section>
        <section className="vm-privacy-section">
          <div className="project-row">
            <h3>Проверка текста</h3>
            <span className="project-spacer" />
            <Action run={preview}>Предпросмотр</Action>
          </div>
          <Field label="Текст для проверки (необязательно)" model={previewInput} />
          {examples}
          {present(previewStatus)}
        </section>
        <div className="vm-privacy-footer">
          <small>Пути подключённых папок отображаются в гостевом представлении. Предпросмотр остановленной VM использует сохранённый план.</small>
          <Action
            run={() =>
              apply("qemu-filter-save", vm.name, {
                filter: config(),
              })
            }
            primary={true}
          >
            Сохранить фильтр
          </Action>
        </div>
      </div>
    );
  }
  return { lyraFilterSettings };
}


const MAX_PRIVACY_ROWS=36;
const emptyRule={source:"",action:"hide",replacement:""};
const tagNames={IP:"IP",MAC:"MAC",USER:"Пользователь",HOST:"Компьютер",PATH:"Путь",DATA:"Другое"};
const tagOrder=["USER","HOST","PATH","DATA","IPv4-EU","IPv4-RU","IPv4-external","IPv6-EU","IPv6-RU","IPv6-external","IPv4","IPv6","MAC"];
function inferredTag(value){
  const s=value.trim();
  if(/^(?:[0-9a-f]{2}:){5}[0-9a-f]{2}$/i.test(s)||/^(?:[0-9a-f]{2}-){5}[0-9a-f]{2}$/i.test(s))return "MAC";
  if(/^\d{1,3}(?:\.\d{1,3}){3}$/.test(s)&&s.split(".").every(n=>Number(n)<=255))return "IP";
  if(s.includes(":")&&/^[0-9a-f:.]+(?:%[0-9a-z_.-]+)?$/i.test(s))return "IP";
  if(s.startsWith("/")||/^[a-z]:\\/i.test(s))return "PATH";
  return "DATA";
}
const rowTag=r=>Object.hasOwn(tagNames,r.tag)?r.tag:inferredTag(r.source);
// Keep IP in saved policies and label numbering, split only the display.
const displayTag=r=>rowTag(r)==="IP"?(r.source.includes(":")?"IPv6":"IPv4"):rowTag(r);
const sortTag=r=>{
  const tag=displayTag(r);
  if(!r.external||rowTag(r)!=="IP")return tag;
  return tag+"-"+(r.regions?.includes("EU")?"EU":r.regions?.includes("RU")?"RU":"external");
};
const sortPrivacyRows=items=>[...items].sort((a,b)=>tagOrder.indexOf(sortTag(a))-tagOrder.indexOf(sortTag(b)));
// Old policies encode automatic values as an empty replacement. Keep that
// wire format, but never let clearing a manual input switch modes.
const draftRule=r=>r.action==="replace"&&!r.replacement?{...r,action:"auto"}:r;

const automaticCategories=[
  ["ipv4","IPv4","IPV4"],["ipv6","IPv6","IPV6"],["local_ip","Локальный IP","LOCALIP4"],["mac","MAC","MAC"],
  ["user","Пользователь","USER"],["host","Компьютер","HOST"],["path","Домашний путь","PATH"]
];
const automaticActions=(value,local)=>{
  const actions=Object.fromEntries(automaticCategories.filter(([key])=>local||key!=="local_ip").map(([key])=>[key,["label","off"].includes(value?.[key])?value[key]:"hide"]));
  if(local&&value?.local_ip===undefined)actions.local_ip=actions.ipv4===actions.ipv6?actions.ipv4:"inherit";
  return actions;
};
const defaultPrivacyActions={ipv4:"off",ipv6:"off",local_ip:"label",mac:"label",user:"label",host:"label",path:"off"};
const localAutoLabel="Автоподстановка (не рекомендуется)";


function PreviewText({result}) {
  const before=result?.before.split("\n")||[], after=result?.after.split("\n")||[];
  const aligned=before.length===after.length;
  const unchanged=aligned?after.filter((line,i)=>line.trim()&&line===before[i]).length:0;
  // Warn about ambiguous glued text in the preview; never infer or rewrite
  // an identifier embedded inside another token.
  const possibleJoinedIp=!!result&&[...result.after.matchAll(/(?<![\d.])(?:\d{1,3}\.){3}\d{1,3}(?![\d.])/g)].some(m=>{
    if(!m[0].split(".").every(n=>Number(n)<=255))return false;
    const left=result.after[m.index-1]||"",right=result.after[m.index+m[0].length]||"";
    return /[\p{L}_]/u.test(left)||/[\p{L}_]/u.test(right);
  });
  return <>
    <div className="vm-filter-preview privacy-compare"><div><small>До</small><pre>{result?.before||"—"}</pre></div><div><small>После {unchanged>0&&<span className="privacy-unchanged-count">· Без изменений: {unchanged}</span>}</small><pre>{result?.after?after.map((line,i)=><span key={i} className={aligned&&line.trim()&&line===before[i]?"privacy-unchanged-line":undefined}>{line}{i<after.length-1?"\n":""}</span>):"—"}</pre></div></div>
    {possibleJoinedIp&&<small className="privacy-preview-warning" role="status">Возможно, IP слит с другими символами. Фильтр может пропустить такое значение. Разделяйте адрес и текст перед проверкой.</small>}
    {Array.isArray(result?.mount_checks)&&<div className="privacy-mount-checks">
      <h3>Подключённые папки <small>{result.mount_checks.length}</small></h3>
      {result.mount_checks.length===0?<small>Нет подтверждённых путей в выбранной VM.</small>:result.mount_checks.map((m,i)=><div className="privacy-mount-check" key={i}>
        <code>{m.before}</code><span aria-hidden="true">→</span><code>{m.after}</code>
        <small className={"privacy-mount-status "+m.status}>{m.status==="mapped"?"Путь VM":m.status==="unchanged"?"Без изменений":"Обработан правилом"}</small>
      </div>)}
      <small>Проверяется преобразование путей, а не содержимое или доступность файлов.</small>
    </div>}
  </>;
}

export function GlobalPrivacy({headerTarget}) {
  const session=useRuntime();
  const qemu=session.catalog.qemu;
  const previous=[...new Set(qemu.vms.flatMap(v=>{
    const f=v.preferences?.filter;
    return [...(f?.literals||[]), ...(f?.rules||[]).map(r=>r.source)];
  }))];
  const initial=sortPrivacyRows(qemu.global_filter?.rules?.map(draftRule)||previous.slice(0,MAX_PRIVACY_ROWS).map(source=>({...emptyRule,source})));
  const supportsTags=qemu.capabilities?.global_privacy_tags===true;
  const supportsVmValues=qemu.capabilities?.global_privacy_vm_values===true;
  const supportsContext=qemu.capabilities?.global_privacy_vm_preview===true;
  const [selectedVm,setSelectedVm]=useState("");
  const selected=qemu.vms.find(vm=>vm.name===selectedVm)||qemu.vms[0];
  const previewVm=supportsContext ? selected?.name||"" : "";
  const [vmResults,setVmResults]=useState(()=>new Map());
  const [macRevision,setMacRevision]=useState(0);
  const vmResult=vmResults?.get(previewVm);
  const rowResults=vmResult?.values;
  const macStatus=vmResult?.macStatus;
  const canProbeMac=qemu.capabilities?.privacy_mac_probe&&macStatus==="missing";
  const resultsError=vmResults===null||vmResult===null;
  const supportsAuto=qemu.capabilities?.global_privacy_auto_hide===true;
  const initialAuto=qemu.global_filter ? qemu.global_filter.auto_hide_other!==false : !supportsAuto;
  const [autoHide,setAutoHide]=useState(initialAuto);
  const supportsAutoActions=qemu.capabilities?.global_privacy_auto_actions===true;
  const supportsAutoOff=qemu.capabilities?.global_privacy_auto_off===true;
  const supportsLocalIp=qemu.capabilities?.global_privacy_local_ip===true;
  const supportsKeep=qemu.capabilities?.global_privacy_keep===true;
  const supportsLocalDiscovery=qemu.capabilities?.global_privacy_local_discovery===true;
  const [discoveredLocal,setDiscoveredLocal]=useState(()=>new Set());
  const localRow=row=>discoveredLocal.has(row.source.trim())||vmResult?.localSources?.has(row.source.trim())||/^\[LOCALIP[46]?-/i.test(rowResults?.get(row.source.trim())||"");
  function openDiscovery(kind){return kind==="local"?discover():checkPublicIp();}
  const initialActions=automaticActions(qemu.global_filter?.auto_actions,supportsLocalIp);
  const [autoActions,setAutoActions]=useState(initialActions);
  function changeAutoAction(key,action){
    editEpoch.current++;setResult(null);setAutoActions(old=>({...old,[key]:action}));
  }
  const nextId=useRef(initial.length);
  const [rows,setRows]=useState(()=>initial.map((r,id)=>({...r,id})));
  const [found,setFound]=useState(false);
  const [notice,setNotice]=useState("");
  const [sample,setSample]=useState("");
  const [result,setResult]=useState(null);
  const editEpoch=useRef(0);
  const discovering=useRef(false);
  const values=items=>JSON.stringify(items.map(r=>({source:r.source,action:r.action,replacement:r.replacement||"",tag:rowTag(r),external:!!r.external,regions:r.regions||[]})));
  function rowChanges(row){
    const original=initial[row.id];
    if(!original)return {added:true};
    return {
      source:row.source!==original.source||rowTag(row)!==rowTag(original)||!!row.external!==!!original.external||JSON.stringify(row.regions||[])!==JSON.stringify(original.regions||[]),
      action:row.action!==original.action,
      result:(row.replacement||"")!==(original.replacement||"")
    };
  }
  const changedClass=(name,changed)=>name+(changed?" privacy-field-changed":"");
  const dirty=values(rows)!==values(initial)||autoHide!==initialAuto||JSON.stringify(autoActions)!==JSON.stringify(initialActions);
  const canSave=dirty||(!qemu.global_filter&&(initial.length>0||supportsAuto));
  function cancel(){
    editEpoch.current++;
    nextId.current=initial.length;
    setRows(initial.map((r,id)=>({...r,id})));
    setAutoHide(initialAuto);
    setAutoActions(initialActions);
    setFound(false);setDiscoveredLocal(new Set());setNotice("");setSample("");setResult(null);
  }
  const revise=fn=>{editEpoch.current++;setResult(null);setRows(fn);};
  const add=()=>{if(rows.length<MAX_PRIVACY_ROWS)revise(old=>old.length<MAX_PRIVACY_ROWS?[...old,{...emptyRule,id:nextId.current++}]:old);};
  const edit=(id,change)=>revise(old=>old.map(r=>r.id===id?{...r,...change}:r));
  const drop=id=>revise(old=>old.filter(r=>r.id!==id));
  async function probeMac(){
    if(!previewVm||macStatus!=="missing")return;
    if(!await session.ask("Определить MAC для «"+(selected.preferences?.display_name||previewVm)+"»? QEMU на несколько секунд создаст изолированный адаптер без дисков, доступа к сети и запуска ОС. Адрес сохранится до обычного запуска VM."))return;
    await session.api("global-filter-probe-mac",previewVm,{confirm:true});
    editEpoch.current++;setResult(null);setMacRevision(n=>n+1);
  }
  async function checkPublicIp(){
    if(!await session.ask("Проверить IPv4 и IPv6 через Hetzner (EU) и MyIPv4.ru (RU)? Оба сервиса увидят адрес выхода компьютера. В черновике обновятся только адреса тех направлений, которые ответили. После сохранения старые адреса выйдут из этих правил."))return;
    const epoch=editEpoch.current;
    const reply=await session.api("global-filter-public-ip","",{confirm:true,regions});
    const observations=[];
    for(const kind of ["IPv4","IPv6"]){
      for(const region of regions){
        const source=reply[region]?.[kind.toLowerCase()];
        if(source!==null){
          if(typeof source!=="string"||inferredTag(source)!=="IP"||source.includes(":")!==(kind==="IPv6"))throw Error("Некорректный адрес Runtime.");
          observations.push({source,region});
        }
      }
    }
    if(!observations.length){setNotice("Не удалось проверить внешний IP.");return;}
    const matches=[...new Set(observations.map(o=>o.source))].filter(v=>rows.some(r=>!r.external&&r.source.trim()===v));
    const link=matches.length>0&&await session.ask("В списке уже есть "+matches.join(", ")+". Привязать эти строки к проверке и обновлять при смене IP? Действие этих строк сохранится.");
    if(editEpoch.current!==epoch){setNotice("Черновик изменился во время проверки. Повторите запрос.");return;}
    const refreshed=refreshExternal(rows,observations,link,supportsVmValues?"auto":"label");
    const next=refreshed.rows;
    while(next.length>MAX_PRIVACY_ROWS){
      const empty=next.findIndex(r=>!r.source.trim()&&!r.replacement.trim());
      if(empty<0){setNotice("Недостаточно места. Список не изменён. Освободите строк: "+(next.length-MAX_PRIVACY_ROWS));return;}
      next.splice(empty,1);
    }
    for(const row of next)if(row.id===undefined)row.id=nextId.current++;
    revise(sortPrivacyRows(next));
    setNotice(refreshed.conflict?"У совпавших адресов были разные действия. В черновике выбрано «Скрыть».":"");
  }
  async function discover(preset=false){
    if(discovering.current)return;
    discovering.current=true;
    try{
      const epoch=editEpoch.current;
      const data=await session.api("global-filter-discover");
      if(editEpoch.current!==epoch){setNotice("Черновик изменился во время проверки. Повторите запрос.");return;}
      if(!Array.isArray(data.values)||data.values.length>MAX_PRIVACY_ROWS||data.values.some(v=>typeof v!=="string"||v.length<3||v.length>256||v.trim()!==v||/[\u0000-\u001f\u007f]/.test(v)))throw Error("Некорректный ответ Runtime.");
      const tags=new Map(),local=new Set();
      if(supportsTags){
        if(!Array.isArray(data.items)||data.items.length!==data.values.length||data.items.some(it=>!it||!data.values.includes(it.source)||!Object.hasOwn(tagNames,it.tag)||(supportsLocalDiscovery&&(typeof it.local_ip!=="boolean"||it.local_ip&&it.tag!=="IP"))))throw Error("Некорректные типы данных Runtime.");
        for(const it of data.items){
          tags.set(it.source,it.tag);
          if(it.local_ip===true)local.add(it.source);
        }
        if(tags.size!==new Set(data.values).size)throw Error("Некорректные типы данных Runtime.");
      }
      for(const row of rows)if(localRow(row))local.add(row.source.trim());
      if(supportsKeep&&rows.length){
        // Classify draft strings without resolving any guest identifiers.
        const sources=[...new Set(rows.map(r=>r.source.trim()).filter(v=>v.length>=3&&v.length<=256&&!/[\u0000-\u001f\u007f]/.test(v)))];
        if(sources.length){
          const classified=await session.api("global-filter-results","",{filter:{rules:sources.map(source=>({source,action:"keep"})),auto_hide_other:false}});
          if(classified.local_ip_sources!==undefined){
            if(!Array.isArray(classified.local_ip_sources)||classified.local_ip_sources.some(s=>!sources.includes(s)))throw Error("Некорректная классификация локальных IP.");
            for(const source of classified.local_ip_sources)local.add(source);
          }
        }
        if(editEpoch.current!==epoch){setNotice("Черновик изменился во время проверки. Повторите поиск.");return;}
      }
      const known=new Set(rows.map(r=>r.source.trim()));
      const newLocal=[...local].filter(v=>!known.has(v));
      const existingLocal=[...local].filter(v=>known.has(v));
      let localAction="keep";
      if(supportsKeep&&(preset||newLocal.length||existingLocal.length)){
        const details=[existingLocal.length?"В таблице: "+existingLocal.length:"",newLocal.length?"Новые: "+newLocal.length:""].filter(Boolean).join(" · ");
        const question=preset?"Быстрая настройка\nВыберите действие для локальных IP. При автоподстановке адреса вне таблицы получат метки.":"Что делать с локальными IP?\n"+details+". Изменятся только правила локальных IP в таблице.";
        localAction=await session.askChoice(question,[
          {value:"keep",label:"Оставить как есть"},
          {value:"label",label:"Метка"},
          {value:"hide",label:"Скрыть"},
          {value:"auto",label:localAutoLabel,disabled:!supportsVmValues}
        ]);
        if(!localAction)return;
        if(editEpoch.current!==epoch){setNotice("Черновик изменился во время проверки. Повторите поиск.");return;}
      }
      applyDiscovered(data,tags,local,preset,localAction);
    }finally{discovering.current=false;}
  }
  function applyDiscovered(data,tags,local,preset,localAction){
    setFound(true);
    setDiscoveredLocal(local);
    if(preset){
      setAutoHide(true);
      const outside=localAction==="auto"?"label":localAction==="keep"?"off":localAction;
      setAutoActions(automaticActions({...defaultPrivacyActions,local_ip:outside},supportsLocalIp));
    }
    const known=new Set(rows.map(r=>r.source.trim()));
    const additions=[...new Set(data.values)].filter(v=>!known.has(v));
    const room=Math.max(0,MAX_PRIVACY_ROWS-rows.filter(r=>r.source.trim()||r.replacement.trim()).length);
    // Only update actions for classified local addresses after confirmation.
    revise(()=>{
      const next=rows.map(r=>{
        const source=r.source.trim();
        const tagged=tags.has(source)?{...r,tag:tags.get(source)}:r;
        return local.has(source)&&supportsKeep?{...tagged,action:localAction,replacement:""}:tagged;
      });
      for(const value of new Set(data.values)){
        if(next.some(r=>r.source.trim()===value))continue;
        const i=next.findIndex(r=>!r.source.trim()&&!r.replacement.trim());
        const tag=tags.get(value)||inferredTag(value);
        const action=supportsKeep?(local.has(value)?localAction:"label"):preset?"label":supportsVmValues?"auto":"label";
        const rule={...emptyRule,source:value,tag,action};
        if(i>=0)next[i]={...rule,id:next[i].id};
        else if(next.length<MAX_PRIVACY_ROWS)next.push({...rule,id:nextId.current++});
      }
      return sortPrivacyRows(next);
    });
    setNotice(additions.length>room?"Список заполнен. Не добавлено: "+(additions.length-room):"");
  }
  function config(forTable=false){
    const active=rows.filter(r=>r.source.trim()||r.replacement.trim());
    const missing=r=>r.action==="replace"&&!r.replacement.trim();
    if(!forTable&&active.some(missing))throw Error("Введите ручную замену или выберите «Автоподстановка».");
    const rules=sortPrivacyRows(active.filter(r=>!missing(r))).map(r=>({
      source:r.source.trim(),action:r.action==="auto"?"replace":r.action,replacement:r.action==="replace"?r.replacement.trim():"",...(supportsTags?{tag:rowTag(r)}:{}),...(r.external?{external:true,...(r.regions?.length?{regions:r.regions}:{})}:{})
    }));
    if(rules.some(r=>r.source.length<3))throw Error("Введите не менее трёх символов в исходном значении.");
    if(!supportsVmValues&&active.some(r=>r.action==="auto"))throw Error("Обновите Runtime для автоподстановки.");
    if(new Set(rules.map(r=>r.source)).size!==rules.length)throw Error("Удалите повторяющиеся исходные значения.");
    const actions=Object.fromEntries(Object.entries(autoActions).filter(([,value])=>value!=="inherit"));
    return supportsAuto?{rules,auto_hide_other:autoHide,...(supportsAutoActions?{auto_actions:actions}:{})}:{rules};
  }
  function chooseVm(name){
    editEpoch.current++;setResult(null);setSelectedVm(name);
  }
  useEffect(()=>{
    if(!supportsContext)return;
    let active=true;
    setVmResults(new Map());
    let filter;
    try{filter=config(true);}catch{setVmResults(null);return;}
    if(!filter.rules.length)return;
    // Keep the shared draft free of resolved VM data. Load the visible VM
    // first, then the others without flooding the single RuntimeOwner.
    const names=[previewVm,...qemu.vms.map(vm=>vm.name).filter(name=>name!==previewVm)];
    const timer=setTimeout(async()=>{
      for(const name of names){
        let results=null;
        try{
          const data=await session.api("global-filter-results",name,{filter});
          if(!Array.isArray(data.results)||data.results.length!==filter.rules.length||data.results.some((r,i)=>r?.source!==filter.rules[i].source||typeof r.result!=="string"))throw Error("Некорректный результат.");
          results={values:new Map(data.results.map(r=>[r.source,r.result])),localSources:new Set(Array.isArray(data.local_ip_sources)?data.local_ip_sources:[]),macStatus:data.mac_status};
        }catch{/* An unavailable VM must not invalidate other previews. */}
        if(!active)return;
        setVmResults(previous=>new Map(previous).set(name,results));
      }
    },120);
    return ()=>{active=false;clearTimeout(timer);};
  },[rows,autoHide,autoActions,qemu.vms,supportsContext,macRevision]);
  function replacementHint(row){
    if(resultsError)return "Результат недоступен";
    const source=row.source.trim();
    const value=rowResults?.get(source);
    if(!source||value===source)return "Нет данных, без замены";
    if(value===undefined)return "…";
    if(value==="***")return "*** · автоскрытие";
    return value;
  }
  async function preview(){
    const epoch=editEpoch.current;
    const data=await session.api("global-filter-preview",supportsContext?previewVm:"",{filter:config(),text:sample.trim()?sample:""});
    if(epoch!==editEpoch.current)return;
    if(typeof data.before!=="string"||typeof data.after!=="string")throw Error("Некорректный ответ Runtime.");
    if(data.mount_checks!==undefined&&(!Array.isArray(data.mount_checks)||data.mount_checks.some(m=>!m||typeof m.before!=="string"||typeof m.after!=="string"||!["mapped","unchanged","filtered"].includes(m.status))))throw Error("Некорректная проверка путей.");
    setResult(data);
  }
  if(qemu.capabilities?.global_privacy!==true)return <Card><p>Обновите Runtime для общих настроек приватности.</p></Card>;
  const counts={},labels=new Map();
  for(const r of sortPrivacyRows(rows)){
    if(r.source.trim()&&r.action==="label"){
      const tag=rowTag(r);
      counts[tag]=(counts[tag]||0)+1;
      labels.set(r.id,"["+tag+"-"+counts[tag]+"]");
    }
  }
  const headerActions=<>
    {supportsAutoOff&&<Action run={()=>discover(true)} disabled={session.busy}>Быстрая настройка</Action>}
    <Action direct run={cancel} disabled={!dirty||session.busy}>Отмена</Action>
    <Action primary disabled={!canSave||session.busy} run={()=>session.apply("global-filter-save","",{filter:config()},rows.some(r=>r.action==="keep"&&r.source.trim())?"Значения с действием «Оставить как есть» останутся видны в ответах Host Shell. Сохранить для всех VM?":autoHide&&!Object.values(autoActions).includes("off")?"Сохранить общую политику приватности для всех VM?":"Данные вне списка в отключённых категориях могут быть видны в ответах Host Shell. Сохранить для всех VM?")}>Сохранить</Action>
  </>;
  return <>
    {headerTarget&&createPortal(headerActions,headerTarget)}
    {supportsAuto&&<Card className="privacy-auto-setting">
      <div className="privacy-auto-heading">
        <div><h3>Автоматическое скрытие</h3><small>{autoHide?"Для распознанных данных вне списка ниже.":"Применяются только правила из списка ниже."}</small></div>
        <button type="button" className={"vm-power-switch"+(autoHide?" on":"")} role="switch" aria-checked={String(autoHide)} aria-label="Автоматическое скрытие" disabled={session.busy} onClick={()=>{editEpoch.current++;setResult(null);setAutoHide(v=>!v);}}><span className="vm-switch-track"><span className="vm-switch-thumb"/></span></button>
      </div>
      {autoHide&&supportsAutoActions&&<div className={"privacy-auto-categories"+(supportsLocalIp?" with-local-ip":"")}>
        {automaticCategories.filter(([key])=>supportsLocalIp||key!=="local_ip").map(([key,name,tag])=><label key={key} className="privacy-auto-category">
          <span>{key==="local_ip"?"Локальный IP (вне таблицы)":name}</span>
          <select aria-label={"Автоскрытие: "+name} value={autoActions[key]} disabled={session.busy} onChange={e=>changeAutoAction(key,e.target.value)}>
            {key==="local_ip"&&autoActions[key]==="inherit"&&<option value="inherit">Как IPv4 / IPv6</option>}
            {supportsAutoOff&&<option value="off">Не скрывать</option>}
            <option value="hide">Скрыть · ***</option>
            <option value="label">Метка · {tag}-1</option>
          </select>
        </label>)}
      </div>}
      {autoHide&&<small className="privacy-auto-warning">Автораспознавание может давать ложные срабатывания и пропускать данные.</small>}
    </Card>}
    <Card className="shared-privacy">
    <div className="privacy-inventory-heading">
      <div><h3>Мои данные <span className="privacy-count">{rows.filter(r=>r.source.trim()).length}</span></h3><small>Автоподстановка зависит от VM. Ручная замена общая.</small></div>
      <div className="privacy-inventory-actions">
        {qemu.capabilities?.privacy_public_ip&&<Action run={()=>openDiscovery("external")}>Проверить внешний IP</Action>}
        <Action run={()=>openDiscovery("local")}>{found||qemu.global_filter?"Обновить мои данные":"Найти мои данные"}</Action>
        <Action className="project-icon-button" direct run={add} disabled={rows.length>=MAX_PRIVACY_ROWS} aria-label="Добавить значение" title="Добавить значение"><Glyph name="+"/></Action>
      </div>
    </div>
    {notice&&<p className="privacy-notice" role="status">{notice}</p>}
    {!qemu.global_filter&&previous.length>MAX_PRIVACY_ROWS&&<p role="alert">В прежних правилах больше 36 значений. Проверьте список: в черновик перенесены первые 36.</p>}
    {rows.length ? <div className="privacy-inventory">
      <div className="privacy-inventory-columns"><span>Исходное значение</span><span>Действие</span>
        <div className="privacy-result-heading"><span>Результат</span>{supportsContext&&qemu.vms.length>0&&<select aria-label="VM для предпросмотра" value={previewVm} onChange={e=>chooseVm(e.target.value)}>
          {qemu.vms.map(vm=><option key={vm.name} value={vm.name}>{vm.preferences?.display_name||vm.name}</option>)}
        </select>}
        {canProbeMac&&<Action run={probeMac} aria-describedby="privacy-mac-note">Получить MAC</Action>}
        </div>
        {canProbeMac&&<small id="privacy-mac-note">MAC ещё не сохранён. Он появится при запуске VM или после проверки.</small>}
        {macStatus==="observed"&&<small>MAC с последнего запуска VM.</small>}
      </div>
      {rows.map((r,i)=>{
        const change=rowChanges(r);
        return <div className={"privacy-inventory-row"+(change.added?" privacy-row-new":"")} key={r.id}>
        <div className={changedClass("privacy-source",change.source)}><span className="privacy-tag">{r.regions?.length?regionalTags(r).join(" · "):r.external?"Внешний "+displayTag(r):r.source.trim()?tagNames[displayTag(r)]||displayTag(r):"—"}</span><input aria-label={"Исходное значение "+(i+1)} placeholder="Исходное значение" value={r.source} maxLength={256} autoComplete="off" spellCheck={false} onChange={e=>edit(r.id,{source:e.target.value,tag:undefined,external:false,regions:undefined})}/></div>
        <select className={changedClass("",change.action)} aria-label={"Действие "+(i+1)} value={r.action} onChange={e=>edit(r.id,{action:e.target.value,replacement:""})}>
          <option value="hide">Скрыть</option><option value="label">Метка</option>
          {supportsKeep&&<option value="keep">Оставить как есть</option>}
          {supportsVmValues&&<option value="auto">{localRow(r)?localAutoLabel:"Автоподстановка"}</option>}
          <option value="replace">Ручная замена</option>
        </select>
        {r.action==="keep"?<div className={changedClass("privacy-result privacy-keep-value",change.result)} title="Останется без изменений">{r.source||"—"}</div>:
          r.action==="auto"?<div className={changedClass("privacy-result privacy-auto-value",change.result)} title={replacementHint(r)}>
            <span className="privacy-auto-text">{replacementHint(r)}</span>
            {macStatus==="estimated"&&rowTag(r)==="MAC"&&/^(?:[0-9a-f]{2}:){5}[0-9a-f]{2}$/i.test(replacementHint(r))&&<span className="privacy-mac-tag" title="Предварительный MAC. Уточнится при запуске VM.">Предварительный</span>}
          </div>:
          r.action==="replace"?<input className={changedClass("",change.result)} aria-label={"Ручная замена "+(i+1)} placeholder="Введите замену" required title="Одна замена для всех VM" value={r.replacement} maxLength={96} autoComplete="off" spellCheck={false} onChange={e=>edit(r.id,{replacement:e.target.value})}/>:
          <div className={changedClass("privacy-result",change.result)} title={r.action==="hide"?"Скрыто":"Автоматическая метка, например IPV4-1"}>{rowResults?.get(r.source.trim())||(r.action==="hide"?"***":supportsTags&&!(supportsLocalIp&&rowTag(r)==="IP")?(labels.get(r.id)||"Автоматическая метка"):"Автоматическая метка")}</div>}
        <Action className="project-icon-button danger" direct run={()=>drop(r.id)} aria-label={"Удалить значение "+(i+1)} title="Удалить значение"><Glyph name="trash"/></Action>
      </div>})}
    </div>:<div className="privacy-empty"><Glyph name="privacy"/><strong>Пока нет данных</strong><small>Найдите локальные значения или добавьте свои вручную.</small></div>}
    {resultsError&&<small role="status">Для предпросмотра проверьте правила и доступность VM.</small>}
    {dirty&&<small>Есть несохранённые изменения.</small>}
    </Card>
    <Card className="privacy-preview-card">
      <h3>Проверка текста</h3>
      <div className="stack">
        {previewVm&&<small>Предпросмотр для {selected.preferences?.display_name||previewVm}.</small>}
        <label className="field">Текст для проверки (необязательно)<textarea value={sample} maxLength={4096} placeholder="Введите свой текст или оставьте поле пустым" onChange={e=>{editEpoch.current++;setResult(null);setSample(e.target.value);}}/></label>
        <div className="privacy-preview-action"><small>Пустое поле проверит пример, ваши правила и подключённые папки выбранной VM.</small><Action run={preview}>Предпросмотр</Action></div>
        <PreviewText result={result}/>
        <small>Если у VM нет подходящего значения, исходный текст сохраняется. При включённом автоскрытии распознанные данные вне списка обрабатываются по выбранным правилам.</small>
      </div>
    </Card>
  </>;
}
