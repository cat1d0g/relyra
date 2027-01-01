import {
  checkProposal,
  checkDiagnostics,
  hostDraftExact,
  proposalSteps,
  parseHostShellProposal,
  inboxHex,
  inboxSource,
  sameInboxSource,
  hostShellInboxView,
  exact,
  vmShellProposalView,
  vmProposalContext,
  validOwnerText,
  ownerOutputExcerpt,
} from "./contracts.js";
import {
  Card,
  Field,
  Actions,
  Action,
  Fold,
  present,
  action,
  control,
  feedbackText,
  slot,
  input,
  options,
  area,
} from "./components.jsx";
export function hostFeatures(session) {
  const { requireNoHostPlan, act, notice, api, render, ask } = session;
  function commandPanel(project, imported = null) {
    if (!session.catalog.qemu?.capabilities?.host_command) return null;
    const program = input("/bin/cat", "/bin/cat"),
      args = area({
        value: '["input0"]',
      }),
      inputs = area({}),
      review = slot("div", {}),
      result = slot("div", {}),
      permissions = slot("div", {});
    const call = (op, fields = {}) =>
      api("host-command-" + op, "", {
        project: project.key,
        ...fields,
      });
    let hasPreparedTicket = false,
      vmSource = null,
      resultVersion = 0;
    const panelRevision = session.renderRevision;
    const rows = [
        {
          program,
          args,
          inputs,
        },
      ],
      extra = slot("div", {
        className: "stack",
      });
    const add = action("Добавить шаг", () => {
      requireNoHostPlan();
      if (rows.length >= 6) return;
      const n = rows.length + 1;
      rows.push({
        program: input("Программа шага " + n),
        args: area({
          value: "[]",
        }),
        inputs: area({}),
      });
      vmSource = null;
      refreshSteps();
    });
    function refreshSteps() {
      resultVersion++;
      review.set();
      result.set();
      add.disabled = rows.length >= 6;
      extra.reconcile(
        ...rows.slice(1).map((row, i) => {
          const n = i + 2;
          return (
            <Card key={row.program.id}>
              <h3>{"Шаг " + n}</h3>
              <Field label="Программа или путь" model={row.program} />
              <Field label="Аргументы JSON" model={row.args} />
              <Field label="Входы по одному на строку" model={row.inputs} />
              <Actions>
                {rows.slice(0, n - 1).map((_, k) => (
                  <Action
                    key={k}
                    run={() => {
                      requireNoHostPlan();
                      const lines = row.inputs.value.split("\n").filter(Boolean);
                      const ref = "step:" + (k + 1);
                      if (!lines.includes(ref)) lines.push(ref);
                      row.inputs.value = lines.join("\n");
                      review.set(
                        <p>
                          {"Шаг " +
                            n +
                            " получит " +
                            ref +
                            " как input" +
                            lines.indexOf(ref) +
                            ". Укажите это имя в аргументах."}
                        </p>,
                      );
                    }}
                  >
                    {"Взять stdout шага " + (k + 1)}
                  </Action>
                ))}
              </Actions>
              {present(
                n === rows.length
                  ? [
                      <Action
                        run={() => {
                          requireNoHostPlan();
                          rows.pop();
                          refreshSteps();
                        }}
                      >
                        Убрать последний шаг
                      </Action>,
                    ]
                  : [],
              )}
            </Card>
          );
        }),
      );
    }
    function readRows() {
      return rows.map(({ program, args, inputs }, i) => {
        let argv;
        try {
          argv = JSON.parse(args.value);
        } catch {}
        if (!program.value || !Array.isArray(argv) || !argv.every((a) => typeof a === "string"))
          throw Error("Шаг " + (i + 1) + ". Укажите программу и массив строк JSON для аргументов.");
        return {
          program: program.value,
          args: argv,
          inputs: inputs.value.split("\n").filter(Boolean),
        };
      });
    }
    const draft = area({
      placeholder: "JSON запроса host_shell_request из Paseo",
    });
    async function importDraft() {
      if (hasPreparedTicket) throw Error("Сначала отмените или завершите текущий подтверждаемый план.");
      const p = parseHostShellProposal(draft.value);
      if (!p) throw Error("Некорректный запрос Host Shell. Запуска не было.");
      // The copied agent/VM workspace path is informational, not an authority
      // or automatic project mapping. The owner selects the concrete root.
      if (
        !(await ask(
          "Непроверенный запрос из чата " +
            p.source.agent +
            " · workspace " +
            p.source.workspace +
            "\nПуть агента: " +
            p.source.cwd +
            "\nВыбранный проект Runtime: " +
            project.root +
            "\nЗагрузить только поля команды в этот проект без запуска и выдачи прав?",
        ))
      )
        return;
      fillDraft(p);
    }
    function fillDraft(p) {
      rows.splice(1);
      const steps = proposalSteps(p.spec);
      for (const [i, step] of steps.entries()) {
        if (i > 0)
          rows.push({
            program: input("Программа шага " + (i + 1)),
            args: area({}),
            inputs: area({}),
          });
        rows[i].program.value = step.program;
        rows[i].args.value = JSON.stringify(step.args);
        rows[i].inputs.value = step.inputs.join("\n");
      }
      refreshSteps();
      vmSource = null;
      review.set(
        <p>
          Запрос загружен, но не проверен. Сверьте проект, команду и входы. Подготовьте новый план и
          подтвердите отдельно.
        </p>,
      );
      result.set();
    }
    function inboxPanel() {
      if (session.catalog.qemu?.capabilities?.host_shell_proposal_inbox !== true) return null;
      if (!project.shared)
        return (
          <Fold title="Локальные запросы Host Shell">
            <p>
              Очередь доступна только для проекта с отдельно разрешённым shared-доступом. Разрешение проекта
              автоматически не выдаётся.
            </p>
          </Fold>
        );
      const agent = input("Agent ID"),
        workspace = input("Workspace ID"),
        cwd = control("input", {
          type: "text",
          value: project.root,
          readOnly: true,
        }),
        rows = slot("div", {
          className: "stack",
        }),
        feedback = slot("div", {});
      const callInbox = (op, fields = {}) =>
        api("shell-proposal-inbox", "", {
          request: {
            op,
            project: project.key,
            ...fields,
          },
        });
      const sourceText = (s) =>
        "Agent ID: " + s.agent + "\nWorkspace ID: " + s.workspace + "\nФизический cwd: " + s.cwd;
      const ack = (r, status) =>
        hostDraftExact(r, ["status", "execution_supported"]) &&
        r.status === status &&
        r.execution_supported === false;
      async function refreshInbox() {
        rows.set();
        const scopes = hostShellInboxView(await callInbox("list"), project);
        if (!scopes)
          throw Error("Некорректный список локальных запросов. Загрузка и подтверждение недоступны.");
        for (const row of scopes)
          rows.extend(
            <Card>
              <h3>Связка локального источника</h3>
              <p>{sourceText(row.source)}</p>
              <p>{"Scope ID: " + row.scope}</p>
              <p>
                {"Ожидают: " + row.requests.length + "/4 · оставшиеся уникальные запросы: " + row.remaining}
              </p>
              <Action
                run={async () => {
                  if (
                    !(await ask(
                      sourceText(row.source) +
                        "\nScope: " +
                        row.scope +
                        "\nОтозвать связку и удалить её ожидающие запросы? Уже загруженные поля и отдельные планы не отменяются.",
                    ))
                  )
                    return;
                  rows.set();
                  feedback.set();
                  if (
                    !ack(
                      await callInbox("revoke", {
                        scope: row.scope,
                      }),
                      "revoked",
                    )
                  )
                    throw Error("Отзыв не подтверждён. Обновите список, без автоматического повтора.");
                  feedback.set(<p>Связка отозвана. Это не остановка команды.</p>);
                  await refreshInbox();
                }}
              >
                Отозвать связку
              </Action>
              {row.requests.map((entry) => (
                <Card key={entry.request_id}>
                  <h3>Запрос · в очереди</h3>
                  <p>{"Request ID: " + entry.request_id}</p>
                  <pre>{JSON.stringify(entry.proposal.spec, null, 2)}</pre>
                  <Actions>
                    <Action
                      run={async () => {
                        if (hasPreparedTicket)
                          throw Error("Сначала отмените или завершите текущий подтверждаемый план.");
                        const verifySelected = async () => {
                          const fresh = (await refreshInbox()).find(
                            (s) => s.scope === row.scope && sameInboxSource(s.source, row.source),
                          );
                          const selected = fresh?.requests.find((r) => r.request_id === entry.request_id);
                          if (
                            !selected ||
                            JSON.stringify(selected.proposal) !== JSON.stringify(entry.proposal)
                          )
                            throw Error("Запрос изменился или больше не доступен. Поля не загружены.");
                          return selected.proposal;
                        };
                        await verifySelected();
                        if (
                          !(await ask(
                            sourceText(row.source) +
                              "\nScope: " +
                              row.scope +
                              "\nRequest: " +
                              entry.request_id +
                              "\n" +
                              JSON.stringify(entry.proposal.spec, null, 2) +
                              "\nЗагрузить только поля команды без запуска и выдачи прав?",
                          ))
                        )
                          return;
                        // An owner dialog may stay open while another tab revokes a scope.
                        // This remains a local copy only; prepare a native plan separately.
                        fillDraft(await verifySelected());
                        feedback.set(
                          <p>
                            Запрос скопирован в поля Host Shell. Он остаётся в очереди до отдельного удаления.
                            Запуска не было.
                          </p>,
                        );
                      }}
                    >
                      Загрузить запрос в Host Shell
                    </Action>
                    <Action
                      run={async () => {
                        if (
                          !(await ask(
                            sourceText(row.source) +
                              "\nRequest: " +
                              entry.request_id +
                              "\nУбрать именно этот запрос? Это не отменяет загруженные поля или отдельный план.",
                          ))
                        )
                          return;
                        rows.set();
                        feedback.set();
                        if (
                          !ack(
                            await callInbox("dismiss", {
                              scope: row.scope,
                              request_id: entry.request_id,
                            }),
                            "dismissed-not-executed",
                          )
                        )
                          throw Error(
                            "Удаление не подтверждено. Обновите список, без автоматического повтора.",
                          );
                        feedback.set(<p>Запрос убран из очереди.</p>);
                        await refreshInbox();
                      }}
                    >
                      Убрать запрос
                    </Action>
                  </Actions>
                </Card>
              ))}
            </Card>,
          );
        if (!scopes.length) rows.set(<p>Связок нет.</p>);
        return scopes;
      }
      return (
        <Fold title="Локальные запросы Host Shell">
          <p>
            Только локальный доверенный Paseo-адаптер. Введите точные ID вручную; Runtime не проверяет
            существование агента. Связка не выдаёт прав и не запускает команды. После перезапуска или
            отключения shared-доступа очередь исчезнет.
          </p>
          <Field label="Локальный Agent ID" model={agent} />
          <Field label="Локальный Workspace ID" model={workspace} />
          <Field label="Физический корень проекта (cwd)" model={cwd} />
          <Actions>
            <Action
              run={async () => {
                const source = {
                  agent: agent.value,
                  workspace: workspace.value,
                  cwd: project.root,
                };
                if (!inboxSource(source, project.root))
                  throw Error("Нужны точные ID и физический ASCII-путь проекта.");
                if (
                  !(await ask(
                    sourceText(source) +
                      "\nПроект: " +
                      project.key +
                      "\nСоздать связку только для передачи запросов, без запуска и выдачи прав?",
                  ))
                )
                  return;
                rows.set();
                feedback.set();
                const reply = await callInbox("bind", {
                  source,
                });
                if (
                  !hostDraftExact(reply, ["status", "scope", "execution_supported"]) ||
                  reply.status !== "bound-not-executable" ||
                  reply.execution_supported !== false ||
                  !inboxHex(reply.scope)
                )
                  throw Error("Связка не подтверждена. Обновите список, без автоматического повтора.");
                feedback.set(
                  <p>
                    {"Связка создана: " +
                      reply.scope +
                      ". Настройка доверенного адаптера выполняется отдельно."}
                  </p>,
                );
                await refreshInbox();
              }}
            >
              Связать локальный источник
            </Action>
            <Action run={refreshInbox}>Обновить локальные запросы</Action>
          </Actions>
          {present(feedback)}
          {present(rows)}
        </Fold>
      );
    }
    const save = async (receipt) => {
      const dir = input("Полный путь или ID каталога с записью"),
        file = input("report-name.txt");
      return (
        <Actions>
          <Field label="Каталог Toolchain" model={dir} />
          <Field label="Новый файл" model={file} />
          <Action
            run={async () => {
              const { grants } = await api("toolchain-list", "", {
                project: project.key,
              });
              const g = grants.find(
                (g) => (g.id === dir.value || g.path === dir.value) && g.directory && g.rights.write,
              );
              if (!g) throw Error("Запросите запись в каталог через Доступ Toolchain.");
              if (
                !(await ask(
                  "Создать новый файл " + g.path + "/" + file.value + " из ранее полученного stdout?",
                ))
              )
                return;
              await call("save", {
                receipt,
                grant: g.id,
                file: file.value,
              });
              notice("Отчёт сохранён.");
            }}
          >
            Сохранить stdout
          </Action>
        </Actions>
      );
    };
    // Only propose rights for paths typed by the owner or already in this
    // project's registry. Never interpret stdout/stderr as an access request.
    async function offerAccess(spec, { program, inputs }, resolved) {
      // A lookup is read-only. Keep the entered name and resolve it for this
      // exact proposed plan; the final owner review shows the actual path.
      const system = (k) => /^\/(usr\/)?bin\/[^/]+$/.test(k);
      const access = (op, fields = {}) =>
        api("toolchain-" + op, "", {
          project: project.key,
          ...fields,
        });
      if (!spec.program.startsWith("/") && !spec.program.startsWith("grant:")) {
        const r = await access("resolve", {
          program: spec.program,
        });
        if (
          r.status !== "suggested" ||
          r.program !== spec.program ||
          typeof r.path !== "string" ||
          !r.path.startsWith("/")
        )
          throw Error("Путь к программе не подтверждён.");
        if (program.value !== spec.program) throw Error("Имя программы изменилось. Повторите поиск.");
        resolved.push(spec.program + " → " + r.path);
        spec.program = r.path;
      }
      const selected = [spec.program, ...spec.inputs];
      if (!selected.some((k, i) => k.startsWith("grant:") || (k.startsWith("/") && (i > 0 || !system(k)))))
        return false;
      const { grants } = await access("list");
      for (const [index, k] of selected.entries()) {
        const execute = index === 0;
        if (execute && system(k)) continue;
        if (!k.startsWith("grant:") && !k.startsWith("/")) continue;
        const capable = (g) => g.rights.read && (!execute || g.rights.execute);
        const leaf = k.slice(k.lastIndexOf("/") + 1);
        const member =
          leaf &&
          !leaf.startsWith(".") &&
          !leaf.includes("\\") &&
          new TextEncoder().encode(leaf).length <= 255;
        const explicit = k.startsWith("grant:");
        if (
          execute &&
          !explicit &&
          grants.some(
            (g) =>
              g.directory &&
              g.directory_tree &&
              g.rights.read &&
              g.rights.execute &&
              !g.rights.write &&
              k.startsWith(g.path + "/"),
          )
        )
          continue;
        let path = k;
        if (explicit) {
          const [id, child, ...rest] = k.slice(6).split("/");
          const g = grants.find((g) => g.id === id);
          if (!g) throw Error("Разрешение недоступно. Укажите полный путь или действующий ID.");
          if (rest.length || (g.directory ? !child || !member : child !== undefined))
            throw Error("После ID каталога укажите /имя одного файла без подкаталогов.");
          if (g.directory && !g.directory_members)
            throw Error(
              "Для этого каталога не разрешён выбор файлов Host Shell. Запросите его в разделе «Доступ Toolchain».",
            );
          if (capable(g)) continue;
          path = g.directory ? g.path + "/" + child : g.path;
        } else {
          // Prefer the narrowest grant. Explicit IDs never switch authority.
          const usable = grants.filter(capable).sort((a, b) => Number(b.saved) - Number(a.saved));
          const g =
            usable.find((g) => !g.directory && g.path === k) ||
            (member && usable.find((g) => g.directory && g.directory_members && g.path + "/" + leaf === k));
          if (g) {
            const ref = "grant:" + g.id + (g.directory ? "/" + leaf : "");
            if (execute) spec.program = ref;
            else spec.inputs[index - 1] = ref;
            continue;
          }
        }
        const rights = {
          read: true,
          write: false,
          execute,
        };
        const label = execute ? "Чтение и выполнение" : "Чтение";
        const request = async (saved) => {
          const reply = await access("request", {
            path,
            rights,
            saved,
            reuse: true,
          });
          let r = reply.grant;
          if (reply.status !== "already_granted") {
            r = reply.request;
            if (r.directory)
              throw Error("Нужен файл. Для доступа к каталогу используйте раздел «Доступ Toolchain».");
            if (
              !(await ask(
                [
                  project.root,
                  r.path,
                  label,
                  saved ? "Выдать доступ до отзыва без запуска?" : "Выдать разовое разрешение без запуска?",
                ].join("\n"),
              ))
            )
              return;
            await access("approve", {
              id: r.id,
            });
          }
          const current = inputs.value.split("\n").filter(Boolean);
          if (execute && program.value === k) program.value = "grant:" + r.id;
          else if (!execute && current[index - 1] === k) {
            current[index - 1] = "grant:" + r.id;
            inputs.value = current.join("\n");
          }
          review.set(
            <p>
              {"Доступ к " +
                r.path +
                (r.saved ? " до отзыва." : " на один запуск.") +
                " Проверьте поля и подготовьте команду заново."}
            </p>,
          );
        };
        review.set(
          <Card>
            <h3>Требуется доступ</h3>
            <p>{project.root}</p>
            <p>{path}</p>
            <p>{label}</p>
            <Actions>
              <Action run={() => request(false)}>Запросить на один запуск</Action>
              <Action run={() => request(true)}>Запросить до отзыва</Action>
            </Actions>
          </Card>,
        );
        return true;
      }
      return false;
    }
    // Owner-authored text only. The native VM channel cannot prove chat
    // identity or execute a plan; the exact ticket closure supplies this draft.
    function manualResult(result, source, ticket, version) {
      if (
        !source ||
        !["complete", "failed", "cancelled", "timeout", "output_limit"].includes(result.status) ||
        !(result.exit === null || Number.isInteger(result.exit)) ||
        typeof result.stdout !== "string" ||
        typeof result.stderr !== "string" ||
        new TextEncoder().encode(result.stdout + result.stderr).length > 196608
      )
        return null;
      const preview = slot("div", {}),
        direct = slot("div", {});
      const report = {
        version: 1,
        type: "host-shell-owner-result",
        request_id: source.requestId,
        vm: source.vm,
        generation: source.generation,
        status: result.status,
        exit: result.exit,
        stdout: result.stdout,
        stderr: result.stderr,
      };
      let attempted = false,
        editorVersion = 0;
      const checkLocal = () => {
        requireNoHostPlan();
        if (
          attempted ||
          version !== resultVersion ||
          panelRevision !== session.renderRevision ||
          session.tab !== "projects"
        )
          throw Error("Этот результат устарел или ответ уже был отправлен. Автоматического повтора нет.");
      };
      async function verifyContext() {
        checkLocal();
        const c = await api("catalog");
        const vm = c?.qemu?.vms?.filter((v) => v.name === source.vm);
        if (
          vm?.length !== 1 ||
          JSON.stringify(vmProposalContext(c, vm[0])) !== JSON.stringify(source.context)
        )
          throw Error("Связка VM или проект изменились. Ответ не отправлен.");
        checkLocal();
      }
      async function verify() {
        await verifyContext();
        const { target } = source.context;
        const expected = {
          vm: source.vm,
          generation: source.generation,
          project: project.key,
          target,
        };
        const view = vmShellProposalView(
          await api("qemu-shell-proposal-view", source.vm, {
            generation: source.generation,
          }),
          expected,
        );
        const entry = view?.requests.find((r) => r.requestId === source.requestId);
        if (!entry || JSON.stringify(entry.spec) !== JSON.stringify(source.spec))
          throw Error("Исходный запрос больше не доступен. Ответ не отправлен.");
        await verifyContext();
      }
      const open = action("Подготовить ответ для VM", () => {
        checkLocal();
        const editor = ++editorVersion;
        const checkEditor = () => {
          checkLocal();
          if (editor !== editorVersion) throw Error("Этот редактор ответа больше не активен.");
        };
        const note = area({
          value: "",
          spellCheck: false,
          autoComplete: "off",
          placeholder: "Выберите фрагмент вывода или напишите сообщение",
        });
        const feedback = slot("div", {});
        const fill = (label, raw) => {
          checkEditor();
          const excerpt = ownerOutputExcerpt(raw);
          note.value = excerpt.value;
          feedback.set(
            <p>
              {label +
                (excerpt.truncated ? " · показано начало до 4096 байт" : "") +
                (excerpt.escaped ? " · непечатаемые/неподдерживаемые символы записаны как \\u{...}" : "") +
                ". Проверьте и удалите секреты."}
            </p>,
          );
        };
        const outcome =
          result.status === "complete" ? "succeeded" : result.status === "cancelled" ? "cancelled" : "failed";
        async function send(withText) {
          checkEditor();
          const owner_text = note.value;
          if (withText && !validOwnerText(owner_text))
            throw Error(
              "Введите от 1 до 4096 байт UTF-8. Допустимы печатный ASCII, русские буквы, переводы строк и табуляция.",
            );
          await verify();
          checkEditor();
          const detail =
            source.vm +
            " · поколение " +
            source.generation +
            "\nПроект: " +
            project.root +
            " · " +
            project.key +
            "\nRequest ID: " +
            source.requestId +
            "\nПроверенный план: " +
            ticket +
            "\nСтатус: " +
            outcome;
          if (
            !(await ask(
              "Передать ответ в VM? Чат не подтверждён.\n" +
                detail +
                "\n" +
                (withText ? "Точный текст: " + JSON.stringify(owner_text) : "Только статус, без текста.") +
                "\nПроверьте конфиденциальные данные. Получить ответ можно один раз.",
            ))
          )
            return;
          if (withText && note.value !== owner_text) throw Error("Текст изменился. Подтвердите заново.");
          await verify();
          checkEditor();
          if (withText && note.value !== owner_text) throw Error("Текст изменился. Подтвердите заново.");
          attempted = true;
          const payload = {
            generation: source.generation,
            project: project.key,
            request_id: source.requestId,
            outcome,
          };
          if (withText)
            Object.assign(payload, {
              owner_text,
              confirm_owner_text: owner_text,
            });
          direct.set(<p>Отправка ответа… Автоматического повтора не будет.</p>);
          const reply = await api("qemu-shell-proposal-result", source.vm, payload);
          if (
            !exact(reply, ["status", "execution_supported"]) ||
            reply.status !== "owner-result-ready" ||
            reply.execution_supported !== false
          )
            throw Error("Ответ не подтверждён. Проверьте очередь VM; автоматически повторять нельзя.");
          direct.set(<p>Ответ доступен для однократного получения в VM. Получение не подтверждено.</p>);
          open.disabled = true;
        }
        direct.set(
          <p>
            {"Выбран исходный запрос " +
              source.requestId +
              " · " +
              source.vm +
              ". Чат не подтверждён. Результат вручную проверяет владелец, сырой вывод не отправляется автоматически."}
          </p>,
          <Actions>
            <Action run={() => fill("stdout", result.stdout)} disabled={!result.stdout}>
              Вставить начало stdout
            </Action>
            <Action run={() => fill("stderr", result.stderr)} disabled={!result.stderr}>
              Вставить начало stderr
            </Action>
          </Actions>,
          <Field label="Текст ответа для VM (до 4096 байт)" model={note} />,
          feedback,
          <Actions>
            <Action run={() => send(false)}>Передать только статус</Action>
            <Action run={() => send(true)} primary={true}>
              Подтвердить передачу текста в VM
            </Action>
          </Actions>,
        );
      });
      return (
        <Actions>
          {present(open)}
          {present(direct)}
          <Action
            run={async () => {
              if (
                !(await ask(
                  "Проверьте stdout и stderr: они могут содержать конфиденциальные данные. Показать текст только для ручного копирования? Ничего не отправляется автоматически.",
                ))
              )
                return;
              preview.set(
                <p>
                  Передайте текст нужному агенту вручную, если весь вывод безопасно раскрыть. Источник чата не
                  подтверждён.
                </p>,
                area({
                  "aria-label": "Результат Host Shell для ручного копирования",
                  readOnly: true,
                  value: JSON.stringify(report),
                }),
              );
            }}
          >
            Подготовить результат для передачи агенту
          </Action>
          {present(preview)}
        </Actions>
      );
    }
    async function prepare() {
      requireNoHostPlan();
      hasPreparedTicket = false;
      const version = ++resultVersion;
      review.set();
      result.set();
      const steps = readRows(),
        original = JSON.stringify(steps),
        resolved = [];
      const multi = steps.length > 1;
      const spec = multi
        ? {
            steps,
          }
        : steps[0];
      const matchingVm = vmSource && JSON.stringify(spec) === JSON.stringify(vmSource.spec) ? vmSource : null;
      for (const [i, step] of steps.entries()) {
        if (await offerAccess(step, rows[i], resolved)) {
          if (multi)
            review.extend(
              <p>{"Доступ для шага " + (i + 1) + ". После выбора подготовьте весь план заново."}</p>,
            );
          return;
        }
      }
      if (JSON.stringify(readRows()) !== original) throw Error("Поля изменились. Подготовьте план заново.");
      let prepared;
      try {
        prepared = await call("prepare", {
          spec,
        });
      } catch (e) {
        review.set(
          <Card>
            <h3>Команда не запущена</h3>
            <p>{e.message}</p>
            <p>
              Для входа нужен файл с чтением, для внешней программы также выполнение. Проверьте предпросмотр
              проекта и разрешения Toolchain.
            </p>
            <Action run={prepare}>Подготовить заново</Action>
          </Card>,
        );
        return;
      }
      const { ticket, review: plan } = prepared;
      hasPreparedTicket = true;
      session.pendingHostPlan = {
        project: project.key,
        ticket,
      };
      const details = JSON.stringify(plan, null, 2);
      review.set(
        <h3>{multi ? "Проверьте все шаги, файлы и связи" : "Проверьте точную команду и файлы"}</h3>,
        ...resolved.map((x) => <p>{"PATH Runtime: " + x}</p>),
        <pre>{details}</pre>,
        <Actions>
          <Action
            run={async () => {
              if (
                session.pendingHostPlan?.ticket !== ticket ||
                session.pendingHostPlan?.project !== project.key
              )
                throw Error("План больше не доступен.");
              if (JSON.stringify(readRows()) !== original)
                throw Error("Поля изменились. Отмените план и подготовьте его заново.");
              if (
                !(await ask(
                  (multi
                    ? "Разрешить последовательный запуск " + steps.length + " шагов для "
                    : "Разрешить одну команду для ") +
                    project.root +
                    "?\n" +
                    details,
                ))
              )
                return;
              hasPreparedTicket = false;
              session.pendingHostPlan = null;
              review.set();
              // Keep the normal busy gate closed. Only this ticket may interrupt run.
              const running = feedbackText(
                multi ? "Выполняется план из " + steps.length + " шагов." : "Ожидаем результат команды.",
              );
              const stop = action(
                multi ? "Остановить план" : "Остановить команду",
                async () => {
                  if (stop.disabled) return;
                  stop.disabled = true;
                  running.content = "Ожидаем подтверждения остановки…";
                  try {
                    const reply = await call("stop", {
                      ticket,
                    });
                    if (reply.status !== "cancelled") throw Error("Остановка не подтверждена.");
                    running.content = "Команда остановлена. Получаем результат…";
                  } catch {
                    running.content =
                      "Остановка не подтверждена. Дождитесь результата или повторите запрос остановки.";
                    stop.disabled = false;
                  }
                },
                false,
                false,
                true,
              );
              result.set(running, stop);
              let r;
              try {
                r = await call("run", {
                  ticket,
                });
              } catch (e) {
                result.set(
                  <Card>
                    <h3>Запуск не подтверждён Runtime</h3>
                    <p>{e.message}</p>
                    <p>Проверьте результат вручную. Автоматического повтора нет.</p>
                    <Action run={prepare}>Подготовить новый запрос</Action>
                  </Card>,
                );
                return;
              }
              const summary = multi ? (
                <Card>
                  <h3>{"Выполнено шагов: " + r.steps.length + " из " + steps.length}</h3>
                  {r.steps.map((s) => (
                    <p>{"Шаг " + s.step + " · " + s.status + " · " + (s.exit ?? "без кода")}</p>
                  ))}
                  <p>Ниже вывод последнего выполнявшегося шага.</p>
                </Card>
              ) : null;
              if (r.status === "cancelled") {
                result.set(
                  ...[
                    summary,
                    <h3>{multi ? "План остановлен владельцем" : "Команда остановлена владельцем"}</h3>,
                    <p>Потоки закрыты. Показан частичный вывод. Автоматического повтора нет.</p>,
                    <p>stdout</p>,
                    <pre>{r.stdout}</pre>,
                    <p>stderr</p>,
                    <pre>{r.stderr}</pre>,
                    manualResult(r, matchingVm, ticket, version),
                    <Action run={prepare}>Подготовить новый запрос</Action>,
                  ].filter(Boolean),
                );
                return;
              }
              result.set(
                ...[
                  summary,
                  <h3>{"Завершение · " + r.status + " · " + (r.exit ?? "без кода")}</h3>,
                  <p>stdout</p>,
                  <pre>{r.stdout}</pre>,
                  <p>stderr</p>,
                  <pre>{r.stderr}</pre>,
                  manualResult(r, matchingVm, ticket, version),
                  ...(r.receipt
                    ? [
                        <p>{"SHA-256 · " + r.sha256}</p>,
                        <Action
                          run={() => {
                            inputs.value = [
                              "stdout:" + r.receipt,
                              ...inputs.value.split("\n").filter((x) => x && !x.startsWith("stdout:")),
                            ].join("\n");
                            review.set(
                              <p>
                                Результат станет input0. Проверьте программу и нумерацию остальных входов
                                перед новым подтверждением.
                              </p>,
                            );
                          }}
                        >
                          Использовать stdout как первый вход
                        </Action>,
                        await save(r.receipt),
                      ]
                    : []),
                  ...(r.status !== "complete"
                    ? [
                        <p>
                          Повтора не было. Вывод команды не доказывает причину отказа. Проверьте права и
                          список входов, затем подготовьте новый запрос.
                        </p>,
                        <Action run={prepare}>Подготовить новый запрос</Action>,
                      ]
                    : []),
                ].filter(Boolean),
              );
            }}
          >
            {present(multi ? "Подтвердить весь план" : "Подтвердить один запуск")}
          </Action>
          <Action
            run={async () => {
              if (
                session.pendingHostPlan?.ticket !== ticket ||
                session.pendingHostPlan?.project !== project.key
              )
                throw Error("План больше не доступен.");
              // Do not lose the local plan if cancellation was not confirmed.
              const reply = await call("cancel", {
                ticket,
              });
              if (reply.status !== "cancelled") throw Error("Отмена не подтверждена. Повторите её вручную.");
              hasPreparedTicket = false;
              session.pendingHostPlan = null;
              review.set();
            }}
          >
            Отменить
          </Action>
        </Actions>,
      );
    }
    const fromVm =
      imported &&
      imported.context.project === project.key &&
      imported.context.root === project.root &&
      imported.context.target === project.target &&
      project.shared === true;
    if (fromVm) {
      fillDraft(imported.entry);
      vmSource = {
        requestId: imported.entry.requestId,
        vm: imported.context.vm,
        generation: imported.context.generation,
        spec: imported.entry.spec,
        context: imported.context,
      };
      review.extend(
        <p>
          {"Запрос скопирован по вашему выбору. Источник на момент копирования: " +
            imported.context.vm +
            " · поколение " +
            imported.context.generation +
            " · проект " +
            project.key +
            " · Request ID " +
            imported.entry.requestId +
            ". Источник – непроверенный процесс VM, без привязки к чату. Это не текущий статус очереди и не разрешение."}
        </p>,
      );
    }
    return (
      <Fold title="Host Shell" open={!!fromVm} id={fromVm ? "vm-shell-import-" + project.key : null}>
        <p>
          Дочерние процессы наследуют песочницу. Сети и прямой записи в проект нет; во временный TMPDIR можно
          писать. Входы — копии input0, input1 и далее. Остановка охватывает исходную группу процессов;
          отделившиеся процессы могут остаться.
        </p>
        <Fold title="Запрос из Paseo">
          <p>Вставка запроса только заполняет поля, не запускает программу и не даёт прав.</p>
          <Field label="JSON запроса Host Shell" model={draft} />
          <Action run={importDraft}>Загрузить запрос Host Shell</Action>
        </Fold>
        {inboxPanel()}
        <p>
          Введите имя из PATH Runtime, полный путь или grant:ID. Разрешение каталога действует для отдельных
          файлов прямо в нём. В аргументах можно указать точный путь выбранного входа.
        </p>
        <h3>Шаг 1</h3>
        <Field label="Программа или путь" model={program} />
        <Field label="Аргументы JSON" model={args} />
        <Field
          label="Входы по одному на строку. Путь из предпросмотра проекта, полный путь для запроса или grant:ID"
          model={inputs}
        />
        {present(extra)}
        <p>До 6 шагов. Вывод передаётся только в явно выбранные входы. При ошибке план останавливается.</p>
        <Actions>
          {present(add)}
          <Action
            run={async () => {
              const { grants } = await api("toolchain-list", "", {
                project: project.key,
              });
              permissions.set(
                ...grants.map((g) => (
                  <p>
                    {g.path +
                      (g.directory_tree
                        ? " · весь каталог Host Shell"
                        : g.directory_members
                          ? " · выбор файлов Host Shell"
                          : "") +
                      " · grant:" +
                      g.id +
                      " · " +
                      Object.keys(g.rights)
                        .filter((k) => g.rights[k])
                        .join(", ")}
                  </p>
                )),
              );
            }}
          >
            Показать ID разрешений
          </Action>
          <Action run={prepare} primary>
            Подготовить команду
          </Action>
        </Actions>
        {present(permissions)}
        {present(review)}
        {present(result)}
      </Fold>
    );
  }
  function toolchainPanel(project) {
    const path = input("/полный/путь"),
      out = slot("div", {}),
      list = slot("div", {});
    const rightNames = {
      read: "Чтение",
      write: "Запись",
      execute: "Выполнение",
    };
    const boxes = Object.fromEntries(
      Object.keys(rightNames).map((k) => [
        k,
        control("input", {
          type: "checkbox",
        }),
      ]),
    );
    const members = control("input", {
      type: "checkbox",
      checked: false,
    });
    const tree = control("input", {
      type: "checkbox",
      checked: false,
    });
    const duration = options(
      [
        ["once", "Один раз"],
        ["saved", "До отзыва"],
      ],
      "once",
    );
    const rightsText = (r) =>
      Object.keys(rightNames)
        .filter((k) => r[k])
        .map((k) => rightNames[k])
        .join(", ");
    const call = (op, fields = {}) =>
      api(op, "", {
        project: project.key,
        ...fields,
      });
    async function refresh() {
      const { grants } = await call("toolchain-list");
      list.set(
        ...grants.map((g) => {
          const id = g.id;
          return (
            <div>
              <p>
                {(g.directory ? "Каталог " : "Файл ") +
                  g.path +
                  (g.directory_tree
                    ? " · весь каталог Host Shell"
                    : g.directory_members
                      ? " · выбор файлов Host Shell"
                      : "") +
                  " · " +
                  rightsText(g.rights) +
                  " · " +
                  (g.saved ? "до отзыва" : "однократно")}
              </p>
              <Actions>
                {present(
                  !g.directory && g.rights.read ? (
                    <Action
                      run={async () => {
                        const r = await call("toolchain-digest", {
                          id,
                        });
                        out.set(<p>{r.sha256 || "ОС отказала в чтении. Автоматического повтора нет."}</p>);
                        await refresh();
                      }}
                    >
                      Вычислить SHA-256
                    </Action>
                  ) : null,
                )}
                {present(
                  !g.directory && g.rights.write ? (
                    <Action
                      run={async () => {
                        const r = await call("toolchain-write-check", {
                          id,
                        });
                        out.set(
                          <p>
                            {r.status === "writable"
                              ? "Файл открыт для записи без изменений."
                              : "ОС отказала в записи."}
                          </p>,
                        );
                        await refresh();
                      }}
                    >
                      Проверить запись без изменения файла
                    </Action>
                  ) : null,
                )}
                {present(
                  g.directory && g.rights.read && session.catalog.qemu.capabilities.build_plan ? (
                    <Action
                      run={async () => {
                        project.selectedToolchain = {
                          id,
                          path: g.path,
                        };
                        out.set(<p>{"Для следующего плана выбран " + g.path}</p>);
                      }}
                    >
                      Выбрать для проверки Rust
                    </Action>
                  ) : null,
                )}
                <Action
                  run={async () => {
                    await call("toolchain-revoke", {
                      id,
                    });
                    if (project.selectedToolchain?.id === id) delete project.selectedToolchain;
                    out.set();
                    await refresh();
                  }}
                >
                  Отозвать
                </Action>
              </Actions>
            </div>
          );
        }),
      );
      if (!grants.length) list.set(<p>Разрешений нет.</p>);
    }
    return (
      <Fold title="Доступ Toolchain">
        <Field label="Канонический путь к файлу или каталогу" model={path} />
        <Actions>
          {Object.keys(boxes).map((k) => (
            <Field key={k} label={rightNames[k]} model={boxes[k]} />
          ))}
          <Field label="Срок доступа" model={duration} />
        </Actions>
        <Field
          label="Разрешить Host Shell выбирать файлы прямо в этом каталоге без подкаталогов"
          model={members}
        />
        <Field
          label="Добавить весь каталог и вложенные каталоги в песочницу Host Shell (чтение / выполнение)"
          model={tree}
        />
        <p>
          Весь выбранный каталог становится доступным командам этого проекта на Mac. Это не доступ VM к
          каталогу. Проверьте содержимое, не выбирайте каталоги с личными данными. Запись в целое дерево
          запрещена. Отзыв действует для следующих запусков; уже запущенные отделившиеся процессы могут
          сохранить права.
        </p>
        <p>Запись фиксируется отдельно. Для сохранения нового отчёта нужен каталог с правом записи.</p>
        <Actions>
          <Action
            run={async () => {
              const rights = Object.fromEntries(Object.entries(boxes).map(([k, b]) => [k, b.checked]));
              if (!Object.values(rights).some(Boolean)) throw Error("Выберите хотя бы одно право доступа.");
              if (tree.checked && (!rights.read || rights.write))
                throw Error("Для целого каталога нужно чтение; запись только во временный каталог.");
              const reply = await call("toolchain-request", {
                path: path.value,
                rights,
                saved: duration.value === "saved",
                directory_members: members.checked,
                ...(tree.checked
                  ? {
                      directory_tree: true,
                    }
                  : {}),
                reuse: true,
              });
              if (reply.status === "already_granted") {
                out.set(
                  <p>
                    {"Доступ уже выдан для " +
                      reply.grant.path +
                      (reply.grant.saved ? " до отзыва." : " однократно.")}
                  </p>,
                );
                await refresh();
                return;
              }
              const r = reply.request;
              if (
                !(await ask(
                  [
                    "Проект " + project.root,
                    (r.directory ? "Каталог " : "Файл ") + r.path,
                    rightsText(r.rights),
                    ...(r.directory_tree
                      ? [
                          "Целое дерево: Host Shell сможет читать все доступные вложенные файлы" +
                            (r.rights.execute ? " и запускать программы из дерева" : "") +
                            ". Без записи, без монтирования в VM. Проверьте содержимое.",
                        ]
                      : []),
                    ...(r.directory_members
                      ? [
                          "Host Shell может выбирать отдельные файлы прямо в этом каталоге для чтения" +
                            (r.rights.execute ? " и выполнения" : "") +
                            ".",
                        ]
                      : []),
                    r.saved ? "Сохранить до отзыва?" : "Разрешить один раз?",
                  ].join("\n"),
                ))
              )
                return;
              await call("toolchain-approve", {
                id: r.id,
              });
              await refresh();
            }}
          >
            Запросить доступ
          </Action>
          <Action run={refresh}>Показать разрешения</Action>
        </Actions>
        {present(list)}
        {present(out)}
      </Fold>
    );
  }
  function deferredBuildPanel(project) {
    if (session.catalog.qemu?.capabilities?.build_plan !== true) return null;
    const select = control(
      "select",
      {},
      <option value="probe">Rust · Проверить версию</option>,
      ...(session.catalog.qemu.capabilities.rust_file_check === true
        ? [<option value="check">Rust · Проверить выбранные исходники</option>]
        : []),
      <option value="validate">Rust · Проверить файлы (без запуска)</option>,
      <option value="build">Rust · План сборки</option>,
      <option value="test">Rust · План тестов</option>,
    );
    const result = slot("div", {}),
      entry = input("src/lib.rs"),
      files = area({}),
      kind = control(
        "select",
        {},
        <option value="lib">Библиотека</option>,
        <option value="bin">Программа (без линковки)</option>,
      );
    entry.value = "src/lib.rs";
    files.value = "src/lib.rs";
    let proposal = null;
    const handoff = input("JSON запроса Rust Check из Paseo"),
      handoffPanel = (
        <div>
          <p>{"Ключ проекта для запроса Paseo: " + project.key}</p>
          <Field label="Запрос из совпадающего workspace" model={handoff} />
          <Action
            run={async () => {
              let raw = null;
              try {
                if (handoff.value.length <= 16000) raw = JSON.parse(handoff.value);
              } catch {}
              const next = checkProposal(raw);
              if (!next || next.project !== project.key || next.root !== project.root)
                throw Error("Запрос не соответствует этому проекту.");
              proposal = next;
              select.value = "check";
              controls.hidden = false;
              entry.value = next.entry;
              kind.value = next.kind;
              files.value = next.files.join("\n");
              result.set(<p>Запрос заполнен. Выбери toolchain и подтверди хеши отдельно.</p>);
            }}
          >
            Загрузить запрос Rust Check
          </Action>
        </div>
      );
    const controls = slot(
      "div",
      {},
      <Field label="Корневой Rust-файл" model={entry} />,
      <Field label="Тип crate" model={kind} />,
      <Field label="Разрешённые .rs в src/ (по одному на строку, включая корневой)" model={files} />,
    );
    controls.hidden = select.value !== "check";
    select.on("change", () => {
      controls.hidden = select.value !== "check";
      result.set();
    });
    const digest = (x) => typeof x === "string" && /^[a-f0-9]{64}$/.test(x);
    const matches = (a, b) =>
      a &&
      b &&
      a.entry === b.entry &&
      a.kind === b.kind &&
      a.source_sha256 === b.source_sha256 &&
      a.toolchain_sha256 === b.toolchain_sha256 &&
      Array.isArray(a.files) &&
      Array.isArray(b.files) &&
      a.files.length === b.files.length &&
      a.files.every((x, i) => x.path === b.files[i].path && x.sha256 === b.files[i].sha256);
    return (
      <div>
        {present(session.catalog.qemu.capabilities.rust_file_check === true ? [handoffPanel] : [])}
        <Field label="Профиль локальной задачи" model={select} />
        {present(controls)}
        <Actions>
          <Action
            run={async () => {
              const profile = select.value,
                check = profile === "check";
              const spec = check
                ? {
                    entry: entry.value.trim(),
                    files: files.value
                      .split(/\r?\n/)
                      .map((x) => x.trim())
                      .filter(Boolean)
                      .sort(),
                    kind: kind.value,
                  }
                : null;
              const receiptProposal =
                check &&
                proposal &&
                proposal.entry === spec.entry &&
                proposal.kind === spec.kind &&
                JSON.stringify(proposal.files) === JSON.stringify(spec.files)
                  ? proposal
                  : null;
              if (
                check &&
                (!spec.files.includes(spec.entry) ||
                  new Set(spec.files.map((x) => x.toLowerCase())).size !== spec.files.length ||
                  spec.files.length > 32)
              )
                throw Error("Укажите уникальные файлы, включая корневой (до 32).");
              const selected = project.selectedToolchain;
              const r = await api(selected ? "host-shell-plan" : "build-plan", "", {
                project: project.key,
                profile,
                ...(selected
                  ? {
                      id: selected.id,
                    }
                  : {}),
                ...(check
                  ? {
                      check: spec,
                    }
                  : {}),
              });
              if (selected) {
                delete project.selectedToolchain;
                if (r.toolchain !== selected.path) throw Error("Путь изменился.");
              }
              if (
                r.status !== "awaiting_owner" ||
                r.execution_supported !== false ||
                r.executed !== false ||
                r.project !== project.key ||
                r.profile !== profile ||
                !/^[a-f0-9]{32}$/.test(r.draft || "") ||
                typeof r.toolchain !== "string"
              )
                throw Error("Некорректный план Runtime.");
              const probe = profile === "probe",
                validate = profile === "validate";
              if (
                check &&
                (!r.check ||
                  r.check.entry !== spec.entry ||
                  r.check.kind !== spec.kind ||
                  !digest(r.check.source_sha256) ||
                  !digest(r.check.toolchain_sha256) ||
                  !Array.isArray(r.check.files) ||
                  r.check.files.length !== spec.files.length ||
                  !r.check.files.every((x, i) => x.path === spec.files[i] && digest(x.sha256)))
              )
                throw Error("Некорректный план проверки исходников.");
              if (
                (probe || validate) &&
                (r.probe_command !== "rustc --version" || !/^[a-f0-9]{64}$/.test(r.probe_sha256 || ""))
              )
                throw Error("Некорректная проверка Runtime.");
              result.set(
                <p>{"Toolchain: " + r.toolchain}</p>,
                <p>{r.reason}</p>,
                ...(probe || validate
                  ? [<p>{"Команда: rustc --version · SHA-256 проверенных файлов: " + r.probe_sha256}</p>]
                  : []),
                ...(check
                  ? [
                      <p>{"Корневой файл: " + r.check.entry + " (" + r.check.kind + ")"}</p>,
                      <pre>{r.check.files.map((x) => x.path + " · " + x.sha256).join("\n")}</pre>,
                      <p>{"Исходники · SHA-256: " + r.check.source_sha256}</p>,
                      <p>{"Toolchain · SHA-256: " + r.check.toolchain_sha256}</p>,
                    ]
                  : []),
                <Action
                  run={async () => {
                    const question = check
                      ? "Проверить только " +
                        r.check.files.map((x) => x.path).join(", ") +
                        " в проекте " +
                        project.root +
                        " с " +
                        r.toolchain +
                        "? Корневой файл: " +
                        r.check.entry +
                        ". Код не запускается; результат проверки в проект не записывается."
                      : probe
                        ? "Разрешить только rustc --version для закреплённого Rust toolchain " +
                          r.toolchain +
                          "? Код проекта не будет запущен."
                        : validate
                          ? "Проверить закреплённые файлы Rust toolchain " +
                            r.toolchain +
                            "? Runtime не запустит код; будет дана команда ручной проверки версии."
                          : "Подтвердить план " +
                            (profile === "build" ? "сборки" : "тестов") +
                            " для " +
                            project.root +
                            " с " +
                            r.toolchain +
                            "? Код не будет запущен.";
                    if (!(await ask(question))) return;
                    const accepted = await api("build-plan-approve", "", {
                      draft: r.draft,
                      project: project.key,
                      profile,
                    });
                    if (accepted.execution_supported !== false || accepted.executed !== false)
                      throw Error("Некорректное подтверждение Runtime.");
                    if (check) {
                      if (
                        accepted.status !== "check_complete" ||
                        accepted.project !== project.key ||
                        accepted.profile !== "check" ||
                        accepted.compiler_executed !== true ||
                        typeof accepted.passed !== "boolean" ||
                        !matches(accepted.check, r.check)
                      )
                        throw Error("Некорректный результат проверки файла.");
                      const diagnostics = checkDiagnostics(accepted, r.check);
                      if (!diagnostics) throw Error("Некорректная диагностика Rust.");
                      result.set(
                        <p>
                          {accepted.passed
                            ? "Исходники: проверка пройдена."
                            : "Исходники: проверить не удалось."}
                        </p>,
                        <p>{accepted.reason}</p>,
                        ...(diagnostics.lines.length
                          ? [
                              <p>
                                Краткая диагностика rustc (локально, пути скрыты). Не пересылается в Paseo.
                              </p>,
                              <pre>{diagnostics.lines.join("\n")}</pre>,
                            ]
                          : []),
                        ...(diagnostics.truncated
                          ? [<p>Часть диагностики не показана: достигнут лимит вывода.</p>]
                          : []),
                        ...(receiptProposal
                          ? [
                              <p>
                                Скопируй квитанцию в Paseo. Это информационный результат, не разрешение на
                                запуск.
                              </p>,
                              area({
                                "aria-label": "Квитанция проверки Rust",
                                readOnly: true,
                                value: JSON.stringify({
                                  version: 1,
                                  type: "rust-check-owner-receipt",
                                  proposal: receiptProposal,
                                  passed: accepted.passed,
                                  source_sha256: accepted.check.source_sha256,
                                  toolchain_sha256: accepted.check.toolchain_sha256,
                                  files: accepted.check.files,
                                }),
                              }),
                            ]
                          : []),
                      );
                    } else if (probe) {
                      if (
                        accepted.status !== "probe_complete" ||
                        accepted.probe_executed !== true ||
                        accepted.probe_sha256 !== r.probe_sha256 ||
                        !/^[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}(?:-nightly|-beta|-dev)?$/.test(
                          accepted.probe_version || "",
                        )
                      )
                        throw Error("Некорректный результат проверки Rust.");
                      result.set(<p>{"Версия Rust: " + accepted.probe_version}</p>, <p>{accepted.reason}</p>);
                    } else if (validate) {
                      if (
                        accepted.status !== "toolchain_validated" ||
                        accepted.probe_executed !== false ||
                        accepted.probe_sha256 !== r.probe_sha256 ||
                        typeof accepted.manual_command !== "string"
                      )
                        throw Error("Некорректный результат проверки Rust.");
                      result.set(
                        <p>
                          Файлы toolchain подтверждены. Команда для ручной проверки версии вне Runtime (без
                          его песочницы):
                        </p>,
                        <pre>{accepted.manual_command}</pre>,
                        <p>{accepted.reason}</p>,
                      );
                    } else {
                      if (accepted.status !== "approved_intent")
                        throw Error("Некорректное подтверждение Runtime.");
                      result.set(<p>Намерение подтверждено. Код не запускался.</p>, <p>{accepted.reason}</p>);
                    }
                  }}
                >
                  {present(
                    check
                      ? "Разрешить проверку исходников"
                      : probe
                        ? "Разрешить только проверку версии"
                        : validate
                          ? "Подтвердить проверку файлов"
                          : "Подтвердить только намерение",
                  )}
                </Action>,
              );
            }}
          >
            Выбрать toolchain и подготовить план
          </Action>
        </Actions>
        {present(result)}
      </div>
    );
  }
  function hostShellPage(imported = null) {
    const choices = session.catalog.projects.filter((p) => p && p.key && p.root);
    if (imported) session.hostProject = imported.context.project;
    if (!choices.some((p) => p.key === session.hostProject)) session.hostProject = choices[0]?.key || "";
    const chooser = options(
      choices.map((p) => [p.key, p.root]),
      session.hostProject,
    );
    chooser.on("change", () => {
      if (session.busy || session.pendingHostPlan) chooser.value = session.hostProject;
      return act(() => {
        requireNoHostPlan();
        session.hostProject = chooser.value;
        render();
      });
    });
    const selected = choices.find((p) => p.key === session.hostProject);
    return (
      <>
        <Field label="Рабочая папка" model={chooser} />
        {selected ? (
          <>
            {toolchainPanel(selected)}
            {commandPanel(selected, imported)}
            {!session.catalog.qemu.capabilities?.host_command && (
              <p>Host Shell недоступен для этой установки Runtime.</p>
            )}
          </>
        ) : (
          <Card className="empty">
            <p>Сначала подключите папку проекта.</p>
          </Card>
        )}
      </>
    );
  }
  return { commandPanel, toolchainPanel, deferredBuildPanel, hostShellPage };
}
