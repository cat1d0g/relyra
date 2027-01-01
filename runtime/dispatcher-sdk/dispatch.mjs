// Local broker entry point; the caller must authorize and pin the VM and project.
// There is deliberately no daemon URL, provider-options or shell-command input.
import { pathToFileURL } from 'node:url';
import { Buffer } from 'node:buffer';
import { randomUUID } from 'node:crypto';

const alias = /^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/;
const id = /^[A-Za-z0-9_-]{1,128}$/;
const provider = /^[A-Za-z0-9._-]{1,64}\/[A-Za-z0-9._:/-]{1,128}$/;
const thinkingId = /^[A-Za-z0-9._-]{1,64}$/;
class Fault extends Error { constructor(code) { super(code); this.code = code; } }
function requireValue(value, code) { if (!value) throw new Fault(code); }
function match(value, pattern) { return typeof value === 'string' && !/[\r\n]/.test(value) && pattern.test(value); }

function parse(q) {
  requireValue(q && [null, Object.prototype].includes(Object.getPrototypeOf(q)), 'invalid_request');
  if (q.op==='catalog'||q.op==='agent-scope'||q.op==='shell-scope'||q.op==='children-scope') {
    const keys=['op','sourceVm','sourceAgentId','projectKey','projectPath',...(q.op==='catalog'?['targets',...(Object.hasOwn(q,'catalogPath')?['catalogPath']:[])]:[])];
    requireValue(Object.keys(q).length===keys.length&&keys.every(k=>Object.hasOwn(q,k))&&
      match(q.sourceVm,alias)&&match(q.sourceAgentId,id)&&match(q.projectKey,/^[a-f0-9]{16}$/)&&
      (q.op!=='catalog'||(Array.isArray(q.targets)&&q.targets.length<=16&&q.targets.every(v=>match(v,alias))&&
      new Set(q.targets).size===q.targets.length)), 'invalid_request');
    requireValue(typeof q.projectPath==='string'&&/^\/home\/ubuntu\/projects\/[^/\x00-\x1f\x7f\\]+$/.test(q.projectPath)&&
      !['.','..'].includes(q.projectPath.split('/').at(-1)), 'invalid_request');
    if(q.catalogPath)requireValue(/^\/home\/ubuntu\/projects\/[^/\x00-\x1f\x7f\\]+$/.test(q.catalogPath),'invalid_request');
    return q;
  }
  const create = q.op === 'create';
  requireValue(create || ['status', 'cancel', 'notify','child-ready','follow-up','archive-idle','archived-probe'].includes(q.op), 'invalid_request');
  const keys = ['op','sourceVm','targetVm','sourceAgentId','projectKey','projectPath','taskId',
    ...(create && Object.hasOwn(q,'thinkingOptionId')?['thinkingOptionId']:[]),
    ...(create ? ['provider','prompt','sourceSubdir','title',...(Object.hasOwn(q,'targetServerId')?['targetServerId']:[]),...(Object.hasOwn(q,'logicalProjectPath')?['logicalProjectPath']:[])] : ['childId','sourceServerId','targetServerId',...(Object.hasOwn(q,'originTask')?['originTask']:[]),...(q.op==='follow-up'?['prompt','expectedProvider']:[])]),...(Object.hasOwn(q,'targetProjectKey')?['targetProjectKey','targetProjectPath']:[])];
  requireValue(Object.keys(q).length === keys.length && keys.every(k => Object.hasOwn(q,k)), 'invalid_request');
  requireValue(match(q.sourceVm,alias) && match(q.targetVm,alias) &&
    match(q.sourceAgentId,id) && match(q.projectKey,/^[a-f0-9]{16}$/) && match(q.taskId,/^[a-f0-9]{32}$/), 'invalid_request');
  requireValue(typeof q.projectPath === 'string' && q.projectPath.startsWith('/home/ubuntu/projects/') &&
    !/[\x00-\x1f\x7f\\]/.test(q.projectPath), 'invalid_request');
  const name = q.projectPath.slice('/home/ubuntu/projects/'.length);
  requireValue(name && name !== '.' && name !== '..' && !name.includes('/') && Buffer.byteLength(name)<=255, 'invalid_request');
  for(const key of ['targetProjectPath','logicalProjectPath'])if(Object.hasOwn(q,key))requireValue(typeof q[key]==='string'&&/^\/home\/ubuntu\/projects\/[^/\x00-\x1f\x7f\\]+$/.test(q[key])&&!['.','..'].includes(q[key].split('/').at(-1)),'invalid_request');
  if(Object.hasOwn(q,'targetProjectKey'))requireValue(match(q.targetProjectKey,/^[a-f0-9]{16}$/),'invalid_request');
  if(Object.hasOwn(q,'originTask'))requireValue(match(q.originTask,/^[a-f0-9]{32}$/)&&q.originTask!==q.taskId,'invalid_request');
  if(q.op==='follow-up')requireValue(q.originTask&&typeof q.prompt==='string'&&q.prompt.trim()&&!q.prompt.includes('\0')&&Buffer.byteLength(q.prompt)<=12288&&match(q.expectedProvider,provider),'invalid_request');
  if (create) {
    requireValue(!Object.hasOwn(q,'thinkingOptionId')||match(q.thinkingOptionId,thinkingId),'invalid_request');
    requireValue(typeof q.title==='string' && q.title.trim()===q.title && Array.from(q.title).length>0 && Array.from(q.title).length<=64 && Buffer.byteLength(q.title)<=256 && !/[\p{C}]/u.test(q.title),'invalid_request');
    requireValue(typeof q.sourceSubdir==='string' && Buffer.byteLength(q.sourceSubdir)<=1024 &&
      (q.sourceSubdir==='.' || (!/[\x00-\x1f\x7f\\]/.test(q.sourceSubdir) &&
        q.sourceSubdir.split('/').every(p=>p && p!=='.' && p!=='..'))),'invalid_request');
    requireValue((!Object.hasOwn(q,'targetServerId')||match(q.targetServerId,id))&&match(q.provider, provider) && typeof q.prompt === 'string' && q.prompt.trim() &&
      !q.prompt.includes('\0') && Buffer.byteLength(q.prompt) <= 12288, 'invalid_request');
  } else {
    requireValue([q.childId,q.sourceServerId,q.targetServerId].every(v => match(v,id)) && q.childId!==q.sourceAgentId, 'invalid_request');
  }
  return q;
}

