import { cloneElement, useEffect, useId, useState } from "react";
import { ResourceControls } from "./resource-controls.jsx";
import { IsolationDashboard } from "./resources.jsx";
import { TerminalPanel } from "./terminal.jsx";
import { Button } from "../relyra-design-system.jsx";
import {
  Card,
  Glyph,
  MotionList,
  SmoothPanel,
  Actions,
  input,
  Field,
  Action,
  Fold,
  present,
  slot,
  options,
  number,
  projectIcon,
  vmTitle,
  useRuntime,
  useSnapshot,
  store,
} from "./components.jsx";
function MachineStatus({vm,transition}) {
  const session=useRuntime();
  const {operation}=useSnapshot(transition);
  const [observation,setObservation]=useState(vm);
  useEffect(()=>{
    if(vm.state!=="Running"||vm.ready!==false)return;
    let active=true, pending=false, timer;
    const refresh=async()=>{
      if(!active)return;
      if(!pending&&!session.busy&&session.tab==="vms"&&document.visibilityState==="visible"){
        pending=true;
        try{
          const catalog=await session.api("catalog");
          const next=catalog?.qemu?.vms?.find(v=>v.name===vm.name);
          if(active&&next){
            setObservation(next);
            if(next.ready===true||next.state!=="Running")return;
          }
        }catch{/* retry on next observation */}
        finally{pending=false;}
      }
      if(active)timer=setTimeout(refresh,1500);
    };
    timer=setTimeout(refresh,1000);
    return()=>{active=false;clearTimeout(timer);};
  },[session,vm]);
  const running=observation.state==="Running";
  const waiting=!!operation||running&&observation.ready===false;
  const status=operation==="start"?"Запускается":operation==="stop"?"Останавливается":operation==="restart"?"Перезапускается":
    running?(observation.ready===false?"Загружается":observation.ready===true?"Работает":"Запущена"):
    ({Stopped:"Остановлена",Starting:"Запускается",Stopping:"Останавливается",Restarting:"Перезапускается",Failed:"Ошибка"})[observation.state]||observation.state;
  return <span className={"machine-status"+(waiting?" loading":running?" online":"")} role="status"><i/>{status}</span>;
}
function ConsoleToggle({vm,state,run}){
  const session=useRuntime();
  const {open,pending}=useSnapshot(state);
  if(vm.state!=="Running")return null;
  const available=vm.console===true||session.sshAvailable(vm);
  return <Action className={"project-icon-button vm-header-icon vm-terminal-button"+(open?" enabled":"")}
    aria-label={open?"Закрыть консоль VM":"Открыть консоль VM"}
    title={open?"Закрыть консоль VM":pending?"Подключение…":available?"Открыть консоль VM":"Терминал пока недоступен"}
    aria-expanded={open} disabled={pending||!available} run={run}><Glyph name="terminal"/></Action>;
}
function PowerControls({vm,transition,onPower}){
  const {operation}=useSnapshot(transition);
  const running=vm.state==="Running", stopped=vm.state==="Stopped";
  const label=running?"Остановить VM":"Запустить VM";
  return <div className="vm-power-controls">
    <Button variant="secondary" className="project-icon-button vm-header-icon" title="Перезапустить VM" aria-label="Перезапустить VM"
      disabled={!running||!!operation} onClick={event=>onPower("restart",event?.currentTarget)}><Glyph name="refresh"/></Button>
    <button type="button" className={"vm-power-switch"+(running?" on":"")} role="switch" aria-checked={String(running)}
      aria-label={label} title={label} disabled={!!operation||!running&&!stopped}
      onClick={event=>onPower(running?"stop":"start",event?.currentTarget)}><span className="vm-switch-track"><span className="vm-switch-thumb"/></span></button>
  </div>;
}
function MachineSummary({ vm }) {
  const session=useRuntime();
  const [allocated,setAllocated]=useState(vm.disk_allocated_bytes);
  const [resident,setResident]=useState(vm.usage?.rss_bytes);
  const combined=session.catalog.qemu.capabilities?.vm_resource_usage===true;
  useEffect(()=>{
    setAllocated(vm.disk_allocated_bytes);
    setResident(vm.usage?.rss_bytes);
  },[vm.disk_allocated_bytes,vm.usage?.rss_bytes,vm.state,vm.disk_gib,vm.memory_mib]);
  useEffect(()=>{
    if(vm.state!=="Running"||!combined&&session.catalog.qemu.capabilities?.vm_disk_usage!==true)return;
    let alive=true, pending=false;
    const refresh=async()=>{
      if(!alive||pending||session.busy||session.tab!=="vms"||document.visibilityState!=="visible")return;
      pending=true;
      try{
        const result=await session.api(combined?"qemu-resource-usage":"qemu-disk-usage",vm.name);
        if(alive){
          setAllocated(result.disk_gib===vm.disk_gib&&Number.isSafeInteger(result.disk_allocated_bytes)&&result.disk_allocated_bytes>=0?result.disk_allocated_bytes:null);
          if(combined)setResident(result.memory_mib===vm.memory_mib&&Number.isSafeInteger(result.memory_resident_bytes)&&result.memory_resident_bytes>=0?result.memory_resident_bytes:null);
        }
      }catch{if(alive){setAllocated(null);if(combined)setResident(null);}}
      finally{pending=false;}
    };
    const timer=setInterval(refresh,15000);timer.unref?.();
    return ()=>{alive=false;clearInterval(timer);};
  },[session,vm,combined]);
  const format=value=>{
    if(!Number.isSafeInteger(value)||value<0)return "?";
    const gib=value/1024**3;
    return new Intl.NumberFormat("ru-RU",{maximumFractionDigits:gib>0&&gib<0.01?3:gib>0&&gib<0.1?2:1}).format(gib);
  };
  const formatted=format(allocated),ramUsed=format(vm.state==="Stopped"?0:resident);
  const memoryLimit=Number.isFinite(vm.memory_mib)&&vm.memory_mib>0?new Intl.NumberFormat("ru-RU",{maximumFractionDigits:1}).format(vm.memory_mib/1024):"?";
  return <div className="machine-resource-summary">
    {[["cpu","Процессоры",vm.cpus??"?","CPU"],["memory","Оперативная память",`${ramUsed} / ${memoryLimit}`,"ГБ"],["disk","Диск",`${formatted} / ${vm.disk_gib??"?"}`,"ГБ"]].map(([icon,label,value,unit])=><div className="machine-resource" key={icon} title={icon==="disk"?"Фактически выделенные блоки файлов виртуального диска на компьютере / виртуальный объём. Это не занятость файловой системы Ubuntu.":icon==="memory"?"Резидентная память процесса QEMU на компьютере / память, выделенная VM. Резидентная память включает накладные расходы QEMU и может превышать выделенный объём.":undefined}>
      <span className="machine-resource-icon"><Glyph name={icon}/></span><span className="machine-resource-text"><small>{label}</small><strong>{value} <span>{unit}</span></strong></span>
    </div>)}
  </div>;
}
function ConsoleArea({state,display}){
  const {open}=useSnapshot(state);
  return <SmoothPanel open={open} className="vm-console-motion">{present(display)}</SmoothPanel>;
}
function ResourceDashboard({vm,settings}) {
  const session=useRuntime();
  const [opened,setOpened]=useState(false), id=useId();
  const stopped=vm.state==="Stopped", editing=stopped&&opened;
  const cancel=()=>{if(!session.busy)setOpened(false);};
  const help=stopped?"Настройки ресурсов":"Выключите VM, чтобы изменить ресурсы";
  useEffect(()=>{if(!stopped)setOpened(false);},[stopped]);
  return <section className="machine-resource-dashboard">
    <div className="machine-resource-toolbar">
      <MachineSummary vm={vm}/>
      <Action className={"project-icon-button resource-gear"+(editing?" active":"")} direct run={()=>{if(stopped&&!session.busy)setOpened(v=>!v);}} title={help} aria-label="Настройки ресурсов" aria-disabled={!stopped} aria-expanded={editing} aria-controls={id}><Glyph name="adjust"/></Action>
    </div>
    <MotionList resize items={[<div key="resource-settings" data-motion-key="resource-settings" id={id} className="machine-resource-editor" hidden={!editing}>{present(settings.type===ResourceControls?cloneElement(settings,{editing,onCancel:cancel}):settings)}</div>]}/>
  </section>;
}
export function machinesFeatures(session) {
  const { act, api, apply, globalProjects, ask } = session;
  function removal(vm) {
    return projectIcon("trash","Удалить VM",async()=>{
      if(!(await ask("Удалить виртуальную машину «"+vmTitle(vm)+"»?")))return;
      if(!(await ask("Виртуальный диск и все данные внутри VM будут удалены безвозвратно. Продолжить?")))return;
      await apply("qemu-remove",vm.name,{});
    },vm.state!=="Stopped","danger");
  }
  async function openConsole(vm, display, state) {
    if(state.read().open){session.closeConsole();return;}
    if(state.read().pending)return;
    session.closeConsole();
    state.update({pending:true});
    const name=vm.name, ssh=session.sshManagement(vm);
    const viaSsh=session.catalog.qemu.capabilities?.ssh_terminal===true&&session.sshAvailable(vm);
    let terminal=null;
    try{
      if(viaSsh||vm.console===true){
        const reply=await api(viaSsh?"qemu-ssh-terminal-open":"qemu-console-open",name);
        if(typeof reply?.terminal!=="string"||!/^[a-f0-9]{32}$/.test(reply.terminal))
          throw Error("Runtime не подтвердил терминал VM.");
        terminal=reply.terminal;
      }
      if(!terminal&&!ssh)return;
      function close(){
        if(session.closeConsole!==close)return;
        // Revoke input and close the native SSH child immediately. Retain the
        // inert visual panel only for the short height/opacity transition.
        const exiting=display.items;
        session.clearManagement();
        state.update({open:false,pending:false});
        session.closeConsole=()=>{};
        if(viaSsh&&terminal)void api("qemu-ssh-terminal-close",name,{terminal}).catch(()=>{});
        const clear=()=>{if(display.items===exiting)display.set();};
        if(window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches)clear();
        else {const timer=setTimeout(clear,340);timer.unref?.();}
      }
      session.closeConsole=close;
      state.update({open:true,pending:false});
      display.set(terminal
        ? <TerminalPanel name={name} terminal={terminal} close={close} ssh={ssh} isLive={()=>state.read().open&&session.closeConsole===close}/>
        : <div className="stack vm-terminal-panel">{ssh.button}{ssh.details}</div>);
    }finally{state.update({pending:false});}
  }
  function vmCard(vm) {
    const n = vm.name,
      running = vm.state === "Running",
      stopped = vm.state === "Stopped",
      h = session.hw(vm),
      m = globalProjects() ? null : session.mounts(vm.mounts || []),
      size = number((vm.disk_gib || 2) + 1, 1024, (vm.disk_gib ?? 15) + 1);
    const transition=store({operation:null}), consoleState=store({open:false,pending:false});
    const onPower=(operation,anchor=null)=>{
      if(session.busy||transition.read().operation)return;
      return act(async()=>{
        const question=operation==="stop"?"Выключить":operation==="restart"?"Перезапустить":null;
        if(question&&!(await ask(question+" VM «"+vmTitle(vm)+"»?")))return;
        transition.update({operation});
        session.closeConsole();
        try{await apply("qemu-action",n,{action:operation});}
        finally{transition.update({operation:null});}
      },anchor);
    };
    const tree = slot("div", {
        className: "stack",
      }),
      display = slot("div", {}),
      base = options(
        (vm.mounts || [])
          .filter(
            (s) =>
              s.mode === "read-write" &&
              !s.common &&
              (!globalProjects() ||
                session.catalog.project_groups.some(
                  (p) =>
                    p.enabled &&
                    p.git_state?.owner_worktree &&
                    p.git_state.root === session.catalog.projects.find((q) => q.key === s.key)?.root,
                )),
          )
          .map((s) => [s.key, session.catalog.projects.find((p) => p.key === s.key)?.root || s.key]),
      );
    async function list() {
      const r = await api("worktree-list", n);
      tree.set(
        ...r.worktrees.map((w) => (
          <div className="project">
            <h3>{w.checkout || w.token}</h3>
            <p>
              {w.state === "registered"
                ? "В реестре · " + w.mode + " · " + w.base_commit
                : "Базовый проект недоступен"}
            </p>
            <Action
              run={async () => {
                if (!(await ask("Убрать регистрацию? Файлы и ветка останутся."))) return;
                await api("worktree-detach", n, {
                  token: w.token,
                });
                await list();
              }}
              disabled={!stopped}
            >
              Отсоединить
            </Action>
          </div>
        )),
        ...(r.worktrees.length ? [] : [<p>Зарегистрированных worktree нет.</p>]),
      );
    }
    const sshSupported = session.catalog.qemu.capabilities?.local_ssh === true;
    const sshStateKnown = sshSupported
      ? vm.local_ssh === null || vm.local_ssh?.state === "stopped"
      : vm.local_ssh == null && vm.ssh_port == null;
    const persistent = session.catalog.qemu.capabilities?.persistent_vm_preferences === true;
    const settings = persistent ? (
      <ResourceControls vm={vm} />
    ) : (
      <div className="stack">
        {h.view}
        <Action
          run={() =>
            apply("qemu-configure-hardware", n, {
              ...h.get(),
              ssh: sshSupported && vm.local_ssh !== null,
              bridge: false,
            })
          }
          disabled={!stopped || !sshStateKnown}
        >
          Сохранить ресурсы
        </Action>
        <Field label="Новый размер диска, ГБ" model={size} />
        <Action
          run={() =>
            apply(
              "qemu-resize-disk",
              n,
              {
                disk_gib: size.valueAsNumber,
              },
              "Увеличить виртуальный диск?",
            )
          }
          disabled={!stopped || !vm.disk_gib || vm.disk_gib >= 1024}
        >
          Увеличить диск
        </Action>
        {present(
          m
            ? [
                <h3>Подключения проектов</h3>,
                m.view,
                <Action
                  run={() =>
                    apply("qemu-configure-shares", n, {
                      projects: m.get(),
                    })
                  }
                  disabled={!stopped}
                >
                  Сохранить подключения
                </Action>,
              ]
            : [],
        )}
      </div>
    );
    const displayName=vmTitle(vm), canRename=session.catalog.qemu.capabilities?.vm_display_name===true;
    const renameBox=slot("div",{className:"project-inline vm-rename-editor"});
    const newName=input("Название VM",displayName);
    renameBox.hidden=true;
    if(canRename)renameBox.extend(<Actions>
      <Field label="Новое название" model={newName}/>
      <Action primary run={()=>apply("qemu-name-save",n,{display_name:newName.value.trim()})}>Сохранить имя</Action>
      <Action direct run={()=>{renameBox.hidden=true;newName.value=displayName;}}>Отмена</Action>
    </Actions>);
    const title = (diagnosticControl) => (
      <div className="vm-card-heading">
        <h3 title={displayName}>{displayName}</h3>
        {canRename&&projectIcon("✎","Переименовать VM",()=>{renameBox.hidden=!renameBox.hidden;newName.value=displayName;},false,"vm-header-icon vm-rename-button")}
        <MachineStatus vm={vm} transition={transition}/>
        <span className="project-spacer"/>
        {diagnosticControl}
        <ConsoleToggle vm={vm} state={consoleState} run={()=>openConsole(vm,display,consoleState)}/>
        <PowerControls vm={vm} transition={transition} onPower={onPower}/>
      </div>
    );
    // Build the unaffected panels once so toggling diagnostics does not
    // recreate their draft bindings, asynchronous operations or state.
    const proxyPanel=persistent?null:present(session.proxyCard(vm));
    const privacyPanel=persistent&&session.catalog.qemu.capabilities?.lyra_filter===true&&!session.catalog.qemu.global_filter?<Fold title="Phantom">{session.lyraFilterSettings(vm,false)}</Fold>:null;
    const proposalPanel=session.vmProposalCard(vm);
    const firstBootPanel=session.paseoFirstBootStatus(vm);
    const stagePanel=session.paseoStageCard(vm);
    const paseoPanel=session.paseoLinkCard(vm);
    const sshEnablePanel=session.legacySshEnable(vm);
    const removePanel=removal(vm);
    return session.networkCheck(vm,(diagnosticControl,diagnosticPanel)=>(
      <Card className="machine">
        {title(diagnosticControl)}
        {canRename&&present(renameBox)}
        <ConsoleArea state={consoleState} display={display}/>
        <ResourceDashboard vm={vm} settings={settings} />
        {persistent?<IsolationDashboard vm={vm} diagnosticPanel={diagnosticPanel}/>:<>{diagnosticPanel}{proxyPanel}</>}
        {(vm.sync_errors || []).map((e) => (
          <p>{e}</p>
        ))}
        {privacyPanel}
        {proposalPanel}
        {firstBootPanel}
        {stagePanel}
        {paseoPanel}
        <Fold title="Рабочие деревья Git">
          <p>
            Создаются из HEAD проекта с правом записи. Запись в реестре не означает, что каталог уже подключён
            в VM.
          </p>
          <Action run={list}>Показать реестр</Action>
          {present(tree)}
          <Field label="Исходный проект" model={base} />
          <Action
            run={async () => {
              await api("worktree-create", n, {
                project: base.value,
              });
              await list();
            }}
            disabled={!stopped || !base.value || !sshStateKnown}
          >
            Создать worktree
          </Action>
        </Fold>
        <div className="vm-card-footer">
          {sshEnablePanel}
          <span className="project-spacer"/>
          {removePanel}
        </div>
      </Card>
    ));
  }
  return { vmCard };
}
