import { verifiedLocalSsh, exact, vmProposalProjects } from "./contracts.js";
import {
  Field,
  Action,
  Fold,
  present,
  action,
  control,
  feedbackText,
  slot,
  input,
  options,
  number,
} from "./components.jsx";
export function accessFeatures(session) {
  const { api, apply, load, ask } = session;
  function managementCard(vm) {
    const supported = session.catalog.qemu.capabilities?.local_ssh === true,
      x = vm.local_ssh;
    const details = slot("div", {
        className: "stack",
      }),
      running = vm.state === "Running";
    const configured = supported && x != null && ["stopped", "pending"].includes(x.state);
    async function check() {
      const reply = await api("qemu-ssh-info", vm.name, {
        verify: true,
      });
      const info = verifiedLocalSsh(reply, running, supported, vm.name);
      if (!info) {
        details.set(
          <p>SSH пока не подтверждён для текущего запуска. Обновите список и повторите проверку позже.</p>,
        );
        return;
      }
      let active = true;
      let timer = setTimeout(() => session.clearManagement(), 60000);
      timer.unref?.();
      session.clearManagement = () => {
        active = false;
        clearTimeout(timer);
        details.set();
        session.clearManagement = () => {};
      };
      const copied = feedbackText("");
      const copy = action(
        "Скопировать команду SSH",
        async () => {
          if (!active) return;
          try {
            await navigator.clipboard.writeText(info.command);
            if (active) copied.content = "Команда скопирована.";
          } catch {
            if (active) copied.content = "Выделите команду и скопируйте вручную.";
          }
        },
        false,
        false,
        true,
      );
      details.set(
        <h3>Проверено в текущем запуске</h3>,
        <p>Только локальный компьютер. Не адрес VM для телефона.</p>,
        <code>{info.user + "@" + info.host + ":" + info.port}</code>,
        <code>{info.fingerprint}</code>,
        <p>Команда для ручного запуска на этом Mac с проверенной локальной конфигурацией:</p>,
        <code>{info.command}</code>,
        copy,
        copied,
        <p>{"Конфигурация: " + info.configPath + " · SSH alias: " + info.alias}</p>,
        <p>
          В Paseo подключение хоста выполняется вручную штатным пунктом Settings → Add host → Remote SSH.
          Подключение Paseo и запуск агента не проверены. Прямой выход в сеть отключён, панель не регистрирует
          хост автоматически.
        </p>,
      );
    }
    const change = vm.ssh_change;
    const toggle =
      vm.state === "Stopped" &&
      typeof change?.enabled === "boolean" &&
      /^[a-f0-9]{32}$/.test(change.ticket) &&
      ((change.enabled && x?.state === "stopped") || (!change.enabled && x === null && supported));
    return (
      <Fold title="Локальное SSH-управление">
        <p>
          {!supported
            ? "Недоступно в текущем Runtime."
            : configured
              ? running
                ? "Запрошено для этой VM; готовность проверяется отдельно."
                : "Настроено для этой VM. Подключение только после запуска."
              : change
                ? "Проброс отключён. Ключи сохранены."
                : "Не включено при создании VM."}
        </p>
        <p>
          Только входящее локальное управление с компьютера. SSH не даёт прямого выхода в интернет. Ключи
          создаются только при первоначальной настройке VM.
        </p>
        {present(
          toggle ? (
            <Action
              run={() =>
                apply(
                  "qemu-local-ssh",
                  vm.name,
                  {
                    enabled: !change.enabled,
                    ticket: change.ticket,
                  },
                  vm.name +
                    " · " +
                    (change.enabled
                      ? "Отключить проброс при следующих запусках? Ключи сохранятся."
                      : "Разрешить при следующих запусках проброс с 127.0.0.1 на порт 22 этой VM?"),
                )
              }
            >
              {present(change.enabled ? "Отключить локальный SSH" : "Включить локальный SSH")}
            </Action>
          ) : null,
        )}
        <Action run={check} disabled={!configured || !running}>
          Проверить локальное SSH
        </Action>
        {present(details)}
      </Fold>
    );
  }
  function proxyCard(vm) {
    if (session.catalog.qemu.capabilities?.approved_proxy !== true) return null;
    const active = vm.approved_proxy;
    if (active) {
      const labels = {
        waiting: "Ожидаем гостевую службу",
        listening: "Служба слушает в VM",
        closed: "Канал закрыт",
      };
      return (
        <Fold title={"Прокси · " + (labels[active.status] || "Статус неизвестен")}>
          <p>{"Адрес для приложений в VM · " + active.guest}</p>
          <p>
            {"Прокси · " +
              (active.route.proxy_host || "127.0.0.1") +
              ":" +
              active.route.proxy_port +
              " → " +
              [active.route, ...(active.route.additional || [])]
                .map((d) => d.destination + ":" + d.port)
                .join(", ")}
          </p>
          <p>
            {"Туннелей открыто за запуск · " +
              active.connected +
              " · сейчас активно " +
              active.active +
              " · отказов по правилам " +
              active.denied +
              " · ошибок прокси " +
              active.failed}
          </p>
          <p>
            Счётчики относятся к этому запуску. Готовность службы не подтверждает доступность назначения.
            Перезапуск вернёт VM в автономный режим.
          </p>
          <Action run={() => load("vms")}>Обновить состояние</Action>
          <Action
            run={() =>
              apply("qemu-proxy-revoke", vm.name, {
                generation: active.generation,
              })
            }
          >
            Закрыть канал и отозвать доступ
          </Action>
        </Fold>
      );
    }
    if (vm.state !== "Stopped" || !vm.proxy_supported)
      return (
        <p>
          {vm.state === "Stopped" ? "Прокси недоступен для этой версии гостевой службы." : "Прокси отключён."}
        </p>
      );
    const protocol = options(
        [
          ["http", "HTTP CONNECT"],
          ["socks5", "SOCKS5 с DNS на прокси"],
        ],
        "http",
      ),
      upstream = number(1, 65535, 3128),
      destination = input("service.example"),
      port = number(1, 65535, 443),
      review = slot("div", {}),
      proxyHost = input("127.0.0.1"),
      extra = input("other.example:443, assets.example:443"),
      username = input(""),
      password = control("input", {
        type: "password",
        autoComplete: "off",
        value: "",
      });
    const combinedChoices =
      session.catalog.qemu.capabilities?.proxy_vm_shell_proposals === true
        ? vmProposalProjects(session.catalog, vm)
        : [];
    const combinedProject = combinedChoices.length
      ? options([["", "Только прокси"], ...combinedChoices.map((p) => [p.key, p.root + " · " + p.mode])], "")
      : null;
    const cardRevision = session.renderRevision;
    const selected = () => combinedProject?.value || "";
    let revision = 0;
    const routeFromForm = () => {
      const route = {
        protocol: protocol.value,
        proxy_port: upstream.valueAsNumber,
        destination: destination.value.trim().toLowerCase(),
        port: port.valueAsNumber,
      };
      const host = proxyHost.value.trim();
      if (host) route.proxy_host = host;
      if (extra.value.trim())
        route.additional = extra.value.split(",").map((item) => {
          const parts = item.trim().toLowerCase().split(":");
          if (parts.length !== 2 || !parts[0] || !/^\d+$/.test(parts[1]))
            throw Error("Укажите дополнительные назначения в формате домен:порт.");
          return {
            destination: parts[0],
            port: Number(parts[1]),
          };
        });
      if (username.value || password.value)
        route.credentials = {
          username: username.value,
          password: password.value,
        };
      return route;
    };
    const publicRoute = ({ credentials, ...route }) =>
      credentials
        ? {
            ...route,
            authenticated: true,
          }
        : route;
    const sameRoute = (a, b) =>
      a &&
      b &&
      Object.keys(a).length === Object.keys(b).length &&
      Object.entries(b).every(([k, v]) => JSON.stringify(a[k]) === JSON.stringify(v));
    function invalidate(message = "") {
      revision++;
      review.set(...(message ? [<p>{message}</p>] : []));
    }
    for (const control of [
      protocol,
      upstream,
      destination,
      port,
      proxyHost,
      extra,
      username,
      password,
      ...(combinedProject ? [combinedProject] : []),
    ]) {
      control.on("input", () => invalidate("Параметры изменились. Проверьте их заново."));
      control.on("change", () => invalidate("Параметры изменились. Проверьте их заново."));
    }
    return (
      <Fold title="Сеть · разрешить прокси на один запуск">
        <p>
          По умолчанию сеть отключена. Прямого подключения нет. Все приложения VM смогут подключаться только к
          указанным назначениям через один доверенный прокси. SOCKS5 передаёт логин и пароль без встроенного
          шифрования; используйте доверенный защищённый канал. Пароль не передаётся VM и не сохраняется.
        </p>
        <Field label="Протокол" model={protocol} />
        <Field label="IPv4 прокси (пусто – локальный)" model={proxyHost} />
        <Field label="Порт прокси" model={upstream} />
        <Field label="Разрешённое доменное имя" model={destination} />
        <Field label="Порт назначения" model={port} />
        <Field label="Дополнительные назначения через запятую" model={extra} />
        <Field label="Логин SOCKS5 (необязательно)" model={username} />
        <Field label="Пароль SOCKS5 (необязательно)" model={password} />
        {present(
          combinedProject
            ? [
                <Field label="Канал запросов Host Shell, общий проект" model={combinedProject} />,
                <p>
                  Дополнительный канал передаёт только запросы от непроверенного процесса VM. Ни одна команда
                  на Mac не запускается.
                </p>,
              ]
            : [],
        )}
        <Action
          run={async () => {
            session.clearProxyReview();
            invalidate();
            const route = routeFromForm(),
              preparedRevision = revision,
              created = Date.now(),
              project = selected();
            const choice = project ? combinedChoices.find((p) => p.key === project) : null;
            if (project && !choice) throw Error("Выберите уже подключённый общий проект.");
            const current = () =>
              cardRevision === session.renderRevision &&
              session.tab === "vms" &&
              preparedRevision === revision &&
              sameRoute(route, routeFromForm()) &&
              selected() === project &&
              Date.now() - created < 120000;
            const verify = async () => {
              if (!current()) return false;
              if (!choice) return true;
              const c = await api("catalog");
              const v = c?.qemu?.vms?.filter?.((x) => x?.name === vm.name);
              const p = v?.length === 1 ? vmProposalProjects(c, v[0]).find((x) => x.key === project) : null;
              return (
                current() &&
                c?.qemu?.capabilities?.proxy_vm_shell_proposals === true &&
                v?.length === 1 &&
                v[0].state === "Stopped" &&
                v[0].proxy_supported === true &&
                v[0].shell_proposal === null &&
                JSON.stringify(p) === JSON.stringify(choice)
              );
            };
            session.clearProxyReview = () =>
              invalidate("Предыдущая проверка больше не действует. Проверьте параметры заново.");
            if (!(await verify())) {
              invalidate("Проект или VM изменились. Обновите каталог.");
              return;
            }
            const {
              name,
              ticket,
              review: reply,
            } = await api(
              choice ? "qemu-proxy-shell-proposal-prepare" : "qemu-proxy-prepare",
              vm.name,
              choice
                ? {
                    route,
                    project,
                  }
                : {
                    route,
                  },
            );
            if (!(await verify())) return;
            const r = choice ? reply?.proxy : reply;
            if (
              choice &&
              (!exact(reply, ["proxy", "proposal"]) ||
                !exact(reply.proposal, [
                  "project",
                  "target",
                  "source",
                  "execution_supported",
                  "single_boot",
                ]) ||
                reply.proposal.project !== project ||
                reply.proposal.target !== choice.target ||
                reply.proposal.source !== "unverified-vm-workload" ||
                reply.proposal.execution_supported !== false ||
                reply.proposal.single_boot !== true)
            ) {
              invalidate();
              throw Error("Некорректная проверка канала запросов Runtime. Запуск не разрешён.");
            }
            const guest = route.protocol === "http" ? "http://127.0.0.1:3128" : "socks5h://127.0.0.1:1080";
            if (
              name !== vm.name ||
              !/^[a-f0-9]{32}$/.test(ticket || "") ||
              !r ||
              !sameRoute(r.route, publicRoute(route)) ||
              r.upstream !== (route.proxy_host || "127.0.0.1") ||
              r.guest !== guest ||
              r.single_boot !== true
            ) {
              invalidate();
              throw Error("Некорректная проверка прокси Runtime. Запуск не разрешён.");
            }
            const details =
              vm.name +
              " · " +
              route.protocol +
              " · " +
              (route.proxy_host || "127.0.0.1") +
              ":" +
              route.proxy_port +
              " → " +
              [route, ...(route.additional || [])].map((d) => d.destination + ":" + d.port).join(", ") +
              (route.credentials ? " · с аутентификацией" : "") +
              (choice
                ? "\nЗапросы VM · " +
                  choice.root +
                  " · " +
                  choice.key +
                  " · " +
                  choice.target +
                  ". Никакие команды не выполняются."
                : "");
            review.set(
              <h3>Доступ на один запуск</h3>,
              <p>{details}</p>,
              <p>{"Прокси в приложении гостя · " + guest}</p>,
              <p>Подтверждение действует не более двух минут. Изменение параметров отменяет проверку.</p>,
              <Action
                run={async () => {
                  if (!(await verify())) {
                    invalidate("Проверка устарела. Проверьте параметры заново.");
                    return;
                  }
                  if (!(await ask(details + "\nРазрешить доступ на этот запуск VM?"))) {
                    invalidate("Запуск не разрешён. Для нового запроса проверьте параметры заново.");
                    return;
                  }
                  // Confirmation may stay open past the ticket deadline.
                  if (!(await verify())) {
                    invalidate("Проверка устарела. Проверьте параметры заново.");
                    return;
                  }
                  invalidate();
                  username.value = "";
                  password.value = "";
                  await apply(choice ? "qemu-proxy-shell-proposal-start" : "qemu-proxy-start", vm.name, {
                    ticket,
                  });
                }}
              >
                Подтвердить и запустить VM
              </Action>,
            );
          }}
        >
          Проверить параметры
        </Action>
        {present(review)}
      </Fold>
    );
  }
  return { managementCard, proxyCard };
}
