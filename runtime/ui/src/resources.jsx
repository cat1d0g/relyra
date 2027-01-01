import {
  Field,
  Action,
  Fold,
  present,
  action,
  control,
  slot,
  input,
  options,
  number,
} from "./components.jsx";
export function resourcesFeatures(session) {
  const { notice, api, apply, ask } = session;
  function environmentFields(desired) {
    const entries = Object.entries(session.catalog.qemu.regions || {});
    if (!entries.length) return null;
    const unique = (property, label) => {
      const seen = new Set();
      return entries
        .filter(([, x]) => {
          if (seen.has(x[property])) return false;
          seen.add(x[property]);
          return true;
        })
        .map(([id, x]) => [id, label(x)]);
    };
    const selectPreset = (property, label, key) => {
      const selected = entries.find(([id]) => id === key)?.[1]?.[property];
      const opts = unique(property, label);
      const id =
        opts.find(([id]) => entries.find(([k]) => k === id)?.[1]?.[property] === selected)?.[0] || "utc";
      return options(opts, id);
    };
    const region = selectPreset(
      "locale",
      (r) => (r.locale === "C" ? "Стандартный (C.UTF-8)" : r.country + " · " + r.locale),
      desired.region,
    );
    const language = selectPreset(
      "locale",
      (r) => (r.locale === "C" ? "Английский (C.UTF-8)" : r.country + " · " + r.locale),
      desired.language,
    );
    const timezone = selectPreset("zone", (r) => r.zone + " · " + r.city, desired.timezone);
    return {
      view: (
        <div className="vm-network-grid">
          <Field label="Региональные форматы" model={region} />
          <Field label="Язык системы" model={language} />
          <Field label="Часовой пояс" model={timezone} />
        </div>
      ),
      get: () => ({
        region: region.value,
        language: language.value,
        timezone: timezone.value,
      }),
    };
  }
  function environmentSettings(vm) {
    if (session.catalog.qemu.capabilities?.vm_environment !== true) return null;
    const pref = vm.preferences || {},
      desired = pref.environment_pending ||
        pref.environment || {
          region: "utc",
          language: "utc",
          timezone: "utc",
        };
    const fields = environmentFields(desired);
    if (!fields)
      return (
        <div className="vm-isolation-section">
          <h3>Регион, язык и время</h3>
          <p>Список локалей недоступен.</p>
        </div>
      );
    const editable = vm.state === "Stopped" || vm.state === "Running";
    return (
      <div className="vm-isolation-section">
        <h3>Регион, язык и время</h3>
        {fields.view}
        {present(
          pref.environment_pending
            ? [
                <p>
                  {pref.environment_error
                    ? "Не применено: " + pref.environment_error
                    : pref.environment_armed
                      ? "Настраивается Ubuntu. Дождитесь готовности локального SSH и установки пакетов."
                      : "Настройки сохранены. Применятся после следующего запуска или перезапуска VM."}
                </p>,
              ]
            : pref.environment
              ? [<p>Настройки подтверждены внутри Ubuntu.</p>]
              : [<p>Фактические настройки Ubuntu ещё не менялись через эту панель.</p>],
        )}
        <p>
          Часовой пояс меняется без изменения системного времени. Недостающие языковые пакеты Runtime
          загружает на Mac и передаёт в VM по локальному SSH.
        </p>
        <Action
          run={() =>
            apply(
              "qemu-environment-save",
              vm.name,
              {
                environment: fields.get(),
              },
              "Сохранить настройки локали и часового пояса для следующего запуска этой VM?",
            )
          }
          disabled={!editable}
          primary={true}
        >
          Сохранить окружение
        </Action>
      </div>
    );
  }
  function networkCheck(vm) {
    if (vm.state !== "Running" || session.catalog.qemu.capabilities?.vm_network_check !== true) return null;
    const result = slot("span", {
      className: "vm-network-result",
    });
    return (
      <div className="vm-network-check">
        <Action
          run={async () => {
            result.set("Проверяю из VM…");
            try {
              const r = await api("qemu-network-check", vm.name);
              if (
                r.status === "online" &&
                typeof r.ip === "string" &&
                /^[0-9a-f:.]+$/i.test(r.ip) &&
                r.ip.length <= 45
              )
                result.set("Внешний IP: ", <code>{r.ip}</code>);
              else if (r.status === "offline") result.set("Без интернета");
              else result.set("Нет ответа от сервиса проверки IP.");
            } catch (e) {
              result.set("Проверка не удалась: " + e.message);
            }
          }}
        >
          Проверить сеть
        </Action>
        {present(result)}
      </div>
    );
  }
  function isolationCard(vm) {
    const saved = vm.preferences?.proxy,
      active = vm.approved_proxy;
    const mode = options(
        [
          ["offline", "Без интернета"],
          ["proxy", "Прокси"],
        ],
        saved ? "proxy" : "offline",
      ),
      protocol = options(
        [
          ["http", "HTTP"],
          ["socks5", "SOCKS5"],
        ],
        saved?.protocol || "socks5",
      ),
      host = input("IP-адрес прокси", saved?.proxy_host || "127.0.0.1"),
      port = number(1, 65535, saved?.proxy_port || 1080),
      username = input(saved?.authenticated ? "Логин сохранён (введите заново)" : "Необязательно"),
      password = control("input", {
        type: "password",
        autoComplete: "new-password",
        placeholder: saved?.authenticated ? "Пароль сохранён (введите заново)" : "Необязательно",
        value: "",
      });
    const proxyFields = slot(
      "div",
      {
        className: "vm-network-grid",
      },
      <Field label="Тип" model={protocol} />,
      <Field label="IP" model={host} />,
      <Field label="Порт" model={port} />,
      <Field label="Логин" model={username} />,
      <Field label="Пароль" model={password} />,
    );
    proxyFields.hidden = mode.value !== "proxy";
    mode.on("change", () => {
      proxyFields.hidden = mode.value !== "proxy";
    });
    const canEdit = vm.state === "Stopped" || vm.state === "Running";
    const status = active ? (
      <p>
        {"Сейчас: прокси " +
          (active.status === "listening"
            ? "подключён"
            : active.status === "waiting"
              ? "запускается"
              : "недоступен") +
          " · " +
          active.guest}
      </p>
    ) : (
      <p>{vm.state === "Running" ? "Сейчас: без интернета" : "VM остановлена."}</p>
    );
    const save = action(
      "Сохранить сеть",
      async () => {
        let route = null;
        if (mode.value === "proxy") {
          route = {
            protocol: protocol.value,
            proxy_host: host.value.trim(),
            proxy_port: port.valueAsNumber,
            policy: "upstream",
          };
          if (username.value || password.value) {
            if (!username.value || !password.value) throw Error("Укажите логин и пароль вместе.");
            route.credentials = {
              username: username.value,
              password: password.value,
            };
          }
          if (
            saved?.authenticated &&
            !route.credentials &&
            !(await ask("Сохранить без ранее сохранённых логина и пароля?"))
          )
            return;
        }
        const accepted = await ask(
          route
            ? "Сохранить этот прокси для всех последующих запусков VM? Прокси должен быть доверенным и самостоятельно ограничивать доступ к своим локальным сетям."
            : "Отключить прокси для этой VM?",
        );
        if (!accepted) return;
        await apply("qemu-network-save", vm.name, {
          route,
        });
        username.value = "";
        password.value = "";
        notice(
          vm.state === "Running" && route
            ? "Сеть сохранена. Новый прокси подключится после перезапуска."
            : "Настройки сети сохранены.",
        );
      },
      !canEdit,
      true,
    );
    return (
      <Fold title="Изоляция и окружение">
        <div className="vm-isolation-section">
          <h3>Сеть</h3>
          <Field label="Режим" model={mode} />
          {present(proxyFields)}
          {present(status)}
          {present(
            saved?.authenticated
              ? [
                  <p>
                    Реквизиты сохранены в приватном файле на Mac (не зашифрованы) и не передаются VM. При
                    изменении прокси введите их заново.
                  </p>,
                ]
              : [],
          )}
          <p>
            Прямой выход в сеть отключён. Если прокси недоступен, прямого подключения не будет. Приложения
            используют локальный адрес прокси внутри VM.
          </p>
          <p>
            HTTP и SOCKS5 сами по себе не шифруют реквизиты до прокси. Используйте доверенный защищённый
            канал.
          </p>
          {present(save)}
        </div>
        {environmentSettings(vm)}
        {session.lyraFilterSettings(vm)}
      </Fold>
    );
  }
  return { environmentFields, networkCheck, isolationCard };
}
