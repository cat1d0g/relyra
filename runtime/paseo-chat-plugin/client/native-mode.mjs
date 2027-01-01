// Match only the exact active workspace route. Never hide controls on host,
// draft, plugin or unrelated workspace screens.
export function isNativeWorkspaceRoute(path,hostId,workspaceId) {
  if(typeof path!=="string"||!hostId||!workspaceId)return false;
  const route=path.split("/").filter(Boolean);
  return route.length===4&&route[0]==="h"&&route[1]===hostId&&route[2]==="workspace"&&route[3]===workspaceId;
}
