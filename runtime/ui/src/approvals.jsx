import { useEffect } from "react";
import {
  exact,
  lowerHex,
  vmName,
  generation,
  specView,
  vmShellProposalView,
  vmProposalProjects,
  vmProposalContext,
  validOwnerText,
} from "./contracts.js";
import {
  Card,
  vmTitle,
  Field,
  Actions,
  Action,
  Fold,
  present,
  action,
  control,
  feedbackText,
  slot,
  options,
  area,
} from "./components.jsx";
function InboxCard({ watch, title, children }) {
  useEffect(watch, [watch]);
  return (
    <Card>
      <h3>{title}</h3>
      {children}
    </Card>
  );
}
export function approvalsFeatures(session) {
  const { requireNoHostPlan, act, notice, api, apply, load, render, globalProjects, ask } = session;
  function vmProposalCard(vm, inbox = false) {
    if (session.catalog.qemu?.capabilities?.vm_shell_proposals !== true) return null;
    const context = vmProposalContext(session.catalog, vm),
      choices = vmProposalProjects(session.catalog, vm);
    const output = slot("div", {
        className: "stack",
      }),
      feedback = slot("div", {});
    const panelRevision = session.renderRevision;
    const label = inbox ? vmTitle(vm) + " · Host Shell" : "Host Shell · запросы от VM (эксперимент)";
    const introduction = feedbackText(
      "VM может передать запрос Host Shell и один раз получить подтверждённый вами статус и, по вашему выбору, короткое сообщение. Вывод команды автоматически не добавляется. Источник – непроверенный процесс VM, без привязки к чату. Запуска и прав на Mac нет. Связка действует только в этом запуске.",
    );
    const same = (a, b) => a && b && JSON.stringify(a) === JSON.stringify(b);
    const ack = (r, status) =>
      exact(r, ["status", "execution_supported"]) && r.status === status && r.execution_supported === false;
    async function fresh() {
      if (panelRevision !== session.renderRevision || session.tab !== (inbox ? "approvals" : "vms"))
        throw Error("Карточка VM устарела. Обновите список.");
      const c = await api("catalog");
      if (panelRevision !== session.renderRevision || session.tab !== (inbox ? "approvals" : "vms"))
        throw Error("Карточка VM устарела. Обновите список.");
      if (c?.qemu?.capabilities?.vm_shell_proposals !== true || !Array.isArray(c.qemu.vms))
        throw Error("Возможность VM-запросов больше не доступна. Обновите каталог.");
      const v = c.qemu.vms.filter((x) => x?.name === vm.name);
      if (v.length !== 1) throw Error("VM больше не подтверждена. Обновите каталог.");
      return {
        c,
        v: v[0],
      };
    }
    if (vm.state === "Stopped" && vm.shell_proposal === null) {
      const choice = options(
        [["", "Выберите подключённый общий проект"], ...choices.map((x) => [x.key, x.root])],
        "",
      );
      const start = async () => {
        const chosen = choices.find((x) => x.key === choice.value);
        if (!chosen) throw Error("Выберите уже подключённый общий проект.");
        const verify = async () => {
          const { c, v } = await fresh();
          if (
            v.state !== "Stopped" ||
            v.shell_proposal !== null ||
            choice.value !== chosen.key ||
            !same(
              vmProposalProjects(c, v).find((x) => x.key === chosen.key),
              chosen,
            )
          )
            throw Error("Состояние VM или подключение проекта изменилось. Обновите каталог.");
        };
        await verify();
        if (
          !(await ask(
            vmTitle(vm) +
              "\nПроект: " +
              chosen.root +
              " · " +
              chosen.key +
              "\n" +
              chosen.target +
              "\nЗапустить VM с каналом для запросов на один запуск? Никакие команды не выполняются.",
          ))
        )
          return;
        await verify();
        await apply("qemu-shell-proposal-start", vm.name, {
          project: chosen.key,
        });
      };
      return (
        <Fold title={label}>
          {present(introduction)}
          <Field label="Подключённый общий проект" model={choice} />
          <Action run={start} disabled={!choices.length} primary={true}>
            Запустить VM с каналом запросов
          </Action>
        </Fold>
      );
    }
    if (!context)
      return (
        <Fold title={label}>
          {present(introduction)}
          <p>
            Нет подтверждённой связки для текущего запуска. Обычный запуск или перезапуск не включает канал
            запросов.
          </p>
        </Fold>
      );
    const { vm: name, generation: gen, project, target, root: path } = context;
    const expected = {
      vm: name,
      generation: gen,
      project,
      target,
    };
    const detail = name + " · поколение " + gen + "\nПроект: " + project + " · " + path + "\n" + target;
    async function verifyContext() {
      const { c, v } = await fresh();
      if (!same(vmProposalContext(c, v), context))
        throw Error("Связка изменилась или отозвана. Обновите каталог; старые запросы недоступны.");
      return c;
    }
    async function read() {
      await verifyContext();
      const view = vmShellProposalView(
        await api("qemu-shell-proposal-view", name, {
          generation: gen,
        }),
        expected,
      );
      if (!view) throw Error("Некорректный список VM-запросов. Запросы недоступны.");
      // Recheck the independent catalog after the response, not guest data.
      const current = await verifyContext();
      return {
        view,
        current,
      };
    }
    async function verifyEntry(entry) {
      const { view, current } = await read();
      const e = view.requests.find((r) => r.requestId === entry.requestId);
      if (!same(e, entry)) throw Error("Запрос изменился или больше не доступен. Обновите список.");
      return {
        entry: e,
        current,
      };
    }
    function reportControls(entry) {
      const statuses = [
        ["succeeded", "Выполнено"],
        ["failed", "Ошибка"],
        ["cancelled", "Отменено"],
        ["declined", "Отклонено"],
      ];
      const pick = control(
        "select",
        {},
        <option value="">Выберите статус</option>,
        ...statuses.map(([value, label]) => <option value={value}>{label}</option>),
      );
      const note = area({
        value: "",
        autoComplete: "off",
        spellCheck: false,
        placeholder: "Напишите безопасный для VM текст",
      });
      async function send(withText) {
        const selected = statuses.find(([value]) => value === pick.value);
        if (!selected) throw Error("Сначала выберите статус.");
        const [outcome, title] = selected;
        const owner_text = note.value;
        if (withText && !validOwnerText(owner_text))
          throw Error(
            "Введите сообщение до 4096 байт UTF-8. Допустимы русские буквы, печатные символы ASCII, переводы строк и табуляция.",
          );
        await verifyEntry(entry);
        const summary = withText
          ? "Сообщение целиком: " + JSON.stringify(owner_text)
          : "Только статус, без сообщения.";
        if (
          !(await ask(
            "Передать ответ в VM? Чат не подтверждён.\n" +
              name +
              " · поколение " +
              gen +
              "\nПроект: " +
              project +
              "\nRequest ID: " +
              entry.requestId +
              "\nСтатус: " +
              title +
              " (" +
              outcome +
              ")\n" +
              summary +
              "\nБез запуска команды и автоматической передачи stdout/stderr. Получить ответ можно один раз.\n" +
              path +
              "\n" +
              target,
          ))
        )
          return;
        await verifyEntry(entry);
        if (withText && note.value !== owner_text) throw Error("Текст изменился. Подтвердите заново.");
        const payload = {
          generation: gen,
          project,
          request_id: entry.requestId,
          outcome,
        };
        if (withText)
          Object.assign(payload, {
            owner_text,
            confirm_owner_text: owner_text,
          });
        if (!ack(await api("qemu-shell-proposal-result", name, payload), "owner-result-ready"))
          throw Error("Ответ не подтверждён. Обновите список. Автоматического повтора не будет.");
        feedback.set(
          <p>
            {"Статус «" +
              title +
              "»" +
              (withText ? " и ваше сообщение" : "") +
              " доступны для однократного получения в VM. Получение не подтверждено."}
          </p>,
        );
      }
      return (
        <Actions>
          <Field label="Ваш ответ на запрос Host Shell" model={pick} />
          <Action run={() => send(false)}>Передать статус в VM</Action>
          <Field label="Сообщение владельца для VM" model={note} />
          <p>
            До 4096 байт UTF-8. Русские буквы, печатные символы ASCII, переводы строк и табуляция. Не
            указывайте секреты. Чат не подтверждён.
          </p>
          <Action run={() => send(true)}>Передать статус и сообщение в VM</Action>
        </Actions>
      );
    }
    const quickEnabled = session.catalog.qemu?.capabilities?.host_shell_vm_quick === true;
    const repeatRules = slot("div", {
        className: "stack",
      }),
      recent = slot("div", {
        className: "stack",
      });
    const command = (operation, data = {}) =>
      api("host-command-" + operation, "", {
        project,
        ...data,
      });
    let watcher = null,
      knownRules = [],
      lastView = null,
      accessChoice = null;
    const blockedAuto = new Set();
    const onPage = () =>
      panelRevision === session.renderRevision && session.tab === (inbox ? "approvals" : "vms");
    const currentRules = () => knownRules.filter((r) => r.vm === name && r.generation === gen);
    function scheduleWatch(delay = 1500) {
      if (watcher !== null) {
        clearTimeout(watcher);
        watcher = null;
      }
      if (!quickEnabled || !onPage() || (!inbox && !currentRules().length)) return;
      watcher = setTimeout(async () => {
        watcher = null;
        if (!onPage()) return;
        if (!session.busy && !session.pendingHostPlan) {
          await act(async () => {
            try {
              await refresh(true, true);
            } catch (e) {
              lastView = null;
              output.set(<p>Очередь недоступна. Обновите список VM.</p>);
              throw e;
            }
          });
        } else scheduleWatch();
      }, delay);
      watcher?.unref?.();
    }
    async function loadRules() {
      if (!quickEnabled) return;
      const r = await command("rules-list");
      if (
        !Array.isArray(r.rules) ||
        r.rules.length > 32 ||
        r.rules.some(
          (x) =>
            !exact(x, ["id", "vm", "generation", "spec", "delivery"]) ||
            !lowerHex(x.id, 32) ||
            !vmName(x.vm) ||
            !generation(x.generation) ||
            !specView(x.spec, "a".repeat(32)) ||
            !["status", "text"].includes(x.delivery),
        )
      )
        throw Error("Список разрешений Host Shell не подтверждён.");
      const next = r.rules.map((x) => ({
        ...x,
        spec: specView(x.spec, "a".repeat(32)),
      }));
      if (same(knownRules, next) && repeatRules.items.length) return;
      knownRules = next;
      repeatRules.set(
        ...knownRules.map((r) => (
          <Card>
            <h3>{"Разрешать всегда · " + r.vm + " · поколение " + r.generation}</h3>
            <p>
              {r.delivery === "text"
                ? "Ограниченный вывод передаётся в VM"
                : "Автоматически передаётся только статус"}
            </p>
            <pre>{JSON.stringify(r.spec, null, 2)}</pre>
            <Action
              run={async () => {
                requireNoHostPlan();
                if (!(await ask("Отозвать точное разрешение этой команды?"))) return;
                const revoked = await command("rule-revoke", {
                  id: r.id,
                });
                if (revoked.status !== "revoked") throw Error("Отзыв не подтверждён.");
                await refresh();
              }}
            >
              Отозвать разрешение Host Shell
            </Action>
          </Card>
        )),
      );
      if (!knownRules.length) repeatRules.set(<p>Постоянных разрешений команд нет.</p>);
    }
    async function quickPrepare(entry, automatic = false) {
      requireNoHostPlan();
      const verified = await verifyEntry(entry);
      if (verified.current.qemu?.capabilities?.host_shell_vm_quick !== true)
        throw Error("Быстрое подтверждение недоступно.");
      let r;
      const origin = {
        vm: name,
        generation: gen,
        request_id: entry.requestId,
      };
      try {
        r = await command("prepare-vm", origin);
      } catch (error) {
        if (verified.current.qemu?.capabilities?.host_shell_vm_access !== true) throw error;
        if (automatic) {
          blockedAuto.add(entry.requestId);
          await refresh(false);
          return;
        }
        const needed = await command("access-vm", origin);
        if (needed.status === "no_missing_toolchain") throw error;
        if (
          !exact(needed, [
            "status",
            "ticket",
            "program",
            "directory",
            "rights",
            "directory_tree",
            "vm",
            "generation",
            "request_id",
          ]) ||
          needed.status !== "access_needed" ||
          !lowerHex(needed.ticket, 32) ||
          typeof needed.program !== "string" ||
          typeof needed.directory !== "string" ||
          !needed.directory.startsWith("/") ||
          needed.program.slice(0, needed.program.lastIndexOf("/")) !== needed.directory ||
          !exact(needed.rights, ["read", "write", "execute"]) ||
          needed.rights.read !== true ||
          needed.rights.write !== false ||
          needed.rights.execute !== true ||
          needed.directory_tree !== true ||
          needed.vm !== name ||
          needed.generation !== gen ||
          needed.request_id !== entry.requestId
        )
          throw Error("Предложение доступа Toolchain не подтверждено.");
        const accessTicket = needed.ticket;
        accessChoice = {
          ticket: accessTicket,
          entry,
        };
        // Preserve the suggestion while the inbox watcher sees the same list.
        lastView = (await read()).view;
        const approve = async (saved) => {
          if (accessChoice?.ticket !== accessTicket || !onPage())
            throw Error("Предложение доступа устарело.");
          await verifyEntry(entry);
          if (
            !(await ask(
              detail +
                "\nRequest ID: " +
                entry.requestId +
                "\nПрограмма: " +
                needed.program +
                "\nКаталог: " +
                needed.directory +
                "\nЧтение и выполнение всего дерева, без записи и без доступа VM к каталогу. Проверьте содержимое." +
                (saved
                  ? "\nДобавить в Toolchain до отзыва для этого проекта?"
                  : "\nРазрешить только для этого запроса и одного запуска?") +
                "\nКоманда ещё не запускается.",
            ))
          )
            return;
          await verifyEntry(entry);
          if (accessChoice?.ticket !== accessTicket) throw Error("Предложение доступа устарело.");
          accessChoice = null;
          lastView = null;
          const grant = await command("grant-vm", {
            ticket: accessTicket,
            saved,
          });
          if (
            !exact(grant, ["status", "saved", "directory", "grant"]) ||
            grant.status !== "access_granted" ||
            grant.saved !== saved ||
            grant.directory !== needed.directory ||
            !lowerHex(grant.grant, 32)
          )
            throw Error("Доступ не подтверждён. Проверьте Toolchain; автоматического повтора нет.");
          feedback.set(
            <p>
              {saved ? "Каталог добавлен в Toolchain." : "Каталог разрешён только для исходного запроса."}
            </p>,
          );
          await quickPrepare(entry);
        };
        output.set(
          <Card>
            <h3>Требуется доступ Toolchain</h3>
            <p>{detail}</p>
            <p>{"Request ID: " + entry.requestId}</p>
            <p>{"Программа: " + needed.program}</p>
            <p>{"Каталог: " + needed.directory}</p>
            <p>
              Чтение и выполнение содержимого каталога и подкаталогов. Без записи, без монтирования в VM. Это
              не разрешение на запуск.
            </p>
            <Actions>
              <Action run={() => approve(false)} primary={true}>
                Разрешить доступ один раз
              </Action>
              <Action run={() => approve(true)}>Разрешать всегда · добавить в Toolchain</Action>
              <Action
                run={async () => {
                  accessChoice = null;
                  lastView = null;
                  await refresh(false);
                }}
              >
                Отменить запрос доступа
              </Action>
            </Actions>
          </Card>,
        );
        scheduleWatch();
        return;
      }
      accessChoice = null;
      if (
        !r ||
        r.status !== "awaiting_owner" ||
        !lowerHex(r.ticket, 32) ||
        !r.review ||
        typeof r.rememberable !== "boolean" ||
        !(
          r.rule === null ||
          (exact(r.rule, ["id", "delivery"]) &&
            lowerHex(r.rule.id, 32) &&
            ["status", "text"].includes(r.rule.delivery))
        )
      )
        throw Error("План VM не подтверждён.");
      const ticket = r.ticket,
        review = JSON.stringify(r.review, null, 2);
      session.pendingHostPlan = {
        project,
        ticket,
      };
      lastView = null;
      const shareText = control("input", {
        type: "checkbox",
        checked: false,
      });
      const check = () =>
        session.pendingHostPlan?.ticket === ticket && session.pendingHostPlan.project === project && onPage();
      async function run(approval, delivery) {
        if (!check()) throw Error("План устарел.");
        if (
          approval !== "reuse" &&
          !(await ask(
            (approval === "always"
              ? "Разрешать всегда эту точную команду до отзыва или нового запуска VM?"
              : "Разрешить один запуск?") +
              "\n" +
              detail +
              "\nRequest ID: " +
              entry.requestId +
              "\n" +
              review +
              "\n" +
              (delivery === "text"
                ? "В VM будет автоматически передан ограниченный вывод. Он может содержать личные данные."
                : "В VM автоматически передаётся только статус."),
          ))
        )
          return;
        blockedAuto.add(entry.requestId);
        session.pendingHostPlan = null;
        const running = feedbackText("Выполняется Host Shell…");
        const stop = action(
          "Остановить Host Shell",
          async () => {
            stop.disabled = true;
            try {
              const x = await command("stop", {
                ticket,
              });
              if (x.status !== "cancelled") throw Error();
              running.content = "Команда остановлена.";
            } catch {
              running.content = "Остановка не подтверждена.";
              stop.disabled = false;
            }
          },
          false,
          false,
          true,
        );
        output.set(running, stop);
        let x;
        try {
          x = await command("run-vm", {
            ticket,
            approval,
            delivery,
          });
        } catch (e) {
          output.set(<p>Выполнение не подтверждено. Автоматического повтора не будет.</p>);
          throw e;
        }
        recent.set(
          <h3>Последний ответ Host Shell</h3>,
          <p>
            {"Статус: " +
              x.status +
              " · " +
              (x.vm_delivery === "ready" ? "Ответ доступен в VM" : "Доставка не подтверждена")}
          </p>,
          <p>stdout (владелец)</p>,
          <pre>{x.stdout || ""}</pre>,
          <p>stderr (владелец)</p>,
          <pre>{x.stderr || ""}</pre>,
        );
        await refresh(false);
      }
      if (
        automatic &&
        r.rule &&
        currentRules().some(
          (x) =>
            x.id === r.rule.id &&
            x.delivery === r.rule.delivery &&
            JSON.stringify(x.spec) === JSON.stringify(entry.spec),
        )
      ) {
        await run("reuse", r.rule.delivery);
        return;
      }
      if (automatic) blockedAuto.add(entry.requestId);
      output.set(
        <Card>
          <h3>Команда на Mac</h3>
          <p>{detail}</p>
          <p>{"Request ID: " + entry.requestId}</p>
          <pre>{review}</pre>
          <Field label="Автоматически передавать ограниченный текст вывода в VM" model={shareText} />
          <p>
            Если флажок снят, VM получит только статус. Текст может содержать чувствительные данные. Чат не
            подтверждён.
          </p>
          {present(
            r.rule
              ? [
                  <Action run={() => run("reuse", r.rule.delivery)}>
                    Использовать ранее выданное разрешение
                  </Action>,
                ]
              : [],
          )}
          <Actions>
            <Action run={() => run("once", shareText.checked ? "text" : "status")} primary={true}>
              Разрешить один раз
            </Action>
            {present(
              r.rememberable
                ? [
                    <Action run={() => run("always", shareText.checked ? "text" : "status")}>
                      Разрешать всегда (этот запуск VM)
                    </Action>,
                  ]
                : [],
            )}
            <Action
              run={async () => {
                if (!check()) return;
                const x = await command("cancel", {
                  ticket,
                });
                if (x.status !== "cancelled") throw Error("Отмена не подтверждена.");
                session.pendingHostPlan = null;
                await refresh(false);
              }}
            >
              Отменить проверку
            </Action>
          </Actions>
        </Card>,
      );
    }
    async function refresh(allowAuto = true, background = false) {
      const { view } = await read();
      if (!background) feedback.set();
      await loadRules();
      if (quickEnabled && allowAuto && !session.pendingHostPlan && !accessChoice) {
        const matched = view.requests.find(
          (e) =>
            !blockedAuto.has(e.requestId) &&
            currentRules().some((r) => JSON.stringify(r.spec) === JSON.stringify(e.spec)),
        );
        if (matched) {
          try {
            await quickPrepare(matched, true);
          } catch (e) {
            knownRules = [];
            throw e;
          }
          if (!session.pendingHostPlan) scheduleWatch();
          return;
        }
      }
      if (
        background &&
        (same(lastView, view) || (accessChoice && view.requests.some((e) => same(e, accessChoice.entry))))
      ) {
        scheduleWatch();
        return;
      }
      lastView = view;
      accessChoice = null;
      output.set(
        <p>{"Ожидают: " + view.requests.length + "/4 · оставшиеся уникальные запросы: " + view.remaining}</p>,
        ...view.requests.map((entry) => (
          <Card>
            <h3>{entry.statusLabel}</h3>
            <p>{"Request ID: " + entry.requestId}</p>
            <pre>{JSON.stringify(entry.spec, null, 2)}</pre>
            {present(
              inbox ? <Fold title="Ручной ответ">{reportControls(entry)}</Fold> : reportControls(entry),
            )}
            <Actions>
              {present(
                quickEnabled
                  ? [
                      <Action run={() => quickPrepare(entry)} primary={true}>
                        Проверить и разрешить команду
                      </Action>,
                    ]
                  : [],
              )}
              {present(
                inbox
                  ? [
                      <Action
                        run={async () => {
                          requireNoHostPlan();
                          await verifyEntry(entry);
                          if (
                            !(await ask(
                              detail +
                                "\nRequest ID: " +
                                entry.requestId +
                                "\nОтклонить этот запрос и передать статус в VM?",
                            ))
                          )
                            return;
                          await verifyEntry(entry);
                          if (
                            !ack(
                              await api("qemu-shell-proposal-result", name, {
                                generation: gen,
                                project,
                                request_id: entry.requestId,
                                outcome: "declined",
                              }),
                              "owner-result-ready",
                            )
                          )
                            throw Error("Отказ не подтверждён.");
                          await refresh(false);
                          feedback.set(<p>Запрос отклонён. VM может получить статус.</p>);
                        }}
                      >
                        Отклонить
                      </Action>,
                    ]
                  : [],
              )}
              <Action
                run={async () => {
                  requireNoHostPlan();
                  await verifyEntry(entry);
                  if (
                    !(await ask(
                      detail +
                        "\nRequest ID: " +
                        entry.requestId +
                        "\n" +
                        JSON.stringify(entry.spec, null, 2) +
                        "\nЗагрузить только поля в Host Shell этого проекта? Запуска и выдачи прав не будет.",
                    ))
                  )
                    return;
                  const verified = await verifyEntry(entry);
                  requireNoHostPlan();
                  if (verified.current.qemu?.capabilities?.host_command !== true)
                    throw Error("Host Shell недоступен. Поля не загружены.");
                  // The import is consumed by this exact render only, never persisted.
                  session.catalog = verified.current;
                  session.hostProject = context.project;
                  session.tab = globalProjects() ? "host" : "projects";
                  render({
                    context,
                    entry: verified.entry,
                  });
                  notice(
                    "Запрос загружен в Host Shell выбранного проекта. Подготовка и подтверждение выполняются отдельно.",
                  );
                }}
              >
                Загрузить в Host Shell выбранного проекта
              </Action>
              <Action
                run={async () => {
                  await verifyEntry(entry);
                  if (
                    !(await ask(
                      detail +
                        "\nRequest ID: " +
                        entry.requestId +
                        "\nУбрать именно этот запрос? Это не отменяет отдельный Host Shell план.",
                    ))
                  )
                    return;
                  await verifyEntry(entry);
                  if (
                    !ack(
                      await api("qemu-shell-proposal-dismiss", name, {
                        generation: gen,
                        request_id: entry.requestId,
                      }),
                      "dismissed-not-executed",
                    )
                  )
                    throw Error("Удаление не подтверждено. Обновите список, без автоматического повтора.");
                  await refresh();
                  feedback.set(
                    <p>
                      Запрос убран из очереди. Это не отменяет отдельный Host Shell план и не сообщает о
                      результате команды.
                    </p>,
                  );
                }}
              >
                Убрать запрос VM
              </Action>
            </Actions>
          </Card>
        )),
        ...(!view.requests.length ? [<p>Запросов пока нет.</p>] : []),
      );
      scheduleWatch();
    }
    const pairBox = slot("div", {
        className: "stack",
      }),
      pairInfo = slot("div", {});
    if (session.catalog.qemu?.capabilities?.paseo_vm_approval === true)
      pairBox.extend(
        <h3>Подтверждения в Paseo</h3>,
        <p>
          Подключается локальный daemon на Mac, только к этой VM и проекту. Код не отправляйте агенту или
          гостевой VM.
        </p>,
        <Actions>
          <Action
            run={async () => {
              requireNoHostPlan();
              await verifyContext();
              if (
                !(await ask(
                  detail +
                    "\nРазрешить доверенному локальному Paseo подтверждать запросы этой VM в течение 30 минут? Новый код отзывает предыдущую связку.",
                ))
              )
                return;
              await verifyContext();
              const r = await api("paseo-approval-issue", "", {
                vm: name,
                generation: gen,
                project,
              });
              if (
                !exact(r, ["status", "code", "seconds"]) ||
                r.status !== "pairing_code" ||
                !lowerHex(r.code, 32) ||
                r.seconds !== 120
              )
                throw Error("Код не подтверждён.");
              pairInfo.set(
                <p>
                  Код действует 2 минуты, один раз. Введите его только в Host Shell локального Paseo на Mac.
                </p>,
                control("input", {
                  "aria-label": "Одноразовый код Paseo",
                  readOnly: true,
                  value: r.code,
                }),
              );
            }}
          >
            Подключить Paseo
          </Action>
          <Action
            run={async () => {
              if (!(await ask("Отозвать подтверждения Paseo для " + name + "?"))) return;
              const r = await api("paseo-approval-revoke", "", {
                vm: name,
                generation: gen,
                project,
              });
              if (r.status !== "revoked") throw Error("Отзыв не подтверждён.");
              pairInfo.set(<p>Связка отозвана.</p>);
            }}
          >
            Отозвать сопряжение Paseo
          </Action>
        </Actions>,
        pairInfo,
      );
    const contents = [
      introduction,
      <p>{detail}</p>,
      ...(session.catalog.qemu?.capabilities?.paseo_vm_approval === true ? [pairBox] : []),
      <p>
        Связка не означает, что общий проект уже подключён внутри гостя. Если просмотр недоступен, проверьте
        готовность VM и повторите обновление вручную.
      </p>,
      <Actions>
        <Action run={refresh}>Обновить запросы VM</Action>
        <Action
          run={async () => {
            output.set();
            feedback.set();
            await verifyContext();
            if (
              !(await ask(
                detail +
                  "\nОтозвать канал и удалить запросы этого запуска? Это не останавливает VM или самостоятельную команду.",
              ))
            )
              return;
            await verifyContext();
            if (
              !ack(
                await api("qemu-shell-proposal-revoke", name, {
                  generation: gen,
                }),
                "revoked",
              )
            )
              throw Error("Отзыв не подтверждён. Обновите каталог, без автоматического повтора.");
            await load(inbox ? "approvals" : "vms");
            notice("Канал запросов отозван.");
          }}
        >
          Отозвать канал запросов VM
        </Action>
      </Actions>,
      feedback,
      ...(quickEnabled ? [repeatRules, recent] : []),
      output,
    ];
    if (inbox) {
      function watch() {
        scheduleWatch(0);
        return () => clearTimeout(watcher);
      }
      return (
        <InboxCard title={label} watch={watch}>
          {present(contents)}
        </InboxCard>
      );
    }
    return <Fold title={label}>{present(contents)}</Fold>;
  }
  return { vmProposalCard };
}
