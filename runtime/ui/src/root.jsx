import { Component, useEffect, useLayoutEffect, useRef, useState, useMemo, memo } from "react";
import { createRoot } from "react-dom/client";
import { BrandBackdrop, RelyraBrand, Button } from "../relyra-design-system.jsx";
import {
  Action,
  Confirmation,
  Card,
  MotionList,
  Glyph,
  Runtime,
  vmTitle,
  useRuntime,
  useSnapshot,
  present,
} from "./components.jsx";
import { createSession } from "./session.js";
import { vmProposalContext } from "./contracts.js";
import { Setup } from "./setup.jsx";
import { Updates } from "./updates.jsx";
import { GlobalPrivacy } from "./privacy.jsx";

const sections = {
  projects: "Проекты",
  vms: "Виртуальные машины",
  privacy: "Phantom",
  host: "Host Shell",
  approvals: "Подтверждения",
  setup: "Настройка",
  paseo: "Paseo",
  updates: "Обновления",
};
function Rail({ tab, authorized }) {
  const { load, act, catalog, releaseUpdate } = useRuntime();
  const version=releaseUpdate?.state==="enrolled" && typeof releaseUpdate.current==="string" && /^\d+\.\d+\.\d+$/.test(releaseUpdate.current) ? releaseUpdate.current : null;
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
          {version&&<small className="brand-version" title="Установленная версия">v{version}</small>}
        </div>
        <nav ref={nav} aria-label="Разделы Runtime">
          {Object.entries(sections).filter(([id])=>id!=="privacy"||catalog?.qemu.capabilities?.global_privacy===true).map(([id, label]) => (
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
function Projects({ imported, renderMain, revision }) {
  const session = useRuntime();
  const panels = useMemo(() => session.projectPage(imported), [session, revision, imported]);
  const grouped = session.globalProjects();
  // Grouped project pages return the common-folder panel first.
  const content = (
    <>
      {grouped && renderMain ? <>
        <div className="projects-list-heading">{present(panels[1])}</div>
        <div className="projects-list-scroll" role="region" aria-label="Список проектов" tabIndex={0}>
          <MotionList className="projects-list" items={panels.slice(3)}/>
        </div>
      </> : present(panels)}
    </>
  );
  if (!grouped || !renderMain) return content;
  return (
    <>
      {renderMain(content,present(panels[2]))}
      <section className="shared-folders-panel" aria-label="Общие папки">
        {present(panels[0])}
      </section>
    </>
  );
}
function Machines({vmCreationOpen,onVmCreationChange}) {
  const session = useRuntime();
  const { vms, errors = [] } = session.catalog.qemu;
  const form=session.creationForm(vmCreationOpen,onVmCreationChange);
  return (
    <>
      {form}
      {errors.map((error, index) => (
        <Card key={index}>
          <h3>{vmTitle(error.name)}</h3>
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
  privacy: GlobalPrivacy,
  vms: Machines,
  host: Host,
  approvals: RequestList,
  paseo: Paseo,
  setup: Setup,
  updates: Updates,
};
class PageBoundary extends Component {
  state = { failed: false, resetKey: undefined };
  static getDerivedStateFromProps(props,state) { return props.resetKey!==state.resetKey?{failed:false,resetKey:props.resetKey}:null; }
  static getDerivedStateFromError() {
    return { failed: true };
  }
  render() {
    if (this.state.failed)
      return this.props.fallback ?? (
        <Card>
          <p role="alert">Не удалось открыть раздел. Обновите каталог Runtime.</p>
        </Card>
      );
    return this.props.children;
  }
}
const Backdrop = memo(BrandBackdrop);
function App() {
  const session = useRuntime();
  const { tab, revision, authorized, progress, status, bad, dialog, imported } = useSnapshot(session.ui);
  const [vmCreation,setVmCreation]=useState(null);
  const [privacyHeader,setPrivacyHeader]=useState(null);
  const vmCreationOpen=tab==="vms"&&vmCreation?.revision===revision&&vmCreation.open;
  const onVmCreationChange=open=>{if(!session.busy)setVmCreation({revision,open:!!open});};
  const title = useRef(null);
  const workspace = useRef(null), exitLayer = useRef(null), priorCommon = useRef(null);
  const previous = useRef(tab);
  const pendingFade=useRef(null), incomingFade=useRef([]), contentLayer=useRef(null);
  const contentNodes=()=>[...workspace.current?.querySelectorAll?.(":scope > main > .page-heading, :scope > main > .page") || []];
  useLayoutEffect(() => {
    session.beforeNavigate = next => {
      if(session.tab==="privacy"||window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches)return;
      const main=workspace.current?.querySelector?.(":scope > main");
      if(!main?.getBoundingClientRect)return;
      const origin=main.getBoundingClientRect();
      const snapshots=contentNodes().map(node=>{
        const rect=node.getBoundingClientRect(), clone=node.cloneNode(true);
        const originals=[node,...node.querySelectorAll("*")], copies=[clone,...clone.querySelectorAll("*")];
        const scrolls=originals.flatMap((source,i)=>source.scrollTop||source.scrollLeft?[{target:copies[i],top:source.scrollTop,left:source.scrollLeft}]:[]);
        clone.inert=true;clone.setAttribute("aria-hidden","true");clone.removeAttribute("id");
        clone.querySelectorAll("dialog,.motion-ghosts").forEach(n=>n.remove());
        clone.querySelectorAll("[id],[data-motion-key]").forEach(n=>{n.removeAttribute("id");n.removeAttribute("data-motion-key");});
        clone.querySelectorAll("input[type=password],input.proxy-secret,input.proxy-username").forEach(n=>{n.value="";n.removeAttribute("value");});
        Object.assign(clone.style,{position:"absolute",left:(rect.left-origin.left-main.clientLeft)+"px",top:(rect.top-origin.top-main.clientTop)+"px",width:rect.width+"px",height:rect.height+"px",margin:0,overflow:"hidden",opacity:window.getComputedStyle(node).opacity,pointerEvents:"none"});
        return {clone,scrolls};
      });
      if(snapshots.length)pendingFade.current={next,snapshots};
    };
    return ()=>{
      session.beforeNavigate=null;
      incomingFade.current.forEach(animation=>animation.cancel());
      pendingFade.current=null;
    };
  },[session]);
  useLayoutEffect(() => {
    if (imported)
      document
        .getElementById?.("vm-shell-import-" + imported.context.project)
        ?.scrollIntoView?.({ block: "start" });
    else if (previous.current !== tab) {
      title.current?.focus?.({ preventScroll: true });
      window.scrollTo?.(0, 0);
    }
    if(previous.current!==tab&&pendingFade.current?.next===tab){
      const {snapshots}=pendingFade.current;
      pendingFade.current=null;
      incomingFade.current.forEach(animation=>animation.cancel());
      incomingFade.current=[];
      const layer=contentLayer.current;
      if(layer?.replaceChildren&&!window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches){
        const portrait=document.createElement("div");
        portrait.className="content-crossfade-snapshot";
        portrait.inert=true;portrait.setAttribute("aria-hidden","true");
        snapshots.forEach(({clone})=>portrait.appendChild(clone));
        layer.replaceChildren(portrait);
        snapshots.forEach(({scrolls})=>scrolls.forEach(({target,top,left})=>{if(target){target.scrollTop=top;target.scrollLeft=left;}}));
        const duration=240, easing="ease-in-out";
        const outgoing=portrait.animate([{opacity:1},{opacity:0}],{duration,easing,fill:"forwards"});
        outgoing.finished.then(()=>portrait.remove(),()=>portrait.remove());
        incomingFade.current=contentNodes().filter(node=>typeof node.animate==="function").map(node=>node.animate([{opacity:0},{opacity:1}],{duration,easing}));
      }
    }
    previous.current = tab;
  }, [tab, revision, imported]);
  useEffect(() => () => session.dispose(), [session]);
  const Page = pages[tab];
  const heading = !authorized
    ? "Нужна авторизация владельца"
    : !session.catalog
      ? "Каталог Runtime"
      : tab === "setup"
        ? "Подготовка виртуальных машин"
        : tab === "host"
          ? "Host Shell и Toolchain"
          : sections[tab];
  const hasCommonPanel = tab === "projects" && authorized && session.catalog && session.globalProjects();
  useLayoutEffect(() => {
    const layer=exitLayer.current, current=workspace.current?.querySelector?.(":scope > .shared-folders-panel");
    const before=priorCommon.current;
    priorCommon.current=current;
    if(!layer?.replaceChildren)return;
    layer.replaceChildren();
    if(current||!before||!window.matchMedia?.("(min-width:1181px) and (prefers-reduced-motion:no-preference)")?.matches)return;
    // Keep an inert visual copy only for the departing panel's layout transition.
    // It never owns controls, focus, network actions, or a live modal.
    const ghost=before.cloneNode(true);
    ghost.inert=true;ghost.setAttribute("aria-hidden","true");ghost.removeAttribute("aria-label");
    ghost.querySelectorAll("dialog,.motion-ghosts").forEach(n=>n.remove());
    ghost.querySelectorAll("[id]").forEach(n=>n.removeAttribute("id"));
    ghost.classList.add("workspace-exit-panel");layer.appendChild(ghost);
    // The disappearing track clips the panel until the grid reaches zero.
    const timer=setTimeout(()=>ghost.remove(),340);
    return ()=>{clearTimeout(timer);ghost.remove();};
  },[hasCommonPanel]);
  // Refresh only an idle project view. Never discard drafts or approvals, or
  // refresh a different section out from under an active owner workflow.
  useEffect(() => {
    if(!hasCommonPanel||imported||typeof document.addEventListener!=="function")return;
    const idle=()=>document.visibilityState==="visible"&&!session.busy&&!session.pendingHostPlan&&
      !session.ui.read().dialog&&!document.querySelector("main .project-inline:not([hidden]), .shared-folders-panel dialog[open]");
    const refresh=()=>{if(idle())session.refreshProjects(idle);};
    const timer=setInterval(refresh,15000);
    window.addEventListener("focus",refresh);
    document.addEventListener("visibilitychange",refresh);
    return ()=>{clearInterval(timer);window.removeEventListener("focus",refresh);document.removeEventListener("visibilitychange",refresh);};
  },[hasCommonPanel,session,imported]);
  const renderMain = (children,headerActions=null) => (
    <main id="workspace" tabIndex={-1} aria-busy={!!progress}>
      <header className="page-heading">
        <h1 className="title" ref={title} tabIndex={-1}>{heading}</h1>
        {headerActions}
        {tab==="privacy"&&authorized&&session.catalog&&<div className="privacy-page-actions" ref={setPrivacyHeader}/>}
        {tab==="vms"&&authorized&&session.catalog&&<Action className={"project-icon-button vm-create-plus"+(vmCreationOpen?" enabled":"")} direct run={()=>onVmCreationChange(!vmCreationOpen)} disabled={session.catalog.qemu.available===false} title="Создать VM" aria-label="Добавить VM" aria-expanded={!!vmCreationOpen} aria-controls="vm-create-editor"><Glyph name="+"/></Action>}
      </header>
      <div className="page stack" key={hasCommonPanel ? "projects" : revision}>{children}</div>
      <div className="content-crossfade-layer" ref={contentLayer} aria-hidden="true"/>
    </main>
  );
  return (
    <>
      <Backdrop />
      <button className="skip" type="button" onClick={() => title.current?.focus()}>
        К содержимому
      </button>
      <div ref={workspace} className={"workspace"+(hasCommonPanel?" has-common-panel":"")}>
        <div className="workspace-shadows" aria-hidden="true"><i/><i/><i/></div>
        <div className="workspace-exit-layer" ref={exitLayer} aria-hidden="true"/>
        <Rail tab={tab} authorized={authorized} />
        {hasCommonPanel ? (
          <PageBoundary resetKey={revision} fallback={renderMain(<Card><p role="alert">Не удалось открыть раздел.</p><Action run={() => session.load()}>Повторить</Action></Card>)}>
            <Projects imported={imported} renderMain={renderMain} revision={revision}/>
          </PageBoundary>
        ) : renderMain(
          !authorized ? (
            <Card>
              <p>Запустите relyra.command, чтобы авторизовать этот браузер. После этого откройте обычный локальный адрес.</p>
            </Card>
          ) : !session.catalog ? (
            <Card><p>{progress ? "Загрузка каталога…" : "Каталог недоступен."}</p>{!progress&&<Action run={() => session.load()}>Повторить</Action>}</Card>
          ) : (
            <PageBoundary><Page imported={imported} vmCreationOpen={!!vmCreationOpen} onVmCreationChange={onVmCreationChange} headerTarget={privacyHeader}/></PageBoundary>
          )
        )}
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
