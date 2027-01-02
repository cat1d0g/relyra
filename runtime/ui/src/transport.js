const operations = new Set([
  "project-folder-inspect",
  "project-folder-open",
  "project-working-dir",
  "project-working-clear",
  "project-folder-as-working",
  "project-git-init",
  "project-common-add",
  "project-common-mode",
  "project-common-remove",
  "project-groups-init",
  "project-groups-sync",
  "project-group-create",
  "project-group-rename",
  "project-group-toggle",
  "project-group-remove",
  "project-folder-add",
  "project-folder-mode",
  "project-folder-main",
  "project-folder-remove",
  "onboarding-status",
  "paseo-cache-prepare",
  "vm-defaults-save",
  "paseo-host-status",
  "paseo-host-select",
  "paseo-host-clear",
  "release-update-status",
  "release-auto-configure",
  "dispatch-queue",
  "shell-proposal-inbox",
  "catalog",
  "choose",
  "add",
  "remove",
  "preview-share",
  "share-project",
  "qemu-catalog",
  "qemu-paseo-stage",
  "qemu-paseo-connect",
  "qemu-paseo-disconnect",
  "qemu-paseo-connection-status",
  "qemu-base-prepare",
  "qemu-create",
  "qemu-create-configured",
  "qemu-configure-hardware",
  "qemu-configure-shares",
  "qemu-resize-disk",
  "qemu-name-save",
  "qemu-resource-save",
  "qemu-network-save",
  "qemu-network-check",
  "qemu-environment-check",
  "qemu-ip-intelligence-check",
  "netro-cache-prepare",
  "qemu-disk-usage",
  "qemu-resource-usage",
  "qemu-disk-shrink-assess",
  "qemu-disk-shrink",
  "qemu-environment-save",
  "global-filter-save",
  "global-filter-preview",
  "global-filter-results",
  "global-filter-discover",
  "global-filter-public-ip",
  "global-filter-probe-mac",
  "qemu-filter-save",
  "qemu-filter-preview",
  "qemu-filter-discover",
  "qemu-proxy-prepare",
  "qemu-proxy-start",
  "qemu-proxy-revoke",
  "qemu-proxy-shell-proposal-prepare",
  "qemu-proxy-shell-proposal-start",
  "qemu-shell-proposal-start",
  "qemu-shell-proposal-view",
  "qemu-shell-proposal-result",
  "qemu-shell-proposal-dismiss",
  "qemu-shell-proposal-revoke",
  "qemu-remove",
  "qemu-action",
  "qemu-local-ssh",
  "qemu-ssh-info",
  "qemu-console-open",
  "qemu-ssh-terminal-open",
  "qemu-ssh-terminal-close",
  "qemu-console-output",
  "qemu-console-input",
  "worktree-create",
  "worktree-list",
  "worktree-detach",
  "host-command-prepare",
  "host-command-run",
  "host-command-cancel",
  "host-command-stop",
  "host-command-save",
  "host-command-prepare-vm",
  "host-command-run-vm",
  "host-command-access-vm",
  "host-command-grant-vm",
  "host-command-rules-list",
  "host-command-rule-revoke",
  "paseo-approval-issue",
  "paseo-approval-revoke",
  "toolchain-resolve",
  "toolchain-request",
  "toolchain-list",
  "toolchain-approve",
  "toolchain-revoke",
  "toolchain-digest",
  "toolchain-write-check",
  "host-shell-plan",
  "build-plan",
  "build-plan-approve",
  "build-plan-status",
  "mcp-plan-catalog",
  "mcp-plan-call",
  "mcp-confirm-plan",
  "mcp-run-plan",
  "mcp-cancel-plan",
]);
export function ownerFromLink(browser, loc, history, storage) {
  const valid = (value) => /^[a-f0-9]{64}$/.test(value || "");
  if (!valid(browser)) return null;
  const key = "lyra-owner-" + browser;
  if (loc.hash) {
    const owner = loc.hash.startsWith("#owner=") ? loc.hash.slice(7) : "";
    history.replaceState(null, "", loc.pathname);
    if (!valid(owner)) {
      storage?.removeItem(key);
      return null;
    }
    storage?.setItem(key, owner);
    return owner;
  }
  const owner = storage?.getItem(key);
  return valid(owner) ? owner : null;
}
// Remember an already-authorized browser for the current Runtime instance.
// The browser token rotates at startup; a stale encrypted grant cannot be
// opened by a different service that later occupies this loopback origin.
const rememberedOwnerKey="relyra-owner-session-v1";
const ownerTokenValid=value=>typeof value==="string"&&/^[a-f0-9]{64}$/.test(value);
const hexBytes=hex=>Uint8Array.from(hex.match(/../g)||[],byte=>Number.parseInt(byte,16));
const toHex=bytes=>Array.from(new Uint8Array(bytes),byte=>byte.toString(16).padStart(2,"0")).join("");
async function ownerCryptoKey(browser,cryptoImpl){
  return cryptoImpl.subtle.importKey("raw",hexBytes(browser),"AES-GCM",false,["encrypt","decrypt"]);
}
export async function ownerForBrowser(browser,loc,history,tabStorage,persistent,cryptoImpl=globalThis.crypto){
  if(!ownerTokenValid(browser))return null;
  const explicit=!!loc.hash;
  let owner=null;
  try{owner=ownerFromLink(browser,loc,history,tabStorage);}catch{}
  if(explicit&&!owner){
    try{persistent?.removeItem(rememberedOwnerKey);}catch{}
    return null;
  }
  if(!persistent||!cryptoImpl?.subtle)return owner;
  try{
    const key=await ownerCryptoKey(browser,cryptoImpl);
    if(owner){
      const iv=cryptoImpl.getRandomValues(new Uint8Array(12));
      const data=await cryptoImpl.subtle.encrypt({name:"AES-GCM",iv},key,new TextEncoder().encode(owner));
      persistent.setItem(rememberedOwnerKey,JSON.stringify({iv:toHex(iv),data:toHex(data)}));
      return owner;
    }
    const saved=JSON.parse(persistent.getItem(rememberedOwnerKey)||"null");
    if(!saved)return null;
    if(typeof saved.iv!=="string"||!/^[a-f0-9]{24}$/.test(saved.iv)||typeof saved.data!=="string"||!/^[a-f0-9]{160}$/.test(saved.data))throw Error("Invalid remembered session");
    const plain=await cryptoImpl.subtle.decrypt({name:"AES-GCM",iv:hexBytes(saved.iv)},key,hexBytes(saved.data));
    owner=new TextDecoder().decode(plain);
    if(!ownerTokenValid(owner))throw Error("Invalid owner token");
    try{tabStorage?.setItem("lyra-owner-"+browser,owner);}catch{}
    return owner;
  }catch{
    try{persistent.removeItem(rememberedOwnerKey);}catch{}
    return ownerTokenValid(owner)?owner:null;
  }
}
export function client(browser, owner, send = fetch) {
  return async (operation, name = "", fields = {}) => {
    if (
      !owner ||
      !operations.has(operation) ||
      Object.hasOwn(fields, "operation") ||
      Object.hasOwn(fields, "name")
    )
      throw Error("Нет доступа к операции владельца.");
    const r = await send("/api/project", {
      method: "POST",
      credentials: "same-origin",
      redirect: "error",
      ...(operation==="qemu-ssh-terminal-close"?{keepalive:true}:{}),
      headers: { "Content-Type": "application/json", "X-Lyra-Token": browser, "X-Lyra-Owner": owner },
      body: JSON.stringify({ name, operation, ...fields }),
    });
    let result;
    try {
      result = await r.json();
    } catch {
      throw Error("Runtime не вернул JSON (HTTP " + r.status + ").");
    }
    if (!r.ok) throw Error((result.error || "Запрос отклонён") + " (HTTP " + r.status + ")");
    return result;
  };
}
