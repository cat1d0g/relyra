import { useId, useState, useLayoutEffect, useRef } from "react";
import { Icon } from "../relyra-design-system.jsx";
import { filters } from "./contracts.js";
import {
  useRuntime,
  useSnapshot,
  Card,
  Field,
  Actions,
  Action,
  Stack,
  present,
  action,
  slot,
  modalSlot,
  segmentedField,
  input,
  projectIcon,
  Glyph,
  MotionList,
} from "./components.jsx";

function FolderPicker({model, choose, label="Папка на компьютере"}) {
  return <div className="folder-path-row">
    <Field label={label} model={model}/>
    <Action className="folder-picker-button" title="Выбрать каталог" aria-label="Выбрать каталог" run={choose}>
      <Glyph name="projects"/>
    </Action>
  </div>;
}

function FirstFolderPlaceholder({folderBox, name, live}) {
  const {hidden} = useSnapshot(folderBox.state);
  if (!hidden) return null;
  return <Card className="empty project-first-folder" data-motion-key="first-folder">
    <Glyph name="projects"/>
    <h4>Нет папок</h4>
    <p>Первая папка станет основной папкой проекта.</p>
    <Action title={"Добавить папку в " + name} run={() => { folderBox.hidden = false; }} disabled={live}>
      <Glyph name="+"/> Добавить папку
    </Action>
  </Card>;
}

const folderDisplayName = root => root?.split(/[\\/]/).filter(Boolean).at(-1) || root || "Недоступная папка";

function FolderPaths({folderName,root,target,targetLabel="В Ubuntu",main=false}) {
  const [expanded,setExpanded]=useState(false), [overflow,setOverflow]=useState(false);
  const id=useId(), ref=useRef(null);
  useLayoutEffect(()=>{
    const node=ref.current;
    if(!node?.querySelectorAll || expanded)return;
    const measure=()=>setOverflow([...node.querySelectorAll("strong,.folder-path")].some(n=>n.scrollWidth>n.clientWidth+1));
    measure();
    const observer=typeof ResizeObserver==="function"?new ResizeObserver(measure):null;
    observer?.observe(node);
    return ()=>observer?.disconnect();
  },[folderName,root,target,main,expanded]);
  const canExpand=overflow||expanded;
  const content=<>
    <span className="folder-path-toggle">
      <span className="folder-mark"><Glyph name="projects"/></span>
      <strong title={root || folderName} dir="auto">{folderName}</strong>
      {main&&<span className="folder-main-badge">Основная папка</span>}
      {canExpand&&<Icon name="arrow"/>}
    </span>
    <span id={id} className="folder-path-details">
      {root && <span className="folder-location"><span className="folder-path-label">На компьютере</span><small className="folder-path" title={root} dir="auto">{root}</small></span>}
      <span className="folder-location"><span className="folder-path-label">{targetLabel}</span><small className="folder-path guest-folder-path" title={target} dir="auto">{target}</small></span>
    </span>
  </>;
  function toggle() {
    // Don't collapse a path when the user has just selected text for copying.
    const selection=window.getSelection?.();
    if(selection?.toString() && ref.current?.contains(selection.anchorNode))return;
    setExpanded(value=>!value);
  }
  return <div ref={ref} className={"project-folder-name"+(expanded?" paths-expanded":"")}>
    {canExpand ? <button type="button" className="folder-path-hitarea" aria-expanded={expanded} aria-controls={id}
      title={expanded?"Свернуть пути":"Показать полные пути"} onClick={toggle}>{content}</button>
      : <div className="folder-path-hitarea folder-path-static">{content}</div>}
  </div>;
}

function FolderAccess({ folder, project, live }) {
  const { act, apply } = useRuntime();
  function change({ target }) {
    const mode = target.value;
    target.value = folder.mode;
    if (mode === folder.mode) return;
    const question =
      "Изменить доступ для всех VM?\n" +
      folder.root +
      "\n" +
      (mode === "read-only" ? "Только чтение" : "Чтение и запись");
    return act(() =>
      apply(
        project ? "project-folder-mode" : "project-common-mode",
        "",
        {
          ...(project ? { id: project.id } : {}),
          key: folder.key,
          mode,
        },
        question,
      ),
    );
  }
  return (
    <div className="folder-access-select">
    <select
      value={folder.mode}
      aria-label={"Доступ к " + (folder.root || "папке")}
      disabled={live || !folder.available}
      onChange={change}
    >
      <option value="read-only">Чтение</option>
      <option value="read-write">Чтение и запись</option>
    </select>
    </div>
  );
}

