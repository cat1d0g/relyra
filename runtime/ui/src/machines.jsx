import { ResourceControls } from "./resource-controls.jsx";
import { TerminalPanel } from "./terminal.jsx";
import {
  Card,
  Field,
  Action,
  Fold,
  present,
  slot,
  options,
  number,
  projectIcon,
  vmTitle,
} from "./components.jsx";
function MachineSummary({ vm }) {
  const running = vm.state === "Running";
  const status = running
    ? vm.ready
      ? "Запущена и готова"
      : "Запущена"
    : vm.state === "Stopped"
      ? "Остановлена"
      : vm.state;
  return (
    <div className="machine-summary">
      <span className={running ? "machine-info online" : "machine-info"}>{status}</span>
      <span>
        <b>{vm.cpus}</b> CPU
      </span>
      <span>
        <b>{vm.memory_mib / 1024}</b> ГиБ RAM
      </span>
      <span>
        Диск <b>{vm.disk_gib ?? "?"}</b> ГиБ
      </span>
    </div>
  );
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
        {running ? "Вкл" : "Выкл"}
      </button>
    );
    const remove = projectIcon(
      "trash",
      "Удалить VM",
      async () => {
        if (!(await ask("Удалить виртуальную машину «" + vmTitle(name) + "»?"))) return;
        if (!(await ask("Виртуальный диск и все данные внутри VM будут удалены безвозвратно. Продолжить?")))
          return;
        await apply("qemu-remove", name, {});
      },
      !stopped,
      "danger",
    );
    return (
      <div className="vm-power-controls">
        {toggle}
        <Action
          run={() =>
            apply("qemu-action", name, {
              action: "restart",
            })
          }
          disabled={!running}
        >
          Перезапустить
        </Action>
        {present(remove)}
      </div>
    );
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
      <Fold title="Настройки ресурсов">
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
        <Field label="Новый размер диска, ГиБ" model={size} />
        <Action
          run={() =>
            apply(
              "qemu-resize-disk",
              n,
              {
                disk_gib: size.valueAsNumber,
              },
              "Увеличить виртуальный диск? Уменьшение не поддерживается.",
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
      </Fold>
    );
    const title = (
      <div className="vm-card-heading">
        <h3>{vmTitle(n)}</h3>
        {powerControls(vm)}
      </div>
    );
    return (
      <Card className="machine">
        {title}
        <MachineSummary vm={vm} />
        {session.networkCheck(vm)}
        {(vm.sync_errors || []).map((e) => (
          <p>{e}</p>
        ))}
        {present(settings)}
        {present(persistent ? session.isolationCard(vm) : session.proxyCard(vm))}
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
        <Action run={() => openConsole(n, display)} disabled={!running || !vm.console}>
          Открыть консоль VM
        </Action>
        {present(display)}
      </Card>
    );
  }
  return { vmCard };
}
