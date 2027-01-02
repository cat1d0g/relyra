import { createRef, useEffect, useId, useState, useRef } from "react";
import { Action, useRuntime } from "./components.jsx";

const ramSizes = Array.from({length: 8}, (_, i) => (i + 1) * 1024);
const gib = (n) => n + " ГБ";

function ResourceSlider({ label, min, max, format, value, onChange, inputRef, valueEditor }) {
  const id = useId();
  return (
    <div className="slider-row">
      <div className="slider-head">
        <label htmlFor={id}>{label}</label>
        {valueEditor ?? <output htmlFor={id}>{format(value)}</output>}
      </div>
      <input
        id={id}
        type="range"
        min={min}
        max={max}
        ref={inputRef}
        value={value}
        aria-valuetext={format(value)}
        onChange={(event) => onChange(Number(event.target.value))}
      />
      <div className="range-labels">
        <span>{format(min)}</span>
        <span>{format(max)}</span>
      </div>
    </div>
  );
}


const validDisk = (n) => Number.isInteger(n) && n >= 3 && n <= 1024;
const normalDiskMax = 20;
const diskSliderMax = (size, base = 3) => Math.min(1024, Math.max(normalDiskMax, size, base >= normalDiskMax ? base + 4 : base));

// Creation uses the same labelled sliders and one-GiB increments as existing VMs.
export function creationResourceFields(defaults) {
  const cpu = createRef(), ram = createRef(), exact = createRef();
  return {
    view: <CreationResources defaults={defaults} cpu={cpu} ram={ram} exact={exact} />,
    get() {
      const cpus = Number(cpu.current.value), memory = ramSizes[Number(ram.current.value)];
      const disk_gib = Number(exact.current.value);
      if (!Number.isInteger(cpus) || cpus < 1 || cpus > 8 || !memory || !validDisk(disk_gib))
        throw Error("Проверьте параметры ресурсов VM.");
      return {cpus, memory, disk_gib};
    },
  };
}
function CreationResources({defaults, cpu, ram, exact}) {
  const [cores, setCores] = useState(defaults.cpus);
  const [memory, setMemory] = useState(Math.max(0, ramSizes.indexOf(defaults.memory)));
  const [disk, setDisk] = useState(defaults.disk_gib);
  const [diskMax, setDiskMax] = useState(diskSliderMax(defaults.disk_gib));
  const [typed, setTyped] = useState(String(defaults.disk_gib));
  return <div className="vm-resource-grid vm-create-resources">
    <ResourceSlider label="Процессоры" min={1} max={8} value={cores} inputRef={cpu} format={n=>n+" CPU"} onChange={setCores}/>
    <ResourceSlider label="Оперативная память" min={0} max={ramSizes.length-1} value={memory} inputRef={ram} format={n=>gib(ramSizes[n]/1024)} onChange={setMemory}/>
    <ResourceSlider label="Виртуальный диск" min={3} max={diskMax} value={disk} format={gib} onChange={n=>{setDisk(n);setTyped(String(n));}} valueEditor={
      <span className="disk-value-editor">
        <input ref={exact} type="number" aria-label="Точный размер, ГБ" title="Точный размер, ГБ" min={3} max={1024} step={1} required value={typed} aria-invalid={!validDisk(Number(typed))} onChange={e=>{const value=e.target.value;setTyped(value);const n=Number(value);if(validDisk(n)){setDisk(n);setDiskMax(diskSliderMax(n));}}}/><span>ГБ</span>
      </span>}/>

  </div>;
}

