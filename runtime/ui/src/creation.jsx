import { useLayoutEffect, useRef, useState } from "react";
import { creationResourceFields } from "./resource-controls.jsx";
import {
  Card,
  Field,
  Actions,
  Action,
  Stack,
  Glyph,
  MotionList,
  present,
  labelled,
  control,
  input,
  options,
  number,
  useRuntime,
} from "./components.jsx";
function VmCreation({makeFields,available,empty,dependencyCard,editing,onEditingChange}) {
  const session=useRuntime(), previous=useRef(editing);
  const [draft,setDraft]=useState(()=>({key:0,fields:makeFields()}));
  useLayoutEffect(()=>{
    if(previous.current&&!editing)setDraft(old=>({key:old.key+1,fields:makeFields()}));
    previous.current=editing;
  },[editing]);
  function open(){if(available&&!session.busy)onEditingChange(true);}
  function cancel(){if(!session.busy)onEditingChange(false);}
  return <section className={"stack vm-creation-section"+(empty?" is-empty":"")}>
    {dependencyCard}
    <MotionList resize items={[
      ...(empty?[<Card key="empty-vms" data-motion-key="empty-vms" className="empty vm-empty" hidden={editing}>
        <Glyph name="vms"/>
        <h3>Пока нет виртуальных машин</h3>
        <p>Создайте первую VM для работы с ИИ-агентами.</p>
        <Action primary direct run={open} disabled={!available}><Glyph name="+"/> Создать VM</Action>
      </Card>]:[]),
      <Card key="create-vm" data-motion-key="create-vm" id="vm-create-editor" className="vm-create-editor" hidden={!editing}>
        <div className="project-row"><h3>Создать VM</h3><span className="project-spacer"/><Action direct run={cancel} disabled={session.busy} variant="textbtn">Отмена</Action></div>
        <div key={draft.key} className="vm-create-draft">{draft.fields}</div>
      </Card>,
    ]}/>
  </section>;
}

