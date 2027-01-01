import { Preparation } from "./preparation.jsx";
import { checkedHostPaseo } from "./contracts.js";
import {
  Card,
  Field,
  Actions,
  Action,
  Fold,
  present,
  action,
  slot,
  input,
  options,
  area,
} from "./components.jsx";
export function paseoFeatures(session) {
  const { notice, api, load, render, ask } = session;
  function dispatchPanel(project) {
    const body = slot("div", {}),
      tasks = slot("div", {}),
      parent = input("ID родительской задачи");
    const request = (op, data = {}) =>
      api("dispatch-queue", "", {
        request: {
          op,
          project: project.key,
          ...data,
        },
      });
    async function refresh() {
      tasks.set();
      const { revision, scopes } = await request("scopes");
      body.set(
        <Actions>
          <Field label="ID родительской задачи" model={parent} />
          <Action
            run={async () => {
              const id = parent.value;
              if (!(await ask("Связать " + id + " с " + project.root + "?"))) return;
              await request("bind-parent", {
                parent: id,
                expected_revision: revision,
              });
              await refresh();
            }}
          >
            Связать с проектом
          </Action>
        </Actions>,
        ...scopes.map((s) => (
          <Action run={() => show(s)}>{s.parent + " · " + s.active_count + "/" + s.active_limit}</Action>
        )),
      );
    }
    async function show(s) {
      const scope = s.scope,
        { revision, tasks: rows } = await request("list", {
          scope,
        });
      const title = input("Название задачи"),
        prompt = area({}),
        level = options(
          ["low", "medium", "high", "max"].map((x) => [x, x]),
          "medium",
        );
      async function change(op, data, question) {
        if (!(await ask(project.root + " · " + s.parent + "\n" + question))) return;
        await request(op, {
          scope,
          expected_revision: revision,
          ...data,
        });
        tasks.set();
        await refresh();
        await show(s);
      }
      tasks.set(
        <h3>{s.parent}</h3>,
        <p>{"Ключ проекта · " + project.key}</p>,
        <p>{"Scope для Paseo · " + scope}</p>,
        ...rows.map((t) => (
          <Fold title={t.title + " · " + t.state}>
            <p>{t.id + " · " + t.reasoning}</p>
            <pre>{t.prompt}</pre>
            <p>{t.reported_summary || ""}</p>
            <Actions>
              {present(
                ["pending-handoff", "handoff-claimed"].includes(t.state)
                  ? [
                      <Action
                        run={() =>
                          change(
                            "cancel",
                            {
                              task: t.id,
                            },
                            "Отменить " + t.id + " в очереди? Это не остановит внешнее выполнение.",
                          )
                        }
                      >
                        Отменить в очереди
                      </Action>,
                    ]
                  : [],
              )}
              {present(
                t.state === "archived" ? null : (
                  <Action
                    run={() =>
                      change(
                        "archive",
                        {
                          task: t.id,
                        },
                        "Архивировать " + t.id + "?",
                      )
                    }
                  >
                    В архив
                  </Action>
                ),
              )}
            </Actions>
          </Fold>
        )),
        <Field label="Название" model={title} />,
        <Field label="Текст для передачи" model={prompt} />,
        <Field label="Уровень рассуждения" model={level} />,
        <Action
          run={() =>
            change(
              "create",
              {
                title: title.value,
                prompt: prompt.value,
                reasoning: level.value,
              },
              "Сохранить для передачи через Dispatch?\n" +
                title.value +
                " · " +
                level.value +
                "\n" +
                prompt.value,
            )
          }
        >
          Добавить в очередь
        </Action>,
      );
    }
    return (
      <Card>
        <h3>{"Dispatch · " + project.root}</h3>
        <p>
          Общая очередь с подключённым плагином Paseo. Runtime не запускает агентов. После конфликта обновите
          очередь вручную.
        </p>
        <Action run={refresh}>Обновить очередь</Action>
        {present(body)}
        {present(tasks)}
      </Card>
    );
  }
  function hostPaseoPanel() {
    const u = session.hostPaseo;
    if (!u)
      return (
        <Card>
          <h3>Paseo на компьютере</h3>
          <p>Состояние установки не подтверждено.</p>
          <Action run={() => load("paseo")}>Проверить установленный Paseo</Action>
        </Card>
      );
    const platform = {
      macos: "macOS",
      linux: "Linux",
      windows: "Windows",
      unsupported: "Неизвестная платформа",
    }[u.platform];
    if (!u.selection_supported)
      return (
        <Card>
          <h3>Paseo на компьютере</h3>
          <p>
            {platform +
              " · выбор установленного приложения пока не поддерживается. Этот шаг можно пропустить."}
          </p>
        </Card>
      );
    const kind = {
      "desktop-app": "Приложение",
      "npm-cli": "CLI",
    };
    const path = input("Абсолютный путь к приложению или CLI", u.selected?.path || "");
    const save = async (p) => {
      if (!p.trim().startsWith("/")) throw Error("Укажите абсолютный путь к установленному Paseo.");
      const saved = checkedHostPaseo(
        await api("paseo-host-select", "", {
          path: p.trim(),
        }),
      );
      if (saved?.selected?.state !== "selected") throw Error("Runtime не подтвердил выбор установки.");
      session.hostPaseo = saved;
      render();
      notice("Установка Paseo выбрана. Подключение не проверялось.");
    };
    const clear = async () => {
      const saved = checkedHostPaseo(await api("paseo-host-clear"));
      if (!saved || saved.selected !== null) throw Error("Runtime не подтвердил сброс выбора.");
      session.hostPaseo = saved;
      render();
      notice("Выбор Paseo сброшен. Само приложение не изменено.");
    };
    return (
      <Card>
        <h3>Paseo на компьютере</h3>
        <p>
          {platform +
            " · необязательный шаг. Выбор установленного приложения не запускает его и не подключает демон."}
        </p>
        {present(
          u.selected?.state === "selected"
            ? [
                <p>{"Выбрано: " + kind[u.selected.kind] + " · " + u.selected.version}</p>,
                <code className="path">{u.selected.path}</code>,
              ]
            : u.selected?.state === "invalid"
              ? [
                  <p>Выбранная установка больше не распознана. Укажите актуальный путь.</p>,
                  <code className="path">{u.selected.path}</code>,
                ]
              : [<p>Установка ещё не выбрана.</p>],
        )}
        {present(
          u.candidates.length
            ? [
                <h3>Найденные установки</h3>,
                ...u.candidates.map((c) => (
                  <div className="project">
                    <p>{kind[c.kind] + " · " + c.version}</p>
                    <code className="path">{c.path}</code>
                    <Action
                      run={() => save(c.path)}
                      disabled={u.selected?.state === "selected" && u.selected.path === c.path}
                    >
                      Использовать эту установку
                    </Action>
                  </div>
                )),
              ]
            : [<p>В стандартных каталогах установка не найдена. Можно указать путь вручную.</p>],
        )}
        <Field label="Путь к установленному Paseo" model={path} />
        <Actions>
          <Action run={() => save(path.value)} primary={true}>
            Сохранить путь
          </Action>
          <Action run={() => load("paseo")}>Проверить установленный Paseo</Action>
          {present(u.selected ? [<Action run={clear}>Очистить выбор</Action>] : [])}
        </Actions>
        <p>Подключение: не проверялось. Linux-пакеты в VM настраиваются отдельно.</p>
      </Card>
    );
  }
  function paseoPage() {
    const review = slot("div", {
      className: "stack",
    });
    const available = session.catalog.qemu.capabilities?.mcp_owner_plan === true;
    const hex = (v, n) => typeof v === "string" && v.length === n && /^[a-f0-9]+$/.test(v);
    async function form() {
      const data = await api("mcp-plan-catalog");
      if (
        data.invocation_supported !== false ||
        !Number.isSafeInteger(data.revision) ||
        data.revision < 0 ||
        !Array.isArray(data.servers)
      )
        throw Error("Некорректный каталог деклараций.");
      const declared = data.servers.filter(
        (s) =>
          s.enabled_intent === true &&
          s.invocation_supported === false &&
          Array.isArray(s.tools) &&
          s.tools.some((t) => t.permission === "unverified"),
      );
      const target = options(declared.map((s) => [s.id, s.name + " · " + s.id]));
      const tools = options([]),
        schema = slot("pre", {}),
        argumentsField = area({
          rows: 5,
          value: "{}",
          maxLength: 32768,
        });
      const result = slot("div", {
          className: "stack",
        }),
        ref = () => declared.find((s) => s.id === target.value)?.tools.find((t) => t.name === tools.value);
      function showSchema() {
        schema.content = ref() ? JSON.stringify(ref().inputSchema, null, 2) : "";
      }
      function chooseTools() {
        const rows = (declared.find((s) => s.id === target.value)?.tools || []).filter(
          (t) => t.permission === "unverified",
        );
        tools.set(...rows.map((t) => <option value={t.name}>{t.name}</option>));
        tools.value = rows[0]?.name || "";
        // The next select options commit after this change handler.
        schema.content = rows.length ? JSON.stringify(rows[0].inputSchema, null, 2) : "";
      }
      target.on("change", chooseTools);
      tools.on("change", showSchema);
      chooseTools();
      const prepare = action(
        "Проверить аргументы",
        async () => {
          result.set();
          const t = ref(),
            server = target.value,
            tool = tools.value;
          if (!t || !server || !tool) throw Error("Выберите декларацию инструмента.");
          if (new TextEncoder().encode(argumentsField.value).length > 32768)
            throw Error("Аргументы превышают 32 КиБ.");
          const p = await api("mcp-plan-call", "", {
            expected_revision: data.revision,
            server,
            tool,
            arguments_json: argumentsField.value,
          });
          if (
            p.state !== "awaiting-owner-review" ||
            typeof p.execution_supported !== "boolean" ||
            (p.execution_supported && !hex(p.endpoint_binding_sha256, 64)) ||
            !hex(p.ticket, 32) ||
            p.revision !== data.revision ||
            p.server !== server ||
            p.tool !== tool ||
            !hex(p.arguments_sha256, 64) ||
            !hex(p.declaration_sha256, 64) ||
            !hex(p.manifest_sha256, 64) ||
            typeof p.arguments_json !== "string" ||
            !Number.isSafeInteger(p.expires_in_seconds) ||
            p.expires_in_seconds <= 0
          )
            throw Error("Нативный план не подтверждён.");
          target.disabled = tools.disabled = argumentsField.disabled = prepare.disabled = true;
          const finish = async (action) => {
            if (
              action === "run" &&
              !(await ask(
                "Выполнить один раз " +
                  p.server +
                  " / " +
                  p.tool +
                  " через уже запущенный локальный MCP? Инструмент может иметь побочные эффекты.",
              ))
            )
              return;
            result.set(
              <p>{action === "run" ? "Отправляем разрешённый вызов…" : "Проверяем состояние плана…"}</p>,
            );
            try {
              const r = await api(
                action === "run"
                  ? "mcp-run-plan"
                  : action === "review"
                    ? "mcp-confirm-plan"
                    : "mcp-cancel-plan",
                "",
                {
                  ticket: p.ticket,
                },
              );
              if (action === "run") {
                if (
                  r.execution_supported !== true ||
                  r.revision !== p.revision ||
                  r.server !== p.server ||
                  r.tool !== p.tool ||
                  r.arguments_sha256 !== p.arguments_sha256 ||
                  !["completed", "tool-error", "outcome-unknown"].includes(r.state)
                )
                  throw Error("Результат MCP не подтверждён.");
                if (r.state === "outcome-unknown")
                  result.set(
                    <p>
                      Результат неизвестен. Инструмент мог выполниться. Не повторяйте вызов без отдельной
                      проверки.
                    </p>,
                  );
                else {
                  if (typeof r.result_json !== "string") throw Error("Результат MCP не подтверждён.");
                  result.set(
                    <h3>{r.state === "completed" ? "Ответ локального MCP" : "MCP вернул ошибку"}</h3>,
                    <pre>{r.result_json}</pre>,
                  );
                }
              } else {
                const confirm = action === "review";
                if (
                  r.execution_supported !== false ||
                  r.state !== (confirm ? "reviewed-not-executed" : "cancelled") ||
                  (confirm &&
                    (r.revision !== p.revision ||
                      r.server !== p.server ||
                      r.tool !== p.tool ||
                      r.arguments_sha256 !== p.arguments_sha256))
                )
                  throw Error("Статус проверки не получен.");
                result.set(<p>{confirm ? "План рассмотрен. Вызов не выполнялся." : "План отменён."}</p>);
              }
            } catch (e) {
              result.set(
                <p>
                  {action === "run"
                    ? "Результат вызова не подтверждён. Не повторяйте его автоматически."
                    : "Проверка не подтверждена. Создайте новый план."}
                </p>,
              );
              throw e;
            } finally {
              target.disabled = tools.disabled = argumentsField.disabled = prepare.disabled = false;
            }
          };
          result.set(
            <h3>Просмотр точного плана</h3>,
            <p>{p.server + " / " + p.tool}</p>,
            <p>
              {"План действует " +
                p.expires_in_seconds +
                " с. Просмотр не запускает инструмент и не выдаёт разрешение."}
            </p>,
            <p>
              {p.execution_supported
                ? "Локальный endpoint закреплён. Одноразовый вызов проверит живую декларацию перед отправкой."
                : "Локальный endpoint не подключён; возможен только просмотр."}
            </p>,
            <pre>{p.arguments_json}</pre>,
            <code>{"SHA-256 аргументов: " + p.arguments_sha256}</code>,
            <code>{"SHA-256 декларации: " + p.declaration_sha256}</code>,
            <Actions>
              <Action run={() => finish("cancel")}>Отменить план</Action>
              <Action run={() => finish("review")}>Подтвердить просмотр без запуска</Action>
              {present(
                p.execution_supported
                  ? [
                      <Action run={() => finish("run")} primary={true}>
                        Выполнить один раз
                      </Action>,
                    ]
                  : [],
              )}
            </Actions>,
          );
        },
        !declared.length,
        true,
      );
      review.set(
        <h3>Проверка декларации MCP</h3>,
        <p>
          Серверы должны быть зарегистрированы владельцем в каталоге Paseo и не отозваны. Не вводите секреты.
          План проверяет схему и фиксирует точные аргументы. Вызов возможен только после отдельного
          подтверждения владельца и только к уже запущенному локальному endpoint.
        </p>,
        ...(declared.length
          ? [
              <Field label="Декларация сервера" model={target} />,
              <Field label="Заявленный инструмент" model={tools} />,
              schema,
              <Field label="Аргументы JSON" model={argumentsField} />,
              prepare,
              result,
            ]
          : [<p>Нет включённых и не отозванных деклараций для проверки.</p>]),
      );
    }
    const guestSetup =
      session.catalog.qemu.capabilities?.onboarding === true
        ? [
            <Card>
              <h3>Paseo в виртуальной машине</h3>
              <p>
                Отдельный необязательный этап. Пакеты для гостевой системы не затрагивают установленный на
                компьютере Paseo.
              </p>
              {present(
                session.setup
                  ? [
                      <h3>Пакеты Paseo для Linux ARM64 · 0.22.4</h3>,
                      <p>
                        Кеш около 96 МБ, скачивается только по вашей команде. Доступен для подготовки в
                        изолированной VM; демон и аккаунты не запускаются.
                      </p>,
                      <Preparation />,
                    ]
                  : [
                      <p>Состояние кеша не подтверждено.</p>,
                      <Action run={() => load("paseo")}>Проверить настройки Paseo</Action>,
                    ],
              )}
              <Actions>
                <Action run={() => load("setup")}>Назад к настройке VM</Action>
                <Action
                  run={() => load("vms")}
                  disabled={
                    !(session.setup?.qemu && session.setup?.image_tool && session.setup?.ubuntu === "ready")
                  }
                  primary={true}
                >
                  Перейти к созданию VM
                </Action>
              </Actions>
            </Card>,
          ]
        : [];
    return [
      ...(session.catalog.qemu.capabilities?.paseo_host_selection === true ? [hostPaseoPanel()] : []),
      ...guestSetup,
      <Card>
        <h3>Автоматическая интеграция Paseo пока не подключена</h3>
        <p>
          Скиллы, MCP и разрешения агентов относятся к Paseo. Очередь Dispatch доступна для общих проектов.
        </p>
        <p>
          Проверить локальное SSH для поддерживаемой VM можно в её карточке. Подключение хоста к Paseo
          выполняется вручную штатной функцией Remote SSH; эта панель не запускает агент и не регистрирует
          хост.
        </p>
      </Card>,
      ...(session.catalog.qemu?.capabilities?.dispatch_queue
        ? session.catalog.projects.filter((p) => p.shared).map(dispatchPanel)
        : []),
      <Card>
        <h3>MCP: проверка плана владельцем</h3>
        <p>
          {available
            ? "Предварительная проверка аргументов. Одноразовый вызов доступен только для отдельно подключённого локального endpoint; сетевые серверы и запуск команд Runtime не поддерживает."
            : "Включите отдельный доверенный MCP-каталог Runtime для проверки деклараций."}
        </p>
        <Action run={form} disabled={!available}>
          Открыть проверку плана
        </Action>
        {present(review)}
      </Card>,
    ];
  }
  return { paseoPage };
}