export function ResourceControls({vm, editing=false, onCancel}) {
  const session=useRuntime();
  const {apply,ask,notice,api,load}=session;
  const pending = vm.preferences?.resources;
  const base = vm.disk_gib ?? 3;
  const cpu = useRef(null),
    ram = useRef(null),
    exact = useRef(null);
  const [cores, setCores] = useState(pending?.cpus ?? vm.cpus ?? 2);
  const [memory, setMemory] = useState(Math.max(0, ramSizes.indexOf(pending?.memory ?? vm.memory_mib)));
  const [disk, setDisk] = useState(pending?.disk_gib ?? vm.disk_gib ?? 16);
  const [diskMax, setDiskMax] = useState(diskSliderMax(disk, base));
  const [typed, setTyped] = useState(String(disk));
  const [assessment,setAssessment]=useState(null), [checking,setChecking]=useState(false), [assessmentError,setAssessmentError]=useState(false);
  const shrinkSupported=session.catalog.qemu.capabilities?.vm_disk_shrink===true;
  // Closing either via the gear or Cancel discards only this local draft.
  // Read the latest confirmed preferences, not the initial component props.
  useEffect(()=>{
    if(editing)return;
    const savedDisk=pending?.disk_gib??vm.disk_gib??16;
    setCores(pending?.cpus??vm.cpus??2);
    setMemory(Math.max(0,ramSizes.indexOf(pending?.memory??vm.memory_mib)));
    setDisk(savedDisk);setTyped(String(savedDisk));setDiskMax(diskSliderMax(savedDisk,base));
    setAssessment(null);setChecking(false);setAssessmentError(false);
  },[editing,pending?.cpus,pending?.memory,pending?.disk_gib,vm.cpus,vm.memory_mib,vm.disk_gib,base]);
  useEffect(()=>{
    if(!editing||!shrinkSupported||vm.state!=="Stopped")return;
    let alive=true;
    setChecking(true);setAssessmentError(false);setAssessment(null);
    api("qemu-disk-shrink-assess",vm.name).then(result=>{
      if(!alive)return;
      if(result?.current_gib!==base||!Number.isInteger(result.minimum_gib)||result.minimum_gib<3||result.minimum_gib>base||![result.free_at_min_bytes,result.current_free_bytes,result.headroom_bytes,result.warning_below_bytes].every(n=>Number.isSafeInteger(n)&&n>=0)||result.headroom_bytes!==512*1024**2||result.warning_below_bytes!==3*1024**3)throw Error("Некорректный результат проверки");
      setAssessment(result);
    }).catch(()=>{if(alive)setAssessmentError(true);}).finally(()=>{if(alive)setChecking(false);});
    return ()=>{alive=false;};
  },[editing,shrinkSupported,vm.name,vm.state,base]);
  const minimum=vm.state==="Stopped"&&assessment?assessment.minimum_gib:base;
  const valid = (size) => Number.isInteger(size) && size >= minimum && size <= 1024;
  // Only warn for a requested shrink. In a newly cloned VM the guest
  // filesystem may not yet be expanded to the current virtual disk limit.
  const selectedSize=Number(typed);
  const projectedFree=assessment&&valid(selectedSize)&&selectedSize<base
    ?assessment.free_at_min_bytes+(selectedSize-minimum)*1024**3:null;
  function editSize(event) {
    const { value, valueAsNumber } = event.target;
    setTyped(value);
    if (valid(valueAsNumber)) { setDisk(valueAsNumber); setDiskMax(diskSliderMax(valueAsNumber, base)); }
  }
  async function save() {
    if(vm.state!=="Stopped")throw Error("Выключите VM, чтобы изменить ресурсы.");
    const disk_gib = Number(exact.current.value);
    if (!valid(disk_gib)) throw Error("Размер диска ниже проверенного безопасного минимума или вне диапазона.");
    const resources = {
      cpus: Number(cpu.current.value),
      memory: ramSizes[Number(ram.current.value)],
      disk_gib,
    };
    if(disk_gib<base){
      if(!assessment||vm.state!=="Stopped")throw Error("Сначала остановите VM и подтвердите безопасный минимум.");
      const warning=projectedFree!==null&&projectedFree<3*1024**3?" Свободного места останется меньше 3 ГБ.":"";
      if(!(await ask("Уменьшить виртуальный диск до "+disk_gib+" ГБ? Исходный диск сохранится в резервной копии."+warning)))return;
      let receipt;
      try{receipt=await api("qemu-disk-shrink",vm.name,{disk_gib,confirm:true});}catch(error){try{await load();}catch{}throw error;}
      if(receipt?.disk_gib!==disk_gib||receipt.backup_retained!==true||!Number.isSafeInteger(receipt.free_bytes)||receipt.free_bytes<512*1024**2){try{await load();}catch{}throw Error("Результат уменьшения не подтверждён. Проверьте состояние VM; автоматического повтора не будет.");}
      await apply("qemu-resource-save", vm.name, resources);
      notice("Диск уменьшен. Резервная копия исходного образа сохранена.");return;
    }
    if (
      disk_gib > base &&
      !(await ask("Увеличить виртуальный диск до " + disk_gib + " ГБ?"))
    )
      return;
    await apply("qemu-resource-save", vm.name, resources);
    notice("Настройки сохранены. Применятся при следующем запуске VM.");
  }
  return (
    <div className="stack">
      <div className="vm-resource-grid">
        <ResourceSlider
          label="Процессоры"
          inputRef={cpu}
          min={1}
          max={8}
          value={cores}
          format={(n) => n + " CPU"}
          onChange={setCores}
        />
        <ResourceSlider
          label="Оперативная память"
          inputRef={ram}
          min={0}
          max={ramSizes.length - 1}
          value={memory}
          format={(n) => gib(ramSizes[n] / 1024)}
          onChange={setMemory}
        />
        <div className="vm-disk-control">
          <ResourceSlider
            label="Виртуальный диск"
            min={minimum}
            max={diskMax}
            value={disk}
            format={gib}
            onChange={(n) => {
              setDisk(n);
              setTyped(String(n));
            }}
          />
          <label className="field">
            Точный размер, ГБ
            <input
              ref={exact}
              type="number"
              min={minimum}
              max={1024}
              value={typed}
              onChange={editSize}
              required
              aria-invalid={!valid(Number(typed))}
            />
          </label>
        </div>
      </div>
      {pending && (
        <p>
          Сохранены новые ресурсы · вступят в силу после перезапуска. Действующие: {vm.cpus} CPU ·{" "}
          {vm.memory_mib / 1024} ГБ RAM · {vm.disk_gib} ГБ диск.
        </p>
      )}
      {checking?<p>Проверяем безопасный минимум на копии диска…</p>:assessment?<p>Безопасный минимум: {assessment.minimum_gib} ГБ. Исходный диск сохраняется при уменьшении.</p>:assessmentError?<p>Не удалось подтвердить безопасный минимум.</p>:null}
      {projectedFree!==null&&projectedFree<3*1024**3&&<p className="disk-low-space" role="status">Мало свободного места: после изменения останется примерно {(projectedFree/1024**3).toLocaleString("ru-RU",{maximumFractionDigits:1})} ГБ. Рекомендуется не менее 3 ГБ.</p>}
      <div className="resource-editor-actions">
        <Action run={save} primary disabled={!vm.disk_gib || vm.state!=="Stopped"}>
          Применить
        </Action>
        {onCancel&&<Action direct run={onCancel} disabled={session.busy}>Отмена</Action>}
      </div>
    </div>
  );
}
