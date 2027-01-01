// The shipped module is also the source. All mutations are owner-scoped POSTs.
const operations = new Set([
  "project-folder-inspect","project-working-dir","project-working-clear","project-folder-as-working","project-git-init","project-common-add","project-common-mode","project-common-remove","project-groups-init","project-groups-sync","project-group-create","project-group-rename","project-group-toggle","project-group-remove","project-folder-add","project-folder-mode","project-folder-main","project-folder-remove",
  "onboarding-status","paseo-cache-prepare","release-update-status","release-auto-configure",
  "dispatch-queue","shell-proposal-inbox","catalog", "choose", "add", "remove", "preview-share", "share-project", "qemu-catalog",
  "qemu-paseo-stage", "qemu-base-prepare", "qemu-create", "qemu-create-configured", "qemu-configure-hardware", "qemu-configure-shares", "qemu-resize-disk", "qemu-resource-save", "qemu-network-save", "qemu-network-check", "qemu-environment-save", "qemu-filter-save", "qemu-filter-preview", "qemu-filter-discover",
  "qemu-proxy-prepare","qemu-proxy-start","qemu-proxy-revoke","qemu-proxy-shell-proposal-prepare","qemu-proxy-shell-proposal-start",
  "qemu-shell-proposal-start","qemu-shell-proposal-view","qemu-shell-proposal-result","qemu-shell-proposal-dismiss","qemu-shell-proposal-revoke",
  "qemu-remove", "qemu-action", "qemu-local-ssh", "qemu-ssh-info", "qemu-console-open", "qemu-console-output", "qemu-console-input",
  "worktree-create", "worktree-list", "worktree-detach",
  "host-command-prepare","host-command-run","host-command-cancel","host-command-stop","host-command-save",
  "host-command-prepare-vm","host-command-run-vm","host-command-access-vm","host-command-grant-vm","host-command-rules-list","host-command-rule-revoke",
  "paseo-approval-issue","paseo-approval-revoke",
  "toolchain-resolve","toolchain-request","toolchain-list","toolchain-approve","toolchain-revoke","toolchain-digest","toolchain-write-check","host-shell-plan",
  "build-plan", "build-plan-approve", "build-plan-status",
  "mcp-plan-catalog", "mcp-plan-call", "mcp-confirm-plan", "mcp-run-plan", "mcp-cancel-plan",
]);
export function ownerFromLink(browser, loc, history, storage) {
  const valid = value => /^[a-f0-9]{64}$/.test(value || "");
  if (!valid(browser)) return null;
  const key = "lyra-owner-" + browser;
  if (loc.hash) {
    const owner = loc.hash.startsWith("#owner=") ? loc.hash.slice(7) : "";
    history.replaceState(null, "", loc.pathname);
    if (!valid(owner)) { storage?.removeItem(key); return null; }
    storage?.setItem(key, owner);
    return owner;
  }
  const owner = storage?.getItem(key);
  return valid(owner) ? owner : null;
}
export function client(browser, owner, send = fetch) {
  return async (operation, name = "", fields = {}) => {
    if (!owner || !operations.has(operation) || Object.hasOwn(fields,"operation") || Object.hasOwn(fields,"name"))
      throw Error("Нет доступа к операции владельца.");
    const r = await send("/api/project", {method:"POST", credentials:"same-origin", redirect:"error",
      headers:{"Content-Type":"application/json","X-Lyra-Token":browser,"X-Lyra-Owner":owner},
      body:JSON.stringify({name,operation,...fields})});
    let result;
    try { result = await r.json(); } catch { throw Error("Runtime не вернул JSON (HTTP " + r.status + ")."); }
    if (!r.ok) throw Error((result.error || "Запрос отклонён") + " (HTTP " + r.status + ")");
    return result;
  };
}
const filters = () => ({gitignore:true,lyraignore:true,private:true});
function el(tag, attrs, ...children) {
  const node=document.createElement(tag);
  for (const [k,v] of Object.entries(attrs||{})) {
    if (k.startsWith("on")) node.addEventListener(k.slice(2),v);
    else if (k==="class") node.className=v;
    else if (v!=null) node[k]=v;
  }
  node.append(...children.flat().filter(x=>x!=null)); return node;
}
const text = s=>el("p",{},s), head = s=>el("h3",{},s);
const group=(...x)=>el("div",{class:"clean-actions"},...x);
const card=(...x)=>el("section",{class:"panel clean-card"},...x);
const field=(s,input)=>el("label",{class:"clean-field"},s,input);
const input=(hint="",v="")=>el("input",{type:"text",placeholder:hint,value:v});
function options(items,value) {
  const s=el("select",{},...items.map(([v,t])=>el("option",{value:v},t)));
  if(value!=null)s.value=String(value);return s;
}
const number=(min,max,value)=>el("input",{type:"number",min,max,value,required:true});
const disclosure=(name,...x)=>el("details",{},el("summary",{},name),...x);
// These are display-only management details, never a connection request.
export function verifiedLocalSsh(reply,running,capability,expectedName) {
  const x=reply?.local_ssh;
  if(capability!==true||running!==true||!reply||Object.keys(reply).length!==1||x?.state!=="ready"||
    Object.keys(x).length!==7||x.host!=="127.0.0.1"||x.user!=="ubuntu"||
    !Number.isInteger(x.port)||x.port<1024||x.port>65535||
    typeof x.fingerprint!=="string"||!/^SHA256:[A-Za-z0-9+/]{43}=?$/.test(x.fingerprint)||
    typeof x.alias!=="string"||!/^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/.test(x.alias)||x.alias!==expectedName||
    typeof x.config_path!=="string"||new TextEncoder().encode(x.config_path).length>4096||
    !x.config_path.startsWith("/")||/[\x00-\x1f\x7f]/.test(x.config_path)||
    x.config_path.split("/").slice(1).some(part=>!part||part==="."||part==="..")||
    !x.config_path.endsWith("/vms/"+x.alias+"/ssh/client.conf"))return null;
  const quote=value=>"'"+value.replace(/'/g,"'\"'\"'")+"'";
  return {host:x.host,user:x.user,port:x.port,fingerprint:x.fingerprint,
    alias:x.alias,configPath:x.config_path,command:"ssh -F "+quote(x.config_path)+" "+x.alias};
}
// Portable JSON handoff only. Never transport credentials, grants, or file contents.
const exactProposal=(v,ks)=>v&&typeof v==="object"&&!Array.isArray(v)&&Object.keys(v).length===ks.length&&ks.every(k=>Object.hasOwn(v,k));
const pathOk=p=>typeof p==="string"&&p.length<=200&&p.startsWith("src/")&&p.endsWith(".rs")&&p.split("/").length<=10&&p.split("/").every(x=>/^[A-Za-z0-9_-][A-Za-z0-9_.-]*$/.test(x));
const rootOk=p=>typeof p==="string"&&p.length<=4096&&p.startsWith("/")&&!/[\x00-\x1f\x7f]/.test(p)&&p.slice(1).split("/").every(x=>x&&x!=="."&&x!=="..");
const keyOk=p=>typeof p==="string"&&/^[a-f0-9]{16}$/.test(p);
const workspaceOk=p=>typeof p==="string"&&/^[A-Za-z0-9_.-]{1,128}$/.test(p);
export function checkProposal(value){
 if(!exactProposal(value,["version","type","project","root","workspace","entry","kind","files"])||value.version!==1||value.type!=="rust-check-proposal"||
   !keyOk(value.project)||!rootOk(value.root)||!workspaceOk(value.workspace)||!["lib","bin"].includes(value.kind)||!pathOk(value.entry)||
   !Array.isArray(value.files)||value.files.length===0||value.files.length>32||
   !value.files.every(pathOk)||!value.files.includes(value.entry)||new Set(value.files.map(x=>x.toLowerCase())).size!==value.files.length)return null;
 return {version:1,type:"rust-check-proposal",project:value.project,root:value.root,workspace:value.workspace,entry:value.entry,kind:value.kind,files:[...value.files].sort()};
}

// Only local owner display: rustc output is untrusted data. No diagnostic
// is part of the portable Paseo receipt. Locations must be approved paths.
export function checkDiagnostics(reply, manifest){
 if(!Array.isArray(reply?.diagnostics)||reply.diagnostics.length>12||
   typeof reply.diagnostics_truncated!=="boolean"||!Array.isArray(manifest?.files))return null;
 const approved=new Set(manifest.files.map(f=>f.path));
 const result=[];
 for(const d of reply.diagnostics){
  if(!exactProposal(d,["level","code","message","location"])||!["error","warning"].includes(d.level)||
    !(d.code===null||typeof d.code==="string"&&/^E[0-9]{4}$/.test(d.code))||
    typeof d.message!=="string"||[...d.message].length>240||/[\/\\\p{Cc}\p{Cf}\p{Cs}]/u.test(d.message))return null;
  const l=d.location;
  if(l!==null&&(!exactProposal(l,["path","line","column"])||!approved.has(l.path)||!pathOk(l.path)||
    !Number.isSafeInteger(l.line)||l.line<1||l.line>1000000||!Number.isSafeInteger(l.column)||l.column<1||l.column>1000000))return null;
  result.push([d.level==="error"?"Ошибка":"Предупреждение",d.code,l&&l.path+":"+l.line+":"+l.column,d.message].filter(Boolean).join(" · "));
 }
 return {lines:result,truncated:reply.diagnostics_truncated};
}

// Portable data only. There are no grants, tickets, process IDs, owner tokens,
// endpoints or claims of execution in a proposal. Runtime revalidates the plan.
const hostDraftExact=(v,ks)=>!!v&&typeof v==="object"&&!Array.isArray(v)&&Object.keys(v).length===ks.length&&ks.every(k=>Object.hasOwn(v,k));
const hostDraftPlain=s=>typeof s==="string"&&!/[\p{Cc}\p{Cf}\p{Cs}]/u.test(s);
const hostDraftIdentity=s=>typeof s==="string"&&/^[A-Za-z0-9_.-]{1,128}$/.test(s);
const hostDraftRoot=s=>hostDraftPlain(s)&&s.length<=4096&&s.startsWith("/")&&s.slice(1).split("/").every(x=>x&&x!=="."&&x!=="..");
const hostDraftProgram=s=>typeof s==="string"&&/^(?:\/(?:usr\/)?bin\/)?[A-Za-z0-9_-][A-Za-z0-9_.-]{0,127}$/.test(s);
const hostDraftFile=s=>typeof s==="string"&&s.length<=500&&s.split("/").length<=12&&s.split("/").every(x=>/^[A-Za-z0-9_-][A-Za-z0-9_. -]*$/.test(x));
const draftInput=(s,i)=>hostDraftFile(s)||typeof s==="string"&&/^step:[1-5]$/.test(s)&&Number(s.slice(5))<=i;
const proposalSteps=spec=>Object.hasOwn(spec,"steps")?spec.steps:[spec];
function proposalSpec(v,validArg=hostDraftPlain){
 const step=(p,i)=>{
  if(!hostDraftExact(p,["program","args","inputs"])||!hostDraftProgram(p.program)||!Array.isArray(p.args)||p.args.length>64||
    ![...p.args].every(x=>validArg(x)&&x.length<=2048)||p.args.reduce((n,x)=>n+x.length,0)>12000||
    !Array.isArray(p.inputs)||p.inputs.length>12||![...p.inputs].every(x=>draftInput(x,i))||new Set(p.inputs).size!==p.inputs.length)return null;
  return {program:p.program,args:[...p.args],inputs:[...p.inputs]};
 };
 if(hostDraftExact(v,["steps"])){
  if(!Array.isArray(v.steps)||v.steps.length<2||v.steps.length>6)return null;
  const steps=[...v.steps].map(step);
  return steps.every(Boolean)?{steps}:null;
 }
 return step(v,0);
}
export function hostShellProposal(v){
 if(!hostDraftExact(v,["version","type","status","source","spec"])||v.version!==1||v.type!=="host-shell-proposal"||v.status!=="draft-not-executed")return null;
 const s=v.source;
 if(!hostDraftExact(s,["agent","workspace","cwd"])||!hostDraftIdentity(s.agent)||!hostDraftIdentity(s.workspace)||!hostDraftRoot(s.cwd))return null;
 const spec=proposalSpec(v.spec);if(!spec)return null;
 const canonical={version:1,type:"host-shell-proposal",status:"draft-not-executed",source:{agent:s.agent,workspace:s.workspace,cwd:s.cwd},spec};
 return new TextEncoder().encode(JSON.stringify(canonical)).length<=32000?canonical:null;
}

export function parseHostShellProposal(raw){
 if(typeof raw!=="string"||raw.length>32000)return null;
 try{return hostShellProposal(JSON.parse(raw));}catch{return null;}
}

// The local inbox is owner-only and narrower than the manual paste format.
// A list row is display data; it is never a Host Shell plan or permission.
const inboxHex=s=>typeof s==="string"&&/^[a-f0-9]{32}$/.test(s);
const inboxAscii=s=>typeof s==="string"&&/^[\x20-\x7e]*$/.test(s);
const inboxSource=(s,root)=>hostDraftExact(s,["agent","workspace","cwd"])&&hostDraftIdentity(s.agent)&&hostDraftIdentity(s.workspace)&&hostDraftRoot(s.cwd)&&inboxAscii(s.cwd)&&s.cwd===root;
const sameInboxSource=(a,b)=>a.agent===b.agent&&a.workspace===b.workspace&&a.cwd===b.cwd;
export function hostShellInboxView(value,project){
 if(!project?.shared||!keyOk(project.key)||!hostDraftRoot(project.root)||!hostDraftExact(value,["execution_supported","scopes"])||value.execution_supported!==false||!Array.isArray(value.scopes)||value.scopes.length>16)return null;
 const scopes=[],ids=new Set(),sources=new Set();
 for(const row of value.scopes){
  if(!hostDraftExact(row,["scope","project","source","requests","remaining"])||!inboxHex(row.scope)||ids.has(row.scope)||row.project!==project.key||!inboxSource(row.source,project.root)||!Array.isArray(row.requests)||row.requests.length>4||!Number.isInteger(row.remaining)||row.remaining<0||row.remaining+row.requests.length>16)return null;
  const source={agent:row.source.agent,workspace:row.source.workspace,cwd:row.source.cwd},sourceKey=JSON.stringify(source);
  if(sources.has(sourceKey))return null;
  ids.add(row.scope);sources.add(sourceKey);
  const requests=[],seen=new Set();
  for(const entry of row.requests){
   if(!hostDraftExact(entry,["request_id","proposal"])||!inboxHex(entry.request_id)||seen.has(entry.request_id))return null;
   const proposal=hostShellProposal(entry.proposal);
   if(!proposal||!sameInboxSource(proposal.source,source)||!proposalSteps(proposal.spec).every(s=>s.args.every(inboxAscii)))return null;
   seen.add(entry.request_id);requests.push({request_id:entry.request_id,proposal});
  }
  scopes.push({scope:row.scope,project:row.project,source,requests,remaining:row.remaining});
 }
 return scopes;
}

// Exact owner-display data only. Independently bind the view to the current
// catalog row and configured shared base project; no proposal is executable.
const exact=(v,keys)=>!!v&&typeof v==='object'&&!Array.isArray(v)&&Object.keys(v).length===keys.length&&keys.every(k=>Object.hasOwn(v,k));
const lowerHex=(s,n)=>typeof s==='string'&&s.length===n&&/^[a-f0-9]+$/.test(s);
const vmName=s=>typeof s==='string'&&/^lyra-qemu-[a-z0-9][a-z0-9-]{0,28}$/.test(s);
const generation=n=>Number.isSafeInteger(n)&&n>0;
const ascii=(s,max)=>typeof s==='string'&&s.length<=max&&/^[\x20-\x7e]*$/.test(s);
function targetPath(s){
 if(typeof s!=='string'||!s.startsWith('/home/ubuntu/projects/'))return false;
 const leaf=s.slice('/home/ubuntu/projects/'.length);
 return !!leaf&&leaf!=='.'&&leaf!=='..'&&!/[\/\\\p{Cc}\p{Cf}\p{Cs}]/u.test(leaf)&&new TextEncoder().encode(leaf).length<=255;
}
function specView(spec,id){
 const data=proposalSpec(spec,inboxAscii);
 return data&&JSON.stringify({version:1,op:'submit',request_id:id,spec:data}).length<=32000?data:null;
}
export function vmShellProposalView(reply,expected){
 if(!exact(expected,['vm','generation','project','target'])||!vmName(expected.vm)||!generation(expected.generation)||!lowerHex(expected.project,16)||!targetPath(expected.target)||
  !exact(reply,['source','source_chat_verified','execution_supported','vm','generation','project','target','requests','remaining'])||reply.source!=='unverified-vm-workload'||reply.source_chat_verified!==false||reply.execution_supported!==false||
  reply.vm!==expected.vm||reply.generation!==expected.generation||reply.project!==expected.project||reply.target!==expected.target||!Array.isArray(reply.requests)||reply.requests.length>4||
  !Number.isInteger(reply.remaining)||reply.remaining<0||reply.remaining+reply.requests.length>16)return null;
 const entries=[],seen=new Set();
 for(const row of reply.requests){
  if(!exact(row,['request_id','status','spec'])||!lowerHex(row.request_id,32)||seen.has(row.request_id)||row.status!=='draft-not-executed')return null;
  const spec=specView(row.spec,row.request_id);if(!spec)return null;
  entries.push({requestId:row.request_id,status:'draft-not-executed',statusLabel:'Запрос · в очереди',spec});seen.add(row.request_id);
 }
 return {
  vm:expected.vm,generation:expected.generation,project:expected.project,target:expected.target,
  title:'Запрос Host Shell от VM '+expected.vm,
  contextLabel:'Поколение '+expected.generation+' · проект '+expected.project+' · '+expected.target,
  sourceLabel:'Непроверенный процесс VM. Чат или агент не установлен.',
  notice:'Запрос в очереди. Сам по себе не запускает команды и не даёт прав на файлы.',
  executionSupported:false,remaining:reply.remaining,requests:entries
 };
}