export function projectsFeatures(session) {
  const { api, apply, globalProjects } = session;
  function groupProjectPage(imported = null) {
    const live = session.catalog.qemu.vms.some((v) => v.state !== "Stopped"),
      groups = session.catalog.project_groups;
    const liveCommon = live && session.catalog.live_common_folders?.ready === true;
    const folderBlocked = (id) => live && (!!id || !liveCommon);
    const standaloneBlocked = (checked, id) =>
      live && !id && (checked.registered !== false || !!checked.overlap);
    const liveCommonReason = session.catalog.live_common_folders?.reason;
    const applyGroup = (op, fields, question) => apply(op, "", fields, question);
    const firstFolderEnables = id => !!id && session.catalog.qemu.capabilities?.project_first_folder_enable === true &&
      groups.some(project => project.id === id && !project.folders.length && !project.working_dir);
    const enableNotice = id => firstFolderEnables(id) ? " Проект будет включён." : "";
    const folderAlreadyConnected = path => (session.catalog.common_folders || []).some(folder => folder.root === path) ||
      groups.some(project => project.folders.some(folder => folder.root === path));
    const accessLabel = (mode) =>
      mode === "read-write" ? "Чтение и запись" : mode === "read-only" ? "Чтение" : "Доступ родителя";
    const inherited = (mode) => <small>{"Наследуется: " + accessLabel(mode)}</small>;
    const showParent = (checked, id, decision) => {
      decision.set(
        <p>{"Подпапка уже подключённого каталога: " + checked.overlap.root}</p>,
        inherited(checked.overlap.mode),
        ...(id
          ? [
              <p>Можно использовать только как основную папку проекта без отдельного маунта.</p>,
              <Actions>
                <Action
                  run={() =>
                    applyGroup(
                      "project-working-dir",
                      {
                        id,
                        path: checked.path,
                      },
                      "Использовать эту подпапку как основную папку проекта? Доступ наследуется от родителя." + enableNotice(id),
                    )
                  }
                  disabled={live}
                  primary={true}
                >
                  Сделать основной папкой
                </Action>
              </Actions>,
            ]
          : []),
      );
    };
    // Update on directory picker and typed paths; final add always rechecks
    // canonical paths on Runtime before showing decisions or changing state.
    function bindFolderInspector(path, accessField, add, decision, id, requireValidated=false) {
      let seq = 0,
        timer, verified=null;
      const revision = session.renderRevision;
      const reset = () => {
        seq++;
        verified=null;
        clearTimeout(timer);
        accessField.hidden = false;
        add.disabled = requireValidated || folderBlocked(id);
        decision.set();
      };
      const inspect = async () => {
        if (revision !== session.renderRevision) return;
        const value = path.value,
          request = ++seq;
        clearTimeout(timer);
        if (!value.trim()) {
          reset();
          return;
        }
        if(requireValidated && verified===value && !add.disabled) return;
        if(requireValidated) add.disabled=true;
        try {
          const checked = await api("project-folder-inspect", "", {
            path: value,
          });
          if (request !== seq || revision !== session.renderRevision || path.value !== value) return;
          if (checked.overlap?.kind === "parent") {
            accessField.hidden = true;
            add.disabled = true;
            showParent(checked, id, decision);
          } else {
            accessField.hidden = false;
            add.disabled = folderBlocked(id) || standaloneBlocked(checked, id) || (requireValidated && checked.overlap?.kind==="child");
            verified=add.disabled?null:value;
            decision.set();
            if (checked.overlap?.kind === "child")
              decision.extend(<p>{"Внутри папки уже подключён каталог: " + checked.overlap.root}</p>);
            else if (live && !id && checked.registered !== false)
              decision.extend(
                <p>Эта папка уже зарегистрирована. Остановите VM для объединения или изменения прав.</p>,
              );
          }
        } catch (e) {
          if (request === seq && revision === session.renderRevision && path.value === value) {
            accessField.hidden = false;
            verified=null;
            add.disabled = requireValidated || folderBlocked(id);
            decision.set(...(requireValidated?[<p role="status">Каталог не найден или недоступен.</p>]:[]));
          }
        }
      };
      path.on("input", () => {
        reset();
        timer = setTimeout(inspect, 250);
      });
      path.on("change", inspect);
      return {
        inspect,
        reset,
      };
    }
    async function addFolder(path, access, id, decision, accessField, add) {
      const checked = await api("project-folder-inspect", "", {
        path: path.value,
      });
      const op = id ? "project-folder-add" : "project-common-add",
        base = {
          ...(id
            ? {
                id,
              }
            : {}),
          mode: access.value,
        };
      if (checked.overlap?.kind === "parent") {
        accessField.hidden = true;
        add.disabled = true;
        showParent(checked, id, decision);
        return;
      }
      if (checked.overlap?.kind === "child")
        throw Error(
          "Внутри папки уже подключён каталог: " + checked.overlap.root + ". Сначала уберите пересечение.",
        );
      if (folderBlocked(id) || standaloneBlocked(checked, id))
        throw Error("Остановите VM для объединения папок или изменения доступа.");
      if (checked.git_root && checked.git_root !== checked.path) {
        decision.set(
          <p>{"Корень Git: " + checked.git_root}</p>,
          <p>Выберите весь репозиторий или только эту подпапку без Git.</p>,
          <Actions>
            <Action
              run={() =>
                applyGroup(
                  op,
                  {
                    ...base,
                    path: checked.git_root,
                    ...(id
                      ? {
                          working_path: checked.path,
                        }
                      : {}),
                  },
                  "Подключить весь репозиторий с выбранными правами?" + (folderAlreadyConnected(checked.git_root) ? "" : enableNotice(id)),
                )
              }
              disabled={
                folderBlocked(id) ||
                (live && !id && (checked.git_root_registered !== false || checked.git_root_overlap !== false))
              }
              primary={true}
            >
              Весь репозиторий
            </Action>
            <Action
              run={() =>
                applyGroup(
                  op,
                  {
                    ...base,
                    path: checked.path,
                    allow_partial_git: true,
                  },
                  "Подключить только эту папку, без Git и worktree?" + (folderAlreadyConnected(checked.path) ? "" : enableNotice(id)),
                )
              }
              disabled={folderBlocked(id)}
            >
              Только подпапку (без Git)
            </Action>
            <Action run={() => decision.set()}>Отмена</Action>
          </Actions>,
        );
        return;
      }
      await applyGroup(
        op,
        {
          ...base,
          path: checked.path,
        },
        id
          ? folderAlreadyConnected(checked.path)
            ? "Эта папка уже подключена. Сделать её общей для всех VM?"
            : "Добавить папку в проект?" + enableNotice(id)
          : liveCommon
            ? "Добавить общую папку для всех VM без перезапуска?"
            : "Добавить общую папку для всех VM?",
      );
    }
    const common = session.catalog.common_folders || [];
    const dismissCommon=()=> {
      commonBox.hidden=true;
      commonPath.value="";
      commonInspector.reset();
    };
    const commonBox = modalSlot("Добавить общую папку","project-inline common-folder-editor",dismissCommon),
      commonPath = input("/путь/к/папке"),
      commonAccess = segmentedField("Доступ", [
        ["read-only", "Только чтение"],
        ["read-write", "Чтение и запись"],
      ], "read-only"),
      commonDecision = slot("div", {});
    commonBox.hidden = true;
    const commonAccessField = commonAccess,
      commonAdd = action(
        "Добавить общую папку",
        () => {
          commonDecision.set();
          return addFolder(commonPath, commonAccess, null, commonDecision, commonAccessField, commonAdd);
        },
        true,
        true,
      );
    const commonInspector = bindFolderInspector(
      commonPath,
      commonAccessField,
      commonAdd,
      commonDecision,
      null,
      true,
    );
    commonBox.extend(
      <FolderPicker model={commonPath} choose={async () => {
        commonPath.value = (await api("choose")).path;
        await commonInspector.inspect();
      }}/>,
      present(commonAccessField),
      commonDecision,
      <Actions>
        <Action run={dismissCommon}>Отмена</Action>
        {present(commonAdd)}
      </Actions>,
    );
    function openFolder(f) {
      return projectIcon("open", "Открыть папку на компьютере", async () => {
        if(session.catalog.qemu.capabilities?.project_folder_open){
          const result=await api("project-folder-open","",{key:f.key});
          if(result.state!=="opened")throw Error("Runtime не подтвердил открытие папки.");
        }else{
          session.notice("Открытие папки станет доступно после обновления Runtime.");
        }
      }, !f.available || !f.root);
    }
    const commonRows = common.map((f) => {
      const folderName=folderDisplayName(f.root);
      const target=f.overlapping_parent || f.target || "Не подключена";
      return (
        <div className="project-folder-row common-folder-row" data-motion-key={f.key} key={f.key}>
          <FolderPaths folderName={folderName} root={f.root} target={target} targetLabel={f.overlapping_parent ? "Родительская папка" : "В Ubuntu"}/>
          {present(
            f.overlapping_parent ? (
              inherited(f.overlapping_parent_mode)
            ) : (
              <FolderAccess folder={f} live={live} />
            ),
          )}
          {openFolder(f)}
          {projectIcon(
            "trash",
            "Убрать общую папку",
            () =>
              applyGroup(
                "project-common-remove",
                {
                  key: f.key,
                },
                "Убрать общую папку из relyra для всех VM? Файлы останутся на компьютере.",
              ),
            live && (!liveCommon || f.live_removable !== true),
            "danger",
          )}
        </div>
      );
    });
    const commonCard = (
      <Stack>
        <div className="project-row project-heading section-heading">
          <h3>Общие папки</h3>
          <span className="project-spacer" />
          {projectIcon(
            "+",
            "Добавить общую папку",
            () => {
              commonBox.hidden = !commonBox.hidden;
            },
            folderBlocked(null),
          )}
        </div>
        <Card className="common-folders-card">
        {present(
          live
            ? [
                <p>
                  {liveCommon
                    ? "Новые отдельные общие папки можно добавлять и удалять без перезапуска. Изменение прав и объединение требуют остановки VM."
                    : liveCommonReason === "guest-update"
                      ? "Для горячих общих папок обновите гостевую службу и перезапустите VM."
                      : "Горячие изменения общих папок пока недоступны. Проверьте готовность VM или остановите их."}
                </p>,
              ]
            : [],
        )}
        {present(commonBox)}
        <MotionList resize items={commonRows} empty={
          <Card className="empty common-folders-empty" data-motion-key="empty-common">
            <Glyph name="projects"/>
            <h4>Пока нет общих папок</h4>
            <p>Добавленные папки будут доступны всем VM.</p>
          </Card>
        }/>
        </Card>
      </Stack>
    );
    const createBox = slot("div", {
        className: "project-inline",
        "data-motion-key":"create-project",
      }),
      createName = input("Название проекта");
    const plus = projectIcon("+", "Создать проект", () => {
      createBox.hidden = !createBox.hidden;
    });
    createBox.hidden = true;
    createBox.extend(
      <Actions>
        <Field label="Название проекта" model={createName} />
        <Action
          run={() =>
            applyGroup("project-group-create", {
              title: createName.value.trim(),
            })
          }
          disabled={live && !session.catalog.project_groups_active}
          primary={true}
        >
          Создать
        </Action>
        <Action
          run={() => {
            createBox.hidden = true;
            createName.value = "";
          }}
        >
          Отмена
        </Action>
      </Actions>,
    );
    // A blank catalog has no old grants to migrate. Creating its first
    // project/folder initializes the grouped registry through the native API.
    const needsLegacyMigration = !session.catalog.project_groups_active &&
      (groups.length > 0 || session.catalog.projects.length > 0 ||
       (session.catalog.common_folders?.length ?? 0) > 0 ||
       (session.catalog.qemu.errors?.length ?? 0) > 0);
    const header = (
      <Stack data-motion-key="projects-header" key="projects-header">
        <div className="project-row project-heading section-heading">
          <h3>
            Мои проекты <small>{groups.length}</small>
          </h3>
          <span className="project-spacer" />
          {present(plus)}
        </div>
        <MotionList resize items={[createBox]} className="project-header-motion"/>
        {present(live ? [<p>Чтобы изменить доступ к папкам проекта, остановите все VM.</p>] : [])}
        {present(
          session.catalog.project_groups_overlap
            ? [
                <p>
                  Есть пересекающиеся маунты. Перед запуском уберите вложенный маунт или используйте его как
                  рабочий каталог.
                </p>,
              ]
            : [],
        )}
        {present(
          needsLegacyMigration
            ? [
                <p>
                  Есть настройки из старой версии. При переходе сохранятся только права доступа, общие для всех VM.
                </p>,
                <Action
                  run={() =>
                    applyGroup("project-groups-init", {}, "Перенести старые настройки проектов? Будут сохранены только общие права доступа.")
                  }
                  disabled={live}
                >
                  Перенести старые настройки
                </Action>,
              ]
            : [],
        )}
        {present(
          session.catalog.project_groups_active && session.catalog.project_groups_synced === false
            ? [
                <p>Настройки общих папок ещё не синхронизированы.</p>,
                <Action
                  run={() =>
                    applyGroup("project-groups-sync", {}, "Применить сохранённые настройки ко всем VM?")
                  }
                  disabled={live}
                >
                  Синхронизировать
                </Action>,
              ]
            : [],
        )}
      </Stack>
    );
    const cards = groups.map((p) => {
      const renameBox = slot("div", {
          className: "project-inline",
          "data-motion-key":"rename",
        }),
        newName = input("Название проекта", p.name);
      renameBox.hidden = true;
      renameBox.extend(
        <Actions>
          <Field label="Новое название" model={newName} />
          <Action
            run={() =>
              applyGroup(
                "project-group-rename",
                {
                  id: p.id,
                  title: newName.value.trim(),
                },
                "Переименовать проект «" + p.name + "» в «" + newName.value.trim() + "»?",
              )
            }
            disabled={live && !session.catalog.project_groups_active}
            primary={true}
          >
            Сохранить
          </Action>
          <Action
            run={() => {
              renameBox.hidden = true;
              newName.value = p.name;
            }}
          >
            Отмена
          </Action>
        </Actions>,
      );
      const folderBox = slot("div", {
          className: "project-inline",
          "data-motion-key":"folder-editor",
        }),
        path = input("/путь/к/папке"),
        access = segmentedField("Доступ", [
          ["read-only", "Только чтение"],
          ["read-write", "Чтение и запись"],
        ], "read-only"),
        decision = slot("div", {});
      folderBox.hidden = true;
      const accessField = access,
        add = action(
          "Добавить",
          () => {
            inspector.reset();
            return addFolder(path, access, p.id, decision, accessField, add);
          },
          live,
          true,
        );
      const inspector = bindFolderInspector(path, accessField, add, decision, p.id);
      folderBox.extend(
        <FolderPicker model={path} choose={async () => {
          path.value = (await api("choose")).path;
          await inspector.inspect();
        }}/>,
        present(accessField),
        decision,
        <div className="folder-editor-actions actions">
          <Action run={() => {
            folderBox.hidden = true;
            path.value = "";
            inspector.reset();
          }}>Отмена</Action>
          {present(add)}
        </div>,
      );
      const emptyProject = !p.folders.length && !p.working_dir;
      const git = p.git_state || {},
        gitLabel = git.git
          ? "Git-репозиторий найден · " +
            (git.repository_writable ? "чтение и запись" : "чтение") +
            (git.owner_worktree ? " · worktree для остановленной VM" : "")
          : git.reason === "no-git"
            ? "Нет Git-репозитория"
            : git.reason === "root-outside"
              ? "Корень Git не подключён"
              : "Git не проверен";
      const gitRow = git.can_init ? (
        <Action className="project-git-init" title="Инициализировать Git" aria-label="Настроить Git"
          run={() => applyGroup("project-git-init", {id:p.id},
            "Создать Git-репозиторий на Mac в рабочем каталоге? Вложенные репозитории и существующий Git не будут изменены.")}>
          <Glyph name="git"/><span>Настроить Git</span>
        </Action>
      ) : <div className="project-git-status" title={gitLabel} aria-label={gitLabel}><span className="git-status-icon"><Glyph name="git"/></span><span>{gitLabel}</span></div>;
      const alias = p.working_dir?.alias ? (
        <div className="project-folder-row project-mounted-row" data-motion-key="working-alias" key="working-alias">
          <FolderPaths folderName={folderDisplayName(p.working_dir.root)} root={p.working_dir.root} target={p.working_dir.target || "Не подключена"} main/>
          <div className="project-folder-actions">
          {inherited(p.working_dir.mode)}
          {projectIcon(
            "trash",
            "Убрать рабочий каталог",
            () =>
              applyGroup(
                "project-working-clear",
                {
                  id: p.id,
                },
                "Убрать логический рабочий каталог? Маунт останется.",
              ),
            live,
            "danger",
          )}
          </div>
        </div>
      ) : null;
      const titleRow = (
        <div className="project-row project-heading project-card-heading" data-motion-key="title" key="title">
          <h3 className="project-title" title={p.name}>{p.name}</h3>
          {projectIcon(
            "✎",
            "Переименовать " + p.name,
            () => {
              renameBox.hidden = !renameBox.hidden;
            },
            live && !session.catalog.project_groups_active,
          )}
          {projectIcon(
            "trash",
            "Удалить " + p.name,
            () =>
              applyGroup(
                "project-group-remove",
                {
                  id: p.id,
                },
                "Удалить проект «" + p.name + "» из relyra? Исходные папки останутся на компьютере.",
              ),
            live,
            "danger",
          )}
          <span className="project-spacer" />
          {!emptyProject && gitRow}
          <Action className={"vm-power-switch project-switch" + (p.enabled ? " on" : "")}
            role="switch" aria-checked={String(p.enabled)}
            aria-label={p.enabled ? "Отключить проект для всех VM" : "Включить проект для всех VM"}
            title={p.enabled ? "Отключить проект для всех VM" : "Включить проект для всех VM"}
            disabled={live || emptyProject}
            run={() => applyGroup("project-group-toggle", {id:p.id, enabled:!p.enabled},
              (p.enabled ? "Отключить" : "Включить") + " проект для всех VM?") }>
            <span className="vm-switch-track"><span className="vm-switch-thumb"/></span>
          </Action>
        </div>
      );
      const rows = p.folders.map((f) => {
        return (
          <div className="project-folder-row project-mounted-row" data-motion-key={f.key} key={f.key}>
            <FolderPaths folderName={folderDisplayName(f.root)} root={f.root} target={f.target || "Не подключена"} main={f.main}/>
            {f.overlapping_parent && <small className="folder-parent-note">{"Подпапка: " + f.overlapping_parent}</small>}
            <div className="project-folder-actions">
            {present(
              f.overlapping_parent ? (
                inherited(f.overlapping_parent_mode)
              ) : (
                <FolderAccess folder={f} live={live} project={p} />
              ),
            )}
            {present(
              f.overlapping_parent
                ? [
                    projectIcon(
                      "↳",
                      "Сделать основной папкой без отдельного маунта",
                      () =>
                        applyGroup(
                          "project-folder-as-working",
                          {
                            id: p.id,
                            key: f.key,
                          },
                          "Убрать отдельный маунт и использовать папку внутри родительского каталога как рабочую? Права будут наследоваться от родителя.",
                        ),
                      live || !f.available,
                    ),
                  ]
                : [],
            )}
            {present(
              !f.main && !f.overlapping_parent
                ? [
                    projectIcon(
                      "↑",
                      "Сделать основной",
                      () =>
                        applyGroup(
                          "project-folder-main",
                          {
                            id: p.id,
                            key: f.key,
                          },
                          "Сделать эту папку основной?",
                        ),
                      live || !f.available,
                    ),
                  ]
                : [],
            )}
            {openFolder(f)}
            {projectIcon(
              "trash",
              "Убрать папку",
              () =>
                applyGroup(
                  "project-folder-remove",
                  {
                    id: p.id,
                    key: f.key,
                  },
                  "Убрать папку из проекта? Файлы останутся на компьютере.",
                ),
              live,
              "danger",
            )}
            </div>
          </div>
        );
      });
      const folderHeading = <div className="project-row project-subheading section-heading" data-motion-key="folder-heading" key="folder-heading">
        <h4>Папки</h4>
        {projectIcon("+", "Добавить папку в " + p.name, () => { folderBox.hidden = !folderBox.hidden; }, live)}
      </div>;
      return <Card data-motion-key={p.id} key={p.id} className="group-project-card">
        <MotionList resize items={[
          titleRow, renameBox,
          emptyProject ? <FirstFolderPlaceholder key="first-folder" folderBox={folderBox} name={p.name} live={live}/> : folderHeading,
          folderBox, ...(!emptyProject && alias ? [alias] : []), ...rows,
        ]}/>
      </Card>;
    });
    const requested = imported && session.catalog.projects.find((p) => p.key === imported.context.project);
    return [
      commonCard,
      header,
      ...(cards.length ? cards : [<Card className="empty project-empty" data-motion-key="empty-projects" key="empty-projects">
        <Glyph name="projects"/>
        <h3>Пока нет проектов</h3>
        <p>Нажмите «+» рядом с заголовком «Мои проекты», чтобы добавить первый проект.</p>
      </Card>]),
      ...(requested
        ? [
            <Card>
              <h3>Запрос Host Shell</h3>
              {session.commandPanel(requested, imported)}
            </Card>,
          ]
        : []),
    ];
  }
  function projectPage(imported = null) {
    if (globalProjects()) return groupProjectPage(imported);
    const path = input("/полный/путь/к/проекту");
    const rows = session.catalog.projects.map((p) => {
      const preview = slot("div", {}),
        rows = Object.entries(p.sessions || {});
      return (
        <Card>
          <h3>{p.root}</h3>
          <p>{p.shared ? "Разрешён выбор для VM" : "Недоступен для подключения к VM"}</p>
          {rows.map(([name, m]) => (
            <p>{name + " · " + m.mode + " · " + (m.mounted ? "подключён" : "в настройках")}</p>
          ))}
          <Actions>
            <Action
              run={() =>
                apply("share-project", "", {
                  project: p.key,
                  shared: !p.shared,
                })
              }
            >
              {present(p.shared ? "Отозвать общий доступ" : "Разрешить для VM")}
            </Action>
            <Action
              run={async () => {
                const r = await api("preview-share", "", {
                  project: p.key,
                  filters: filters(),
                });
                preview.set(<h3>{"Доступных файлов: " + r.count}</h3>, <pre>{r.files.join("\n")}</pre>);
              }}
            >
              Предпросмотр файлов
            </Action>
            <Action
              run={() =>
                apply(
                  "remove",
                  "",
                  {
                    project: p.key,
                  },
                  "Убрать проект из пула? Исходные файлы останутся.",
                )
              }
            >
              Убрать из пула
            </Action>
          </Actions>
          {present(preview)}
          {session.deferredBuildPanel(p)}
          {session.toolchainPanel(p)}
          {session.commandPanel(p, imported)}
        </Card>
      );
    });
    const buildStatus = (
      <Card>
        <h3>Локальная сборка и тестирование</h3>
        <p>
          {session.catalog.qemu?.capabilities?.build_plan === true
            ? "Можно проверить версию Rust и типы явно выбранных модулей без сторонних зависимостей. Cargo, тесты и программа проекта не запускаются."
            : "Планирование отключено. Для включения: LYRA_RUST_BUILD_PLAN=1 при запуске Runtime. Запуск кода пока недоступен."}
        </p>
      </Card>
    );
    return [
      buildStatus,
      <Card>
        <h3>Добавить папку</h3>
        <p>Папка появится в пуле. Доступ VM разрешается отдельно.</p>
        <FolderPicker label="Каталог на компьютере" model={path} choose={async () => {
          path.value = (await api("choose")).path;
        }}/>
        <Actions>
          <Action
            run={() =>
              apply("add", "", {
                path: path.value,
              })
            }
            primary={true}
          >
            Добавить в пул
          </Action>
        </Actions>
      </Card>,
      ...rows,
    ];
  }
  return { projectPage };
}
