export function isShell(request){return request?.kind==='shell'||request?.kind==='shell-link';}
export function inChat(request,agent,hosts){
  return !!agent&&request.parent===agent.id&&(!isShell(request)||request.hostId===agent.hostId)&&
    hosts.some(h=>(!isShell(request)||h.status==='online')&&h.serverId===agent.hostId&&h.label===request.vm);
}
// A stale poll cannot attach one request's command or approval to another chat.
export function shellRows(hints,details){
  return hints.map(h=>h.kind!=='shell-link'?h:details.find(d=>d.kind==='shell'&&d.requestId===h.id&&
    d.hostId===h.hostId&&d.vm===h.vm&&d.parent===h.parent&&d.project===h.project)??h);
}
// This is an owner-visible metadata hint, not a permission or an execution test.
// A missing field from an older server remains unknown. Only a definite named
// missing tool or a bounded ongoing check suppresses ordinary Allow/auto mode.
export function shellPreflightState(request){
  if(request?.kind!=='shell'||request.guestBuildReason)return 'unknown';
  const p=request.toolchainPreflight;
  if(p?.state==='checking')return 'checking';
  if((p?.state==='available'||p?.state==='missing')&&typeof p.executable==='string'&&/^[A-Za-z0-9][A-Za-z0-9._+-]{0,127}$/.test(p.executable))return p.state;
  return 'unknown';
}
export function ordinaryShellApprovalAvailable(request){
  const state=shellPreflightState(request);
  return state!=='checking'&&state!=='missing';
}
export function shellLiteral(value){
  return JSON.stringify(value).replace(/[\u007f-\u009f\u061c\u200e\u200f\u2028-\u202e\u2066-\u2069]/g,
    c=>'\\u'+c.charCodeAt(0).toString(16).padStart(4,'0'));
}
