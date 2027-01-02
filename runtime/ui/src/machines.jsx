import { cloneElement, useEffect, useId, useState } from "react";
import { ResourceControls } from "./resource-controls.jsx";
import { IsolationDashboard } from "./resources.jsx";
import { TerminalPanel } from "./terminal.jsx";
import {
  Card,
  Glyph,
  MotionList,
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
} from "./components.jsx";
function MachineStatus({vm}) {
  const running=vm.state==="Running";
  const status=running ? vm.ready ? "Готова" : "Запущена" : vm.state==="Stopped" ? "Остановлена" : vm.state;
  return <span className={"machine-status"+(running?" online":"")}><i/>{status}</span>;
}
function MachineSummary({ vm }) {
  const session=useRuntime();
  const [allocated,setAllocated]=useState(vm.disk_allocated_bytes);
  useEffect(()=>{
    if(vm.state!=="Running"||session.catalog.qemu.capabilities?.vm_disk_usage!==true)return;
    let alive=true, pending=false;
    const refresh=async()=>{
      if(!alive||pending||session.busy||session.tab!=="vms"||document.visibilityState!=="visible")return;
      pending=true;
      try{
        const result=await session.api("qemu-disk-usage",vm.name);
        if(alive)setAllocated(result.disk_gib===vm.disk_gib&&Number.isSafeInteger(result.disk_allocated_bytes)&&result.disk_allocated_bytes>=0?result.disk_allocated_bytes:null);
      }catch{if(alive)setAllocated(null);}
      finally{pending=false;}
    };
    const timer=setInterval(refresh,15000);timer.unref?.();
    return ()=>{alive=false;clearInterval(timer);};
  },[session,vm]);
  const used=Number.isSafeInteger(allocated)&&allocated>=0?allocated/1024**3:null;
  const formatted=used===null?"?":used>0&&used<0.1?"<0,1":new Intl.NumberFormat("ru-RU",{maximumFractionDigits:1}).format(used);
  return <div className="machine-resource-summary">
    {[["cpu","Процессоры",vm.cpus??"?","CPU"],["memory","Оперативная память",vm.memory_mib?vm.memory_mib/1024:"?","ГБ"],["disk","Диск · на компьютере",`${formatted} / ${vm.disk_gib??"?"}`,"ГБ"]].map(([icon,label,value,unit])=><div className="machine-resource" key={icon} title={icon==="disk"?"Фактически выделенные блоки файлов виртуального диска на компьютере / виртуальный объём. Это не занятость файловой системы Ubuntu.":undefined}>
      <span className="machine-resource-icon"><Glyph name={icon}/></span><span className="machine-resource-text"><small>{label}</small><strong>{value} <span>{unit}</span></strong></span>
    </div>)}
  </div>;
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
  function powerControls(vm) {
    const running = vm.state === "Running",
      stopped = vm.state === "Stopped",
      name = vm.name;
    const label = running ? "Остановить VM" : "Запустить VM";
    const toggle = (
      <button
        type="button"
        className={"vm-power-switch" + (running ? " on" : "")}
        role="switch"
        aria-checked={String(running)}
        aria-label={label}
        title={label}
        disabled={!running && !stopped}
        onClick={() => act(() => apply("qemu-action", name, { action: running ? "stop" : "start" }))}
      >
        <span className="vm-switch-track">
          <span className="vm-switch-thumb" />
        </span>
      </button>
    );
    return <div className="vm-power-controls">
      {projectIcon("refresh","Перезапустить VM",()=>apply("qemu-action",name,{action:"restart"}),!running,"vm-header-icon")}
      {toggle}
    </div>;
  }
  function removal(vm) {
    return projectIcon("trash","Удалить VM",async()=>{
      if(!(await ask("Удалить виртуальную машину «"+vmTitle(vm)+"»?")))return;
      if(!(await ask("Виртуальный диск и все данные внутри VM будут удалены безвозвратно. Продолжить?")))return;
      await apply("qemu-remove",vm.name,{});
    },vm.state!=="Stopped","danger");
  }
  async function openConsole(name, display) {
    session.closeConsole();
    const { terminal } = await api("qemu-console-open", name);
    function close() {
      display.set();
      session.closeConsole = () => {};
    }
    session.closeConsole = close;
    display.set(<TerminalPanel name={name} terminal={terminal} close={close} />);
  }
  function vmCard(vm) {
    const n = vm.name,
      running = vm.state === "Running",
      stopped = vm.state === "Stopped",
      h = session.hw(vm),
      m = globalProjects() ? null : session.mounts(vm.mounts || []),
      size = number((vm.disk_gib || 2) + 1, 1024, (vm.disk_gib ?? 15) + 1);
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
    const title = (
      <div className="vm-card-heading">
        <h3 title={displayName}>{displayName}</h3>
        {canRename&&projectIcon("✎","Переименовать VM",()=>{renameBox.hidden=!renameBox.hidden;newName.value=displayName;},false,"vm-header-icon vm-rename-button")}
        <MachineStatus vm={vm}/>
        <span className="project-spacer"/>
        {powerControls(vm)}
      </div>
    );
    return (
      <Card className="machine">
        {title}
        {canRename&&present(renameBox)}
        <ResourceDashboard vm={vm} settings={settings} />
        {persistent?<IsolationDashboard vm={vm}/>:<>{session.networkCheck(vm)}{present(session.proxyCard(vm))}</>}
        {(vm.sync_errors || []).map((e) => (
          <p>{e}</p>
        ))}
        {persistent&&session.catalog.qemu.capabilities?.lyra_filter===true&&!session.catalog.qemu.global_filter&&<Fold title="Приватность">{session.lyraFilterSettings(vm,false)}</Fold>}
        {session.vmProposalCard(vm)}
        {session.managementCard(vm)}
        {session.paseoFirstBootStatus(vm)}
        {session.paseoStageCard(vm)}
        {session.paseoLinkCard(vm)}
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
          <Action run={() => openConsole(n, display)} disabled={!running || !vm.console}>Открыть консоль VM</Action>
          {removal(vm)}
        </div>
        {present(display)}
      </Card>
    );
  }
  return { vmCard };
}