export function creationFeatures(session) {
  const { api, apply, load, globalProjects, globalMounts, progress } = session;
  function mounts(existing, onChange = () => {}) {
    const candidates = session.catalog.projects.filter((p) => p.shared),
      read = [];
    const blocks = candidates.map((p) => {
      const saved = existing.find((m) => m.key === p.key);
      const mode = options(
        [
          ["", "Не подключать"],
          ["read-only", "Чтение"],
          ["read-write", "Чтение и запись"],
        ],
        saved?.mode || "",
      );
      mode.on("change", onChange);
      const git = control("input", {
        type: "checkbox",
        checked: saved?.filters?.gitignore ?? true,
      });
      const lyra = control("input", {
        type: "checkbox",
        checked: saved?.filters?.lyraignore ?? true,
      });
      read.push(() =>
        mode.value
          ? {
              key: p.key,
              mode: mode.value,
              filters: {
                private: true,
                gitignore: git.checked,
                lyraignore: lyra.checked,
              },
            }
          : null,
      );
      return (
        <div className="project">
          <Field label={p.root} model={mode} />
          <Actions>
            <label>
              {present(git)}
              {" .gitignore"}
            </label>
            <label>
              {present(lyra)}
              {" .lyraignore"}
            </label>
          </Actions>
        </div>
      );
    });
    return {
      get: () => read.map((f) => f()).filter(Boolean),
      view: (
        <Stack>
          {present(blocks)}
          <p>
            {candidates.length
              ? "Приватные файлы всегда скрыты."
              : "Сначала разрешите проект для VM в разделе «Проекты»."}
          </p>
        </Stack>
      ),
    };
  }
  function hw(vm = {}) {
    const cpu = number(1, 8, vm.cpus ?? 2),
      ram = options(
        Array.from({length: 8}, (_, i) => [(i + 1) * 1024, (i + 1) + " ГБ"]),
        vm.memory_mib ?? 4096,
      );
    return {
      view: (
        <Actions>
          <Field label="Процессоры" model={cpu} />
          <Field label="Оперативная память" model={ram} />
        </Actions>
      ),
      get: () => ({
        cpus: cpu.valueAsNumber,
        memory: Number(ram.value),
      }),
    };
  }
  function creationFields() {
    const d = session.catalog.qemu.vm_defaults || {
      cpus: 2,
      memory: 4096,
      disk_gib: 16,
      environment: {
        region: "utc",
        language: "utc",
        timezone: "utc",
      },
    };
    const suffix = control("input",{type:"text",placeholder:"Введите название",value:"",autoComplete:"off",spellCheck:false}),
      allocation = creationResourceFields(d),
      m = globalProjects() ? null : mounts([]);
    const supported = session.catalog.qemu.capabilities?.local_ssh === true;
    const initialEnvironment =
      session.catalog.qemu.capabilities?.vm_environment === true
        ? session.environmentFields(d.environment)
        : null;
    const paseoAutoSupported = session.catalog.qemu.capabilities?.paseo_first_boot_auto === true;
    const selectedMounts = () => (m ? m.get() : globalMounts());
    const network = session.catalog.qemu.capabilities?.approved_proxy === true && session.catalog.qemu.capabilities?.persistent_vm_preferences === true
      ? session.proxyFieldsFor(null,{segmented:true}) : null;
    const needsBase = session.catalog.qemu.image_ready !== true;
    const baseSupported = session.catalog.qemu.capabilities?.image_prepare === true;
    const baseSource = options(
      [
        ["official", "Скачать оригинальный образ Ubuntu"],
        ["local", "Локальный официальный образ"],
        ["mirror", "Скачать оригинальный образ с GitHub"],
      ],
      "official",
    );
    const basePath = input("/абсолютный/путь/к/официальному-образу.img");
    const basePathField = labelled("Файл в приватной папке на компьютере", basePath);
    basePathField.hidden = true;
    baseSource.on("change", () => {
      basePathField.hidden = baseSource.value !== "local";
    });
    const fields = (
      <div className="vm-create-form">
        <div className="vm-create-body">
        <Field label="Название VM" model={suffix} />
        <section className="vm-create-group">
          <h3>Ресурсы</h3>
          {allocation.view}
        </section>
        {initialEnvironment && <section className="vm-create-group">
          <h3>Регион, язык и время</h3>
          {initialEnvironment.view}
        </section>}
        {network&&<div className="vm-isolation-section vm-create-network">
          <h3>Сеть</h3>
          {network.view}
        </div>}
        {!supported && <p>Локальное SSH-управление недоступно в текущем Runtime.</p>}
        {present(m?.view)}
        {present(
          needsBase && baseSupported
            ? [
                <h3>Базовый образ Ubuntu</h3>,
                <p>
                  При первом создании Runtime подготовит закреплённый неизменённый образ Ubuntu. Загрузка
                  выполняется на компьютере из закреплённого релиза Ubuntu. Если он недоступен, выберите тот
                  же образ локально. GitHub-источник доступен только после публикации оригинальных образов.
                </p>,
                <Field label="Источник" model={baseSource} />,
                basePathField,
              ]
            : needsBase ? [<p>Нужен проверенный базовый образ Ubuntu.</p>] : [],
        )}
        </div>
        <div className="vm-create-footer">
        <Action
          run={async () => {
            const resources = allocation.get();
            const environment = initialEnvironment?.get();
            if (environment && !supported && Object.values(environment).some((v) => v !== "utc"))
              throw Error("Для применения выбранного окружения включите локальное SSH-управление.");
            const route=network?.get()||null;
            if(route && !(await session.ask("Создать VM с этим прокси? Используйте доверенный прокси. Прямое подключение останется заблокированным." + (route.credentials ? " Реквизиты хранятся на компьютере без шифрования, не передаются VM и не шифруются при передаче до прокси." : ""))))return;
            if (needsBase && baseSupported) {
              const source = baseSource.value,
                path = basePath.value.trim();
              if (source === "local" && !path.startsWith("/"))
                throw Error("Укажите абсолютный путь к оригинальному образу Ubuntu.");
              progress.content = "Подготовка и проверка образа Ubuntu…";
              const ready = await api(
                "qemu-base-prepare",
                "",
                source === "local"
                  ? {
                      source,
                      path,
                    }
                  : {
                      source,
                    },
              );
              if (ready.verified !== true || ready.image_ready !== true)
                throw Error("Не удалось подтвердить подготовку образа.");
              progress.content = "Создание VM…";
            }
            if (globalProjects() && !session.catalog.project_groups_active) {
              await api("project-groups-init");
            }
            const configured = !!environment && supported;
            const mountsForVm = selectedMounts();
            const requestedPaseo = paseoAutoSupported && supported && !route && mountsForVm.length === 0;
            const operation=configured ? "qemu-create-configured" : "qemu-create", name="lyra-qemu-"+suffix.value;
            const payload={
              ...resources,
              network: "offline",
              ...(supported
                ? {
                    ssh: true,
                  }
                : {}),
              projects: mountsForVm,
              ...(configured
                ? {
                    environment,
                  }
                : {}),
              ...(requestedPaseo
                ? {
                    paseo_first_boot: "auto",
                  }
                : {}),
            };
            // The Create action also authorizes the first start. The VM is
            // always created offline and a selected proxy must be persisted
            // and confirmed before any start request is issued.
            session.requireNoHostPlan();
            progress.content="Создание VM…";
            const findVm = data => (data?.qemu?.vms ?? data?.vms)?.find(vm=>vm.name===name);
            const created = await api(operation,name,payload);
            if(findVm(created)?.state!=="Stopped"){
              await load();
              throw Error("Не удалось подтвердить создание остановленной VM. Автозапуск не выполнен.");
            }
            const matchesSaved = vm => {
              const saved=vm?.preferences?.proxy;
              return route ? !!saved && saved.protocol===route.protocol && saved.proxy_port===route.proxy_port && saved.proxy_host===route.proxy_host && !!saved.authenticated===!!route.credentials : !saved;
            };
            if(route){
              progress.content="Сохранение прокси…";
              network.clear();
              try {await api("qemu-network-save",name,{route});}catch{}
            }
            // Read back current stopped state before starting, including when
            // the save receipt is uncertain. Never fall back to offline or
            // retry the save/start when the selected route is not confirmed.
            let current;
            try{current=findVm(await api("catalog"));}catch{}
            if(current?.state!=="Stopped"||!matchesSaved(current)){
              try{await load();}catch{}
              throw Error(route ? "VM создана. Не удалось подтвердить сохранение прокси; автозапуск не выполнен." : "VM создана. Не удалось подтвердить её настройки; автозапуск не выполнен.");
            }
            progress.content="Запуск VM…";
            try{await api("qemu-action",name,{action:"start"});}catch{}
            await load();
            if(findVm(session.catalog)?.state!=="Running")
              throw Error("VM создана, но запуск не подтверждён. Проверьте её состояние перед повторным запуском.");
            session.notice(route?"VM создана и запущена с сохранённым прокси.":"VM создана и запущена.");
          }}
          disabled={session.catalog.qemu.available === false}
          primary={true}
        >
          Создать
        </Action>
        </div>
      </div>
    );
    return fields;
  }
  function creationForm(editing,onEditingChange) {
    const empty=session.catalog.qemu.vms.length===0 && !(session.catalog.qemu.errors || []).length;
    const available=session.catalog.qemu.available!==false;
    return <VmCreation makeFields={creationFields} available={available} empty={empty} editing={editing} onEditingChange={onEditingChange} dependencyCard={!available&&(
      <Card className="vm-create-dependencies">
        <p>Не найдены зависимости для создания VM.</p>
        <Action run={()=>load("setup")} primary>Открыть настройку</Action>
      </Card>
    )}/>;
  }
  return { mounts, hw, creationForm };
}
