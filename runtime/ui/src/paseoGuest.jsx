import { verifiedLocalSsh, exactProposal } from "./contracts.js";
import {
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
  vmTitle,
} from "./components.jsx";
export function paseoGuestFeatures(session) {
  const { notice, api, ask, progress } = session;
  function paseoFirstBootStatus(vm) {
    const state = vm.preferences?.paseo_first_boot?.state;
    const labels = {
      pending: "Paseo: ожидает подготовки при первом запуске. Runtime выполнит подготовку один раз.",
      staged:
        "Paseo: пакеты подготовлены. Демон не запущен автоматически, аккаунты и провайдеры не настроены.",
      failed: "Paseo: подготовка при первом запуске не выполнена. Автоматического повтора не будет.",
      ambiguous:
        "Paseo: результат подготовки не подтверждён. Автоматического повтора не будет; проверьте состояние вручную.",
    };
    if (typeof state === "string" && Object.hasOwn(labels, state)) return <p>{labels[state]}</p>;
    if (session.catalog.qemu.capabilities?.paseo_first_boot_auto === true)
      return <p>{vm.preferences?.proxy || vm.approved_proxy ? "Paseo: подключение через прокси пока не поддерживается." : "Paseo: пакеты ещё не подготовлены."}</p>;
    return null;
  }
  function paseoStageCard(vm) {
    const cap = session.catalog.qemu.capabilities;
    if (cap?.paseo_package_stage !== true) return null;
    if (cap?.paseo_first_boot_auto === true && ["pending", "staged"].includes(vm.preferences?.paseo_first_boot?.state)) return null;
    const supported = cap.local_ssh === true;
    const running = vm.state === "Running" && vm.console === true;
    const isolated =
      vm.network === "offline" && !vm.approved_proxy && Array.isArray(vm.mounts) && vm.mounts.length === 0;
    const eligible =
      supported && running && isolated && vm.preferences?.paseo_first_boot?.state !== "pending";
    let sshReady = eligible && vm.local_ssh?.state === "ready";
    const message = feedbackText(
      vm.preferences?.paseo_first_boot?.state === "pending"
        ? "Подготовку первого запуска выполняет Runtime."
        : sshReady
          ? "Локальное SSH готово."
          : "Для подготовки подтвердите готовность локального SSH.",
    );
    let stage;
    const verify = action(
      "Проверить SSH для Paseo",
      async () => {
        sshReady = false;
        stage.disabled = true;
        const reply = await api("qemu-ssh-info", vm.name, {
          verify: true,
        });
        sshReady = !!verifiedLocalSsh(reply, true, supported, vm.name);
        stage.disabled = !sshReady;
        message.content = sshReady ? "Локальное SSH готово." : "Локальное SSH пока не подтверждено.";
      },
      !eligible || !vm.local_ssh || !["pending", "ready"].includes(vm.local_ssh.state),
    );
    stage = action(
      "Подготовить пакеты Paseo",
      async () => {
        if (!eligible || !sshReady) return;
        if (
          !(await ask(
            "Подготовить проверенные локальные пакеты Paseo в VM «" +
              vmTitle(vm) +
              "»? Демон и провайдеры не запускаются и не настраиваются. Интернет VM не включается.",
          ))
        )
          return;
        stage.disabled = true;
        verify.disabled = true;
        sshReady = false;
        message.content = "Подготовка пакетов…";
        try {
          const opened = await api("qemu-console-open", vm.name);
          if (typeof opened?.terminal !== "string" || !/^[a-f0-9]{32}$/.test(opened.terminal))
            throw Error("Не подтверждён текущий сеанс VM.");
          const result = await api("qemu-paseo-stage", vm.name, {
            terminal: opened.terminal,
          });
          if (
            result?.state !== "staged" ||
            result.version !== "0.22.4" ||
            result.arch !== "arm64" ||
            result.daemon_started !== false ||
            result.provider_configured !== false
          )
            throw Error("Runtime не подтвердил безопасную подготовку пакетов Paseo.");
          message.content =
            "Пакеты Paseo " + result.version + " подготовлены. Демон не запущен, провайдеры не настроены.";
        } catch (error) {
          message.content = "Подготовка не подтверждена. Обновите список VM перед повторным ручным запуском.";
          throw error;
        }
      },
      !eligible || !sshReady,
      true,
    );
    return (
      <Fold title="Подготовка Paseo">
        <p>
          Подготовьте проверенный кеш пакетов в разделе Paseo. Размещение в VM только копирует и размещает
          закреплённые пакеты в запущенной изолированной VM; не запускает демон и не настраивает аккаунты или
          провайдеры.
        </p>
        <p>
          {isolated
            ? "Требуется запущенная VM с доступной консолью и подтверждённым локальным SSH."
            : "Доступно только при отключённой сети VM и без подключённых папок."}
        </p>
        <Actions>
          {present(verify)}
          {present(stage)}
        </Actions>
        {present(message)}
      </Fold>
    );
  }
  function paseoLinkCard(vm) {
    const cap = session.catalog.qemu.capabilities;
    if (cap?.paseo_connection !== true) return null;
    const running = vm.state === "Running" && vm.console === true && cap.local_ssh === true && !!vm.local_ssh;
    const allowed =
      running &&
      vm.network === "offline" &&
      !vm.approved_proxy &&
      vm.preferences?.paseo_first_boot?.state !== "pending";
    const details = slot("div", {
      className: "stack",
    });
    const valid = (r) =>
      (r?.state === "disconnected" && exactProposal(r, ["state"])) ||
      (exactProposal(r, ["state", "host", "port", "password", "version", "desktop_registered"]) &&
        r.state === "ready" &&
        r.host === "127.0.0.1" &&
        Number.isInteger(r.port) &&
        r.port >= 1024 &&
        r.port <= 65535 &&
        typeof r.password === "string" &&
        /^[a-f0-9]{48}$/.test(r.password) &&
        r.version === "0.22.4" &&
        r.desktop_registered === false);
    const show = (r) => {
      if (!valid(r)) throw Error("Runtime не подтвердил состояние подключения Paseo.");
      if (r.state === "disconnected") {
        details.set(<p>Соединение отключено.</p>);
        start.disabled = !allowed;
        stop.disabled = true;
        return;
      }
      start.disabled = true;
      stop.disabled = false;
      const address = input("", `${r.host}:${r.port}`);
      address.readOnly = true;
      const password = control("input", {
        type: "password",
        value: r.password,
        readOnly: true,
      });
      const copy = async (input) => {
        if (globalThis.navigator?.clipboard?.writeText) {
          await navigator.clipboard.writeText(input.value);
          notice("Скопировано.");
        } else {
          input.select?.();
          notice("Скопируйте значение из поля.");
        }
      };
      details.set(
        <p>{"Локальный daemon Paseo " + r.version + " готов. Рабочий клиент ещё не зарегистрирован."}</p>,
        <Field label="Адрес для Direct connection" model={address} />,
        <Action run={() => copy(address)}>Скопировать адрес</Action>,
        <Field label="Пароль daemon" model={password} />,
        <Actions>
          <Action run={() => copy(password)}>Скопировать пароль</Action>
          <Action
            run={() => {
              password.type = password.type === "password" ? "text" : "password";
            }}
          >
            Показать / скрыть пароль
          </Action>
        </Actions>,
        <p>
          В установленном Paseo: Settings → Add host → Direct connection. Укажите адрес и пароль. Это
          локальное соединение с текущим запуском VM; после отключения адрес и пароль перестают действовать.
        </p>,
      );
    };
    const request = async (op) => {
      const opened = await api("qemu-console-open", vm.name);
      if (typeof opened?.terminal !== "string" || !/^[a-f0-9]{32}$/.test(opened.terminal))
        throw Error("Не подтверждён текущий сеанс VM.");
      const r = await api(op, vm.name, {
        terminal: opened.terminal,
      });
      show(r);
    };
    const start = action(
      "Подключить Paseo",
      async () => {
        if (
          !allowed ||
          !(await ask(
            "Запустить локальный daemon Paseo в VM «" +
              vmTitle(vm) +
              "» и открыть канал только к нему? Аккаунты и провайдеры не настраиваются.",
          ))
        )
          return;
        progress.content = "Запуск локального Paseo…";
        await request("qemu-paseo-connect");
      },
      !allowed,
      true,
    );
    const stop = action(
      "Отключить Paseo",
      async () => {
        if (!(await ask("Остановить daemon и отозвать локальное подключение этой VM?"))) return;
        await request("qemu-paseo-disconnect");
      },
      !running,
    );
    return (
      <Fold title="Подключение Paseo">
        <p>
          {allowed
            ? "Запускает проверенный гостевой пакет и создаёт отдельное защищённое соединение с текущей VM. Общий SSH forwarding не включается."
            : "Для нового подключения необходима работающая обычная VM без внешней сети, с локальным SSH и подготовленными пакетами."}
        </p>
        <Actions>
          {present(start)}
          <Action run={() => request("qemu-paseo-connection-status")} disabled={!running}>
            Проверить подключение
          </Action>
          {present(stop)}
        </Actions>
        {present(details)}
      </Fold>
    );
  }
  return { paseoFirstBootStatus, paseoStageCard, paseoLinkCard };
}
