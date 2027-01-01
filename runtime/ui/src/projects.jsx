import { filters } from "./contracts.js";
import {
  useRuntime,
  Card,
  Field,
  Actions,
  Action,
  Stack,
  present,
  labelled,
  action,
  slot,
  input,
  options,
  projectIcon,
} from "./components.jsx";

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
    <select
      value={folder.mode}
      aria-label={"Доступ к " + (folder.root || "папке")}
      disabled={live || !folder.available}
      onChange={change}
    >
      <option value="read-only">Чтение</option>
      <option value="read-write">Чтение и запись</option>
    </select>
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
                      "Использовать эту подпапку как основную папку проекта? Доступ наследуется от родителя.",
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
    function bindFolderInspector(path, accessField, add, decision, id) {
      let seq = 0,
        timer;
      const revision = session.renderRevision;
      const reset = () => {
        seq++;
        clearTimeout(timer);
        accessField.hidden = false;
        add.disabled = folderBlocked(id);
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
            add.disabled = folderBlocked(id) || standaloneBlocked(checked, id);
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
            add.disabled = folderBlocked(id);
            decision.set();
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
                  "Подключить весь репозиторий с выбранными правами?",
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
                  "Подключить только эту папку, без Git и worktree?",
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
          ? "Добавить папку? Если она уже в проекте, станет общей с максимальным доступом."
          : liveCommon
            ? "Добавить эту новую общую папку для всех VM без перезапуска?"
            : "Добавить общую папку для всех VM? Если она уже подключена, будет сохранён максимальный доступ.",
      );
    }
    const common = session.catalog.common_folders || [];
    const commonBox = slot("div", {
        className: "project-inline common-folder-editor",
      }),
      commonPath = input("/путь/к/папке"),
      commonAccess = options(
        [
          ["read-only", "Чтение"],
          ["read-write", "Чтение и запись"],
        ],
        "read-only",
      ),
      commonDecision = slot("div", {});
    commonBox.hidden = true;
    const commonAccessField = labelled("Доступ", commonAccess),
      commonAdd = action(
        "Добавить общую папку",
        () => {
          commonInspector.reset();
          return addFolder(commonPath, commonAccess, null, commonDecision, commonAccessField, commonAdd);
        },
        folderBlocked(null),
        true,
      );
    const commonInspector = bindFolderInspector(
      commonPath,
      commonAccessField,
      commonAdd,
      commonDecision,
      null,
    );
    commonBox.extend(
      <Field label="Папка на компьютере" model={commonPath} />,
      <Actions>
        <Action
          run={async () => {
            commonPath.value = (await api("choose")).path;
            await commonInspector.inspect();
          }}
        >
          Выбрать каталог
        </Action>
        {present(commonAccessField)}
        {present(commonAdd)}
        <Action
          run={() => {
            commonBox.hidden = true;
            commonPath.value = "";
            commonInspector.reset();
          }}
        >
          Отмена
        </Action>
      </Actions>,
      commonDecision,
    );
    const commonRows = common.map((f) => {
      return (
        <div className="project-folder-row">
          <div className="project-folder-name">
            <strong>{f.root || "Недоступная папка"}</strong>
            <small>
              {f.overlapping_parent ? "Подпапка: " + f.overlapping_parent : f.target || "Общая папка"}
            </small>
          </div>
          {present(
            f.overlapping_parent ? (
              inherited(f.overlapping_parent_mode)
            ) : (
              <FolderAccess folder={f} live={live} />
            ),
          )}
          {projectIcon(
            "×",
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
      <Card>
        <div className="project-row project-heading">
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
        {present(commonRows)}
        {present(!commonRows.length ? [<p>Папки без привязки к проекту, доступные всем VM.</p>] : [])}
      </Card>
    );
    const createBox = slot("div", {
        className: "project-inline",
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
    const header = (
      <Stack>
        <div className="project-row project-heading">
          <h3>
            Мои проекты <small>{groups.length}</small>
          </h3>
          <span className="project-spacer" />
          {present(plus)}
        </div>
        {present(createBox)}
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
          !session.catalog.project_groups_active
            ? [
                <p>
                  При первом изменении доступ станет общим для всех VM. Сохраняются только права, которые уже
                  были у всех VM.
                </p>,
                <Action
                  run={() =>
                    applyGroup("project-groups-init", {}, "Применить единые настройки проектов ко всем VM?")
                  }
                  disabled={live}
                >
                  Применить общие настройки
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
        }),
        path = input("/путь/к/папке"),
        access = options(
          [
            ["read-only", "Чтение"],
            ["read-write", "Чтение и запись"],
          ],
          "read-only",
        ),
        decision = slot("div", {});
      folderBox.hidden = true;
      const accessField = labelled("Доступ", access),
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
        <Field label="Папка на компьютере" model={path} />,
        <Actions>
          <Action
            run={async () => {
              path.value = (await api("choose")).path;
              await inspector.inspect();
            }}
          >
            Выбрать каталог
          </Action>
          {present(accessField)}
          {present(add)}
          <Action
            run={() => {
              folderBox.hidden = true;
              path.value = "";
              inspector.reset();
            }}
          >
            Отмена
          </Action>
        </Actions>,
        decision,
      );
      const git = p.git_state || {},
        gitLabel = git.git
          ? "Git-репозиторий найден · " +
            (git.repository_writable ? "чтение и запись" : "чтение") +
            (git.owner_worktree ? " · worktree для остановленной VM" : "")
          : git.reason === "no-git"
            ? "Git не инициализирован"
            : git.reason === "root-outside"
              ? "Корень Git не подключён"
              : "Git недоступен";
      const gitRow = (
        <div className="project-row project-git-row">
          <p>{gitLabel}</p>
          <span className="project-spacer" />
          {present(
            git.can_init
              ? [
                  <Action
                    run={() =>
                      applyGroup(
                        "project-git-init",
                        {
                          id: p.id,
                        },
                        "Создать Git-репозиторий на Mac в рабочем каталоге? Вложенные репозитории и существующий Git не будут изменены.",
                      )
                    }
                  >
                    Инициализировать Git
                  </Action>,
                ]
              : [],
          )}
        </div>
      );
      const alias = p.working_dir?.alias ? (
        <div className="project-folder-row">
          <div className="project-folder-name">
            <strong>{p.working_dir.root}</strong>
            <small>{"Основная папка · " + p.working_dir.target}</small>
          </div>
          {inherited(p.working_dir.mode)}
          {projectIcon(
            "×",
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
      ) : null;
      const titleRow = (
        <div className="project-row project-heading">
          <h3>{p.name}</h3>
          {projectIcon(
            "✎",
            "Переименовать " + p.name,
            () => {
              renameBox.hidden = !renameBox.hidden;
            },
            live && !session.catalog.project_groups_active,
          )}
          {projectIcon(
            "×",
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
          {projectIcon(
            "⏻",
            p.enabled ? "Отключить проект для всех VM" : "Включить проект для всех VM",
            () =>
              applyGroup(
                "project-group-toggle",
                {
                  id: p.id,
                  enabled: !p.enabled,
                },
                (p.enabled ? "Отключить" : "Включить") + " проект для всех VM?",
              ),
            live || (!p.folders.length && !p.working_dir),
            p.enabled ? "enabled" : "",
          )}
        </div>
      );
      const rows = p.folders.map((f) => {
        return (
          <div className="project-folder-row">
            <div className="project-folder-name">
              <strong>{f.root || "Недоступная папка"}</strong>
              <small>
                {f.overlapping_parent
                  ? "Подпапка: " + f.overlapping_parent
                  : f.main
                    ? "Основная папка"
                    : f.target || "Дополнительная папка"}
              </small>
            </div>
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
            {projectIcon(
              "×",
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
        );
      });
      return (
        <Card>
          {titleRow}
          {present(renameBox)}
          {gitRow}
          {present(alias)}
          <div className="project-row project-subheading">
            <h4>Папки</h4>
            <span className="project-spacer" />
            {projectIcon(
              "+",
              "Добавить папку в " + p.name,
              () => {
                folderBox.hidden = !folderBox.hidden;
              },
              live,
            )}
          </div>
          {present(folderBox)}
          {present(rows)}
          {present(
            !rows.length && !p.working_dir ? [<p>Добавьте основную папку, чтобы включить проект.</p>] : [],
          )}
        </Card>
      );
    });
    const requested = imported && session.catalog.projects.find((p) => p.key === imported.context.project);
    return [
      commonCard,
      header,
      ...cards,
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
        <Field label="Каталог на компьютере" model={path} />
        <Actions>
          <Action
            run={async () => {
              path.value = (await api("choose")).path;
            }}
          >
            Выбрать каталог
          </Action>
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