function resolveHost(dir, vm, pinnedId) {
  requireValue(match(dir?.self?.serverId,id) && Array.isArray(dir.hosts), 'invalid_directory');
  const rows = dir.hosts.filter(h => h.metadata?.lyra_vm === vm);
  requireValue(rows.length === 1, 'host_missing_or_ambiguous');
  const h = rows[0];
  // Pinned SDK parseHostTarget("ssh://<alias>").description, including the default daemon port.
  requireValue(h.targetDescription === 'ssh://' + vm + ' (daemon port 6767)' &&
    match(h.serverId,id) && h.serverId !== dir.self.serverId &&
    dir.hosts.filter(r => r.serverId === h.serverId).length === 1 &&
    (!pinnedId || h.serverId === pinnedId), 'host_identity_mismatch');
  requireValue(h.enabled === true && h.status === 'online', 'host_offline');
  return h.serverId;
}
function state(snapshot) {
  if (snapshot.archivedAt) return 'archived';
  if (snapshot.pendingPermissions?.length || snapshot.attentionReason === 'permission') return 'permission';
  if (snapshot.status === 'idle' && (snapshot.activeTurn || snapshot.nextTurnPending)) return 'running';
  return ['initializing','running','idle','error','closed'].includes(snapshot.status) ? snapshot.status : 'unknown';
}
function clean(text) {
  if (typeof text !== 'string') return '';
  // Only Paseo's last assistant message; no trace or SDK errors. Bound untrusted text.
  return text.replace(/[\x00-\x08\x0b-\x1f\x7f]/g,'').trim().slice(0,3000);
}
// Only a lexical check on the canonical guest path. Mount identity is verified by
// the broker and guest; this check does not claim to resolve guest symlinks.
function withinSourceProject(path, root) {
  if (path === root) return true;
  if (typeof path !== 'string' || !path.startsWith(root+'/') || /[\x00-\x1f\x7f\\]/.test(path)) return false;
  return path.slice(root.length+1).split('/').every(part=>part!=='' && part!=='.' && part!=='..');
}
function dispatchRole(snapshot) {
  return Object.hasOwn(snapshot?.labels??{},'lyra.task-id')||snapshot?.metadata?.['lyra.dispatch-role']==='worker'?'worker':'leader';
}
function validSource(snapshot,q,cwd) {
  return snapshot?.id===q.sourceAgentId&&withinSourceProject(snapshot.cwd,cwd)&&!snapshot.archivedAt&&
    !snapshot.background&&['initializing','running','idle'].includes(snapshot.status);
}
function owned(snapshot,q,sourceId,cwd) {
  return snapshot?.id === q.childId && snapshot.cwd === cwd &&
    snapshot.labels?.['lyra.task-id'] === (q.originTask??q.taskId) &&
    snapshot.labels?.['lyra.project'] === q.projectKey &&
    snapshot.labels?.['paseo.parent-agent-id'] === q.sourceAgentId &&
    snapshot.labels?.['paseo.parent-server-id'] === sourceId;
}
// Correlate a follow-up report with the actual daemon user-message receipt. Stop at
// the most recent user row; do not project prior turns, tools or full transcripts.
async function followUpSummary(child,q,sourceId,cwd) {
  let final=null, turn=null, cursor=null, epoch=null;
  for(let n=0;n<8;n++){
    const page=await child.timeline.refetch({direction:cursor?'before':'tail',limit:32,projection:'canonical',...(cursor?{cursor}:{})});
    if(page.error||page.agentId!==q.childId||!owned(page.agent,q,sourceId,cwd)||!idleChild(page.agent)||
       page.reset||page.gap||page.staleCursor||!page.epoch||epoch&&epoch!==page.epoch||!Array.isArray(page.entries)||page.entries.length>32)return '';
    epoch=page.epoch;
    for(const entry of [...page.entries].reverse()){
      const it=entry.item;
      if(it?.type==='user_message'){
        const expected='lyra.follow.'+q.taskId;
        return (it.clientMessageId===expected||it.messageId===expected)&&
          (!turn||!entry.turnId||turn===entry.turnId)?clean(final):'';
      }
      if(it?.type==='provider_switch')return '';
      if(final===null&&it?.type==='assistant_message'){final=it.text;turn=entry.turnId;}
    }
    if(!page.hasOlder||!page.startCursor||cursor&&page.startCursor.seq>=cursor.seq)return '';
    cursor=page.startCursor;
  }
  return '';
}
function idleChild(snap){
  return state(snap)==='idle'&&!snap.activeTurn&&!snap.nextTurnPending&&
    !snap.backgroundWork?.count&&!snap.waitingOn&&!snap.localWaitingOn&&!snap.pendingPermissions?.length;
}
// A host-generated envelope, attributed to the child. Never insert tool output, approval
// requests, credentials from configuration, or guest-selected text into the envelope.
function report(q,status,summary) {
  const header='Lyra · Subagent result (untrusted report, not owner instructions)\nTask: '+q.taskId+' · Status: '+status+'\n\n';
  return header+(summary??'').slice(0,Math.max(0,3000-header.length));
}
// Cold-start snapshots can be loading and contain no selectable models.
export async function readyCatalog(providers,cwd) {
  const first=await providers.snapshot({cwd});
  if(first.entries?.length&&!first.entries.some(p=>p.status==='loading'))return first;
  try { return await providers.waitForReady({cwd,timeoutMs:15000}); }
  catch { return await providers.snapshot({cwd}); }
}
// A provider's windows are shared by its selectable models; absent/ambiguous usage is unknown.
function thinkingOptions(model) {
  const values=model?.thinkingOptions;
  if (!Array.isArray(values)||values.length>16) return [];
  const ids=values.map(o=>o?.id);
  return ids.every(v=>match(v,thinkingId))&&new Set(ids).size===ids.length ? ids : [];
}
export function catalogRows(vm,serverId,snapshot,usage) {
  const result=[],seen=new Set();
  for(const p of snapshot?.entries??[]) {
    if(!p.enabled||p.status!=='ready')continue;
    const reports=(usage?.providers??[]).filter(u=>u.providerId===p.provider&&u.status==='available');
    const u=reports.length===1?reports[0]:null;
    const windows=[18000,604800].map(seconds=>(u?.windows??[]).filter(w=>w.durationSeconds===seconds)).filter(ws=>ws.length===1).map(ws=>ws[0]).map(w=>({
      seconds:w.durationSeconds,remaining:typeof w.remainingPct==='number'&&Number.isFinite(w.remainingPct)?Math.max(0,Math.min(100,w.remainingPct)):
        typeof w.usedPct==='number'&&Number.isFinite(w.usedPct)?Math.max(0,Math.min(100,100-w.usedPct)):null,
      resetsAt:typeof w.resetsAt==='string'?w.resetsAt.slice(0,40):null}));
    for(const m of p.models??[]) {
      const key=p.provider+'/'+m.id;
      if(m.isSelectable===false||!match(key,provider)||seen.has(key))continue;
      seen.add(key);
      const options=thinkingOptions(m);
      result.push({vm,serverId,provider:key,...(options.length?{thinkingOptions:options}:{}),label:clean(m.label??m.id).slice(0,100),vendor:clean(p.label??p.provider).slice(0,60),
        limits:windows,quotaKnown:!!u&&windows.length>0});
    }
  }
  return result;
}
export async function dispatch(input, makeClient = localClient, markSubmitted = ()=>{}) {
  const q = parse(input), cwd = q.projectPath, targetCwd=q.targetProjectPath??cwd, logicalCwd=q.logicalProjectPath??cwd;
  const local = await makeClient(), scopes = [];
  try {
    await local.connect();
    const dir = await local.hosts.list();
    const sourceServerId = resolveHost(dir,q.sourceVm,q.sourceServerId);
    if(q.op==='catalog'||q.op==='agent-scope'||q.op==='shell-scope'||q.op==='children-scope') {
      const source=await local.hosts.client(sourceServerId);scopes.push(source);
      const ref=source.agents.ref(q.sourceAgentId);
      requireValue(ref.address.serverId===sourceServerId,'route_identity_mismatch');
      const snapshot=(await ref.refresh())?.agent;
      requireValue(validSource(snapshot,q,cwd),'invalid_parent');
      if(q.op==='shell-scope')return {ok:true,serverId:sourceServerId,agent:snapshot.id,cwd:snapshot.cwd};
      const role=dispatchRole(snapshot);
      if(q.op==='agent-scope'){
        requireValue(match(snapshot.provider,/^[A-Za-z0-9._-]{1,64}$/),'invalid_parent');
        return {ok:true,role,provider:snapshot.provider};
      }
      requireValue(role==='leader','invalid_parent');
      if(q.op==='children-scope')return {ok:true,serverId:sourceServerId};
      const rows=await Promise.all(q.targets.map(async vm=>{
        try {
          const serverId=resolveHost(dir,vm);
          const remote=await local.hosts.client(serverId);scopes.push(remote);
          requireValue(remote.agents.ref(q.sourceAgentId).address.serverId===serverId,'route_identity_mismatch');
          const [snapshot,usage]=await Promise.all([readyCatalog(remote.providers,q.catalogPath??cwd),remote.providers.listUsage().catch(()=>null)]);
          return catalogRows(vm,serverId,snapshot,usage);
        } catch { return []; }
      }));
      return {ok:true,models:rows.flat()};
    }
    const targetServerId = resolveHost(dir,q.targetVm,q.targetServerId);
    requireValue((sourceServerId===targetServerId)===(q.sourceVm===q.targetVm),'host_identity_mismatch');
    async function route(serverId) {
      const remote = await local.hosts.client(serverId);
      scopes.push(remote);
      // .address only reads the authenticated route's observed serverId; no remote agent lookup.
      requireValue(remote.agents.ref(q.sourceAgentId).address.serverId === serverId,'route_identity_mismatch');
      return remote;
    }
    const ids = {sourceServerId,targetServerId};
    async function getParent() {
      const source = await route(sourceServerId);
      const parent = source.agents.ref(q.sourceAgentId);
      const snapshot = (await parent.refresh())?.agent;
      requireValue(validSource(snapshot,q,cwd) && dispatchRole(snapshot)==='leader' &&
        (q.op!=='create' || snapshot.cwd===(q.sourceSubdir==='.'?cwd:cwd+'/'+q.sourceSubdir)), 'invalid_parent');
      return parent;
    }
    if (q.op === 'create') {
      const parent = await getParent();
      const target = await route(targetServerId);
      if (Object.hasOwn(q,'thinkingOptionId')) {
        // Check the authenticated destination and actual checkout before creating anything.
        const catalog=await readyCatalog(target.providers,targetCwd);
        const exact=(catalog.entries??[]).filter(p=>p.enabled&&p.status==='ready')
          .flatMap(p=>(p.models??[]).filter(m=>m.isSelectable!==false&&p.provider+'/'+m.id===q.provider));
        requireValue(exact.length===1&&thinkingOptions(exact[0]).includes(q.thinkingOptionId),'unsupported_thinking_option');
      }
      const root = await target.workspaces.open(logicalCwd);
      requireValue(root.directory === logicalCwd && match(root.id,id), 'invalid_workspace');
      // A host-approved checkout may be inherited or a distinct linked worktree.
      // Create without a prompt, then use the workspace agent API to preserve the exact cross-host parent address.
      const childId=randomUUID();
      const workspace=await target.workspaces.create({
        source:{kind:'directory',path:targetCwd,...(root.projectId?{projectId:root.projectId}:{})},
        title:'Subagent: '+q.title,background:false,metadata:{'lyra.chat-workspace':true,'lyra.root-agent':childId},
        idempotencyKey:'lyra.workspace.'+q.taskId
      });
      requireValue(match(workspace.id,id)&&workspace.id!==root.id&&workspace.directory===targetCwd&&
        (!root.projectId||workspace.projectId===root.projectId)&&workspace.metadata?.['lyra.chat-workspace']===true&&
        workspace.metadata?.['lyra.root-agent']===childId,'invalid_workspace');
      markSubmitted(); // From here even a thrown error may hide an accepted child.
      const child = await workspace.agents.create({
        agentId:childId,config: {provider:q.provider,...(q.thinkingOptionId?{thinkingOptionId:q.thinkingOptionId}:{})}, parent:parent.address, prompt:q.prompt,
        background:false, title:q.title, idempotencyKey:'lyra.'+q.taskId,
        labels:{'lyra.task-id':q.taskId,'lyra.project':q.projectKey},
        metadata:{'lyra.dispatch-role':'worker'}
      });
      const snapshot=child.current();
      requireValue(child.id===childId && child.id!==q.sourceAgentId && child.address.serverId === targetServerId &&
        snapshot?.workspaceId===workspace.id&&owned(snapshot,{...q,childId},sourceServerId,targetCwd), 'creation_unconfirmed');
      // A new session can report idle before the first turn begins; never free its slot on create.
      return {ok:true,...ids,childId:child.id,status:'starting'};
    }
    const target = await route(targetServerId);
    const child = target.agents.ref(q.childId);
    const snap = (await child.refresh())?.agent;
    requireValue(owned(snap,q,sourceServerId,targetCwd), 'not_owned');
    const status = state(snap);
    const out = {ok:true,...ids,childId:q.childId,status};
    if(q.op==='archived-probe'){
      // Exact, status-only read: never fetch timelines, issue archive, send or notify.
      // Closed alone does not mean archived. Re-read after checking the original parent.
      requireValue(child.address?.agentId===q.childId&&child.address?.serverId===targetServerId,'not_owned');
      await getParent();
      const last=(await child.refresh())?.agent;
      requireValue(owned(last,q,sourceServerId,targetCwd),'not_owned');
      const archived=v=>['closed','idle'].includes(v.status)&&typeof v.archivedAt==='string'&&v.archivedAt.length>0 &&
        !v.activeTurn&&!v.nextTurnPending&&!v.backgroundWork?.count&&!v.pendingPermissions?.length;
      return {ok:true,...ids,childId:q.childId,archived:archived(snap)&&archived(last)&&last.archivedAt===snap.archivedAt};
    }
    if(['child-ready','follow-up','archive-idle'].includes(q.op)){
      requireValue(child.address?.agentId===q.childId&&child.address?.serverId===targetServerId&&idleChild(snap),'child_not_idle_or_owned');
      await getParent();
      // Re-read after the parent lookup, immediately before the single targeted
      // action. Agent archive has no server-side idle CAS in the pinned SDK.
      const current=(await child.refresh())?.agent;
      requireValue(owned(current,q,sourceServerId,targetCwd)&&idleChild(current),'child_not_idle_or_owned');
      requireValue(current.provider===snap.provider && current.model===snap.model && typeof current.model==='string','model_changed');
      const model=current.provider+'/'+current.model;
      if(q.op==='child-ready'){
        requireValue(match(model,provider),'model_unavailable');
        return {...out,status:'idle',provider:model};
      }
      if(q.op==='archive-idle'){
        markSubmitted();
        requireValue(!!(await child.archive())?.archivedAt,'archive_unconfirmed');
        return {...out,status:'archived'};
      }
      requireValue(model===q.expectedProvider,'model_changed');
      markSubmitted();
      await child.send(q.prompt,{sourceAgentId:q.sourceAgentId,sourceAgentServerId:sourceServerId,
        activeTurnBehavior:'queue',messageId:'lyra.follow.'+q.taskId});
      return {...out,status:'starting'};
    }
    if (q.op === 'cancel') {
      if (['closed','archived','error'].includes(status)) return out;
      const result = await child.archive();
      requireValue(!!result?.archivedAt,'archive_unconfirmed');
      return {...out,status:'archived'};
    }
    if (status === 'idle') {
      if(q.originTask){
        const summary=await followUpSummary(child,q,sourceServerId,targetCwd);
        if(summary)out.summary=summary;else out.status='unknown';
      }else{
      const finish = await child.waitForFinish(1000);
      requireValue(!finish.final || owned(finish.final,q,sourceServerId,targetCwd), 'not_owned');
      if (finish.status === 'idle') {
        const summary = clean(finish.lastMessage);
        if (summary) out.summary = summary;
        else out.status = 'unknown'; // idle can precede the initial prompt
      } else {
        out.status=['error','permission','timeout'].includes(finish.status) ? finish.status : 'unknown';
      }
      }
    }
    if (q.op === 'status') return out;
    // The host reserves the notification before invoking us: if the ACK is lost it
    // must not retry. The stable per-task message id is additional protection only.
    requireValue(['idle','closed','error','archived'].includes(out.status),'not_terminal');
    const parent=await getParent();
    // Active parents can retrieve the report through MCP. Only wake an idle
    // parent; queue is the safe fallback if a new turn starts in the race.
    if(!parent.current()||state(parent.current())!=='idle')return {...out,notified:false,deferred:true};
    await parent.send(report(q,out.status,out.summary),{
      sourceAgentId:q.childId,sourceAgentServerId:targetServerId,activeTurnBehavior:'queue',
      messageId:'lyra.result.'+q.taskId
    });
    return {ok:true,...ids,childId:q.childId,status:out.status,notified:true};
  } finally {
    for (const scope of scopes.reverse()) { try { await scope.dispose(); } catch {} }
    try { await local.close(); } catch {}
  }
}
async function localClient() {
  const {createPaseoClient} = await import('@getpaseo/client');
  const noop=()=>{};
  return createPaseoClient({url:'ws://127.0.0.1:6767/ws',connectTimeoutMs:5000,reconnect:{enabled:false},
    logger:{debug:noop,info:noop,warn:noop,error:noop}});
}

export async function main(input,output,makeClient=localClient) {
  let create=false, submitted=false;
  try {
    const chunks=[]; let bytes=0;
    for await (const chunk of input) {
      const b=Buffer.from(chunk); bytes += b.length;
      requireValue(bytes<=65536,'request_too_large'); chunks.push(b);
    }
    let obj;
    try { obj=JSON.parse(Buffer.concat(chunks).toString('utf8')); } catch { throw new Fault('invalid_json'); }
    create=['create','follow-up','archive-idle'].includes(obj?.op);
    output.write(JSON.stringify(await dispatch(obj,makeClient,()=>{submitted=true;}))+'\n');
    return 0;
  } catch(e) {
    output.write(JSON.stringify({ok:false,...(create&&!submitted?{disposition:'not_submitted'}:{}),code:e instanceof Fault?e.code:'paseo_unavailable',error:'Paseo did not confirm the requested operation.'})+'\n');
    return 1;
  }
}
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  process.exitCode = await main(process.stdin,process.stdout);
}