export function vmProposalProjects(catalog,vm){
 if(catalog?.qemu?.capabilities?.vm_shell_proposals!==true||!vmName(vm?.name)||!Array.isArray(vm.mounts)||!Array.isArray(catalog.projects))return [];
 const candidates=[];
 for(const m of vm.mounts){
  if(m?.common===true||!lowerHex(m?.key,16)||m.filters?.private!==true||!["read-only","read-write"].includes(m.mode)||vm.mounts.filter(x=>x?.key===m.key).length!==1)continue;
  const matches=catalog.projects.filter(p=>p?.key===m.key);
  const p=matches[0];
  if(matches.length!==1||p.shared!==true||!hostDraftRoot(p.root)||!targetPath(p.target)||p.target!=="/home/ubuntu/projects/"+p.root.split("/").at(-1))continue;
  candidates.push({key:p.key,root:p.root,target:p.target,mode:m.mode});
 }
 return candidates;
}
export function vmProposalContext(catalog,vm){
 const b=vm?.shell_proposal;
 if(vm?.state!=="Running"||!exact(b,["status","source","generation","project","execution_supported"])||b.status!=="bound-not-executable"||b.source!=="unverified-vm-workload"||b.execution_supported!==false||!generation(b.generation))return null;
 const p=vmProposalProjects(catalog,vm).find(p=>p.key===b.project);
 return p?{vm:vm.name,generation:b.generation,project:p.key,target:p.target,root:p.root,mode:p.mode}:null;
}
const ownerTextLimit=4096;
const ownerTextAllowed=s=>typeof s==="string"&&!/[^ -~А-Яа-яЁё\n\t]/u.test(s);
export function validOwnerText(s){
 return ownerTextAllowed(s)&&!!s.trim()&&new TextEncoder().encode(s).length<=ownerTextLimit;
}
// A visible draft only: unsupported characters are escaped, never silently
// interpreted. The owner can edit or discard the bounded prefix before sending.
export function ownerOutputExcerpt(s){
 const encoder=new TextEncoder();let value="",size=0,truncated=false,escaped=false;
 for(const ch of s.replaceAll("\r\n","\n")){
  const part=ownerTextAllowed(ch)?ch:"\\u{"+ch.codePointAt(0).toString(16)+"}";
  const n=encoder.encode(part).length;
  if(size+n>ownerTextLimit){truncated=true;break;}
  escaped ||=part!==ch;value+=part;size+=n;
 }
 return {value,truncated,escaped};
}
// Only backend observations can mark a setup step ready. Invalid or
// incomplete replies never become a positive receipt in the UI.
export function checkedSetup(value){
  if(!exactProposal(value,["qemu","image_tool","ssh","curl","ubuntu","paseo"])||
    ![value.qemu,value.image_tool,value.ssh,value.curl].every(v=>typeof v==="boolean")||
    !["ready","missing","invalid"].includes(value.ubuntu)||
    !["ready","missing","invalid","unsupported"].includes(value.paseo))return null;
  return value;
}
function launch() {
  const page=document.querySelector("#root"),token=document.querySelector('meta[name="lyra-token"]').content;
  let storage;try{storage=sessionStorage;}catch{}
  let owner;try{owner=ownerFromLink(token,location,history,storage);}catch{owner=null;}
  const api=client(token,owner);
  const tabs={setup:"Настройка",projects:"Проекты",vms:"Виртуальные машины",host:"Host Shell",approvals:"Подтверждения",paseo:"Paseo",updates:"Обновления"};
  let tab="projects", catalog=null, releaseUpdate=null, setup=null, firstLoad=true, busy=false, closeConsole=()=>{}, clearManagement=()=>{}, clearProxyReview=()=>{};
  let pendingHostPlan=null,renderRevision=0,hostProject="";
  const requireNoHostPlan=()=>{if(pendingHostPlan)throw Error("Сначала отмените или завершите текущий подтверждаемый план Host Shell.");};
  const nav=el("nav",{}), content=el("div",{class:"clean-stack"}), status=text(""), progress=text("");
  status.setAttribute("role","status");progress.setAttribute("role","status");
  const title=el("h1",{}), crumb=el("div",{class:"crumb"}), notice=(s,bad=false)=>{
    status.textContent=s;status.className=bad?"problem":"clean-note";
  };
  function button(label,fn,disabled=false,primary=false) {
    return el("button",{type:"button",class:primary?"button":"button secondary",disabled,
      onclick:()=>act(fn)},label);
  }
  async function act(fn) {
    if(busy)return;
    busy=true;clearManagement();progress.textContent="Запрос…";page.setAttribute("aria-busy","true");notice("");
    try{await fn();}catch(e){notice(e.message||"Не удалось выполнить запрос",true);}
    finally{busy=false;progress.textContent="";page.removeAttribute("aria-busy");}
  }
  async function load(next=tab) {
    requireNoHostPlan();
    const nextCatalog=await api("catalog");
    if(!Array.isArray(nextCatalog.projects)||!Array.isArray(nextCatalog.qemu?.vms))
      throw Error("Некорректный каталог Runtime.");
    if(firstLoad&&nextCatalog.qemu.capabilities?.onboarding===true&&nextCatalog.qemu.vms.length===0)next="setup";
    firstLoad=false;
    if(next==="updates"){try{releaseUpdate=await api("release-update-status");}catch{releaseUpdate={state:"unavailable"};}}
    if(next==="setup"){
      try{setup=checkedSetup(await api("onboarding-status"));}catch(e){setup=null;notice(e.message||"Не удалось проверить подготовку",true);}
    }
    catalog=nextCatalog;tab=next;render();
  }
  async function apply(op,name,data,confirmText) {
    requireNoHostPlan();
    if(confirmText&&!window.confirm(confirmText))return;
    await api(op,name,data);
    try {await load();} catch(e){throw Error("Операция выполнена, но список не обновился: "+e.message);}
  }
  function commandPanel(project,imported=null){
    if(!catalog.qemu?.capabilities?.host_command)return null;
    const program=input("/bin/cat","/bin/cat"),args=el("textarea",{value:'["input0"]'}),inputs=el("textarea",{}),review=el("div",{}),result=el("div",{}),permissions=el("div",{});
    const call=(op,fields={})=>api("host-command-"+op,"",{project:project.key,...fields});
    let hasPreparedTicket=false, vmSource=null,resultVersion=0;
    const panelRevision=renderRevision;
    const rows=[{program,args,inputs}],extra=el("div",{class:"clean-stack"});
    const add=button("Добавить шаг",()=>{
      requireNoHostPlan();
      if(rows.length>=6)return;
      const n=rows.length+1;
      rows.push({program:input("Программа шага "+n),args:el("textarea",{value:"[]"}),inputs:el("textarea",{})});
      vmSource=null;
      refreshSteps();
    });
    function refreshSteps(){
      resultVersion++;review.replaceChildren();result.replaceChildren();
      add.disabled=rows.length>=6;
      extra.replaceChildren(...rows.slice(1).map((row,i)=>{
        const n=i+2;
        return card(head("Шаг "+n),field("Программа или путь",row.program),
          field("Аргументы JSON",row.args),field("Входы по одному на строку",row.inputs),
          group(...rows.slice(0,n-1).map((_,k)=>button("Взять stdout шага "+(k+1),()=>{
            requireNoHostPlan();
            const lines=row.inputs.value.split("\n").filter(Boolean);
            const ref="step:"+(k+1);
            if(!lines.includes(ref))lines.push(ref);
            row.inputs.value=lines.join("\n");
            review.replaceChildren(text("Шаг "+n+" получит "+ref+" как input"+lines.indexOf(ref)+". Укажите это имя в аргументах."));
          }))),
          ...(n===rows.length?[button("Убрать последний шаг",()=>{requireNoHostPlan();rows.pop();refreshSteps();})]:[]));
      }));
    }
    function readRows(){
      return rows.map(({program,args,inputs},i)=>{
        let argv;
        try{argv=JSON.parse(args.value);}catch{}
        if(!program.value||!Array.isArray(argv)||!argv.every(a=>typeof a==="string"))
          throw Error("Шаг "+(i+1)+". Укажите программу и массив строк JSON для аргументов.");
        return {program:program.value,args:argv,inputs:inputs.value.split("\n").filter(Boolean)};
      });
    }
    const draft=el("textarea",{placeholder:"JSON запроса host_shell_request из Paseo"});
    function importDraft(){
      if(hasPreparedTicket)throw Error("Сначала отмените или завершите текущий подтверждаемый план.");
      const p=parseHostShellProposal(draft.value);
      if(!p)throw Error("Некорректный запрос Host Shell. Запуска не было.");
      // The copied agent/VM workspace path is informational, not an authority
      // or automatic project mapping. The owner selects the concrete root.
      if(!window.confirm("Непроверенный запрос из чата "+p.source.agent+" · workspace "+p.source.workspace+
        "\nПуть агента: "+p.source.cwd+"\nВыбранный проект Runtime: "+project.root+
        "\nЗагрузить только поля команды в этот проект без запуска и выдачи прав?"))return;
      fillDraft(p);
    }
    function fillDraft(p){
      rows.splice(1);
      const steps=proposalSteps(p.spec);
      for(const [i,step] of steps.entries()){
        if(i>0)rows.push({program:input("Программа шага "+(i+1)),args:el("textarea",{}),inputs:el("textarea",{})});
        rows[i].program.value=step.program;
        rows[i].args.value=JSON.stringify(step.args);
        rows[i].inputs.value=step.inputs.join("\n");
      }
      refreshSteps();
      vmSource=null;
      review.replaceChildren(text("Запрос загружен, но не проверен. Сверьте проект, команду и входы. Подготовьте новый план и подтвердите отдельно."));
      result.replaceChildren();
    }
    function inboxPanel(){
      if(catalog.qemu?.capabilities?.host_shell_proposal_inbox!==true)return null;
      if(!project.shared)return disclosure("Локальные запросы Host Shell",text("Очередь доступна только для проекта с отдельно разрешённым shared-доступом. Разрешение проекта автоматически не выдаётся."));
      const agent=input("Agent ID"),workspace=input("Workspace ID"),cwd=el("input",{type:"text",value:project.root,readOnly:true}),rows=el("div",{class:"clean-stack"}),feedback=el("div",{});
      const callInbox=(op,fields={})=>api("shell-proposal-inbox","",{request:{op,project:project.key,...fields}});
      const sourceText=s=>"Agent ID: "+s.agent+"\nWorkspace ID: "+s.workspace+"\nФизический cwd: "+s.cwd;
      const ack=(r,status)=>hostDraftExact(r,["status","execution_supported"])&&r.status===status&&r.execution_supported===false;
      async function refreshInbox(){
        rows.replaceChildren();const scopes=hostShellInboxView(await callInbox("list"),project);
        if(!scopes)throw Error("Некорректный список локальных запросов. Загрузка и подтверждение недоступны.");
        for(const row of scopes)rows.append(card(head("Связка локального источника"),text(sourceText(row.source)),text("Scope ID: "+row.scope),text("Ожидают: "+row.requests.length+"/4 · оставшиеся уникальные запросы: "+row.remaining),
          button("Отозвать связку",async()=>{
            if(!window.confirm(sourceText(row.source)+"\nScope: "+row.scope+"\nОтозвать связку и удалить её ожидающие запросы? Уже загруженные поля и отдельные планы не отменяются."))return;
            rows.replaceChildren();feedback.replaceChildren();
            if(!ack(await callInbox("revoke",{scope:row.scope}),"revoked"))throw Error("Отзыв не подтверждён. Обновите список, без автоматического повтора.");
            feedback.replaceChildren(text("Связка отозвана. Это не остановка команды."));await refreshInbox();
          }),...row.requests.map(entry=>card(head("Запрос · в очереди"),text("Request ID: "+entry.request_id),el("pre",{},JSON.stringify(entry.proposal.spec,null,2)),group(
            button("Загрузить запрос в Host Shell",async()=>{
              if(hasPreparedTicket)throw Error("Сначала отмените или завершите текущий подтверждаемый план.");
              const verifySelected=async()=>{
                const fresh=(await refreshInbox()).find(s=>s.scope===row.scope&&sameInboxSource(s.source,row.source));
                const selected=fresh?.requests.find(r=>r.request_id===entry.request_id);
                if(!selected||JSON.stringify(selected.proposal)!==JSON.stringify(entry.proposal))throw Error("Запрос изменился или больше не доступен. Поля не загружены.");
                return selected.proposal;
              };
              await verifySelected();
              if(!window.confirm(sourceText(row.source)+"\nScope: "+row.scope+"\nRequest: "+entry.request_id+"\n"+JSON.stringify(entry.proposal.spec,null,2)+"\nЗагрузить только поля команды без запуска и выдачи прав?"))return;
              // An owner dialog may stay open while another tab revokes a scope.
              // This remains a local copy only; prepare a native plan separately.
              fillDraft(await verifySelected());
              feedback.replaceChildren(text("Запрос скопирован в поля Host Shell. Он остаётся в очереди до отдельного удаления. Запуска не было."));
            }),button("Убрать запрос",async()=>{
              if(!window.confirm(sourceText(row.source)+"\nRequest: "+entry.request_id+"\nУбрать именно этот запрос? Это не отменяет загруженные поля или отдельный план."))return;
              rows.replaceChildren();feedback.replaceChildren();
              if(!ack(await callInbox("dismiss",{scope:row.scope,request_id:entry.request_id}),"dismissed-not-executed"))throw Error("Удаление не подтверждено. Обновите список, без автоматического повтора.");
              feedback.replaceChildren(text("Запрос убран из очереди."));await refreshInbox();
            }))))));
        if(!scopes.length)rows.replaceChildren(text("Связок нет."));return scopes;
      }
      return disclosure("Локальные запросы Host Shell",text("Только локальный доверенный Paseo-адаптер. Введите точные ID вручную; Runtime не проверяет существование агента. Связка не выдаёт прав и не запускает команды. После перезапуска или отключения shared-доступа очередь исчезнет."),
        field("Локальный Agent ID",agent),field("Локальный Workspace ID",workspace),field("Физический корень проекта (cwd)",cwd),group(button("Связать локальный источник",async()=>{
          const source={agent:agent.value,workspace:workspace.value,cwd:project.root};
          if(!inboxSource(source,project.root))throw Error("Нужны точные ID и физический ASCII-путь проекта.");
          if(!window.confirm(sourceText(source)+"\nПроект: "+project.key+"\nСоздать связку только для передачи запросов, без запуска и выдачи прав?"))return;
          rows.replaceChildren();feedback.replaceChildren();
          const reply=await callInbox("bind",{source});
          if(!hostDraftExact(reply,["status","scope","execution_supported"])||reply.status!=="bound-not-executable"||reply.execution_supported!==false||!inboxHex(reply.scope))throw Error("Связка не подтверждена. Обновите список, без автоматического повтора.");
          feedback.replaceChildren(text("Связка создана: "+reply.scope+". Настройка доверенного адаптера выполняется отдельно."));await refreshInbox();
        }),button("Обновить локальные запросы",refreshInbox)),feedback,rows);
    }

    const save=async receipt=>{
      const dir=input("Полный путь или ID каталога с записью"),file=input("report-name.txt");
      return group(field("Каталог Toolchain",dir),field("Новый файл",file),button("Сохранить stdout",async()=>{
        const {grants}=await api("toolchain-list","",{project:project.key});
        const g=grants.find(g=>(g.id===dir.value||g.path===dir.value)&&g.directory&&g.rights.write);
        if(!g)throw Error("Запросите запись в каталог через Доступ Toolchain.");
        if(!window.confirm("Создать новый файл "+g.path+"/"+file.value+" из ранее полученного stdout?"))return;
        await call("save",{receipt,grant:g.id,file:file.value});notice("Отчёт сохранён.");
      }));
    };
    // Only propose rights for paths typed by the owner or already in this
    // project's registry. Never interpret stdout/stderr as an access request.
    async function offerAccess(spec,{program,inputs},resolved){
      // A lookup is read-only. Keep the entered name and resolve it for this
      // exact proposed plan; the final owner review shows the actual path.
      const system=k=>/^\/(usr\/)?bin\/[^/]+$/.test(k);
      const access=(op,fields={})=>api("toolchain-"+op,"",{project:project.key,...fields});
      if(!spec.program.startsWith("/")&&!spec.program.startsWith("grant:")){
        const r=await access("resolve",{program:spec.program});
        if(r.status!=="suggested"||r.program!==spec.program||typeof r.path!=="string"||!r.path.startsWith("/"))throw Error("Путь к программе не подтверждён.");
        if(program.value!==spec.program)throw Error("Имя программы изменилось. Повторите поиск.");
        resolved.push(spec.program+" → "+r.path);
        spec.program=r.path;
      }
      const selected=[spec.program,...spec.inputs];
      if(!selected.some((k,i)=>k.startsWith("grant:")||(k.startsWith("/")&&(i>0||!system(k)))))return false;
      const {grants}=await access("list");
      for(const [index,k] of selected.entries()){
        const execute=index===0;
        if(execute&&system(k))continue;
        if(!k.startsWith("grant:")&&!k.startsWith("/"))continue;
        const capable=g=>g.rights.read&&(!execute||g.rights.execute);
        const leaf=k.slice(k.lastIndexOf("/")+1);
        const member=leaf&&!leaf.startsWith(".")&&!leaf.includes("\\")&&new TextEncoder().encode(leaf).length<=255;
        const explicit=k.startsWith("grant:");
        if(execute&&!explicit&&grants.some(g=>g.directory&&g.directory_tree&&g.rights.read&&g.rights.execute&&!g.rights.write&&k.startsWith(g.path+"/")))continue;
        let path=k;
        if(explicit){
          const [id,child,...rest]=k.slice(6).split("/");
          const g=grants.find(g=>g.id===id);
          if(!g)throw Error("Разрешение недоступно. Укажите полный путь или действующий ID.");
          if(rest.length||(g.directory?(!child||!member):child!==undefined))throw Error("После ID каталога укажите /имя одного файла без подкаталогов.");
          if(g.directory&&!g.directory_members)throw Error("Для этого каталога не разрешён выбор файлов Host Shell. Запросите его в разделе «Доступ Toolchain».");
          if(capable(g))continue;
          path=g.directory?g.path+"/"+child:g.path;
        }else{
          // Prefer the narrowest grant. Explicit IDs never switch authority.
          const usable=grants.filter(capable).sort((a,b)=>Number(b.saved)-Number(a.saved));
          const g=usable.find(g=>!g.directory&&g.path===k)||
            (member&&usable.find(g=>g.directory&&g.directory_members&&g.path+"/"+leaf===k));
          if(g){
            const ref="grant:"+g.id+(g.directory?"/"+leaf:"");
            if(execute)spec.program=ref;else spec.inputs[index-1]=ref;
            continue;
          }
        }
        const rights={read:true,write:false,execute};
        const label=execute?"Чтение и выполнение":"Чтение";
        const request=async saved=>{
          const reply=await access("request",{path,rights,saved,reuse:true});
          let r=reply.grant;
          if(reply.status!=="already_granted"){
            r=reply.request;
            if(r.directory)throw Error("Нужен файл. Для доступа к каталогу используйте раздел «Доступ Toolchain».");
            if(!window.confirm([project.root,r.path,label,saved?"Выдать доступ до отзыва без запуска?":"Выдать разовое разрешение без запуска?"].join("\n")))return;
            await access("approve",{id:r.id});
          }
          const current=inputs.value.split("\n").filter(Boolean);
          if(execute&&program.value===k)program.value="grant:"+r.id;
          else if(!execute&&current[index-1]===k){current[index-1]="grant:"+r.id;inputs.value=current.join("\n");}
          review.replaceChildren(text("Доступ к "+r.path+(r.saved?" до отзыва.":" на один запуск.")+" Проверьте поля и подготовьте команду заново."));
        };
        review.replaceChildren(card(head("Требуется доступ"),text(project.root),text(path),text(label),
          group(button("Запросить на один запуск",()=>request(false)),button("Запросить до отзыва",()=>request(true)))));
        return true;
      }
      return false;
    }
    // Owner-authored text only. The native VM channel cannot prove chat
    // identity or execute a plan; the exact ticket closure supplies this draft.
    function manualResult(result,source,ticket,version){
      if(!source || !["complete","failed","cancelled","timeout","output_limit"].includes(result.status)||
         !(result.exit===null||Number.isInteger(result.exit))||
         typeof result.stdout!=="string"||typeof result.stderr!=="string"||
         new TextEncoder().encode(result.stdout+result.stderr).length>196608)return null;
      const preview=el("div",{}),direct=el("div",{});
      const report={version:1,type:"host-shell-owner-result",request_id:source.requestId,
        vm:source.vm,generation:source.generation,status:result.status,exit:result.exit,
        stdout:result.stdout,stderr:result.stderr};
      let attempted=false, editorVersion=0;
      const checkLocal=()=>{
        requireNoHostPlan();
        if(attempted||version!==resultVersion||panelRevision!==renderRevision||tab!=="projects")
          throw Error("Этот результат устарел или ответ уже был отправлен. Автоматического повтора нет.");
      };
      async function verifyContext(){
        checkLocal();
        const c=await api("catalog");
        const vm=c?.qemu?.vms?.filter(v=>v.name===source.vm);
        if(vm?.length!==1||JSON.stringify(vmProposalContext(c,vm[0]))!==JSON.stringify(source.context))
          throw Error("Связка VM или проект изменились. Ответ не отправлен.");
        checkLocal();
      }
      async function verify(){
        await verifyContext();
        const {target}=source.context;
        const expected={vm:source.vm,generation:source.generation,project:project.key,target};
        const view=vmShellProposalView(await api("qemu-shell-proposal-view",source.vm,{generation:source.generation}),expected);
        const entry=view?.requests.find(r=>r.requestId===source.requestId);
        if(!entry||JSON.stringify(entry.spec)!==JSON.stringify(source.spec))throw Error("Исходный запрос больше не доступен. Ответ не отправлен.");
        await verifyContext();
      }
      const open=button("Подготовить ответ для VM",()=>{
        checkLocal();
        const editor=++editorVersion;
        const checkEditor=()=>{
          checkLocal();
          if(editor!==editorVersion)throw Error("Этот редактор ответа больше не активен.");
        };
        const note=el("textarea",{value:"",spellcheck:false,autocomplete:"off",placeholder:"Выберите фрагмент вывода или напишите сообщение"});
        const feedback=el("div",{});
        const fill=(label,raw)=>{
          checkEditor();
          const excerpt=ownerOutputExcerpt(raw);
          note.value=excerpt.value;
          feedback.replaceChildren(text(label+(excerpt.truncated?" · показано начало до 4096 байт":"")+(excerpt.escaped?" · непечатаемые/неподдерживаемые символы записаны как \\u{...}":"")+". Проверьте и удалите секреты."));
        };
        const outcome=result.status==="complete"?"succeeded":result.status==="cancelled"?"cancelled":"failed";
        async function send(withText){
          checkEditor();
          const owner_text=note.value;
          if(withText&&!validOwnerText(owner_text))throw Error("Введите от 1 до 4096 байт UTF-8. Допустимы печатный ASCII, русские буквы, переводы строк и табуляция.");
          await verify();checkEditor();
          const detail=source.vm+" · поколение "+source.generation+"\nПроект: "+project.root+" · "+project.key+
            "\nRequest ID: "+source.requestId+"\nПроверенный план: "+ticket+"\nСтатус: "+outcome;
          if(!window.confirm("Передать ответ в VM? Чат не подтверждён.\n"+detail+"\n"+
            (withText?"Точный текст: "+JSON.stringify(owner_text):"Только статус, без текста.")+
            "\nПроверьте конфиденциальные данные. Получить ответ можно один раз."))return;
          if(withText&&note.value!==owner_text)throw Error("Текст изменился. Подтвердите заново.");
          await verify();checkEditor();
          if(withText&&note.value!==owner_text)throw Error("Текст изменился. Подтвердите заново.");
          attempted=true;
          const payload={generation:source.generation,project:project.key,request_id:source.requestId,outcome};
          if(withText)Object.assign(payload,{owner_text,confirm_owner_text:owner_text});
          direct.replaceChildren(text("Отправка ответа… Автоматического повтора не будет."));
          const reply=await api("qemu-shell-proposal-result",source.vm,payload);
          if(!exact(reply,["status","execution_supported"])||reply.status!=="owner-result-ready"||reply.execution_supported!==false)
            throw Error("Ответ не подтверждён. Проверьте очередь VM; автоматически повторять нельзя.");
          direct.replaceChildren(text("Ответ доступен для однократного получения в VM. Получение не подтверждено."));
          open.disabled=true;
        }
        direct.replaceChildren(text("Выбран исходный запрос "+source.requestId+" · "+source.vm+". Чат не подтверждён. Результат вручную проверяет владелец, сырой вывод не отправляется автоматически."),
          group(button("Вставить начало stdout",()=>fill("stdout",result.stdout),!result.stdout),button("Вставить начало stderr",()=>fill("stderr",result.stderr),!result.stderr)),
          field("Текст ответа для VM (до 4096 байт)",note),feedback,
          group(button("Передать только статус",()=>send(false)),button("Подтвердить передачу текста в VM",()=>send(true),false,true)));
      });
      return group(open,direct,button("Подготовить результат для передачи агенту",()=>{
        if(!window.confirm("Проверьте stdout и stderr: они могут содержать конфиденциальные данные. Показать текст только для ручного копирования? Ничего не отправляется автоматически."))return;
        preview.replaceChildren(text("Передайте текст нужному агенту вручную, если весь вывод безопасно раскрыть. Источник чата не подтверждён."),
          el("textarea",{readOnly:true,value:JSON.stringify(report)}));
      }),preview);
    }
    async function prepare(){
      requireNoHostPlan();
      hasPreparedTicket=false;
      const version=++resultVersion;
      review.replaceChildren();result.replaceChildren();
      const steps=readRows(),original=JSON.stringify(steps),resolved=[];
      const multi=steps.length>1;
      const spec=multi?{steps}:steps[0];
      const matchingVm=vmSource&&JSON.stringify(spec)===JSON.stringify(vmSource.spec)?vmSource:null;
      for(const [i,step] of steps.entries()){
        if(await offerAccess(step,rows[i],resolved)){
          if(multi)review.append(text("Доступ для шага "+(i+1)+". После выбора подготовьте весь план заново."));
          return;
        }
      }
      if(JSON.stringify(readRows())!==original)throw Error("Поля изменились. Подготовьте план заново.");
      let prepared;
      try{prepared=await call("prepare",{spec});}
      catch(e){
        review.replaceChildren(card(head("Команда не запущена"),text(e.message),
          text("Для входа нужен файл с чтением, для внешней программы также выполнение. Проверьте предпросмотр проекта и разрешения Toolchain."),
          button("Подготовить заново",prepare)));return;
      }
      const {ticket,review:plan}=prepared;
      hasPreparedTicket=true;pendingHostPlan={project:project.key,ticket};
      const details=JSON.stringify(plan,null,2);
      review.replaceChildren(head(multi?"Проверьте все шаги, файлы и связи":"Проверьте точную команду и файлы"),...resolved.map(x=>text("PATH Runtime: "+x)),el("pre",{},details),group(
        button(multi?"Подтвердить весь план":"Подтвердить один запуск",async()=>{
          if(pendingHostPlan?.ticket!==ticket||pendingHostPlan?.project!==project.key)throw Error("План больше не доступен.");
          if(JSON.stringify(readRows())!==original)throw Error("Поля изменились. Отмените план и подготовьте его заново.");
          if(!window.confirm((multi?"Разрешить последовательный запуск "+steps.length+" шагов для ":"Разрешить одну команду для ")+project.root+"?\n"+details))return;
          hasPreparedTicket=false;pendingHostPlan=null;
          review.replaceChildren();
          // Keep the normal busy gate closed. Only this ticket may interrupt run.
          const running=text(multi?"Выполняется план из "+steps.length+" шагов.":"Ожидаем результат команды.");
          const stop=el("button",{type:"button",class:"button secondary",onclick:async()=>{
            if(stop.disabled)return;
            stop.disabled=true;
            running.textContent="Ожидаем подтверждения остановки…";
            try{
              const reply=await call("stop",{ticket});
              if(reply.status!=="cancelled")throw Error("Остановка не подтверждена.");
              running.textContent="Команда остановлена. Получаем результат…";
            }catch{
              running.textContent="Остановка не подтверждена. Дождитесь результата или повторите запрос остановки.";
              stop.disabled=false;
            }
          }},multi?"Остановить план":"Остановить команду");
          result.replaceChildren(running,stop);
          let r;
          try{r=await call("run",{ticket});}
          catch(e){
            result.replaceChildren(card(head("Запуск не подтверждён Runtime"),text(e.message),text("Проверьте результат вручную. Автоматического повтора нет."),button("Подготовить новый запрос",prepare)));return;
          }
          const summary=multi?card(head("Выполнено шагов: "+r.steps.length+" из "+steps.length),
            ...r.steps.map(s=>text("Шаг "+s.step+" · "+s.status+" · "+(s.exit??"без кода"))),
            text("Ниже вывод последнего выполнявшегося шага.")):null;
          if(r.status==="cancelled"){
            result.replaceChildren(...[summary,head(multi?"План остановлен владельцем":"Команда остановлена владельцем"),text("Потоки закрыты. Показан частичный вывод. Автоматического повтора нет."),
              text("stdout"),el("pre",{},r.stdout),text("stderr"),el("pre",{},r.stderr),manualResult(r,matchingVm,ticket,version),button("Подготовить новый запрос",prepare)].filter(Boolean));
            return;
          }
          result.replaceChildren(...[summary,head("Завершение · "+r.status+" · "+(r.exit??"без кода")),text("stdout"),el("pre",{},r.stdout),text("stderr"),el("pre",{},r.stderr),manualResult(r,matchingVm,ticket,version),
            ...(r.receipt?[text("SHA-256 · "+r.sha256),button("Использовать stdout как первый вход",()=>{
              inputs.value=["stdout:"+r.receipt,...inputs.value.split("\n").filter(x=>x&&!x.startsWith("stdout:"))].join("\n");
              review.replaceChildren(text("Результат станет input0. Проверьте программу и нумерацию остальных входов перед новым подтверждением."));
            }),await save(r.receipt)]:[]),
            ...(r.status!=="complete"?[text("Повтора не было. Вывод команды не доказывает причину отказа. Проверьте права и список входов, затем подготовьте новый запрос."),button("Подготовить новый запрос",prepare)]:[])].filter(Boolean));
        }),button("Отменить",async()=>{
          if(pendingHostPlan?.ticket!==ticket||pendingHostPlan?.project!==project.key)throw Error("План больше не доступен.");
          // Do not lose the local plan if cancellation was not confirmed.
          const reply=await call("cancel",{ticket});
          if(reply.status!=="cancelled")throw Error("Отмена не подтверждена. Повторите её вручную.");
          hasPreparedTicket=false;pendingHostPlan=null;review.replaceChildren();
        })));
    }
    const fromVm=imported&&imported.context.project===project.key&&imported.context.root===project.root&&
      imported.context.target===project.target&&project.shared===true;
    if(fromVm){
      fillDraft(imported.entry);
      vmSource={requestId:imported.entry.requestId,vm:imported.context.vm,generation:imported.context.generation,spec:imported.entry.spec,context:imported.context};
      review.append(text("Запрос скопирован по вашему выбору. Источник на момент копирования: "+imported.context.vm+
        " · поколение "+imported.context.generation+" · проект "+project.key+" · Request ID "+imported.entry.requestId+
        ". Источник – непроверенный процесс VM, без привязки к чату. Это не текущий статус очереди и не разрешение."));
    }
    return el("details",{open:!!fromVm,id:fromVm?"vm-shell-import-"+project.key:null},el("summary",{},"Host Shell"),text("Дочерние процессы наследуют песочницу. Сети и прямой записи в проект нет; во временный TMPDIR можно писать. Входы — копии input0, input1 и далее. Остановка охватывает исходную группу процессов; отделившиеся процессы могут остаться."),
      disclosure("Запрос из Paseo",text("Вставка запроса только заполняет поля, не запускает программу и не даёт прав."),field("JSON запроса Host Shell",draft),button("Загрузить запрос Host Shell",importDraft)),inboxPanel(),
      text("Введите имя из PATH Runtime, полный путь или grant:ID. Разрешение каталога действует для отдельных файлов прямо в нём. В аргументах можно указать точный путь выбранного входа."),
      head("Шаг 1"),field("Программа или путь",program),field("Аргументы JSON",args),field("Входы по одному на строку. Путь из предпросмотра проекта, полный путь для запроса или grant:ID",inputs),
      extra, text("До 6 шагов. Вывод передаётся только в явно выбранные входы. При ошибке план останавливается."),
      group(add,button("Показать ID разрешений",async()=>{
        const {grants}=await api("toolchain-list","",{project:project.key});
        permissions.replaceChildren(...grants.map(g=>text(g.path+(g.directory_tree?" · весь каталог Host Shell":g.directory_members?" · выбор файлов Host Shell":"")+" · grant:"+g.id+" · "+Object.keys(g.rights).filter(k=>g.rights[k]).join(", "))));
      }),button("Подготовить команду",prepare)),permissions,review,result);
  }
  function toolchainPanel(project){
    const path=input("/полный/путь"),out=el("div",{}),list=el("div",{});
    const rightNames={read:"Чтение",write:"Запись",execute:"Выполнение"};
    const boxes=Object.fromEntries(Object.keys(rightNames).map(k=>[k,el("input",{type:"checkbox"})]));
    const members=el("input",{type:"checkbox",checked:false});
    const tree=el("input",{type:"checkbox",checked:false});
    const duration=options([["once","Один раз"],["saved","До отзыва"]],"once");
    const rightsText=r=>Object.keys(rightNames).filter(k=>r[k]).map(k=>rightNames[k]).join(", ");
    const call=(op,fields={})=>api(op,"",{project:project.key,...fields});
    async function refresh(){
      const {grants}=await call("toolchain-list");
      list.replaceChildren(...grants.map(g=>{
        const id=g.id;
        return el("div",{},text((g.directory?"Каталог ":"Файл ")+g.path+(g.directory_tree?" · весь каталог Host Shell":g.directory_members?" · выбор файлов Host Shell":"")+" · "+rightsText(g.rights)+" · "+(g.saved?"до отзыва":"однократно")),
          group(!g.directory&&g.rights.read?button("Вычислить SHA-256",async()=>{
            const r=await call("toolchain-digest",{id});out.replaceChildren(text(r.sha256||"ОС отказала в чтении. Автоматического повтора нет."));await refresh();
          }):null,
          !g.directory&&g.rights.write?button("Проверить запись без изменения файла",async()=>{
            const r=await call("toolchain-write-check",{id});out.replaceChildren(text(r.status==="writable"?"Файл открыт для записи без изменений.":"ОС отказала в записи."));await refresh();
          }):null,
          g.directory&&g.rights.read&&catalog.qemu.capabilities.build_plan?button("Выбрать для проверки Rust",async()=>{
            project.selectedToolchain={id,path:g.path};out.replaceChildren(text("Для следующего плана выбран "+g.path));
          }):null,
          button("Отозвать",async()=>{await call("toolchain-revoke",{id});if(project.selectedToolchain?.id===id)delete project.selectedToolchain;out.replaceChildren();await refresh();})));
      }));
      if(!grants.length)list.replaceChildren(text("Разрешений нет."));
    }
    return el("details",{},el("summary",{},"Доступ Toolchain"),field("Канонический путь к файлу или каталогу",path),
      group(...Object.keys(boxes).map(k=>field(rightNames[k],boxes[k])),duration),
      field("Разрешить Host Shell выбирать файлы прямо в этом каталоге без подкаталогов",members),
      field("Добавить весь каталог и вложенные каталоги в песочницу Host Shell (чтение / выполнение)",tree),
      text("Весь выбранный каталог становится доступным командам этого проекта на Mac. Это не доступ VM к каталогу. Проверьте содержимое, не выбирайте каталоги с личными данными. Запись в целое дерево запрещена. Отзыв действует для следующих запусков; уже запущенные отделившиеся процессы могут сохранить права."),
      text("Запись фиксируется отдельно. Для сохранения нового отчёта нужен каталог с правом записи."),
      group(button("Запросить доступ",async()=>{
        const rights=Object.fromEntries(Object.entries(boxes).map(([k,b])=>[k,b.checked]));
        if(!Object.values(rights).some(Boolean))throw Error("Выберите хотя бы одно право доступа.");
        if(tree.checked&&(!rights.read||rights.write))throw Error("Для целого каталога нужно чтение; запись только во временный каталог.");
        const reply=await call("toolchain-request",{path:path.value,rights,saved:duration.value==="saved",directory_members:members.checked,...(tree.checked?{directory_tree:true}:{}),reuse:true});
        if(reply.status==="already_granted"){
          out.replaceChildren(text("Доступ уже выдан для "+reply.grant.path+(reply.grant.saved?" до отзыва.":" однократно.")));
          await refresh();return;
        }
        const r=reply.request;
        if(!window.confirm(["Проект "+project.root,(r.directory?"Каталог ":"Файл ")+r.path,rightsText(r.rights),...(r.directory_tree?["Целое дерево: Host Shell сможет читать все доступные вложенные файлы"+(r.rights.execute?" и запускать программы из дерева":"")+". Без записи, без монтирования в VM. Проверьте содержимое."]:[]),...(r.directory_members?["Host Shell может выбирать отдельные файлы прямо в этом каталоге для чтения"+(r.rights.execute?" и выполнения":"")+"."]:[]),r.saved?"Сохранить до отзыва?":"Разрешить один раз?"].join("\n")))return;
        await call("toolchain-approve",{id:r.id});await refresh();
      }),button("Показать разрешения",refresh)),list,out);
  }
  function deferredBuildPanel(project){
    if(catalog.qemu?.capabilities?.build_plan!==true)return null;
    const select=el("select",{},el("option",{value:"probe"},"Rust · Проверить версию"),...(catalog.qemu.capabilities.rust_file_check===true?[el("option",{value:"check"},"Rust · Проверить выбранные исходники")]:[]),el("option",{value:"validate"},"Rust · Проверить файлы (без запуска)"),el("option",{value:"build"},"Rust · План сборки"),el("option",{value:"test"},"Rust · План тестов"));
    const result=el("div",{}),entry=input("src/lib.rs"),files=el("textarea",{}),kind=el("select",{},el("option",{value:"lib"},"Библиотека"),el("option",{value:"bin"},"Программа (без линковки)"));
    entry.value="src/lib.rs";files.value="src/lib.rs";
    let proposal=null;
    const handoff=input("JSON запроса Rust Check из Paseo"),handoffPanel=el("div",{},text("Ключ проекта для запроса Paseo: "+project.key),field("Запрос из совпадающего workspace",handoff),button("Загрузить запрос Rust Check",async()=>{
      let raw=null;try{if(handoff.value.length<=16000)raw=JSON.parse(handoff.value);}catch{}
      const next=checkProposal(raw);
      if(!next||next.project!==project.key||next.root!==project.root)throw Error("Запрос не соответствует этому проекту.");
      proposal=next;select.value="check";controls.hidden=false;entry.value=next.entry;kind.value=next.kind;files.value=next.files.join("\n");result.replaceChildren(text("Запрос заполнен. Выбери toolchain и подтверди хеши отдельно."));
    }));
    const controls=el("div",{},field("Корневой Rust-файл",entry),field("Тип crate",kind),field("Разрешённые .rs в src/ (по одному на строку, включая корневой)",files));
    controls.hidden=select.value!=="check";
    select.addEventListener("change",()=>{controls.hidden=select.value!=="check";result.replaceChildren();});
    const digest=x=>typeof x==="string"&&/^[a-f0-9]{64}$/.test(x);
    const matches=(a,b)=>a&&b&&a.entry===b.entry&&a.kind===b.kind&&a.source_sha256===b.source_sha256&&a.toolchain_sha256===b.toolchain_sha256&&Array.isArray(a.files)&&Array.isArray(b.files)&&a.files.length===b.files.length&&a.files.every((x,i)=>x.path===b.files[i].path&&x.sha256===b.files[i].sha256);
    return el("div",{},...(catalog.qemu.capabilities.rust_file_check===true?[handoffPanel]:[]),field("Профиль локальной задачи",select),controls,group(button("Выбрать toolchain и подготовить план",async()=>{
      const profile=select.value,check=profile==="check";
      const spec=check?{entry:entry.value.trim(),files:files.value.split(/\r?\n/).map(x=>x.trim()).filter(Boolean).sort(),kind:kind.value}:null;
      const receiptProposal=check&&proposal&&proposal.entry===spec.entry&&proposal.kind===spec.kind&&JSON.stringify(proposal.files)===JSON.stringify(spec.files)?proposal:null;
      if(check&&(!spec.files.includes(spec.entry)||new Set(spec.files.map(x=>x.toLowerCase())).size!==spec.files.length||spec.files.length>32))throw Error("Укажите уникальные файлы, включая корневой (до 32).");
      const selected=project.selectedToolchain;
      const r=await api(selected?"host-shell-plan":"build-plan","",{project:project.key,profile,...(selected?{id:selected.id}:{}),...(check?{check:spec}:{})});
      if(selected){delete project.selectedToolchain;if(r.toolchain!==selected.path)throw Error("Путь изменился.");}
      if(r.status!=="awaiting_owner"||r.execution_supported!==false||r.executed!==false||r.project!==project.key||r.profile!==profile||!/^[a-f0-9]{32}$/.test(r.draft||"")||typeof r.toolchain!=="string")
        throw Error("Некорректный план Runtime.");
      const probe=profile==="probe",validate=profile==="validate";
      if(check&&(!r.check||r.check.entry!==spec.entry||r.check.kind!==spec.kind||!digest(r.check.source_sha256)||!digest(r.check.toolchain_sha256)||!Array.isArray(r.check.files)||r.check.files.length!==spec.files.length||!r.check.files.every((x,i)=>x.path===spec.files[i]&&digest(x.sha256))))throw Error("Некорректный план проверки исходников.");
      if((probe||validate)&&(r.probe_command!=="rustc --version"||!/^[a-f0-9]{64}$/.test(r.probe_sha256||"")))throw Error("Некорректная проверка Runtime.");
      result.replaceChildren(text("Toolchain: "+r.toolchain),text(r.reason),
        ...((probe||validate)?[text("Команда: rustc --version · SHA-256 проверенных файлов: "+r.probe_sha256)]:[]),
        ...(check?[text("Корневой файл: "+r.check.entry+" ("+r.check.kind+")"),el("pre",{},r.check.files.map(x=>x.path+" · "+x.sha256).join("\n")),text("Исходники · SHA-256: "+r.check.source_sha256),text("Toolchain · SHA-256: "+r.check.toolchain_sha256)]:[]),
        button(check?"Разрешить проверку исходников":probe?"Разрешить только проверку версии":validate?"Подтвердить проверку файлов":"Подтвердить только намерение",async()=>{
          const question=check?"Проверить только "+r.check.files.map(x=>x.path).join(", ")+" в проекте "+project.root+" с "+r.toolchain+"? Корневой файл: "+r.check.entry+". Код не запускается; результат проверки в проект не записывается.":probe?"Разрешить только rustc --version для закреплённого Rust toolchain "+r.toolchain+"? Код проекта не будет запущен.":validate?"Проверить закреплённые файлы Rust toolchain "+r.toolchain+"? Runtime не запустит код; будет дана команда ручной проверки версии.":"Подтвердить план "+(profile==="build"?"сборки":"тестов")+" для "+project.root+" с "+r.toolchain+"? Код не будет запущен.";
          if(!window.confirm(question))return;
          const accepted=await api("build-plan-approve","",{draft:r.draft,project:project.key,profile});
          if(accepted.execution_supported!==false||accepted.executed!==false)throw Error("Некорректное подтверждение Runtime.");
          if(check){
            if(accepted.status!=="check_complete"||accepted.project!==project.key||accepted.profile!=="check"||accepted.compiler_executed!==true||typeof accepted.passed!=="boolean"||!matches(accepted.check,r.check))throw Error("Некорректный результат проверки файла.");
            const diagnostics=checkDiagnostics(accepted,r.check);
            if(!diagnostics)throw Error("Некорректная диагностика Rust.");
            result.replaceChildren(text(accepted.passed?"Исходники: проверка пройдена.":"Исходники: проверить не удалось."),text(accepted.reason),
              ...(diagnostics.lines.length?[text("Краткая диагностика rustc (локально, пути скрыты). Не пересылается в Paseo."),el("pre",{},diagnostics.lines.join("\n"))]:[]),
              ...(diagnostics.truncated?[text("Часть диагностики не показана: достигнут лимит вывода.")]:[]),
              ...(receiptProposal?[text("Скопируй квитанцию в Paseo. Это информационный результат, не разрешение на запуск."),el("textarea",{readOnly:true,value:JSON.stringify({version:1,type:"rust-check-owner-receipt",proposal:receiptProposal,passed:accepted.passed,source_sha256:accepted.check.source_sha256,toolchain_sha256:accepted.check.toolchain_sha256,files:accepted.check.files})})]:[]));
          }else if(probe){
            if(accepted.status!=="probe_complete"||accepted.probe_executed!==true||accepted.probe_sha256!==r.probe_sha256||!/^[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}(?:-nightly|-beta|-dev)?$/.test(accepted.probe_version||""))throw Error("Некорректный результат проверки Rust.");
            result.replaceChildren(text("Версия Rust: "+accepted.probe_version),text(accepted.reason));
          }else if(validate){
            if(accepted.status!=="toolchain_validated"||accepted.probe_executed!==false||accepted.probe_sha256!==r.probe_sha256||typeof accepted.manual_command!=="string")throw Error("Некорректный результат проверки Rust.");
            result.replaceChildren(text("Файлы toolchain подтверждены. Команда для ручной проверки версии вне Runtime (без его песочницы):"),el("pre",{},accepted.manual_command),text(accepted.reason));
          }else{
            if(accepted.status!=="approved_intent")throw Error("Некорректное подтверждение Runtime.");
            result.replaceChildren(text("Намерение подтверждено. Код не запускался."),text(accepted.reason));
          }
        }));
    })),result);
  }
  const globalProjects=()=>catalog?.qemu?.capabilities?.project_groups===true&&Array.isArray(catalog.project_groups);
  function globalMounts(){return [...(catalog.common_folders||[]).map(f=>({key:f.key,mode:f.mode,filters:filters(),common:true})),...catalog.project_groups.filter(p=>p.enabled).flatMap(p=>p.folders.map(f=>({key:f.key,mode:f.mode,filters:filters()})))];}
  function projectIcon(glyph,label,fn,disabled=false,extra=""){
    const b=button(glyph,fn,disabled);b.className="project-icon-button "+extra;b.title=label;b.setAttribute("aria-label",label);return b;
  }
  function groupProjectPage(imported=null){
    const live=catalog.qemu.vms.some(v=>v.state!=="Stopped"), groups=catalog.project_groups;
    const liveCommon=live&&catalog.live_common_folders?.ready===true;
    const folderBlocked=id=>live&&(!!id||!liveCommon);
    const standaloneBlocked=(checked,id)=>live&&!id&&(checked.registered!==false||!!checked.overlap);
    const liveCommonReason=catalog.live_common_folders?.reason;
    const applyGroup=(op,fields,question)=>apply(op,"",fields,question);
    const accessLabel=mode=>mode==="read-write"?"Чтение и запись":mode==="read-only"?"Чтение":"Доступ родителя";
    const inherited=mode=>el("small",{class:"clean-note"},"Наследуется: "+accessLabel(mode));
    const showParent=(checked,id,decision)=>{
      decision.replaceChildren(text("Подпапка уже подключённого каталога: "+checked.overlap.root),
        inherited(checked.overlap.mode),...(id?[text("Можно использовать только как основную папку проекта без отдельного маунта."),
          group(button("Сделать основной папкой",()=>applyGroup("project-working-dir",{id,path:checked.path},"Использовать эту подпапку как основную папку проекта? Доступ наследуется от родителя."),live,true))]:[]));
    };
    // Update on directory picker and typed paths; final add always rechecks
    // canonical paths on Runtime before showing decisions or changing state.
    function bindFolderInspector(path,accessField,add,decision,id){
      let seq=0,timer;
      const revision=renderRevision;
      const reset=()=>{seq++;clearTimeout(timer);accessField.hidden=false;add.disabled=folderBlocked(id);decision.replaceChildren();};
      const inspect=async()=>{
        const value=path.value,request=++seq;clearTimeout(timer);
        if(!value.trim()){reset();return;}
        try{
          const checked=await api("project-folder-inspect","",{path:value});
          if(request!==seq||revision!==renderRevision||path.value!==value)return;
          if(checked.overlap?.kind==="parent"){
            accessField.hidden=true;add.disabled=true;showParent(checked,id,decision);
          }else{
            accessField.hidden=false;add.disabled=folderBlocked(id)||standaloneBlocked(checked,id);decision.replaceChildren();
            if(checked.overlap?.kind==="child")decision.append(text("Внутри папки уже подключён каталог: "+checked.overlap.root));
            else if(live&&!id&&checked.registered!==false)decision.append(text("Эта папка уже зарегистрирована. Остановите VM для объединения или изменения прав."));
          }
        }catch(e){if(request===seq&&revision===renderRevision&&path.value===value){accessField.hidden=false;add.disabled=folderBlocked(id);decision.replaceChildren();}}
      };
      path.addEventListener("input",()=>{reset();timer=setTimeout(inspect,250);});
      path.addEventListener("change",inspect);
      return {inspect,reset};
    }
    async function addFolder(path,access,id,decision,accessField,add){
      const checked=await api("project-folder-inspect","",{path:path.value});
      const op=id?"project-folder-add":"project-common-add",base={...(id?{id}:{}),mode:access.value};
      if(checked.overlap?.kind==="parent"){
        accessField.hidden=true;add.disabled=true;showParent(checked,id,decision);
        return;
      }
      if(checked.overlap?.kind==="child")throw Error("Внутри папки уже подключён каталог: "+checked.overlap.root+". Сначала уберите пересечение.");
      if(folderBlocked(id)||standaloneBlocked(checked,id))throw Error("Остановите VM для объединения папок или изменения доступа.");
      if(checked.git_root&&checked.git_root!==checked.path){
        decision.replaceChildren(text("Корень Git: "+checked.git_root),text("Выберите весь репозиторий или только эту подпапку без Git."),group(
          button("Весь репозиторий",()=>applyGroup(op,{...base,path:checked.git_root,...(id?{working_path:checked.path}:{})},"Подключить весь репозиторий с выбранными правами?"),folderBlocked(id)||(live&&!id&&(checked.git_root_registered!==false||checked.git_root_overlap!==false)),true),
          button("Только подпапку (без Git)",()=>applyGroup(op,{...base,path:checked.path,allow_partial_git:true},"Подключить только эту папку, без Git и worktree?"),folderBlocked(id)),button("Отмена",()=>decision.replaceChildren())));return;
      }
      await applyGroup(op,{...base,path:checked.path},id?"Добавить папку? Если она уже в проекте, станет общей с максимальным доступом.":liveCommon?"Добавить эту новую общую папку для всех VM без перезапуска?":"Добавить общую папку для всех VM? Если она уже подключена, будет сохранён максимальный доступ.");
    }
    const common=catalog.common_folders||[];
    const commonBox=el("div",{class:"project-inline common-folder-editor"}),commonPath=input("/путь/к/папке"),commonAccess=options([["read-only","Чтение"],["read-write","Чтение и запись"]],"read-only"),commonDecision=el("div",{});commonBox.hidden=true;
    const commonAccessField=field("Доступ",commonAccess),commonAdd=button("Добавить общую папку",()=>{commonInspector.reset();return addFolder(commonPath,commonAccess,null,commonDecision,commonAccessField,commonAdd);},folderBlocked(null),true);
    const commonInspector=bindFolderInspector(commonPath,commonAccessField,commonAdd,commonDecision,null);
    commonBox.append(field("Папка на компьютере",commonPath),group(button("Выбрать каталог",async()=>{commonPath.value=(await api("choose")).path;await commonInspector.inspect();}),commonAccessField,commonAdd,button("Отмена",()=>{commonBox.hidden=true;commonPath.value="";commonInspector.reset();})),commonDecision);

    const commonRows=common.map(f=>{
      const select=options([["read-only","Чтение"],["read-write","Чтение и запись"]],f.mode);select.disabled=live||!f.available;
      select.addEventListener("change",()=>act(async()=>{const chosen=select.value;if(!window.confirm("Изменить доступ к общей папке для всех VM?")){select.value=f.mode;return;}try{await applyGroup("project-common-mode",{key:f.key,mode:chosen});}catch(e){select.value=f.mode;throw e;}}));
      return el("div",{class:"project-folder-row"},el("div",{class:"project-folder-name"},el("strong",{},f.root||"Недоступная папка"),el("small",{},f.overlapping_parent?"Подпапка: "+f.overlapping_parent:f.target||"Общая папка")),f.overlapping_parent?inherited(f.overlapping_parent_mode):select,projectIcon("×","Убрать общую папку",()=>applyGroup("project-common-remove",{key:f.key},"Убрать общую папку из relyra для всех VM? Файлы останутся на компьютере."),live&&(!liveCommon||f.live_removable!==true),"danger"));
    });
    const commonCard=card(el("div",{class:"project-row project-heading"},head("Общие папки"),el("span",{class:"project-spacer"}),projectIcon("+","Добавить общую папку",()=>{commonBox.hidden=!commonBox.hidden;},folderBlocked(null))),...(live?[text(liveCommon?"Новые отдельные общие папки можно добавлять и удалять без перезапуска. Изменение прав и объединение требуют остановки VM.":liveCommonReason==="guest-update"?"Для горячих общих папок обновите гостевую службу и перезапустите VM.":"Горячие изменения общих папок пока недоступны. Проверьте готовность VM или остановите их.")]:[]),commonBox,...commonRows,...(!commonRows.length?[text("Папки без привязки к проекту, доступные всем VM.")]:[]));
    const createBox=el("div",{class:"project-inline"}),createName=input("Название проекта");
    const plus=projectIcon("+","Создать проект",()=>{createBox.hidden=!createBox.hidden;});createBox.hidden=true;
    createBox.append(group(createName,button("Создать",()=>applyGroup("project-group-create",{title:createName.value.trim()}),live&&!catalog.project_groups_active,true),button("Отмена",()=>{createBox.hidden=true;createName.value="";})));
    const header=el("div",{class:"clean-stack"},el("div",{class:"project-row project-heading"},head("Проекты"),el("span",{class:"project-spacer"}),plus),createBox,
      ...(live?[text("Чтобы изменить доступ к папкам проекта, остановите все VM.")]:[]),
      ...(catalog.project_groups_overlap?[text("Есть пересекающиеся маунты. Перед запуском уберите вложенный маунт или используйте его как рабочий каталог.")]:[]),
      ...(!catalog.project_groups_active?[text("При первом изменении доступ станет общим для всех VM. Сохраняются только права, которые уже были у всех VM."),button("Применить общие настройки",()=>applyGroup("project-groups-init",{},"Применить единые настройки проектов ко всем VM?"),live)]:[]),
      ...(catalog.project_groups_active&&catalog.project_groups_synced===false?[text("Настройки общих папок ещё не синхронизированы."),button("Синхронизировать",()=>applyGroup("project-groups-sync",{},"Применить сохранённые настройки ко всем VM?"),live)]:[]));
    const cards=groups.map(p=>{
      const renameBox=el("div",{class:"project-inline"}),newName=input("Название проекта",p.name);renameBox.hidden=true;
      renameBox.append(group(newName,button("Сохранить",()=>applyGroup("project-group-rename",{id:p.id,title:newName.value.trim()},"Переименовать проект?"),live&&!catalog.project_groups_active,true),button("Отмена",()=>{renameBox.hidden=true;newName.value=p.name;})));
      const folderBox=el("div",{class:"project-inline"}),path=input("/путь/к/папке"),access=options([["read-only","Чтение"],["read-write","Чтение и запись"]],"read-only"),decision=el("div",{});folderBox.hidden=true;
      const accessField=field("Доступ",access),add=button("Добавить",()=>{inspector.reset();return addFolder(path,access,p.id,decision,accessField,add);},live,true);
      const inspector=bindFolderInspector(path,accessField,add,decision,p.id);
      folderBox.append(field("Папка на компьютере",path),group(button("Выбрать каталог",async()=>{path.value=(await api("choose")).path;await inspector.inspect();}),accessField,add,button("Отмена",()=>{folderBox.hidden=true;path.value="";inspector.reset();})),decision);
      const git=p.git_state||{},gitLabel=git.git?"Git-репозиторий найден · "+(git.repository_writable?"чтение и запись":"чтение")+(git.owner_worktree?" · worktree для остановленной VM":""):git.reason==="no-git"?"Git не инициализирован":git.reason==="root-outside"?"Корень Git не подключён":"Git недоступен";
      const gitRow=el("div",{class:"project-row project-git-row"},text(gitLabel),el("span",{class:"project-spacer"}),...(git.can_init?[button("Инициализировать Git",()=>applyGroup("project-git-init",{id:p.id},"Создать Git-репозиторий на Mac в рабочем каталоге? Вложенные репозитории и существующий Git не будут изменены."),false)]:[]));
      const alias=p.working_dir?.alias?el("div",{class:"project-folder-row"},el("div",{class:"project-folder-name"},el("strong",{},p.working_dir.root),el("small",{},"Основная папка · "+p.working_dir.target)),inherited(p.working_dir.mode),projectIcon("×","Убрать рабочий каталог",()=>applyGroup("project-working-clear",{id:p.id},"Убрать логический рабочий каталог? Маунт останется."),live,"danger")):null;

      const titleRow=el("div",{class:"project-row project-heading"},head(p.name),projectIcon("✎","Переименовать "+p.name,()=>{renameBox.hidden=!renameBox.hidden;},live&&!catalog.project_groups_active),projectIcon("×","Удалить "+p.name,()=>applyGroup("project-group-remove",{id:p.id},"Удалить проект из relyra? Исходные папки останутся на компьютере."),live,"danger"),el("span",{class:"project-spacer"}),projectIcon("⏻",p.enabled?"Отключить проект для всех VM":"Включить проект для всех VM",()=>applyGroup("project-group-toggle",{id:p.id,enabled:!p.enabled},(p.enabled?"Отключить":"Включить")+" проект для всех VM?"),live||(!p.folders.length&&!p.working_dir),p.enabled?"enabled":""));
      const rows=p.folders.map(f=>{
        const select=options([["read-only","Чтение"],["read-write","Чтение и запись"]],f.mode);select.disabled=live||!f.available;
        select.addEventListener("change",()=>act(async()=>{const chosen=select.value;if(!window.confirm("Изменить доступ к этой папке для всех VM?")){select.value=f.mode;return;}try{await applyGroup("project-folder-mode",{id:p.id,key:f.key,mode:chosen});}catch(e){select.value=f.mode;throw e;}}));
        return el("div",{class:"project-folder-row"},el("div",{class:"project-folder-name"},el("strong",{},f.root||"Недоступная папка"),el("small",{},f.overlapping_parent?"Подпапка: "+f.overlapping_parent:f.main?"Основная папка":f.target||"Дополнительная папка")),f.overlapping_parent?inherited(f.overlapping_parent_mode):select,
          ...(f.overlapping_parent?[projectIcon("↳","Сделать основной папкой без отдельного маунта",()=>applyGroup("project-folder-as-working",{id:p.id,key:f.key},"Убрать отдельный маунт и использовать папку внутри родительского каталога как рабочую? Права будут наследоваться от родителя."),live||!f.available)]:[]),
          ...(!f.main&&!f.overlapping_parent?[projectIcon("↑","Сделать основной",()=>applyGroup("project-folder-main",{id:p.id,key:f.key},"Сделать эту папку основной?"),live||!f.available)]:[]),
          projectIcon("×","Убрать папку",()=>applyGroup("project-folder-remove",{id:p.id,key:f.key},"Убрать папку из проекта? Файлы останутся на компьютере."),live,"danger"));
      });
      return card(titleRow,renameBox,gitRow,alias,el("div",{class:"project-row project-subheading"},el("h4",{},"Папки"),el("span",{class:"project-spacer"}),projectIcon("+","Добавить папку в "+p.name,()=>{folderBox.hidden=!folderBox.hidden;},live)),folderBox,...rows,...(!rows.length&&!p.working_dir?[text("Добавьте основную папку, чтобы включить проект.")]:[]));
    });
    const requested=imported&&catalog.projects.find(p=>p.key===imported.context.project);
    return [commonCard,header,...cards,...(requested?[card(head("Запрос Host Shell"),commandPanel(requested,imported))]:[])];
  }
  function projectPage(imported=null){
    if(globalProjects())return groupProjectPage(imported);
    const path=input("/полный/путь/к/проекту");
    const rows=catalog.projects.map(p=>{
      const preview=el("div",{}), rows=Object.entries(p.sessions||{});
      return card(head(p.root),text(p.shared?"Разрешён выбор для VM":"Недоступен для подключения к VM"),
        ...rows.map(([name,m])=>text(name+" · "+m.mode+" · "+(m.mounted?"подключён":"в настройках"))),
        group(button(p.shared?"Отозвать общий доступ":"Разрешить для VM",()=>apply("share-project","",{project:p.key,shared:!p.shared})),
          button("Предпросмотр файлов",async()=>{const r=await api("preview-share","",{project:p.key,filters:filters()});
            preview.replaceChildren(head("Доступных файлов: "+r.count),el("pre",{},r.files.join("\n")));}),
          button("Убрать из пула",()=>apply("remove","",{project:p.key},"Убрать проект из пула? Исходные файлы останутся."))),preview,deferredBuildPanel(p),toolchainPanel(p),commandPanel(p,imported));
    });
    const buildStatus=card(head("Локальная сборка и тестирование"),
      text(catalog.qemu?.capabilities?.build_plan===true
        ?"Можно проверить версию Rust и типы явно выбранных модулей без сторонних зависимостей. Cargo, тесты и программа проекта не запускаются."
        :"Планирование отключено. Для включения: LYRA_RUST_BUILD_PLAN=1 при запуске Runtime. Запуск кода пока недоступен."));
    return [buildStatus,card(head("Добавить папку"),text("Папка появится в пуле. Доступ VM разрешается отдельно."),
      field("Каталог на компьютере",path),group(button("Выбрать каталог",async()=>{path.value=(await api("choose")).path;}),
      button("Добавить в пул",()=>apply("add","",{path:path.value}),false,true))),...rows];
  }
  function hostShellPage(imported=null){
    const choices=catalog.projects.filter(p=>p&&p.key&&p.root);if(imported)hostProject=imported.context.project;
    if(!choices.some(p=>p.key===hostProject))hostProject=choices[0]?.key||"";
    const chooser=options(choices.map(p=>[p.key,p.root]),hostProject);chooser.addEventListener("change",()=>act(()=>{requireNoHostPlan();hostProject=chooser.value;render();}));
    const selected=choices.find(p=>p.key===hostProject);
    return [card(head("Host Shell и Toolchain"),field("Рабочая папка",chooser)),...(selected?[card(head("Toolchain"),toolchainPanel(selected)),card(head("Host Shell"),commandPanel(selected,imported))]:[text("Сначала подключите папку проекта.")])];
  }
  function mounts(existing,onChange=()=>{}) {
    const candidates=catalog.projects.filter(p=>p.shared),read=[];
    const blocks=candidates.map(p=>{
      const saved=existing.find(m=>m.key===p.key);
      const mode=options([["","Не подключать"],["read-only","Чтение"],["read-write","Чтение и запись"]],saved?.mode||"");
      mode.addEventListener("change",onChange);
      const git=el("input",{type:"checkbox",checked:saved?.filters?.gitignore??true});
      const lyra=el("input",{type:"checkbox",checked:saved?.filters?.lyraignore??true});
      read.push(()=>mode.value?{key:p.key,mode:mode.value,filters:{private:true,gitignore:git.checked,lyraignore:lyra.checked}}:null);
      return el("div",{class:"project"},field(p.root,mode),group(el("label",{},git," .gitignore"),el("label",{},lyra," .lyraignore")));
    });
    return {get:()=>read.map(f=>f()).filter(Boolean),view:el("div",{class:"clean-stack"},...blocks,
      text(candidates.length?"Приватные файлы всегда скрыты.":"Сначала разрешите проект для VM в разделе «Проекты»."))};
  }
  function hw(vm={}){
    const cpu=number(1,8,vm.cpus??2),ram=options([1,2,4,8].map(n=>[n*1024,n+" ГиБ"]),vm.memory_mib??4096);
    return {view:group(field("Процессоры",cpu),field("Оперативная память",ram)),get:()=>({cpus:cpu.valueAsNumber,memory:Number(ram.value)})};
  }
  function setupPage(){
    if(catalog.qemu.capabilities?.onboarding!==true)return [card(head("Настройка relyra"),text("Пошаговая настройка недоступна для этой версии Runtime."),button("В проекты",()=>load("projects")))];
    if(!setup)return [card(head("Настройка relyra"),text("Не удалось подтвердить состояние подготовки."),group(button("Проверить ещё раз",()=>load("setup"),false,true),button("Настрою позже",()=>load("projects"))))];
    const u=setup;
    const deps=u.qemu&&u.image_tool, required=deps&&u.ubuntu==="ready";
    const label={ready:"Готово",missing:"Не подготовлено",invalid:"Требуется проверка",unsupported:"Недоступно"};
    const badge=(state)=>el("span",{class:"badge"+(state==="ready"?" running":"")},label[state]);
    const step=(n,title,state,...body)=>card(el("div",{class:"setup-heading"},el("span",{class:"setup-number"},String(n)),head(title),badge(state)),...body);
    const prep=(kind,state)=>{
      const ubuntu=kind==="ubuntu";
      const source=options([["official",ubuntu?"Оригинальный релиз Ubuntu":"Официальные пакеты Paseo (GHCR)"],["local",ubuntu?"Локальный официальный образ":"Локальная папка с архивами"]],"official");
      const path=input(ubuntu?"/абсолютный/путь/к/образу.img":"/абсолютный/путь/к/архивам");
      const pathField=field(ubuntu?"Файл в приватной папке":"Приватная папка с двумя архивами",path);pathField.hidden=true;
      source.addEventListener("change",()=>{pathField.hidden=source.value!=="local";});
      if(state==="ready")return [text(ubuntu?"Контрольная сумма образа подтверждена.":"Оба официальных архива проверены. Можно подготовить их в новой изолированной VM."),button("Проверить ещё раз",()=>load("setup"))];
      if(state==="unsupported")return [text("Этот пакет Paseo пока доступен только для ARM64. Шаг можно пропустить.")];
      if(state==="invalid")return [text("Существующий кеш не прошёл проверку. relyra не перезаписывает такие файлы. Проверьте кеш вручную перед повторной подготовкой."),button("Проверить ещё раз",()=>load("setup"))];
      return [field("Источник",source),pathField,button(ubuntu?"Подготовить образ Ubuntu":"Подготовить кеш Paseo",async()=>{
        const selected=source.value, localPath=path.value.trim();
        if(selected==="local"&&!localPath.startsWith("/"))throw Error("Укажите абсолютный путь.");
        if(selected==="official"&&!u.curl)throw Error("Системный curl не найден. Выберите локальный источник.");
        const message=ubuntu?"Скачать неизменённый образ Ubuntu из закреплённого релиза и проверить SHA-256?":"Скачать два официальных архива Paseo 0.22.4 и Node (около 96 МБ) из GHCR и проверить SHA-256?";
        if(selected==="official"&&!window.confirm(message))return;
        progress.textContent=ubuntu?"Подготовка и проверка образа Ubuntu…":"Подготовка и проверка официальных пакетов Paseo…";
        const ready=await api(ubuntu?"qemu-base-prepare":"paseo-cache-prepare","",selected==="local"?{source:selected,path:localPath}:{source:selected});
        if(ubuntu?ready.image_ready!==true||ready.verified!==true:ready.state!=="verified-cache"||ready.component!=="relyra-guest-paseo"||ready.version!=="0.22.4"||ready.arch!=="arm64"||ready.installed!==false)throw Error("Подготовка не подтверждена.");
        await load("setup");
      },false,true)];
    };
    return [card(el("h2",{},"Начнём с подготовки среды"),text("Три независимых шага. Ничего не скачивается без вашего действия; готовые проверенные файлы используются повторно.")),
      step(1,"Зависимости",deps?"ready":"missing",
        el("div",{class:"setup-dependencies"},...[["QEMU",u.qemu],["qemu-img",u.image_tool],["Локальный SSH (для Paseo)",u.ssh],["curl (для скачивания)",u.curl]].map(([name,ok])=>el("div",{class:"setup-dependency"},el("span",{},name),el("strong",{class:ok?"setup-ok":""},ok?"Найден":"Не найден")))),
        ...(!deps?[text("Если на macOS уже установлен Homebrew, выполните в терминале команду ниже. relyra ничего не устанавливает на хост без вашего участия."),el("code",{class:"path"},"brew install qemu")]:[]),
        button("Проверить зависимости",()=>load("setup"))),
      step(2,"Ubuntu Minimal 24.04 LTS",u.ubuntu,text("Проверенный оригинальный образ нужен для создания VM. Скачивается один раз на компьютер, а не внутрь гостевой системы."),...prep("ubuntu",u.ubuntu)),
      step(3,"Paseo 0.22.4 · необязательно",u.paseo,text("Подготавливает общий кеш Linux ARM64 (около 96 МБ). На медленном соединении загрузка может занять несколько минут. Ни демон, ни провайдеры не запускаются, аккаунты не настраиваются. Позже пакеты можно явно подготовить в VM."),...prep("paseo",u.paseo)),
      card(text(required?"Всё необходимое для создания VM готово.":"Для создания VM необходимы QEMU, qemu-img и проверенный образ Ubuntu."),
        group(button(u.paseo==="ready"?"Перейти к созданию VM":"Продолжить без Paseo",()=>load("vms"),!required,true),button("Настрою позже",()=>load("projects"))))];
  }
  function vmPage(){
    let updatePaseoOpt=()=>{};
    const suffix=input("demo"),size=number(3,1024,16),h=hw(),m=globalProjects()?null:mounts([],()=>updatePaseoOpt());
    const supported=catalog.qemu.capabilities?.local_ssh===true;
    const initialEnvironment=catalog.qemu.capabilities?.vm_environment===true?environmentFields({region:"utc",language:"utc",timezone:"utc"}):null;
    const management=el("input",{type:"checkbox",checked:!!initialEnvironment&&supported,disabled:!supported});
    const paseoFirstSupported=catalog.qemu.capabilities?.paseo_first_boot===true;
    const paseoFirst=el("input",{type:"checkbox",checked:false});
    const paseoFirstHint=text("");
    const selectedMounts=()=>m?m.get():globalMounts();
    const knownPaseoMissing=setup!==null&&setup.paseo!=="ready";
    const canPaseoFirst=()=>paseoFirstSupported&&supported&&management.checked&&selectedMounts().length===0&&!knownPaseoMissing;
    updatePaseoOpt=()=>{
      paseoFirst.disabled=!canPaseoFirst();
      if(paseoFirst.disabled)paseoFirst.checked=false;
      paseoFirstHint.textContent=knownPaseoMissing?"Сначала подготовьте и проверьте кеш Paseo в разделе «Настройка».":!supported||!management.checked?"Включите локальное SSH-управление.":selectedMounts().length?"На первый запуск не должны подключаться проекты и общие папки.":"Runtime дополнительно проверит отсутствие подключений Skills и других ресурсов.";
    };
    management.addEventListener("change",updatePaseoOpt);
    updatePaseoOpt();
    const needsBase=catalog.qemu.image_ready!==true;
    const baseSupported=catalog.qemu.capabilities?.image_prepare===true;
    const baseSource=options([["official","Скачать оригинальный образ Ubuntu"],["local","Локальный официальный образ"],["mirror","Скачать оригинальный образ с GitHub"]],"official");
    const basePath=input("/абсолютный/путь/к/официальному-образу.img");
    const basePathField=field("Файл в приватной папке на компьютере",basePath);basePathField.hidden=true;
    baseSource.addEventListener("change",()=>{basePathField.hidden=baseSource.value!=="local";});
    const create=disclosure("Создать VM",field("Название VM",suffix),h.view,field("Диск, ГиБ",size),
      ...(initialEnvironment?[head("Регион, язык и время"),initialEnvironment.view,text("Окружение будет применено автоматически при первом запуске. Для этого необходим локальный канал SSH.")]:[]),
      el("label",{class:"clean-actions"},management," Локальное SSH-управление"),
      text(supported?"Только при создании VM. Подключение с компьютера к Ubuntu через loopback; выход VM в интернет не включается.":"Локальное SSH-управление пока недоступно в Runtime."),
      ...(paseoFirstSupported?[el("label",{class:"clean-actions"},paseoFirst," Подготовить пакеты Paseo при первом запуске"),text(catalog.qemu.capabilities?.onboarding===true?"Проверенный кеш пакетов можно подготовить в разделе «Настройка». Runtime подготовит пакеты только в новой изолированной VM; демон не запустится, аккаунты и провайдеры не настраиваются.":"Проверенный локальный кэш пакетов должен быть предварительно импортирован офлайн-командой CLI. Runtime подготовит пакеты только в новой изолированной VM; демон не запустится, аккаунты и провайдеры не настраиваются."),...(catalog.qemu.capabilities?.onboarding===true?[button("Открыть настройку Paseo",()=>load("setup"))]:[]),paseoFirstHint]:[]),
      ...(m?[m.view]:[text("Папки подключаются по общим настройкам в разделе «Проекты».")]),...(needsBase&&baseSupported?[head("Базовый образ Ubuntu"),text("При первом создании Runtime подготовит закреплённый неизменённый образ Ubuntu. Загрузка выполняется на компьютере из закреплённого релиза Ubuntu. Если он недоступен, выберите тот же образ локально. GitHub-источник доступен только после публикации оригинальных образов."),field("Источник",baseSource),basePathField]:[text(needsBase?"Нужен проверенный базовый образ в локальном кеше Runtime.":"Базовый образ в кеше. Runtime проверит контрольную сумму при создании VM.")]),
      button("Создать",async()=>{
        const environment=initialEnvironment?.get();
        if(environment&&!management.checked&&Object.values(environment).some(v=>v!=="utc"))throw Error("Для применения выбранного окружения включите локальное SSH-управление.");
        const requestedPaseo=paseoFirst.checked;
        if(requestedPaseo&&!canPaseoFirst())throw Error("Подготовка Paseo при первом запуске требует локального SSH и отсутствия подключённых папок.");
        if(needsBase&&baseSupported){
          const source=baseSource.value,path=basePath.value.trim();
          if(source==="local"&&!path.startsWith("/"))throw Error("Укажите абсолютный путь к оригинальному образу Ubuntu.");
          progress.textContent="Подготовка и проверка образа Ubuntu…";
          const ready=await api("qemu-base-prepare","",source==="local"?{source,path}:{source});
          if(ready.verified!==true||ready.image_ready!==true)throw Error("Не удалось подтвердить подготовку образа.");
          progress.textContent="Создание VM…";
        }
        if(globalProjects()&&!catalog.project_groups_active){await api("project-groups-init");}
        const configured=!!environment&&management.checked;
        if(requestedPaseo&&(!paseoFirst.checked||!canPaseoFirst()))throw Error("Параметры подготовки Paseo изменились. Проверьте форму и повторите создание.");
        await apply(configured?"qemu-create-configured":"qemu-create","lyra-qemu-"+suffix.value,{...h.get(),disk_gib:size.valueAsNumber,network:"offline",...(supported?{ssh:management.checked}:{}),projects:selectedMounts(),...(configured?{environment}:{}),...(requestedPaseo?{paseo_first_boot:true}:{})});
      },catalog.qemu.available===false,true));
    return [card(head("Локальные VM"),text("Ubuntu · без прямого выхода в сеть · UTC"),...(catalog.qemu.available===false?[text("Не найдены зависимости для создания VM."),button("Открыть настройку",()=>load("setup"),false,true)]:[]),create),
      ...(catalog.qemu.errors||[]).map(e=>card(head(e.name),text(e.error))),
      ...catalog.qemu.vms.map(vmCard)];
  }
  function paseoFirstBootStatus(vm){
    const state=vm.preferences?.paseo_first_boot?.state;
    const labels={
      pending:"Paseo: ожидает подготовки при первом запуске. Runtime выполнит подготовку один раз.",
      staged:"Paseo: пакеты подготовлены. Демон не запущен, аккаунты и провайдеры не настроены.",
      failed:"Paseo: подготовка при первом запуске не выполнена. Автоматического повтора не будет.",
      ambiguous:"Paseo: результат подготовки не подтверждён. Автоматического повтора не будет; проверьте состояние вручную."
    };
    return typeof state==="string"&&Object.hasOwn(labels,state)?text(labels[state]):null;
  }
  function paseoStageCard(vm){
    const cap=catalog.qemu.capabilities;
    if(cap?.paseo_package_stage!==true)return null;
    const supported=cap.local_ssh===true;
    const running=vm.state==="Running"&&vm.console===true;
    const isolated=vm.network==="offline"&&!vm.approved_proxy&&Array.isArray(vm.mounts)&&vm.mounts.length===0;
    const eligible=supported&&running&&isolated&&vm.preferences?.paseo_first_boot?.state!=="pending";
    let sshReady=eligible&&vm.local_ssh?.state==="ready";
    const message=text(vm.preferences?.paseo_first_boot?.state==="pending"?"Подготовку первого запуска выполняет Runtime.":sshReady?"Локальное SSH готово.":"Для подготовки подтвердите готовность локального SSH.");
    let stage;
    const verify=button("Проверить SSH для Paseo",async()=>{
      sshReady=false;stage.disabled=true;
      const reply=await api("qemu-ssh-info",vm.name,{verify:true});
      sshReady=!!verifiedLocalSsh(reply,true,supported,vm.name);
      stage.disabled=!sshReady;
      message.textContent=sshReady?"Локальное SSH готово.":"Локальное SSH пока не подтверждено.";
    },!eligible||!vm.local_ssh||!["pending","ready"].includes(vm.local_ssh.state));
    stage=button("Подготовить пакеты Paseo",async()=>{
      if(!eligible||!sshReady)return;
      if(!window.confirm("Подготовить проверенные локальные пакеты Paseo в VM «"+vmTitle(vm.name)+"»? Демон и провайдеры не запускаются и не настраиваются. Интернет VM не включается."))return;
      stage.disabled=true;verify.disabled=true;sshReady=false;
      message.textContent="Подготовка пакетов…";
      try{
        const opened=await api("qemu-console-open",vm.name);
        if(typeof opened?.terminal!=="string"||!/^[a-f0-9]{32}$/.test(opened.terminal))throw Error("Не подтверждён текущий сеанс VM.");
        const result=await api("qemu-paseo-stage",vm.name,{terminal:opened.terminal});
        if(result?.state!=="staged"||result.version!=="0.22.4"||result.arch!=="arm64"||result.daemon_started!==false||result.provider_configured!==false)
          throw Error("Runtime не подтвердил безопасную подготовку пакетов Paseo.");
        message.textContent="Пакеты Paseo "+result.version+" подготовлены. Демон не запущен, провайдеры не настроены.";
      }catch(error){
        message.textContent="Подготовка не подтверждена. Обновите список VM перед повторным ручным запуском.";
        throw error;
      }
    },!eligible||!sshReady,true);
    return disclosure("Подготовка Paseo",text("Кэш пакетов сначала должен быть импортирован проверяемой офлайн-командой CLI. Подготовка только копирует и размещает закреплённые пакеты в запущенной изолированной VM; не запускает демон и не настраивает аккаунты или провайдеры."),
      text(isolated?"Требуется запущенная VM с доступной консолью и подтверждённым локальным SSH.":"Доступно только при отключённой сети VM и без подключённых папок."),
      group(verify,stage),message);
  }
  function managementCard(vm){
    const supported=catalog.qemu.capabilities?.local_ssh===true,x=vm.local_ssh;
    const details=el("div",{class:"clean-stack"}),running=vm.state==="Running";
    const configured=supported&&x!=null&&["stopped","pending"].includes(x.state);
    async function check(){
      const reply=await api("qemu-ssh-info",vm.name,{verify:true});
      const info=verifiedLocalSsh(reply,running,supported,vm.name);
      if(!info){details.replaceChildren(text("SSH пока не подтверждён для текущего запуска. Обновите список и повторите проверку позже."));return;}
      let active=true;
      let timer=setTimeout(()=>clearManagement(),60000);timer.unref?.();
      clearManagement=()=>{active=false;clearTimeout(timer);details.replaceChildren();clearManagement=()=>{};};
      const copied=text("");
      const copy=el("button",{type:"button",class:"button secondary",onclick:async()=>{
        if(!active)return;
        try{await navigator.clipboard.writeText(info.command);if(active)copied.textContent="Команда скопирована.";}
        catch{if(active)copied.textContent="Выделите команду и скопируйте вручную.";}
      }},"Скопировать команду SSH");
      details.replaceChildren(
        head("Проверено в текущем запуске"),
        text("Только локальный компьютер. Не адрес VM для телефона."),
        el("code",{},info.user+"@"+info.host+":"+info.port),
        el("code",{},info.fingerprint),
        text("Команда для ручного запуска на этом Mac с проверенной локальной конфигурацией:"),
        el("code",{},info.command),copy,copied,
        text("Конфигурация: "+info.configPath+" · SSH alias: "+info.alias),
        text("В Paseo подключение хоста выполняется вручную штатным пунктом Settings → Add host → Remote SSH. Подключение Paseo и запуск агента не проверены. Прямой выход в сеть отключён, панель не регистрирует хост автоматически."));
    }
    const change=vm.ssh_change;
    const toggle=vm.state==="Stopped"&&typeof change?.enabled==="boolean"&&/^[a-f0-9]{32}$/.test(change.ticket)&&
      ((change.enabled&&x?.state==="stopped")||(!change.enabled&&x===null&&supported));
    return disclosure("Локальное SSH-управление",
      text(!supported?"Недоступно в текущем Runtime.":configured?(running?"Запрошено для этой VM; готовность проверяется отдельно.":"Настроено для этой VM. Подключение только после запуска."):change?"Проброс отключён. Ключи сохранены.":"Не включено при создании VM."),
      text("Только входящее локальное управление с компьютера. SSH не даёт прямого выхода в интернет. Ключи создаются только при первоначальной настройке VM."),
      toggle?button(change.enabled?"Отключить локальный SSH":"Включить локальный SSH",()=>apply("qemu-local-ssh",vm.name,{enabled:!change.enabled,ticket:change.ticket},
        vm.name+" · "+(change.enabled?"Отключить проброс при следующих запусках? Ключи сохранятся.":"Разрешить при следующих запусках проброс с 127.0.0.1 на порт 22 этой VM?"))):null,
      button("Проверить локальное SSH",check,!configured||!running),
      details);
  }
  function proxyCard(vm){
    if(catalog.qemu.capabilities?.approved_proxy!==true)return null;
    const active=vm.approved_proxy;
    if(active){
      const labels={waiting:"Ожидаем гостевую службу",listening:"Служба слушает в VM",closed:"Канал закрыт"};
      return disclosure("Прокси · "+(labels[active.status]||"Статус неизвестен"),
        text("Адрес для приложений в VM · "+active.guest),
        text("Прокси · "+(active.route.proxy_host||"127.0.0.1")+":"+active.route.proxy_port+" → "+[active.route,...(active.route.additional||[])].map(d=>d.destination+":"+d.port).join(", ")),
        text("Туннелей открыто за запуск · "+active.connected+" · сейчас активно "+active.active+" · отказов по правилам "+active.denied+" · ошибок прокси "+active.failed),
        text("Счётчики относятся к этому запуску. Готовность службы не подтверждает доступность назначения. Перезапуск вернёт VM в автономный режим."),
        button("Обновить состояние",()=>load("vms")),
        button("Закрыть канал и отозвать доступ",()=>apply("qemu-proxy-revoke",vm.name,{generation:active.generation})));
    }
    if(vm.state!=="Stopped"||!vm.proxy_supported)return text(vm.state==="Stopped"?"Прокси недоступен для этой версии гостевой службы.":"Прокси отключён.");
    const protocol=options([["http","HTTP CONNECT"],["socks5","SOCKS5 с DNS на прокси"]],"http"),
      upstream=number(1,65535,3128),destination=input("service.example"),port=number(1,65535,443),review=el("div",{}),
      proxyHost=input("127.0.0.1"),extra=input("other.example:443, assets.example:443"),username=input(""),password=el("input",{type:"password",autocomplete:"off",value:""});
    const combinedChoices=catalog.qemu.capabilities?.proxy_vm_shell_proposals===true?vmProposalProjects(catalog,vm):[];
    const combinedProject=combinedChoices.length?options([['','Только прокси'],...combinedChoices.map(p=>[p.key,p.root+' · '+p.mode])],''):null;
    const cardRevision=renderRevision;
    const selected=()=>combinedProject?.value||'';
    let revision=0;
    const routeFromForm=()=>{
      const route={protocol:protocol.value,proxy_port:upstream.valueAsNumber,destination:destination.value.trim().toLowerCase(),port:port.valueAsNumber};
      const host=proxyHost.value.trim();if(host)route.proxy_host=host;
      if(extra.value.trim())route.additional=extra.value.split(",").map(item=>{
        const parts=item.trim().toLowerCase().split(":");
        if(parts.length!==2||!parts[0]||!/^\d+$/.test(parts[1]))throw Error("Укажите дополнительные назначения в формате домен:порт.");
        return {destination:parts[0],port:Number(parts[1])};
      });
      if(username.value||password.value)route.credentials={username:username.value,password:password.value};
      return route;
    };
    const publicRoute=({credentials,...route})=>credentials?{...route,authenticated:true}:route;
    const sameRoute=(a,b)=>a&&b&&Object.keys(a).length===Object.keys(b).length&&Object.entries(b).every(([k,v])=>JSON.stringify(a[k])===JSON.stringify(v));
    function invalidate(message=""){
      revision++;review.replaceChildren(...(message?[text(message)]:[]));
    }
    for(const control of [protocol,upstream,destination,port,proxyHost,extra,username,password,...(combinedProject?[combinedProject]:[])]){
      control.addEventListener("input",()=>invalidate("Параметры изменились. Проверьте их заново."));
      control.addEventListener("change",()=>invalidate("Параметры изменились. Проверьте их заново."));
    }
    return disclosure("Сеть · разрешить прокси на один запуск",
      text("По умолчанию сеть отключена. Прямого подключения нет. Все приложения VM смогут подключаться только к указанным назначениям через один доверенный прокси. SOCKS5 передаёт логин и пароль без встроенного шифрования; используйте доверенный защищённый канал. Пароль не передаётся VM и не сохраняется."),
      field("Протокол",protocol),field("IPv4 прокси (пусто – локальный)",proxyHost),field("Порт прокси",upstream),field("Разрешённое доменное имя",destination),field("Порт назначения",port),field("Дополнительные назначения через запятую",extra),field("Логин SOCKS5 (необязательно)",username),field("Пароль SOCKS5 (необязательно)",password),
      ...(combinedProject?[field("Канал запросов Host Shell, общий проект",combinedProject),text("Дополнительный канал передаёт только запросы от непроверенного процесса VM. Ни одна команда на Mac не запускается.")]:[]),
      button("Проверить параметры",async()=>{
        clearProxyReview();invalidate();
        const route=routeFromForm(),preparedRevision=revision,created=Date.now(),project=selected();
        const choice=project?combinedChoices.find(p=>p.key===project):null;
        if(project&&!choice)throw Error("Выберите уже подключённый общий проект.");
        const current=()=>cardRevision===renderRevision&&tab==="vms"&&preparedRevision===revision&&sameRoute(route,routeFromForm())&&selected()===project&&Date.now()-created<120000;
        const verify=async()=>{
          if(!current())return false;
          if(!choice)return true;
          const c=await api("catalog");
          const v=c?.qemu?.vms?.filter?.(x=>x?.name===vm.name);
          const p=v?.length===1?vmProposalProjects(c,v[0]).find(x=>x.key===project):null;
          return current()&&c?.qemu?.capabilities?.proxy_vm_shell_proposals===true&&v?.length===1&&v[0].state==="Stopped"&&v[0].proxy_supported===true&&v[0].shell_proposal===null&&JSON.stringify(p)===JSON.stringify(choice);
        };
        clearProxyReview=()=>invalidate("Предыдущая проверка больше не действует. Проверьте параметры заново.");
        if(!await verify()){invalidate("Проект или VM изменились. Обновите каталог.");return;}
        const {name,ticket,review:reply}=await api(choice?"qemu-proxy-shell-proposal-prepare":"qemu-proxy-prepare",vm.name,choice?{route,project}:{route});
        if(!await verify())return;
        const r=choice?reply?.proxy:reply;
        if(choice&&(!exact(reply,["proxy","proposal"])||!exact(reply.proposal,["project","target","source","execution_supported","single_boot"])||reply.proposal.project!==project||reply.proposal.target!==choice.target||reply.proposal.source!=="unverified-vm-workload"||reply.proposal.execution_supported!==false||reply.proposal.single_boot!==true)){
          invalidate();throw Error("Некорректная проверка канала запросов Runtime. Запуск не разрешён.");
        }
        const guest=route.protocol==="http"?"http://127.0.0.1:3128":"socks5h://127.0.0.1:1080";
        if(name!==vm.name||!/^[a-f0-9]{32}$/.test(ticket||"")||!r||!sameRoute(r.route,publicRoute(route))||
          r.upstream!==(route.proxy_host||"127.0.0.1")||r.guest!==guest||r.single_boot!==true){
          invalidate();throw Error("Некорректная проверка прокси Runtime. Запуск не разрешён.");
        }
        const details=vm.name+" · "+route.protocol+" · "+(route.proxy_host||"127.0.0.1")+":"+route.proxy_port+" → "+[route,...(route.additional||[])].map(d=>d.destination+":"+d.port).join(", ")+(route.credentials?" · с аутентификацией":"")+(choice?"\nЗапросы VM · "+choice.root+" · "+choice.key+" · "+choice.target+". Никакие команды не выполняются.":"");
        review.replaceChildren(head("Доступ на один запуск"),text(details),text("Прокси в приложении гостя · "+guest),
          text("Подтверждение действует не более двух минут. Изменение параметров отменяет проверку."),
          button("Подтвердить и запустить VM",async()=>{
            if(!await verify()){
              invalidate("Проверка устарела. Проверьте параметры заново.");return;
            }
            if(!window.confirm(details+"\nРазрешить доступ на этот запуск VM?")){
              invalidate("Запуск не разрешён. Для нового запроса проверьте параметры заново.");return;
            }
            // Confirmation may stay open past the ticket deadline.
            if(!await verify()){
              invalidate("Проверка устарела. Проверьте параметры заново.");return;
            }
            invalidate();
            username.value="";password.value="";
            await apply(choice?"qemu-proxy-shell-proposal-start":"qemu-proxy-start",vm.name,{ticket});
          }));
      }),review);
  }
  function approvalsPage(){
    const active=catalog.qemu.vms.filter(vm=>vmProposalContext(catalog,vm));
    return [card(head("Host Shell"),text("Запросы от текущих запусков VM. Эта локальная панель обновляется автоматически, пока открыта. Новые VM появятся после обновления списка."),
      button("Обновить список VM",()=>load("approvals"))),
      ...(active.length?active.map(vm=>vmProposalCard(vm,true)):[card(text("Нет VM с активным каналом Host Shell."))])];
  }
  function vmProposalCard(vm,inbox=false){
    if(catalog.qemu?.capabilities?.vm_shell_proposals!==true)return null;
    const context=vmProposalContext(catalog,vm),choices=vmProposalProjects(catalog,vm);
    const output=el("div",{class:"clean-stack"}),feedback=el("div",{});
    const panelRevision=renderRevision;
    const label=inbox?vm.name+" · Host Shell":"Host Shell · запросы от VM (эксперимент)";
    const introduction=text("VM может передать запрос Host Shell и один раз получить подтверждённый вами статус и, по вашему выбору, короткое сообщение. Вывод команды автоматически не добавляется. Источник – непроверенный процесс VM, без привязки к чату. Запуска и прав на Mac нет. Связка действует только в этом запуске.");
    const same=(a,b)=>a&&b&&JSON.stringify(a)===JSON.stringify(b);
    const ack=(r,status)=>exact(r,["status","execution_supported"])&&r.status===status&&r.execution_supported===false;
    async function fresh(){
      if(panelRevision!==renderRevision||tab!==(inbox?"approvals":"vms"))throw Error("Карточка VM устарела. Обновите список.");
      const c=await api("catalog");
      if(panelRevision!==renderRevision||tab!==(inbox?"approvals":"vms"))throw Error("Карточка VM устарела. Обновите список.");
      if(c?.qemu?.capabilities?.vm_shell_proposals!==true||!Array.isArray(c.qemu.vms))throw Error("Возможность VM-запросов больше не доступна. Обновите каталог.");
      const v=c.qemu.vms.filter(x=>x?.name===vm.name);
      if(v.length!==1)throw Error("VM больше не подтверждена. Обновите каталог.");
      return {c,v:v[0]};
    }
    if(vm.state==="Stopped"&&vm.shell_proposal===null){
      const choice=options([["","Выберите подключённый общий проект"],...choices.map(x=>[x.key,x.root])],"");
      const start=async()=>{
        const chosen=choices.find(x=>x.key===choice.value);
        if(!chosen)throw Error("Выберите уже подключённый общий проект.");
        const verify=async()=>{
          const {c,v}=await fresh();
          if(v.state!=="Stopped"||v.shell_proposal!==null||choice.value!==chosen.key||!same(vmProposalProjects(c,v).find(x=>x.key===chosen.key),chosen))throw Error("Состояние VM или подключение проекта изменилось. Обновите каталог.");
        };
        await verify();
        if(!window.confirm(vm.name+"\nПроект: "+chosen.root+" · "+chosen.key+"\n"+chosen.target+"\nЗапустить VM с каналом для запросов на один запуск? Никакие команды не выполняются."))return;
        await verify();
        await apply("qemu-shell-proposal-start",vm.name,{project:chosen.key});
      };
      return disclosure(label,introduction,field("Подключённый общий проект",choice),button("Запустить VM с каналом запросов",start,!choices.length,true));
    }
    if(!context)return disclosure(label,introduction,text("Нет подтверждённой связки для текущего запуска. Обычный запуск или перезапуск не включает канал запросов."));
    const {vm:name,generation:gen,project,target,root:path}=context;
    const expected={vm:name,generation:gen,project,target};
    const detail=name+" · поколение "+gen+"\nПроект: "+project+" · "+path+"\n"+target;
    async function verifyContext(){
      const {c,v}=await fresh();
      if(!same(vmProposalContext(c,v),context))throw Error("Связка изменилась или отозвана. Обновите каталог; старые запросы недоступны.");
      return c;
    }
    async function read(){
      await verifyContext();
      const view=vmShellProposalView(await api("qemu-shell-proposal-view",name,{generation:gen}),expected);
      if(!view)throw Error("Некорректный список VM-запросов. Запросы недоступны.");
      // Recheck the independent catalog after the response, not guest data.
      const current=await verifyContext();
      return {view,current};
    }
    async function verifyEntry(entry){
      const {view,current}=await read();
      const e=view.requests.find(r=>r.requestId===entry.requestId);
      if(!same(e,entry))throw Error("Запрос изменился или больше не доступен. Обновите список.");
      return {entry:e,current};
    }
    function reportControls(entry){
      const statuses=[["succeeded","Выполнено"],["failed","Ошибка"],["cancelled","Отменено"],["declined","Отклонено"]];
      const pick=el("select",{},el("option",{value:""},"Выберите статус"),...statuses.map(([value,label])=>el("option",{value},label)));
      const note=el("textarea",{value:"",autocomplete:"off",spellcheck:false,placeholder:"Напишите безопасный для VM текст"});
      async function send(withText){
        const selected=statuses.find(([value])=>value===pick.value);
        if(!selected)throw Error("Сначала выберите статус.");
        const [outcome,title]=selected;
        const owner_text=note.value;
        if(withText&&!validOwnerText(owner_text))
          throw Error("Введите сообщение до 4096 байт UTF-8. Допустимы русские буквы, печатные символы ASCII, переводы строк и табуляция.");
        await verifyEntry(entry);
        const summary=withText?"Сообщение целиком: "+JSON.stringify(owner_text):"Только статус, без сообщения.";
        if(!window.confirm("Передать ответ в VM? Чат не подтверждён.\n"+name+" · поколение "+gen+
          "\nПроект: "+project+"\nRequest ID: "+entry.requestId+"\nСтатус: "+title+" ("+outcome+")\n"+summary+
          "\nБез запуска команды и автоматической передачи stdout/stderr. Получить ответ можно один раз.\n"+path+"\n"+target))return;
        await verifyEntry(entry);
        if(withText&&note.value!==owner_text)throw Error("Текст изменился. Подтвердите заново.");
        const payload={generation:gen,project,request_id:entry.requestId,outcome};
        if(withText)Object.assign(payload,{owner_text,confirm_owner_text:owner_text});
        if(!ack(await api("qemu-shell-proposal-result",name,payload),"owner-result-ready"))
          throw Error("Ответ не подтверждён. Обновите список. Автоматического повтора не будет.");
        feedback.replaceChildren(text("Статус «"+title+"»"+(withText?" и ваше сообщение":"")+" доступны для однократного получения в VM. Получение не подтверждено."));
      }
      return group(field("Ваш ответ на запрос Host Shell",pick),button("Передать статус в VM",()=>send(false)),
        field("Сообщение владельца для VM",note),
        text("До 4096 байт UTF-8. Русские буквы, печатные символы ASCII, переводы строк и табуляция. Не указывайте секреты. Чат не подтверждён."),
        button("Передать статус и сообщение в VM",()=>send(true)));
    }
    const quickEnabled=catalog.qemu?.capabilities?.host_shell_vm_quick===true;
    const repeatRules=el("div",{class:"clean-stack"}),recent=el("div",{class:"clean-stack"});
    const command=(operation,data={})=>api("host-command-"+operation,"",{project,...data});
    let watcher=null,knownRules=[],lastView=null,accessChoice=null;
    const blockedAuto=new Set();
    const onPage=()=>panelRevision===renderRevision&&tab===(inbox?"approvals":"vms");
    const currentRules=()=>knownRules.filter(r=>r.vm===name&&r.generation===gen);
    function scheduleWatch(delay=1500){
      if(watcher!==null){clearTimeout(watcher);watcher=null;}
      if(!quickEnabled||!onPage()||(!inbox&&!currentRules().length))return;
      watcher=setTimeout(async()=>{
        watcher=null;
        if(!onPage())return;
        if(!busy&&!pendingHostPlan){await act(async()=>{try{await refresh(true,true);}catch(e){lastView=null;output.replaceChildren(text("Очередь недоступна. Обновите список VM."));throw e;}});}
        else scheduleWatch();
      },delay);
      watcher?.unref?.();
    }
    async function loadRules(){
      if(!quickEnabled)return;
      const r=await command("rules-list");
      if(!Array.isArray(r.rules)||r.rules.length>32||
        r.rules.some(x=>!exact(x,["id","vm","generation","spec","delivery"])||!lowerHex(x.id,32)||!vmName(x.vm)||!generation(x.generation)||!specView(x.spec,"a".repeat(32))||!["status","text"].includes(x.delivery)))
        throw Error("Список разрешений Host Shell не подтверждён.");
      const next=r.rules.map(x=>({...x,spec:specView(x.spec,"a".repeat(32))}));
      if(same(knownRules,next)&&repeatRules.children.length)return;
      knownRules=next;
      repeatRules.replaceChildren(...knownRules.map(r=>card(head("Разрешать всегда · "+r.vm+" · поколение "+r.generation),
        text(r.delivery==="text"?"Ограниченный вывод передаётся в VM":"Автоматически передаётся только статус"),
        el("pre",{},JSON.stringify(r.spec,null,2)),button("Отозвать разрешение Host Shell",async()=>{
          requireNoHostPlan();if(!window.confirm("Отозвать точное разрешение этой команды?"))return;
          const revoked=await command("rule-revoke",{id:r.id});if(revoked.status!=="revoked")throw Error("Отзыв не подтверждён.");
          await refresh();
        }))));
      if(!knownRules.length)repeatRules.replaceChildren(text("Постоянных разрешений команд нет."));
    }
    async function quickPrepare(entry,automatic=false){
      requireNoHostPlan();
      const verified=await verifyEntry(entry);
      if(verified.current.qemu?.capabilities?.host_shell_vm_quick!==true)throw Error("Быстрое подтверждение недоступно.");
      let r;
      const origin={vm:name,generation:gen,request_id:entry.requestId};
      try{r=await command("prepare-vm",origin);}
      catch(error){
        if(verified.current.qemu?.capabilities?.host_shell_vm_access!==true)throw error;
        if(automatic){blockedAuto.add(entry.requestId);await refresh(false);return;}
        const needed=await command("access-vm",origin);
        if(needed.status==="no_missing_toolchain")throw error;
        if(!exact(needed,["status","ticket","program","directory","rights","directory_tree","vm","generation","request_id"])||
          needed.status!=="access_needed"||!lowerHex(needed.ticket,32)||typeof needed.program!=="string"||
          typeof needed.directory!=="string"||!needed.directory.startsWith("/")||
          needed.program.slice(0,needed.program.lastIndexOf("/"))!==needed.directory||
          !exact(needed.rights,["read","write","execute"])||needed.rights.read!==true||needed.rights.write!==false||needed.rights.execute!==true||
          needed.directory_tree!==true||needed.vm!==name||needed.generation!==gen||needed.request_id!==entry.requestId)
          throw Error("Предложение доступа Toolchain не подтверждено.");
        const accessTicket=needed.ticket;
        accessChoice={ticket:accessTicket,entry};
        // Preserve the suggestion while the inbox watcher sees the same list.
        lastView=(await read()).view;
        const approve=async saved=>{
          if(accessChoice?.ticket!==accessTicket||!onPage())throw Error("Предложение доступа устарело.");
          await verifyEntry(entry);
          if(!window.confirm(detail+"\nRequest ID: "+entry.requestId+"\nПрограмма: "+needed.program+"\nКаталог: "+needed.directory+
            "\nЧтение и выполнение всего дерева, без записи и без доступа VM к каталогу. Проверьте содержимое."+
            (saved?"\nДобавить в Toolchain до отзыва для этого проекта?":"\nРазрешить только для этого запроса и одного запуска?")+
            "\nКоманда ещё не запускается."))return;
          await verifyEntry(entry);
          if(accessChoice?.ticket!==accessTicket)throw Error("Предложение доступа устарело.");
          accessChoice=null;lastView=null;
          const grant=await command("grant-vm",{ticket:accessTicket,saved});
          if(!exact(grant,["status","saved","directory","grant"])||grant.status!=="access_granted"||grant.saved!==saved||grant.directory!==needed.directory||!lowerHex(grant.grant,32))
            throw Error("Доступ не подтверждён. Проверьте Toolchain; автоматического повтора нет.");
          feedback.replaceChildren(text(saved?"Каталог добавлен в Toolchain.":"Каталог разрешён только для исходного запроса."));
          await quickPrepare(entry);
        };
        output.replaceChildren(card(head("Требуется доступ Toolchain"),text(detail),text("Request ID: "+entry.requestId),
          text("Программа: "+needed.program),text("Каталог: "+needed.directory),
          text("Чтение и выполнение содержимого каталога и подкаталогов. Без записи, без монтирования в VM. Это не разрешение на запуск."),
          group(button("Разрешить доступ один раз",()=>approve(false),false,true),button("Разрешать всегда · добавить в Toolchain",()=>approve(true)),
            button("Отменить запрос доступа",async()=>{accessChoice=null;lastView=null;await refresh(false);}))));
        scheduleWatch();
        return;
      }
      accessChoice=null;
      if(!r||r.status!=="awaiting_owner"||!lowerHex(r.ticket,32)||!r.review||typeof r.rememberable!=="boolean"||
        !(r.rule===null||exact(r.rule,["id","delivery"])&&lowerHex(r.rule.id,32)&&["status","text"].includes(r.rule.delivery)))
        throw Error("План VM не подтверждён.");
      const ticket=r.ticket,review=JSON.stringify(r.review,null,2);
      pendingHostPlan={project,ticket};lastView=null;
      const shareText=el("input",{type:"checkbox",checked:false});
      const check=()=>pendingHostPlan?.ticket===ticket&&pendingHostPlan.project===project&&onPage();
      async function run(approval,delivery){
        if(!check())throw Error("План устарел.");
        if(approval!=="reuse"&&!window.confirm((approval==="always"?"Разрешать всегда эту точную команду до отзыва или нового запуска VM?":"Разрешить один запуск?")+
          "\n"+detail+"\nRequest ID: "+entry.requestId+"\n"+review+"\n"+
          (delivery==="text"?"В VM будет автоматически передан ограниченный вывод. Он может содержать личные данные.":"В VM автоматически передаётся только статус.")))return;
        blockedAuto.add(entry.requestId);
        pendingHostPlan=null;
        const running=text("Выполняется Host Shell…");
        const stop=el("button",{type:"button",class:"button secondary",onclick:async()=>{
          stop.disabled=true;
          try{const x=await command("stop",{ticket});if(x.status!=="cancelled")throw Error();running.textContent="Команда остановлена.";}
          catch{running.textContent="Остановка не подтверждена.";stop.disabled=false;}
        }},"Остановить Host Shell");
        output.replaceChildren(running,stop);
        let x;
        try{x=await command("run-vm",{ticket,approval,delivery});}
        catch(e){output.replaceChildren(text("Выполнение не подтверждено. Автоматического повтора не будет."));throw e;}
        recent.replaceChildren(head("Последний ответ Host Shell"),text("Статус: "+x.status+" · "+(x.vm_delivery==="ready"?"Ответ доступен в VM":"Доставка не подтверждена")),
          text("stdout (владелец)"),el("pre",{},x.stdout||""),text("stderr (владелец)"),el("pre",{},x.stderr||""));
        await refresh(false);
      }
      if(automatic&&r.rule && currentRules().some(x=>x.id===r.rule.id&&x.delivery===r.rule.delivery&&JSON.stringify(x.spec)===JSON.stringify(entry.spec))){
        await run("reuse",r.rule.delivery);return;
      }
      if(automatic)blockedAuto.add(entry.requestId);
      output.replaceChildren(card(head("Команда на Mac"),text(detail),text("Request ID: "+entry.requestId),el("pre",{},review),
        field("Автоматически передавать ограниченный текст вывода в VM",shareText),
        text("Если флажок снят, VM получит только статус. Текст может содержать чувствительные данные. Чат не подтверждён."),
        ...(r.rule?[button("Использовать ранее выданное разрешение",()=>run("reuse",r.rule.delivery))]:[]),
        group(button("Разрешить один раз",()=>run("once",shareText.checked?"text":"status"),false,true),
          ...(r.rememberable?[button("Разрешать всегда (этот запуск VM)",()=>run("always",shareText.checked?"text":"status"))]:[]),
          button("Отменить проверку",async()=>{if(!check())return;const x=await command("cancel",{ticket});if(x.status!=="cancelled")throw Error("Отмена не подтверждена.");pendingHostPlan=null;await refresh(false);}))));
    }
    async function refresh(allowAuto=true,background=false){
      const {view}=await read();
      if(!background)feedback.replaceChildren();
      await loadRules();
      if(quickEnabled&&allowAuto&&!pendingHostPlan&&!accessChoice){
        const matched=view.requests.find(e=>!blockedAuto.has(e.requestId)&&currentRules().some(r=>JSON.stringify(r.spec)===JSON.stringify(e.spec)));
        if(matched){
          try{await quickPrepare(matched,true);}
          catch(e){knownRules=[];throw e;}
          if(!pendingHostPlan)scheduleWatch();
          return;
        }
      }
      if(background&&(same(lastView,view)||accessChoice&&view.requests.some(e=>same(e,accessChoice.entry)))){scheduleWatch();return;}
      lastView=view;accessChoice=null;
      output.replaceChildren(text("Ожидают: "+view.requests.length+"/4 · оставшиеся уникальные запросы: "+view.remaining),
        ...view.requests.map(entry=>card(head(entry.statusLabel),text("Request ID: "+entry.requestId),el("pre",{},JSON.stringify(entry.spec,null,2)),inbox?disclosure("Ручной ответ",reportControls(entry)):reportControls(entry),group(
          ...(quickEnabled?[button("Проверить и разрешить команду",()=>quickPrepare(entry),false,true)]:[]),
          ...(inbox?[button("Отклонить",async()=>{
            requireNoHostPlan();await verifyEntry(entry);
            if(!window.confirm(detail+"\nRequest ID: "+entry.requestId+"\nОтклонить этот запрос и передать статус в VM?"))return;
            await verifyEntry(entry);
            if(!ack(await api("qemu-shell-proposal-result",name,{generation:gen,project,request_id:entry.requestId,outcome:"declined"}),"owner-result-ready"))throw Error("Отказ не подтверждён.");
            await refresh(false);feedback.replaceChildren(text("Запрос отклонён. VM может получить статус."));
          })]:[]),
          button("Загрузить в Host Shell выбранного проекта",async()=>{
            requireNoHostPlan();
            await verifyEntry(entry);
            if(!window.confirm(detail+"\nRequest ID: "+entry.requestId+"\n"+JSON.stringify(entry.spec,null,2)+
              "\nЗагрузить только поля в Host Shell этого проекта? Запуска и выдачи прав не будет."))return;
            const verified=await verifyEntry(entry);
            requireNoHostPlan();
            if(verified.current.qemu?.capabilities?.host_command!==true)throw Error("Host Shell недоступен. Поля не загружены.");
            // The import is consumed by this exact render only, never persisted.
            catalog=verified.current;hostProject=context.project;tab=globalProjects()?"host":"projects";render({context,entry:verified.entry});
            notice("Запрос загружен в Host Shell выбранного проекта. Подготовка и подтверждение выполняются отдельно.");
          }),
          button("Убрать запрос VM",async()=>{
            await verifyEntry(entry);
            if(!window.confirm(detail+"\nRequest ID: "+entry.requestId+"\nУбрать именно этот запрос? Это не отменяет отдельный Host Shell план."))return;
            await verifyEntry(entry);
            if(!ack(await api("qemu-shell-proposal-dismiss",name,{generation:gen,request_id:entry.requestId}),"dismissed-not-executed"))throw Error("Удаление не подтверждено. Обновите список, без автоматического повтора.");
            await refresh();feedback.replaceChildren(text("Запрос убран из очереди. Это не отменяет отдельный Host Shell план и не сообщает о результате команды."));
          })))),...(!view.requests.length?[text("Запросов пока нет.")]:[]));
      scheduleWatch();
    }
    const pairBox=el("div",{class:"clean-stack"}),pairInfo=el("div",{});
    if(catalog.qemu?.capabilities?.paseo_vm_approval===true)pairBox.append(head("Подтверждения в Paseo"),text("Подключается локальный daemon на Mac, только к этой VM и проекту. Код не отправляйте агенту или гостевой VM."),
      group(button("Подключить Paseo",async()=>{
        requireNoHostPlan();await verifyContext();
        if(!window.confirm(detail+"\nРазрешить доверенному локальному Paseo подтверждать запросы этой VM в течение 30 минут? Новый код отзывает предыдущую связку."))return;
        await verifyContext();
        const r=await api("paseo-approval-issue","",{vm:name,generation:gen,project});
        if(!exact(r,["status","code","seconds"])||r.status!=="pairing_code"||!lowerHex(r.code,32)||r.seconds!==120)throw Error("Код не подтверждён.");
        pairInfo.replaceChildren(text("Код действует 2 минуты, один раз. Введи только в Host Shell локального Paseo на Mac."),el("input",{readOnly:true,value:r.code}));
      }),button("Отозвать сопряжение Paseo",async()=>{
        if(!window.confirm("Отозвать подтверждения Paseo для "+name+"?"))return;
        const r=await api("paseo-approval-revoke","",{vm:name,generation:gen,project});
        if(r.status!=="revoked")throw Error("Отзыв не подтверждён.");
        pairInfo.replaceChildren(text("Связка отозвана."));
      })),pairInfo);
    const contents=[introduction,text(detail),...(catalog.qemu?.capabilities?.paseo_vm_approval===true?[pairBox]:[]),text("Связка не означает, что общий проект уже подключён внутри гостя. Если просмотр недоступен, проверьте готовность VM и повторите обновление вручную."),
      group(button("Обновить запросы VM",refresh),button("Отозвать канал запросов VM",async()=>{
        output.replaceChildren();feedback.replaceChildren();await verifyContext();
        if(!window.confirm(detail+"\nОтозвать канал и удалить запросы этого запуска? Это не останавливает VM или самостоятельную команду."))return;
        await verifyContext();
        if(!ack(await api("qemu-shell-proposal-revoke",name,{generation:gen}),"revoked"))throw Error("Отзыв не подтверждён. Обновите каталог, без автоматического повтора.");
        await load(inbox?"approvals":"vms");notice("Канал запросов отозван.");
      })),feedback,...(quickEnabled?[repeatRules,recent]:[]),output];
    if(inbox){scheduleWatch(0);return card(head(label),...contents);}
    return disclosure(label,...contents);
  }
  const vmTitle=name=>name.replace(/^lyra-qemu-/,"");
  function resourceSlider(label,min,max,value,formatter,step=1){
    const range=el("input",{type:"range",min,max,step,value:String(value)});
    const readout=el("output",{class:"vm-resource-value"},formatter(Number(value)));
    const sync=()=>readout.replaceChildren(formatter(Number(range.value)));
    range.addEventListener("input",sync);range.addEventListener("change",sync);
    return {range,readout,view:el("label",{class:"vm-resource-slider"},
      el("span",{class:"vm-resource-label"},label,readout),range,
      el("span",{class:"vm-range-labels"},formatter(min),el("span",{class:"project-spacer"}),formatter(max)))};
  }
  function resourceSettings(vm){
    const pending=vm.preferences?.resources,desired=pending||{cpus:vm.cpus,memory:vm.memory_mib,disk_gib:vm.disk_gib};
    const sizes=[1024,2048,4096,8192],ramIndex=Math.max(0,sizes.indexOf(desired.memory));
    const cpu=resourceSlider("Процессоры",1,8,desired.cpus??2,n=>n+" CPU"),
      ram=resourceSlider("Оперативная память",0,3,ramIndex,n=>(sizes[n]/1024)+" ГиБ"),
      disk=resourceSlider("Виртуальный диск",vm.disk_gib??3,1024,desired.disk_gib??vm.disk_gib??16,n=>n+" ГиБ");
    const exactDisk=number(vm.disk_gib??3,1024,desired.disk_gib??vm.disk_gib??16);
    exactDisk.addEventListener("input",()=>{const v=exactDisk.valueAsNumber;if(Number.isInteger(v)&&v>=(vm.disk_gib??3)&&v<=1024){disk.range.value=String(v);disk.readout.replaceChildren(v+" ГиБ");}});
    disk.range.addEventListener("input",()=>{exactDisk.value=disk.range.value;});
    disk.range.addEventListener("change",()=>{exactDisk.value=disk.range.value;});
    const canEdit=vm.state==="Stopped"||vm.state==="Running";
    const applyResources=button("Применить",async()=>{
      const disk_gib=exactDisk.valueAsNumber;
      if(!Number.isInteger(disk_gib)||disk_gib<(vm.disk_gib??3)||disk_gib>1024)throw Error("Размер диска должен быть не меньше текущего.");
      if(disk_gib>(vm.disk_gib??3)&&!window.confirm("Увеличить виртуальный диск до "+disk_gib+" ГиБ? Уменьшение не поддерживается."))return;
      await apply("qemu-resource-save",vm.name,{cpus:Number(cpu.range.value),memory:sizes[Number(ram.range.value)],disk_gib});
      notice(vm.state==="Running"?"Настройки сохранены. Применятся после перезапуска VM.":"Настройки сохранены. Применятся при следующем запуске VM.");
    },!canEdit||!vm.disk_gib,true);
    return disclosure("Настройки ресурсов",el("div",{class:"vm-resource-grid"},cpu.view,ram.view,el("div",{class:"vm-disk-control"},disk.view,field("Точный размер, ГиБ",exactDisk))),
      ...(pending?[text("Сохранены новые ресурсы · вступят в силу после перезапуска. Действующие: "+vm.cpus+" CPU · "+(vm.memory_mib/1024)+" ГиБ RAM · "+vm.disk_gib+" ГиБ диск.")]:[]),
      text("Диск можно только увеличить."),applyResources);
  }
  function environmentFields(desired){
    const entries=Object.entries(catalog.qemu.regions||{});
    if(!entries.length)return null;
    const unique=(property,label)=>{const seen=new Set();return entries.filter(([,x])=>{if(seen.has(x[property]))return false;seen.add(x[property]);return true;}).map(([id,x])=>[id,label(x)]);};
    const selectPreset=(property,label,key)=>{const selected=entries.find(([id])=>id===key)?.[1]?.[property];const opts=unique(property,label);const id=opts.find(([id])=>entries.find(([k])=>k===id)?.[1]?.[property]===selected)?.[0]||"utc";return options(opts,id);};
    const region=selectPreset("locale",r=>r.locale==="C"?"Стандартный (C.UTF-8)":r.country+" · "+r.locale,desired.region);
    const language=selectPreset("locale",r=>r.locale==="C"?"Английский (C.UTF-8)":r.country+" · "+r.locale,desired.language);
    const timezone=selectPreset("zone",r=>r.zone+" · "+r.city,desired.timezone);
    return {view:el("div",{class:"vm-network-grid"},field("Региональные форматы",region),field("Язык системы",language),field("Часовой пояс",timezone)),
      get:()=>({region:region.value,language:language.value,timezone:timezone.value})};
  }
  function environmentSettings(vm){
    if(catalog.qemu.capabilities?.vm_environment!==true)return null;
    const pref=vm.preferences||{},desired=pref.environment_pending||pref.environment||{region:"utc",language:"utc",timezone:"utc"};
    const fields=environmentFields(desired);
    if(!fields)return el("div",{class:"vm-isolation-section"},head("Регион, язык и время"),text("Список локалей недоступен."));
    const editable=vm.state==="Stopped"||vm.state==="Running";
    return el("div",{class:"vm-isolation-section"},head("Регион, язык и время"),fields.view,
      ...(pref.environment_pending?[text(pref.environment_error?"Не применено: "+pref.environment_error:pref.environment_armed?"Настраивается Ubuntu. Дождитесь готовности локального SSH и установки пакетов.":"Настройки сохранены. Применятся после следующего запуска или перезапуска VM.")]:pref.environment?[text("Настройки подтверждены внутри Ubuntu.")]:[text("Фактические настройки Ubuntu ещё не менялись через эту панель.")]),
      text("Часовой пояс меняется без изменения системного времени. Недостающие языковые пакеты Runtime загружает на Mac и передаёт в VM по локальному SSH."),
      button("Сохранить окружение",()=>apply("qemu-environment-save",vm.name,{environment:fields.get()},"Сохранить настройки локали и часового пояса для следующего запуска этой VM?"),!editable,true));
  }
  function lyraFilterSettings(vm){
    if(catalog.qemu.capabilities?.lyra_filter!==true)return null;
    const isNew=vm.preferences?.filter_configured===false||!vm.preferences?.filter;
    const saved=isNew?{mode:"synthetic",scope:"listed",ip:true,mac:true,host:true,paths:true,literals:[],rules:[],templates:{}}:vm.preferences.filter;
    const mode=options([["hide","Скрывать"],["aliases","Заменять метками"],["synthetic","Заменять тестовыми данными"]],saved.mode);
    const scope=options([["all","Все данные выбранных категорий"],["listed","Только следующие значения"]],saved.scope||"all");
    const checks=[
      {key:"ip",label:"IP-адреса",types:[["IP","IP"]]},
      {key:"mac",label:"MAC-адреса",types:[["MAC","MAC"]]},
      {key:"host",label:"Имя пользователя и компьютера",types:[["USER","Имя пользователя"],["HOST","Имя компьютера"]]},
      {key:"paths",label:"Домашний каталог",types:[["PATH","Путь"]]}
    ].map(({key,label,types})=>({key,label,control:el("input",{type:"checkbox",checked:saved[key]===true}),labels:types.map(([kind,title])=>{const control=input(kind,saved.templates?.[kind]||"");return {kind,title,control,field:field(title+" · ваша метка",control)};})}));
    const table=el("div",{class:"vm-filter-rules"});
    const rows=[],detectedSources=new Set();
    function fillTestExamples(){
      if(mode.value!=="synthetic")return 0;
      const home=[...detectedSources].find(x=>x.startsWith("/"));
      const username=home?.split("/").filter(Boolean).at(-1);
      const oldGeneratedName=/^example-value-\d+$/;
      const oldGeneratedPath=/^\/example\/home\/user-\d+$/;
      const candidates=rows.filter(r=>{
        const source=r.source.value.trim(),target=r.synthetic.value.trim();
        return detectedSources.has(source)&&(!target||
          (source.startsWith("/")&&oldGeneratedPath.test(target))||
          (!source.startsWith("/")&&oldGeneratedName.test(target)));
      });
      const used=new Set(rows.filter(r=>!candidates.includes(r)).map(r=>r.synthetic.value.trim()).filter(Boolean));
      let filled=0;
      const counters={mac:0,ip4:0,ip6:0,host:0,other:0};
      for(const row of candidates){
        const source=row.source.value.trim();
        let example,kind;
        if(source===home)example="/example/home/example-user";
        else if(source===username)example="example-user";
        else if(/^(?:[0-9a-f]{2}:){5}[0-9a-f]{2}$/i.test(source)||/^(?:[0-9a-f]{2}-){5}[0-9a-f]{2}$/i.test(source))kind="mac";
        else if(/^\d{1,3}(?:\.\d{1,3}){3}$/.test(source)&&source.split(".").every(x=>Number(x)<=255))kind="ip4";
        else if(source.includes(":")&&/^[0-9a-f:.]+(?:%[0-9a-z_.-]+)?$/i.test(source))kind="ip6";
        else if(!source.startsWith("/")&&!source.includes(":"))kind="host";
        else kind="other";
        if(kind){
          do{
            const n=++counters[kind];
            if(kind==="mac")example="02:00:00:00:00:"+n.toString(16).padStart(2,"0");
            else if(kind==="ip4")example="192.0.2."+n;
            else if(kind==="ip6")example="2001:db8::"+n.toString(16);
            else if(kind==="host")example="example-host"+(n===1?"":"-"+n)+".invalid";
            else example="example-value-"+n;
          }while(used.has(example));
        }
        if(row.synthetic.value!==example){row.synthetic.value=example;filled++;}
        used.add(example);
      }
      return filled;
    }
    const previewInput=el("textarea",{placeholder:"Оставьте пустым для примера с вашими настройками",value:"",maxLength:4096});
    const before=el("pre",{class:"vm-filter-preview-text"},""),after=el("pre",{class:"vm-filter-preview-text"},"");
    const previewStatus=text("Нажмите «Предпросмотр», чтобы увидеть результат.");
    const modeHint=text(""),scopeHint=text("");
    const discoverStatus=text("");
    let discovering=false;
    const discoverButton=button("Обнаружить мои данные",async()=>{
      if(discovering)return;
      discovering=true;discoverButton.disabled=true;
      discoverStatus.replaceChildren("Собираю локальные значения…");
      try{
        const result=await api("qemu-filter-discover",vm.name);
        if(revision!==renderRevision)return;
        if(!Array.isArray(result.values)||result.values.length>32||
          result.values.some(v=>typeof v!=="string"||v.length<3||v.length>256||v.trim()!==v||/[\u0000-\u001f\u007f]/.test(v)))throw Error("Некорректный ответ.");
        let added=0,skipped=0;
        for(const value of new Set(result.values)){
          detectedSources.add(value);
          if(rows.some(r=>r.source.value.trim()===value))continue;
          const empty=rows.find(r=>!r.source.value.trim()&&!r.alias.value.trim()&&!r.synthetic.value.trim());
          if(empty){empty.source.value=value;added++;continue;}
          if(rows.length>=32){skipped++;continue;}
          addRow(value);added++;
        }
        const examples=fillTestExamples();
        renderRows();changed();
        discoverStatus.replaceChildren("Добавлено: "+added+(examples?". Тестовых замен: "+examples:"")+(skipped?". Не поместилось: "+skipped:"")+". Проверьте список и сохраните фильтр.");
      }catch(e){if(revision===renderRevision)discoverStatus.replaceChildren(e.message);}
      finally{discovering=false;discoverButton.disabled=false;}
    });
    const discovery=el("div",{class:"vm-filter-discovery"},discoverButton,
      text("Только локальные данные Mac: адреса активных интерфейсов, имя пользователя и компьютера, домашний каталог. Внешние сервисы не вызываются."),discoverStatus);

    let previewActive=false,previewSeq=0,timer=0;
    const revision=renderRevision;
    const config=()=>({mode:mode.value,scope:scope.value,...Object.fromEntries(checks.map(({key,control})=>[key,control.checked])),literals:[],
      templates:Object.fromEntries(checks.flatMap(c=>c.labels).filter(x=>x.control.value.trim()).map(x=>[x.kind,x.control.value.trim()])),
      rules:rows.filter(r=>r.source.value.trim()).map(r=>({source:r.source.value.trim(),alias:r.alias.value.trim(),synthetic:r.synthetic.value.trim()}))});
    async function preview(){
      previewActive=true;clearTimeout(timer);
      const seq=++previewSeq;
      previewStatus.replaceChildren("Обрабатываю…");
      try{
        const r=await api("qemu-filter-preview",vm.name,{filter:config(),text:previewInput.value});
        if(seq!==previewSeq||revision!==renderRevision)return;
        if(typeof r.before!=="string"||typeof r.after!=="string")throw Error("Некорректный ответ фильтра.");
        before.replaceChildren(r.before);after.replaceChildren(r.after);previewStatus.replaceChildren("Такой текст будет доступен агенту.");
      }catch(e){if(seq===previewSeq&&revision===renderRevision){before.replaceChildren();after.replaceChildren();previewStatus.replaceChildren(e.message);}}
    }
    function changed(){
      if(previewActive){previewSeq++;clearTimeout(timer);timer=setTimeout(preview,220);}
    }
    const renderRows=()=>{
      if(!rows.length){table.replaceChildren(el("p",{class:"vm-filter-empty"},"Правил пока нет."));return;}
      const targetTitle=mode.value==="aliases"?"Метка":mode.value==="synthetic"?"Тестовое значение":null;
      const header=el("thead",{},el("tr",{},el("th",{scope:"col"},"Исходное значение"),
        ...(targetTitle?[el("th",{scope:"col"},targetTitle)]:[]),el("th",{scope:"col",class:"vm-filter-delete-col"},"")));
      const body=el("tbody",{},...rows.map((r,i)=>{
        const target=mode.value==="aliases"?r.alias:mode.value==="synthetic"?r.synthetic:null;
        return el("tr",{},el("td",{},r.source),...(target?[el("td",{},target)]:[]),
          el("td",{class:"vm-filter-delete-col"},projectIcon("×","Удалить правило "+(i+1),()=>{rows.splice(i,1);renderRows();changed();},false,"danger")));
      }));
      table.replaceChildren(el("table",{class:"vm-filter-table"},header,body));
    };
    const categories=el("div",{class:"vm-filter-grid"},...checks.map(({label,control,labels})=>el("div",{class:"vm-filter-category"},
      el("label",{class:"vm-filter-option"},control,label),...labels.map(x=>x.field))));
    function syncMode(){
      const labels=mode.value==="aliases"&&scope.value==="all";
      categories.hidden=scope.value==="listed";
      discovery.hidden=scope.value!=="listed";
      for(const row of checks){for(const x of row.labels){x.field.hidden=!labels;x.control.disabled=!labels||!row.control.checked;}}
      modeHint.replaceChildren(mode.value==="synthetic"?"Используются тестовые данные: IP из документационных диапазонов, примерные имена и пути. Можно задать конкретное тестовое значение для отдельного правила.":mode.value==="aliases"?"Метки в квадратных скобках. Для одинакового значения используется одинаковая метка в пределах ответа.":"Выбранные данные заменяются на ***.");
      scopeHint.replaceChildren(scope.value==="listed"?"Меняются только точные перечисленные ниже значения. Остальные IP, MAC, имена и пути остаются как есть.":"Включённые категории определяются автоматически. Отдельные правила можно добавить ниже.");
      fillTestExamples();renderRows();changed();
    }
    function addRow(source="",alias="",synthetic=""){
      if(rows.length>=32)return;
      const r={source:input("Исходное значение",source),alias:input("Метка",alias),synthetic:input("Тестовое значение (или автоматически)",synthetic)};
      r.source.setAttribute("aria-label","Исходное значение");r.alias.setAttribute("aria-label","Метка замены");r.synthetic.setAttribute("aria-label","Тестовое значение");
      for(const node of Object.values(r))node.addEventListener("input",changed);
      rows.push(r);renderRows();changed();
    }
    for(const r of saved.rules||[])addRow(r.source,r.alias,r.synthetic||"");
    for(const source of saved.literals||[])if(!rows.some(r=>r.source.value===source))addRow(source,"","");
    mode.addEventListener("change",syncMode);scope.addEventListener("change",syncMode);
    for(const row of checks){
      row.control.addEventListener("change",syncMode);
      for(const x of row.labels)x.control.addEventListener("input",changed);
    }
    previewInput.addEventListener("input",changed);
    const examples=el("div",{class:"vm-filter-preview"},el("div",{},el("small",{},"До фильтра"),before),el("div",{},el("small",{},"После фильтра"),after));
    syncMode();
    return el("div",{class:"vm-isolation-section"},head("relyra Filter"),field("Обработка данных",mode),field("Что обрабатывать",scope),modeHint,scopeHint,
      ...(isNew?[text("Начальные настройки. До сохранения действует стандартное скрытие приватных данных.")]:[]),
      categories,
      el("div",{class:"project-row"},head("Свои правила"),el("span",{class:"project-spacer"}),projectIcon("+","Добавить правило",()=>addRow())),
      discovery,table,
      field("Текст для проверки (необязательно)",previewInput),button("Предпросмотр",preview),previewStatus,examples,
      text("Работает на тексте результатов Host Shell. Пути подтверждённых маунтов отображаются в гостевом представлении; явные правила скрытия имеют приоритет. Предпросмотр остановленной VM использует сохранённый план. Права файлов, системные имена и адреса не меняются."),
      button("Сохранить фильтр",()=>apply("qemu-filter-save",vm.name,{filter:config()}),false,true));
  }
  function networkCheck(vm){
    if(vm.state!=="Running"||catalog.qemu.capabilities?.vm_network_check!==true)return null;
    const result=el("span",{class:"vm-network-result"});
    return el("div",{class:"vm-network-check"},button("Проверить сеть",async()=>{
      result.replaceChildren("Проверяю из VM…");
      try {
        const r=await api("qemu-network-check",vm.name);
        if(r.status==="online"&&typeof r.ip==="string"&&/^[0-9a-f:.]+$/i.test(r.ip)&&r.ip.length<=45)result.replaceChildren("Внешний IP: ",el("code",{},r.ip));
        else if(r.status==="offline")result.replaceChildren("Без интернета");
        else result.replaceChildren("Нет ответа от сервиса проверки IP.");
      }catch(e){result.replaceChildren("Проверка не удалась: "+e.message);}
    }),result);
  }
  function isolationCard(vm){
    const saved=vm.preferences?.proxy,active=vm.approved_proxy;
    const mode=options([["offline","Без интернета"],["proxy","Прокси"]],saved?"proxy":"offline"),
      protocol=options([["http","HTTP"],["socks5","SOCKS5"]],saved?.protocol||"socks5"),
      host=input("IP-адрес прокси",saved?.proxy_host||"127.0.0.1"),port=number(1,65535,saved?.proxy_port||1080),
      username=input(saved?.authenticated?"Логин сохранён (введите заново)":"Необязательно"),
      password=el("input",{type:"password",autocomplete:"new-password",placeholder:saved?.authenticated?"Пароль сохранён (введите заново)":"Необязательно",value:""});
    const proxyFields=el("div",{class:"vm-network-grid"},field("Тип",protocol),field("IP",host),field("Порт",port),field("Логин",username),field("Пароль",password));
    proxyFields.hidden=mode.value!=="proxy";
    mode.addEventListener("change",()=>{proxyFields.hidden=mode.value!=="proxy";});
    const canEdit=vm.state==="Stopped"||vm.state==="Running";
    const status=active?text("Сейчас: прокси "+(active.status==="listening"?"подключён":active.status==="waiting"?"запускается":"недоступен")+" · "+active.guest):text(vm.state==="Running"?"Сейчас: без интернета":"VM остановлена.");
    const save=button("Сохранить сеть",async()=>{
      let route=null;
      if(mode.value==="proxy"){
        route={protocol:protocol.value,proxy_host:host.value.trim(),proxy_port:port.valueAsNumber,policy:"upstream"};
        if(username.value||password.value){
          if(!username.value||!password.value)throw Error("Укажите логин и пароль вместе.");
          route.credentials={username:username.value,password:password.value};
        }
        if(saved?.authenticated&&!route.credentials&&!window.confirm("Сохранить без ранее сохранённых логина и пароля?"))return;
      }
      const accepted=window.confirm(route?"Сохранить этот прокси для всех последующих запусков VM? Прокси должен быть доверенным и самостоятельно ограничивать доступ к своим локальным сетям.": "Отключить прокси для этой VM?");
      if(!accepted)return;
      await apply("qemu-network-save",vm.name,{route});
      username.value="";password.value="";
      notice(vm.state==="Running"&&route?"Сеть сохранена. Новый прокси подключится после перезапуска.":"Настройки сети сохранены.");
    },!canEdit,true);
    return disclosure("Изоляция и окружение",
      el("div",{class:"vm-isolation-section"},head("Сеть"),field("Режим",mode),proxyFields,status,
        ...(saved?.authenticated?[text("Реквизиты сохранены в приватном файле на Mac (не зашифрованы) и не передаются VM. При изменении прокси введите их заново.")]:[]),
        text("Прямой выход в сеть отключён. Если прокси недоступен, прямого подключения не будет. Приложения используют локальный адрес прокси внутри VM."),
        text("HTTP и SOCKS5 сами по себе не шифруют реквизиты до прокси. Используйте доверенный защищённый канал."),
        save),
      environmentSettings(vm),lyraFilterSettings(vm));
  }
  function powerControls(vm){
    const running=vm.state==="Running",stopped=vm.state==="Stopped",name=vm.name;
    const toggle=el("button",{type:"button",class:"vm-power-switch"+(running?" on":""),disabled:!running&&!stopped,
      onclick:()=>act(()=>apply("qemu-action",name,{action:running?"stop":"start"}))},
      el("span",{class:"vm-switch-track"},el("span",{class:"vm-switch-thumb"})),el("span",{},running?"Вкл":"Выкл"));
    toggle.setAttribute("role","switch");toggle.setAttribute("aria-checked",String(running));toggle.setAttribute("aria-label",running?"Остановить VM":"Запустить VM");
    toggle.title=running?"Остановить VM":"Запустить VM";
    const remove=projectIcon("×","Удалить VM",async()=>{
      if(!window.confirm("Удалить виртуальную машину «"+vmTitle(name)+"»?"))return;
      if(!window.confirm("Виртуальный диск и все данные внутри VM будут удалены безвозвратно. Продолжить?"))return;
      await apply("qemu-remove",name,{});
    },!stopped,"danger");
    return el("div",{class:"vm-power-controls"},toggle,button("Перезапустить",()=>apply("qemu-action",name,{action:"restart"}),!running),remove);
  }
  function vmCard(vm){
    const n=vm.name,running=vm.state==="Running",stopped=vm.state==="Stopped", h=hw(vm),m=globalProjects()?null:mounts(vm.mounts||[]),size=number((vm.disk_gib||2)+1,1024,(vm.disk_gib??15)+1);
    const tree=el("div",{class:"clean-stack"}), display=el("div",{}), base=options((vm.mounts||[]).filter(s=>s.mode==="read-write"&&!s.common&&(!globalProjects()||catalog.project_groups.some(p=>p.enabled&&p.git_state?.owner_worktree&&p.git_state.root===catalog.projects.find(q=>q.key===s.key)?.root))).map(s=>[s.key,catalog.projects.find(p=>p.key===s.key)?.root||s.key]));
    async function list(){
      const r=await api("worktree-list",n);
      tree.replaceChildren(...r.worktrees.map(w=>el("div",{class:"project"},head(w.checkout||w.token),text(w.state==="registered"?"В реестре · "+w.mode+" · "+w.base_commit:"Базовый проект недоступен"),
        button("Отсоединить",async()=>{if(!confirm("Убрать регистрацию? Файлы и ветка останутся."))return;await api("worktree-detach",n,{token:w.token});await list();},!stopped))),
        ...(r.worktrees.length?[]:[text("Зарегистрированных worktree нет.")]));
    }
    const sshSupported=catalog.qemu.capabilities?.local_ssh===true;
    const sshStateKnown=sshSupported?(vm.local_ssh===null||vm.local_ssh?.state==="stopped"):(vm.local_ssh==null&&vm.ssh_port==null);
    const persistent=catalog.qemu.capabilities?.persistent_vm_preferences===true;
    const settings=persistent?resourceSettings(vm):disclosure("Настройки ресурсов",h.view,button("Сохранить ресурсы",()=>apply("qemu-configure-hardware",n,{...h.get(),ssh:sshSupported&&vm.local_ssh!==null,bridge:false}),!stopped||!sshStateKnown),
      field("Новый размер диска, ГиБ",size),button("Увеличить диск",()=>apply("qemu-resize-disk",n,{disk_gib:size.valueAsNumber},"Увеличить виртуальный диск? Уменьшение не поддерживается."),!stopped||!vm.disk_gib||vm.disk_gib>=1024),
      ...(m?[head("Подключения проектов"),m.view,button("Сохранить подключения",()=>apply("qemu-configure-shares",n,{projects:m.get()}),!stopped)]:[]));
    const title=el("div",{class:"vm-card-heading"},head(vmTitle(n)),powerControls(vm));
    return card(title,text((running?(vm.ready?"Запущена и готова":"Запущена"):stopped?"Остановлена":vm.state)+" · "+vm.cpus+" CPU · "+(vm.memory_mib/1024)+" ГиБ RAM · "+(vm.disk_gib??"?")+" ГиБ"),
      networkCheck(vm),...((vm.sync_errors||[]).map(text)),
      settings,persistent?isolationCard(vm):proxyCard(vm),vmProposalCard(vm),managementCard(vm),paseoFirstBootStatus(vm),paseoStageCard(vm),disclosure("Рабочие деревья Git",text("Создаются из HEAD проекта с правом записи. Запись в реестре не означает, что каталог уже подключён в VM."),
        button("Показать реестр",list),tree,field("Исходный проект",base),button("Создать worktree",async()=>{await api("worktree-create",n,{project:base.value});await list();},!stopped||!base.value||!sshStateKnown)),
      button("Открыть консоль VM",()=>openConsole(n,display),!running||!vm.console),display);
  }
  async function openConsole(name,box){
    closeConsole(); const {terminal}=await api("qemu-console-open",name);
    const output=el("div",{class:"clean-terminal"}),line=input("Строка для гостевой консоли"),info=text("");
    const term=new window.Terminal({disableStdin:true,cols:90,rows:18,scrollback:500});
    let active=true,timer=0,cursor=0;
    function close(){active=false;clearTimeout(timer);term.dispose();box.replaceChildren();closeConsole=()=>{};}
    closeConsole=close;
    box.replaceChildren(output,info,field("Ввод в Ubuntu (не Host Shell)",line),group(button("Отправить строку",async()=>{
      await api("qemu-console-input",name,{terminal,text:line.value+"\r"});line.value="";
    }),button("Закрыть",close)));
    term.open(output);
    if(window.FitAddon?.FitAddon){const fit=new window.FitAddon.FitAddon();term.loadAddon(fit);fit.fit();}

    async function poll(){try{
      const r=await api("qemu-console-output",name,{terminal,cursor});if(!active)return;
      if(r.lost)info.textContent="Часть предыдущего вывода уже недоступна.";
      term.write(Uint8Array.from(atob(r.output),c=>c.charCodeAt(0)));cursor=r.cursor;
      if(r.exit!=null){info.textContent="Консоль завершена.";line.disabled=true;box.querySelector("button").disabled=true;return;}
      timer=setTimeout(poll,650);
    }catch(e){if(active){close();notice("Консоль закрыта: "+e.message,true);}}}
    await poll();
  }
  function dispatchPanel(project){
    const body=el("div",{}),tasks=el("div",{}),parent=input("ID родительской задачи");
    const request=(op,data={})=>api("dispatch-queue","",{request:{op,project:project.key,...data}});
    async function refresh(){
      tasks.replaceChildren();
      const {revision,scopes}=await request("scopes");
      body.replaceChildren(group(parent,button("Связать с проектом",async()=>{
        const id=parent.value;
        if(!window.confirm("Связать "+id+" с "+project.root+"?"))return;
        await request("bind-parent",{parent:id,expected_revision:revision});await refresh();
      })),...scopes.map(s=>button(s.parent+" · "+s.active_count+"/"+s.active_limit,()=>show(s))));
    }
    async function show(s){
      const scope=s.scope,{revision,tasks:rows}=await request("list",{scope});
      const title=input("Название задачи"),prompt=el("textarea",{}),level=options(["low","medium","high","max"].map(x=>[x,x]),"medium");
      async function change(op,data,question){
        if(!window.confirm(project.root+" · "+s.parent+"\n"+question))return;
        await request(op,{scope,expected_revision:revision,...data});
        tasks.replaceChildren();
        await refresh();await show(s);
      }
      tasks.replaceChildren(head(s.parent),text("Ключ проекта · "+project.key),text("Scope для Paseo · "+scope),...rows.map(t=>disclosure(t.title+" · "+t.state,
        text(t.id+" · "+t.reasoning),el("pre",{},t.prompt),text(t.reported_summary||""),
        group(...(["pending-handoff","handoff-claimed"].includes(t.state)?[button("Отменить в очереди",()=>change("cancel",{task:t.id},"Отменить "+t.id+" в очереди? Это не остановит внешнее выполнение."))]:[]),
          t.state==="archived"?null:button("В архив",()=>change("archive",{task:t.id},"Архивировать "+t.id+"?"))))),
        field("Название",title),field("Текст для передачи",prompt),field("Уровень рассуждения",level),
        button("Добавить в очередь",()=>change("create",{title:title.value,prompt:prompt.value,reasoning:level.value},
          "Сохранить для передачи через Dispatch?\n"+title.value+" · "+level.value+"\n"+prompt.value)));
    }
    return card(head("Dispatch · "+project.root),text("Общая очередь с подключённым плагином Paseo. Runtime не запускает агентов. После конфликта обновите очередь вручную."),
      button("Обновить очередь",refresh),body,tasks);
  }
  function paseoPage(){
    const review=el("div",{class:"clean-stack"});
    const available=catalog.qemu.capabilities?.mcp_owner_plan===true;
    const hex=(v,n)=>typeof v==="string"&&v.length===n&&/^[a-f0-9]+$/.test(v);
    async function form(){
      const data=await api("mcp-plan-catalog");
      if(data.invocation_supported!==false||!Number.isSafeInteger(data.revision)||data.revision<0||!Array.isArray(data.servers))throw Error("Некорректный каталог деклараций.");
      const declared=data.servers.filter(s=>s.enabled_intent===true&&s.invocation_supported===false&&Array.isArray(s.tools)&&s.tools.some(t=>t.permission==="unverified"));
      const target=options(declared.map(s=>[s.id,s.name+" · "+s.id]));
      const tools=options([]),schema=el("pre",{}),argumentsField=el("textarea",{rows:5,value:"{}",maxLength:32768});
      const result=el("div",{class:"clean-stack"}),ref=()=>declared.find(s=>s.id===target.value)?.tools.find(t=>t.name===tools.value);
      function showSchema(){schema.textContent=ref()?JSON.stringify(ref().inputSchema,null,2):"";}
      function chooseTools(){
        const rows=(declared.find(s=>s.id===target.value)?.tools||[]).filter(t=>t.permission==="unverified");
        tools.replaceChildren(...rows.map(t=>el("option",{value:t.name},t.name)));
        tools.value=rows[0]?.name||"";showSchema();
      }
      target.addEventListener("change",chooseTools);tools.addEventListener("change",showSchema);chooseTools();
      const prepare=button("Проверить аргументы",async()=>{
        result.replaceChildren();
        const t=ref(),server=target.value,tool=tools.value;
        if(!t||!server||!tool)throw Error("Выберите декларацию инструмента.");
        if(new TextEncoder().encode(argumentsField.value).length>32768)throw Error("Аргументы превышают 32 КиБ.");
        const p=await api("mcp-plan-call","",{expected_revision:data.revision,server,tool,arguments_json:argumentsField.value});
        if(p.state!=="awaiting-owner-review"||typeof p.execution_supported!=="boolean"||(p.execution_supported&&!hex(p.endpoint_binding_sha256,64))||!hex(p.ticket,32)||p.revision!==data.revision||p.server!==server||p.tool!==tool||
          !hex(p.arguments_sha256,64)||!hex(p.declaration_sha256,64)||!hex(p.manifest_sha256,64)||
          typeof p.arguments_json!=="string"||!Number.isSafeInteger(p.expires_in_seconds)||p.expires_in_seconds<=0)throw Error("Нативный план не подтверждён.");
        target.disabled=tools.disabled=argumentsField.disabled=prepare.disabled=true;
        const finish=async(action)=>{
          if(action==="run"&&!window.confirm("Выполнить один раз "+p.server+" / "+p.tool+" через уже запущенный локальный MCP? Инструмент может иметь побочные эффекты."))return;
          result.replaceChildren(text(action==="run"?"Отправляем разрешённый вызов…":"Проверяем состояние плана…"));
          try{
            const r=await api(action==="run"?"mcp-run-plan":action==="review"?"mcp-confirm-plan":"mcp-cancel-plan","",{ticket:p.ticket});
            if(action==="run"){
              if(r.execution_supported!==true||r.revision!==p.revision||r.server!==p.server||r.tool!==p.tool||r.arguments_sha256!==p.arguments_sha256||
                !["completed","tool-error","outcome-unknown"].includes(r.state))throw Error("Результат MCP не подтверждён.");
              if(r.state==="outcome-unknown")result.replaceChildren(text("Результат неизвестен. Инструмент мог выполниться. Не повторяйте вызов без отдельной проверки."));
              else{
                if(typeof r.result_json!=="string")throw Error("Результат MCP не подтверждён.");
                result.replaceChildren(head(r.state==="completed"?"Ответ локального MCP":"MCP вернул ошибку"),el("pre",{},r.result_json));
              }
            }else{
              const confirm=action==="review";
              if(r.execution_supported!==false||r.state!==(confirm?"reviewed-not-executed":"cancelled")||
                (confirm&&(r.revision!==p.revision||r.server!==p.server||r.tool!==p.tool||r.arguments_sha256!==p.arguments_sha256)))throw Error("Статус проверки не получен.");
              result.replaceChildren(text(confirm?"План рассмотрен. Вызов не выполнялся.":"План отменён."));
            }
          }catch(e){result.replaceChildren(text(action==="run"?"Результат вызова не подтверждён. Не повторяйте его автоматически.":"Проверка не подтверждена. Создайте новый план."));throw e;}
          finally{target.disabled=tools.disabled=argumentsField.disabled=prepare.disabled=false;}
        };
        result.replaceChildren(head("Просмотр точного плана"),text(p.server+" / "+p.tool),
          text("План действует "+p.expires_in_seconds+" с. Просмотр не запускает инструмент и не выдаёт разрешение."),
          text(p.execution_supported?"Локальный endpoint закреплён. Одноразовый вызов проверит живую декларацию перед отправкой.":"Локальный endpoint не подключён; возможен только просмотр."),
          el("pre",{},p.arguments_json),el("code",{},"SHA-256 аргументов: "+p.arguments_sha256),
          el("code",{},"SHA-256 декларации: "+p.declaration_sha256),
          group(button("Отменить план",()=>finish("cancel")),button("Подтвердить просмотр без запуска",()=>finish("review")), ...(p.execution_supported?[button("Выполнить один раз",()=>finish("run"),false,true)]:[])));
      },!declared.length,true);
      review.replaceChildren(head("Проверка декларации MCP"),
        text("Серверы должны быть зарегистрированы владельцем в каталоге Paseo и не отозваны. Не вводите секреты. План проверяет схему и фиксирует точные аргументы. Вызов возможен только после отдельного подтверждения владельца и только к уже запущенному локальному endpoint."),
        ...(declared.length?[field("Декларация сервера",target),field("Заявленный инструмент",tools),schema,field("Аргументы JSON",argumentsField),prepare,result]:[text("Нет включённых и не отозванных деклараций для проверки.")]));
    }
    return [card(head("Автоматическая интеграция Paseo пока не подключена"),text("Скиллы, MCP и разрешения агентов относятся к Paseo. Очередь Dispatch доступна для общих проектов."),text("Проверить локальное SSH для поддерживаемой VM можно в её карточке. Подключение хоста к Paseo выполняется вручную штатной функцией Remote SSH; эта панель не запускает агент и не регистрирует хост.")),
      ...(catalog.qemu?.capabilities?.dispatch_queue?catalog.projects.filter(p=>p.shared).map(dispatchPanel):[]),
      card(head("MCP: проверка плана владельцем"),text(available?"Предварительная проверка аргументов. Одноразовый вызов доступен только для отдельно подключённого локального endpoint; сетевые серверы и запуск команд Runtime не поддерживает.":"Включите отдельный доверенный MCP-каталог Runtime для проверки деклараций."),button("Открыть проверку плана",form,!available),review)];
  }
  function updatePage(){
    const u=releaseUpdate;
    if(u?.state==="unenrolled")return [card(head("Обновления relyra"),text("Ключ релизов ещё не настроен. Подключение доверенного публичного ключа выполняется один раз владельцем в терминале после чистой остановки Runtime."),text("Автоматические загрузки выключены."))];
    if(u?.state!=="enrolled" || typeof u.automatic!=="boolean" ||
      ![u.current,u.highest].every(v=>typeof v==="string"&&/^\d+\.\d+\.\d+$/.test(v)))
      return [card(head("Обновления relyra"),text("Проверенные настройки обновления недоступны для этой установки."))];
    return [card(head("Обновления relyra"),text("Установленная версия: "+u.current),
      ...(u.current!==u.highest?[text("Последняя установленная версия до отката: "+u.highest)]:[]),
      text(u.automatic?"Автообновление включено":"Автообновление выключено"),
      text("Проверка подписанного релиза GitHub и установка выполняются только перед следующим запуском Runtime, когда все VM остановлены. Текущая сессия и данные VM не изменяются."),
      button(u.automatic?"Выключить автообновление":"Включить автообновление",()=>apply("release-auto-configure","",{enabled:!u.automatic},
        u.automatic?null:"Разрешить автоматически проверять подписанные релизы GitHub и устанавливать обновления relyra перед запуском Runtime?"),false,!u.automatic))];
  }
  function render(imported=null){
    renderRevision++;
    clearProxyReview();clearProxyReview=()=>{};clearManagement();closeConsole();nav.replaceChildren(...Object.entries(tabs).map(([k,v])=>el("button",{type:"button",class:"nav"+(tab===k?" active":""),onclick:()=>act(()=>load(k))},v)));
    title.textContent=tab==="projects"?"Проекты":tabs[tab];crumb.textContent="relyra Runtime / "+tabs[tab];
    content.replaceChildren(...(!owner?[card(head("Нужна ссылка владельца"),text("Откройте полную ссылку, напечатанную в терминале при запуске Runtime."))]:
      !catalog?[text("Загрузка каталога…")]:tab==="setup"?setupPage():tab==="projects"?projectPage(imported):tab==="vms"?vmPage():tab==="host"?hostShellPage(imported):tab==="approvals"?approvalsPage():tab==="updates"?updatePage():paseoPage()));
    if(imported)document.getElementById?.("vm-shell-import-"+imported.context.project)?.scrollIntoView?.({block:"start"});
    for(const b of nav.children)b.disabled=!owner;
  }
  page.replaceChildren(el("div",{class:"layout"},el("aside",{},el("div",{class:"brand"},el("span",{class:"mark"},"◇"),el("div",{},"relyra",el("small",{},"Runtime"))),el("div",{class:"section-label"},"РАБОЧЕЕ ПРОСТРАНСТВО"),nav),el("main",{},
    el("header",{class:"clean-top"},crumb,button("Обновить",()=>load(),!owner)),el("div",{class:"intro"},title),status,progress,content)));
  render();if(owner)act(()=>load());
}
if(typeof document!=="undefined")launch();
