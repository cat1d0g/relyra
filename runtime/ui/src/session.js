import { client } from "./transport.js";
import { checkedSetup, checkedHostPaseo, filters } from "./contracts.js";
import { store } from "./components.jsx";
import { hostFeatures } from "./host.jsx";
import { projectsFeatures } from "./projects.jsx";
import { creationFeatures } from "./creation.jsx";
import { paseoGuestFeatures } from "./paseoGuest.jsx";
import { accessFeatures } from "./access.jsx";
import { approvalsFeatures } from "./approvals.jsx";
import { resourcesFeatures } from "./resources.jsx";
import { privacyFeatures } from "./privacy.jsx";
import { machinesFeatures } from "./machines.jsx";
import { paseoFeatures } from "./paseo.jsx";

export function createSession(token, owner, { send, confirm } = {}) {
  const api = client(token, owner, send);
  const ui = store({
    tab: "projects",
    revision: 0,
    authorized: !!owner,
    progress: "",
    status: "",
    dialog: null,
  });
  let firstLoad = true,
    dialogId = 0;
  const prompt = (question, choices=null) =>
    new Promise((resolve) => {
      if (ui.read().dialog) return resolve(choices?null:false);
      const id = ++dialogId;
      function finish(choice) {
        if (ui.read().dialog?.id !== id) return;
        ui.update({ dialog: null });
        resolve(choices?(choices.some(item=>!item.disabled&&item.value===choice)?choice:null):choice===true);
      }
      ui.update({ dialog: { id, question, choices, finish, anchor: session.confirmAnchor ?? document.activeElement } });
    });
  const ask=confirm??(question=>prompt(question));
  const askChoice=(question, choices)=>confirm?Promise.resolve(confirm(question)).then(yes=>yes?choices[0].value:null):prompt(question,choices);
  const session = {
    api,
    act,
    ask,
    askChoice,
    load,
    refreshProjects,
    apply,
    ui,
    notice,
    render,
    globalProjects,
    globalMounts,
    requireNoHostPlan,
    tab: "projects",
    renderRevision: 0,
    busy: false,
    hostProject: "",
    pendingHostPlan: null,
    catalog: null,
    setup: null,
    hostPaseo: null,
    releaseUpdate: null,
    progress: {
      set content(progress) {
        ui.update({ progress });
      },
    },
    clearManagement() {},
    clearProxyReview() {},
    closeConsole() {},
  };
  for (const feature of [
    hostFeatures,
    projectsFeatures,
    creationFeatures,
    paseoGuestFeatures,
    accessFeatures,
    approvalsFeatures,
    resourcesFeatures,
    privacyFeatures,
    machinesFeatures,
    paseoFeatures,
  ]) {
    Object.assign(session, feature(session));
  }
  function requireNoHostPlan() {
    if (session.pendingHostPlan)
      throw Error("Сначала отмените или завершите текущий подтверждаемый план Host Shell.");
  }
  function globalProjects() {
    return (
      session.catalog?.qemu.capabilities?.project_groups === true &&
      Array.isArray(session.catalog.project_groups)
    );
  }
  function globalMounts() {
    const { common_folders = [], project_groups } = session.catalog;
    const mount = ({ key, mode }) => ({ key, mode, filters: filters() });
    return [
      ...common_folders.map((f) => ({ ...mount(f), common: true })),
      ...project_groups.filter((p) => p.enabled).flatMap((p) => p.folders.map(mount)),
    ];
  }
  function notice(status, bad = false) {
    ui.update({ status, bad });
  }
  async function act(fn, anchor=null) {
    if (session.busy) return;
    session.busy = true;
    session.confirmAnchor = anchor;
    session.clearManagement();
    ui.update({ progress: "Запрос…", status: "" });
    try {
      await fn();
    } catch (e) {
      notice(e.message || "Не удалось выполнить запрос", true);
    } finally {
      session.busy = false;
      session.confirmAnchor = null;
      ui.update({ progress: "" });
    }
  }
  async function load(next = session.tab) {
    requireNoHostPlan();
    const catalog = await api("catalog");
    if (!Array.isArray(catalog.projects) || !Array.isArray(catalog.qemu?.vms))
      throw Error("Некорректный каталог Runtime.");
    const cap = catalog.qemu.capabilities || {};
    if (firstLoad && cap.onboarding === true && !catalog.qemu.vms.length) next = "setup";
    const readVersion=firstLoad || next === "updates";
    firstLoad = false;
    if (readVersion) {
      try {
        session.releaseUpdate = await api("release-update-status");
      } catch {
        session.releaseUpdate = null;
      }
    }
    if (next === "setup" || (next === "paseo" && cap.onboarding === true)) {
      try {
        session.setup = checkedSetup(await api("onboarding-status"));
      } catch (e) {
        session.setup = null;
        notice(e.message || "Не удалось проверить подготовку", true);
      }
    }
    if (next === "paseo" && cap.paseo_host_selection === true) {
      try {
        session.hostPaseo = checkedHostPaseo(await api("paseo-host-status"));
      } catch {
        session.hostPaseo = null;
      }
    }
    // Finish read-only loading first; capture the old view only when the new
    // catalog is ready to commit. Ordinary refreshes skip this entirely.
    if(session.catalog && next!==session.tab) await session.beforeNavigate?.(next);
    session.catalog = catalog;
    session.tab = next;
    render();
  }
  let refreshingProjects=false;
  async function refreshProjects(idle) {
    if(refreshingProjects||session.tab!=="projects"||!idle())return;
    refreshingProjects=true;
    const revision=session.renderRevision;
    try {
      const catalog=await api("catalog");
      if(!Array.isArray(catalog.projects)||!Array.isArray(catalog.qemu?.vms))return;
      if(session.tab!=="projects"||session.renderRevision!==revision||!idle())return;
      if(JSON.stringify(catalog)===JSON.stringify(session.catalog))return;
      session.catalog=catalog;
      render();
    } catch { /* background check is retried when the view is next idle */ }
    finally { refreshingProjects=false; }
  }
  async function apply(op, name, data, question) {
    requireNoHostPlan();
    if (question && !(await ask(question))) return;
    await api(op, name, data);
    try {
      await load();
    } catch (e) {
      throw Error("Операция выполнена, но список не обновился: " + e.message);
    }
  }
  function invalidate() {
    session.renderRevision++;
    session.clearProxyReview();
    session.clearProxyReview = () => {};
    session.clearManagement();
    session.closeConsole();
  }
  function render(imported = null) {
    invalidate();
    ui.update({ tab: session.tab, revision: session.renderRevision, imported });
  }
  session.dispose = () => {
    invalidate();
    ui.read().dialog?.finish(false);
  };
  return session;
}
