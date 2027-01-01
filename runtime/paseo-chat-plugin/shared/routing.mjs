const ROOT = "/home/ubuntu/projects/";
const COMMON = "/home/ubuntu/common/";
export const HOME = "/home/ubuntu";
export function isLyraHost(host) {
  return typeof host.label === "string" && /^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/.test(host.label);
}
export function logicalProjectPath(path) {
  const root=projectPath(path);
  if(!root)return null;
  const m=/^\/home\/ubuntu\/projects\/lyra-wt-[a-f0-9]{32}-(.+)$/.exec(root);
  return m?ROOT+m[1]:root;
}
export function projectPath(path) {
  if (typeof path !== "string" || /[\x00-\x1f\x7f\\]/.test(path)) return null;
  if (path === HOME) return HOME;
  if(path.startsWith(COMMON))return isLogicalGuestPath(path)?path:null;
  if (!path.startsWith(ROOT)) return null;
  const name = path.slice(ROOT.length).split("/")[0];
  if (!name || name === "." || name === "..") return null;
  const parts = path.slice(ROOT.length).split("/");
  if (parts.some(p => !p || p === "." || p === "..")) return null;
  return ROOT + name;
}

// Used only for owner-selected explicit catalog paths and existing chat routes.
export function isLogicalGuestPath(path){
 return typeof path==="string"&&path.length<=2048&&!/[\x00-\x1f\x7f\\]/.test(path)&&
  (path.startsWith(ROOT)||path.startsWith(COMMON))&&path.split("/").slice(1).every(p=>p&&p!=="."&&p!=="..");
}
