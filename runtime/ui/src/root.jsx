import { Component, useEffect, useLayoutEffect, useRef, useState } from "react";
import { createRoot } from "react-dom/client";
import { RelyraBrand, Button } from "../relyra-design-system.jsx";
import {
  Action,
  Confirmation,
  Card,
  Glyph,
  Runtime,
  useRuntime,
  useSnapshot,
  present,
} from "./components.jsx";
import { createSession } from "./session.js";
import { vmProposalContext } from "./contracts.js";
import { Setup } from "./setup.jsx";
import { Updates } from "./updates.jsx";

const sections = {
  projects: "Проекты",
  vms: "Виртуальные машины",
  host: "Host Shell",
  approvals: "Подтверждения",
  setup: "Настройка",
  paseo: "Paseo",
  updates: "Обновления",
};
function Rail({ tab, authorized }) {
  const { load, act, catalog } = useRuntime();
  const machines = catalog?.qemu.vms ?? [];
  const nav = useRef(null);
  useLayoutEffect(() => {
    const selected = nav.current?.querySelector?.("[aria-current]");
    if (selected && nav.current.scrollWidth > nav.current.clientWidth)
      nav.current.scrollLeft = selected.offsetLeft - nav.current.offsetLeft - 18;
  }, [tab]);
  return (
    <aside>
      <div className="sidebar">
        <div className="wordmark">
          <span className="sr" lang="en">
            relyra
          </span>
          <span aria-hidden="true">
            <RelyraBrand />
          </span>
          <small>Runtime</small>
        </div>
        <nav ref={nav} aria-label="Разделы Runtime">
          {Object.entries(sections).map(([id, label]) => (
            <button
              key={id}
              type="button"
              className="nav-item"
              disabled={!authorized}
              aria-current={tab === id ? "page" : undefined}
              onClick={() => act(() => load(id))}
            >
              <span className="nav-icon">
                <Glyph name={id} />
              </span>
              {label}
            </button>
          ))}
        </nav>
        <div className="system">
          {catalog && (
            <>
              Запущено VM · {machines.filter((vm) => vm?.state === "Running").length} из {machines.length}
            </>
          )}
        </div>
      </div>
    </aside>
  );
}
function RequestList() {
  const session = useRuntime();
  const automatic = session.catalog.qemu.capabilities?.host_shell_vm_quick === true;
  const [requests] = useState(() =>
    session.catalog.qemu.vms
      .filter((vm) => vmProposalContext(session.catalog, vm))
      .map((vm) => session.vmProposalCard(vm, true)),
  );
  return (
    <>
      <Card>
        <h3>Host Shell</h3>
        <p>
          Запросы от текущих запусков VM.{" "}
          {automatic && requests.length > 0 ? "Открытая очередь обновляется автоматически. " : ""}
          Новые VM появятся после обновления списка.
        </p>
        <Action run={() => session.load("approvals")}>Обновить список VM</Action>
      </Card>
      {requests.length ? (
        present(requests)
      ) : (
        <Card className="empty">
          <Glyph name="approvals" />
          <p>Нет VM с активным каналом Host Shell.</p>
        </Card>
      )}
    </>
  );
}
function Projects({ imported }) {
  const session = useRuntime();
  const [panels] = useState(() => session.projectPage(imported));
  return (
    <>
      {present(panels)}
      {session.globalProjects() && !session.catalog.project_groups.length && (
        <Card className="empty">
          <Glyph name="projects" />
          <h3>Пока нет проектов</h3>
          <p>Нажмите «+» рядом с заголовком «Проекты», чтобы добавить первый проект.</p>
        </Card>
      )}
    </>
  );
}
function Machines() {
  const session = useRuntime();
  const { vms, errors = [] } = session.catalog.qemu;
  const [form] = useState(() => session.creationForm());
  return (
    <>
      {form}
      {errors.map((error, index) => (
        <Card key={index}>
          <h3>{error.name}</h3>
          <p role="alert">{error.error}</p>
        </Card>
      ))}
      {vms.map((vm) => (
        <Machine key={vm.name} vm={vm} />
      ))}
    </>
  );
}
function Machine({ vm }) {
  const session = useRuntime();
  const [panel] = useState(() => session.vmCard(vm));
  return panel;
}
function Host({ imported }) {
  const session = useRuntime();
  const [panels] = useState(() => session.hostShellPage(imported));
  return present(panels);
}
function Paseo() {
  const session = useRuntime();
  const [panels] = useState(() => session.paseoPage());
  return present(panels);
}
const pages = {
  projects: Projects,
  vms: Machines,
  host: Host,
  approvals: RequestList,
  paseo: Paseo,
  setup: Setup,
  updates: Updates,
};
class PageBoundary extends Component {
  state = { failed: false };
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    if (this.state.failed)
      return (
        <Card>
          <p role="alert">Не удалось открыть раздел. Обновите каталог Runtime.</p>
        </Card>
      );
    return this.props.children;
  }
}
function App() {
  const session = useRuntime();
  const { tab, revision, authorized, progress, status, bad, dialog, imported } = useSnapshot(session.ui);
  const title = useRef(null);
  const previous = useRef(tab);
  useLayoutEffect(() => {
    if (imported)
      document
        .getElementById?.("vm-shell-import-" + imported.context.project)
        ?.scrollIntoView?.({ block: "start" });
    else if (previous.current !== tab) {
      title.current?.focus?.({ preventScroll: true });
      window.scrollTo?.(0, 0);
    }
    previous.current = tab;
  }, [tab, revision, imported]);
  useEffect(() => () => session.dispose(), [session]);
  const Page = pages[tab];
  const heading = !authorized
    ? "Нужна ссылка владельца"
    : !session.catalog
      ? "Каталог Runtime"
      : tab === "setup"
        ? "Подготовка виртуальных машин"
        : tab === "host"
          ? "Host Shell и Toolchain"
          : sections[tab];
  return (
    <>
      <button className="skip" type="button" onClick={() => title.current?.focus()}>
        К содержимому
      </button>
      <div className="workspace">
        <Rail tab={tab} authorized={authorized} />
        <main id="workspace" tabIndex={-1} aria-busy={!!progress}>
          <header>
            <span>relyra Runtime / {sections[tab]}</span>
            <Action run={() => session.load()} disabled={!authorized} variant="textbtn" className="refresh">
              <Glyph name="refresh" />
              Обновить
            </Action>
          </header>
          <h1 className="title" ref={title} tabIndex={-1}>
            {heading}
          </h1>
          <div className="page stack" key={revision}>
            {!authorized ? (
              <Card>
                <p>Откройте полную ссылку, напечатанную в терминале при запуске Runtime.</p>
              </Card>
            ) : !session.catalog ? (
              <p>
                {progress ? "Загрузка каталога…" : "Каталог недоступен. Повторите запрос кнопкой «Обновить»."}
              </p>
            ) : (
              <PageBoundary>
                <Page imported={imported} />
              </PageBoundary>
            )}
          </div>
        </main>
      </div>
      <div className="feedback" aria-live="polite">
        {progress && !dialog && (
          <div className="toast pending" role="status">
            <i className="spinner" aria-hidden="true" />
            {progress}
          </div>
        )}
        {status && (
          <div className={"toast" + (bad ? " problem" : "")} role={bad ? "alert" : "status"}>
            {status}
            <Button variant="textbtn" aria-label="Закрыть сообщение" onClick={() => session.notice("")}>
              <Glyph name="×" />
            </Button>
          </div>
        )}
      </div>
      {dialog && <Confirmation key={dialog.id} {...dialog} />}
    </>
  );
}
export function mountOwner(container, token, owner, options) {
  const session = createSession(token, owner, options);
  const root = createRoot(container);
  root.render(
    <Runtime.Provider value={session}>
      <App />
    </Runtime.Provider>,
  );
  const ready = owner ? session.act(() => session.load()) : Promise.resolve();
  return { ready, unmount: () => root.unmount() };
}
