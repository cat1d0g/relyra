// Mac-side presentation override for Paseo's native composer.
import {Platform} from "react-native";
import {isNativeWorkspaceRoute} from "./native-mode.mjs";
import {isShell,shellLiteral,shellPreflightState,ordinaryShellApprovalAvailable} from "./shell-approval.mjs";

// Native Desktop provides no per-control visibility API. Apply only to the
// sole visible native agent toolbar in this exact workspace, otherwise show it.
export function hideNativeFullMode(hostId:string,workspaceId:string,label:string) {
  if(Platform.OS!=="web"||typeof document==="undefined"||!document.head||!document.body||!label||label.length>60||/[\x00-\x1f\x7f]/.test(label))return ()=>{};
  const mark="data-lyra-native-full-hidden";
  const style=document.createElement("style");
  style.textContent='['+mark+'] { display: none !important; }';
  document.head.appendChild(style);
  let marked:Element|null=null;
  const unmark=()=>{if(marked){marked.removeAttribute(mark);marked=null;}};
  function reconcile(){
    if(!isNativeWorkspaceRoute(window.location.pathname,hostId,workspaceId)||!document.querySelector("#lyra-native-sidebar")||document.querySelector("#lyra-chats-root")){
      unmark();return;
    }
    const toolbars=Array.from(document.querySelectorAll('[data-testid="agent-controls-toolbar"]')).filter(el=>{
      const rect=el.getBoundingClientRect();
      return rect.width>0&&rect.height>0&&getComputedStyle(el).visibility==="visible"&&!el.closest('[aria-hidden="true"]');
    });
    if(toolbars.length!==1){unmark();return;}
    const labels=["Select agent mode","Выбрать режим агента"].map(p=>(p+" ("+label+")").toLowerCase());
    const candidates=Array.from(toolbars[0].querySelectorAll('[aria-label]')).filter(el=>labels.includes((el.getAttribute("aria-label")??"").toLowerCase()));
    const next=candidates.length===1?candidates[0]:null;
    if(next===marked)return;
    unmark();
    if(next){next.setAttribute(mark,"");marked=next;}
  }
  const observer=new MutationObserver(reconcile);
  observer.observe(document.body,{childList:true,subtree:true,attributes:true,attributeFilter:["aria-label","aria-hidden","class","style","hidden"]});
  window.addEventListener("popstate",reconcile);
  window.addEventListener("resize",reconcile);
  reconcile();
  return ()=>{observer.disconnect();window.removeEventListener("popstate",reconcile);window.removeEventListener("resize",reconcile);unmark();style.remove();};
}

// Right-click is an explicit user gesture on one of our own sidebar rows.
export function bindChatContext(onMenu:(key:string,x:number,y:number)=>void){
  if(Platform.OS!=="web"||typeof document==="undefined")return ()=>{};
  function handle(event:MouseEvent){
    const root=document.getElementById("lyra-native-sidebar");
    const target=event.target;
    if(!root||!(target instanceof Element)||!root.contains(target))return;
    const row=target.closest('[data-testid^="lyra-chat-row-"]');
    if(!row||!root.contains(row))return;
    const key=row.getAttribute("data-testid")?.slice("lyra-chat-row-".length);
    if(!key)return;
    const rect=root.getBoundingClientRect();
    event.preventDefault();event.stopPropagation();
    onMenu(key,Math.max(4,Math.min(event.clientX-rect.left,rect.width-204)),Math.max(4,Math.min(event.clientY-rect.top,rect.height-152)));
  }
  document.addEventListener("contextmenu",handle,true);
  return ()=>document.removeEventListener("contextmenu",handle,true);
}

// Paseo's native agent close button archives the session. A hidden tab
// is a local presentation preference, never an agent archive/delete call.
const hiddenStorage="lyra.hidden-agent-tabs.v1";
export function readHiddenTabs():Set<string>{
  if(Platform.OS!=="web"||typeof window==="undefined")return new Set();
  try{const parsed=JSON.parse(window.localStorage.getItem(hiddenStorage)??"[]");return new Set(Array.isArray(parsed)?parsed.filter(x=>typeof x==="string"&&x.length<180):[]);}
  catch{return new Set();}
}
export function saveHiddenTabs(hidden:Set<string>){
  if(Platform.OS!=="web"||typeof window==="undefined")return;
  try{window.localStorage.setItem(hiddenStorage,JSON.stringify([...hidden]));}catch{}
}
const nativeTabSelector='[data-testid^="workspace-tab-"][aria-selected]';
function nativeAgentId(chip:Element){
  const key=chip.getAttribute("data-testid")??"";
  return key.startsWith("workspace-tab-agent_")?key.slice("workspace-tab-agent_".length):"";
}
function tabFrame(chip:Element,row:Element):Element{
  let el=chip;
  while(el.parentElement&&el.parentElement!==row&&el.parentElement.getAttribute("data-testid")!=="workspace-tabs-scroll"){
    const parent=el.parentElement;
    if(parent.querySelectorAll(nativeTabSelector).length!==1||parent.querySelector('[data-testid="workspace-new-tab-button"]'))break;
    el=parent;
  }
  return el;
}
export function bindSafeTabClose({
  hostId,workspaceId,isHidden,isActive,onClose,onBlank,onFault
}:{
  hostId:string,workspaceId:string,isHidden:(agentId:string)=>boolean,isActive:(agentId:string)=>boolean,
  onClose:(agentId:string)=>"hide"|"native"|"block",onBlank:()=>void,onFault:()=>void
}){
  if(Platform.OS!=="web"||typeof document==="undefined"||!document.body||!document.head)return ()=>{};
  const mark="data-lyra-tab-hidden";
  const style=document.createElement("style");
  style.textContent='['+mark+'] {display:none!important;}';
  document.head.appendChild(style);
  const frames=new Set<Element>();
  function context(){
    return isNativeWorkspaceRoute(window.location.pathname,hostId,workspaceId)&&!!document.getElementById("lyra-native-sidebar");
  }
  function reconcile(){
    if(!context()){for(const f of frames)f.removeAttribute(mark);frames.clear();return;}
    const next=new Set<Element>();
    for(const row of Array.from(document.querySelectorAll('[data-testid="workspace-tabs-row"]'))){
      for(const chip of Array.from(row.querySelectorAll(nativeTabSelector))){
        const id=nativeAgentId(chip);
        if(id&&isHidden(id)&&chip.getAttribute("aria-selected")!=="true")next.add(tabFrame(chip,row));
      }
    }
    for(const f of frames)if(!next.has(f))f.removeAttribute(mark);
    for(const f of next)if(!frames.has(f))f.setAttribute(mark,"");
    frames.clear();for(const f of next)frames.add(f);
  }
  let handledAt=0,lastId="",raf=0,fallback:ReturnType<typeof setTimeout>|undefined;
  function schedule(){if(!raf)raf=window.requestAnimationFrame(()=>{raf=0;reconcile();});}
  function intercept(event:MouseEvent){
    if(!context()||!(event.target instanceof Element))return;
    const button=event.target.closest('[data-testid^="workspace-agent-close-"]');
    const row=button?.closest('[data-testid="workspace-tabs-row"]');
    const id=button?.getAttribute("data-testid")?.slice("workspace-agent-close-".length);
    if(!button||!row||!id||event.button!==0)return;
    const repeat=lastId===id&&Date.now()-handledAt<600;
    // Do not invoke the native onPress for a live chat; consume the sequence.
    if(repeat){event.preventDefault();event.stopImmediatePropagation();return;}
    if(event.type!=="pointerdown"&&event.type!=="click")return;
    const action=onClose(id);
    if(action==="native")return;
    lastId=id;handledAt=Date.now();event.preventDefault();event.stopImmediatePropagation();
    if(action!=="hide"){onFault();return;}
    const chips=Array.from(row.querySelectorAll(nativeTabSelector));
    const chip=row.querySelector('[data-testid="workspace-tab-agent_'+id+'"]');
    if(isActive(id)||chip?.getAttribute("aria-selected")==="true"){
      const other=chips.find(e=>e!==chip&&!isHidden(nativeAgentId(e))&&e.getBoundingClientRect().width>0);
      if(other instanceof HTMLElement){
        other.click();schedule();
        clearTimeout(fallback);
        fallback=setTimeout(()=>{
          if(context()&&isActive(id))onBlank();
        },140);
      }else onBlank();
    }else reconcile();
  }
  const events=["pointerdown","mousedown","pointerup","mouseup","click"] as const;
  for(const name of events)document.addEventListener(name,intercept,true);
  const observer=new MutationObserver(schedule);
  observer.observe(document.body,{subtree:true,childList:true,attributes:true,attributeFilter:["aria-selected","class","style","hidden","aria-hidden"]});
  reconcile();
  return()=>{observer.disconnect();clearTimeout(fallback);if(raf)window.cancelAnimationFrame(raf);for(const name of events)document.removeEventListener(name,intercept,true);for(const f of frames)f.removeAttribute(mark);frames.clear();style.remove();};
}

export function hideNewAgentLaunchers(hostId:string,workspaceId:string){
  if(Platform.OS!=="web"||typeof document==="undefined"||!document.head)return ()=>{};
  const mark="data-lyra-one-agent";
  const style=document.createElement("style");
  style.textContent='['+mark+'] [data-testid="workspace-new-tab-agent"], ['+mark+'] [data-testid="workspace-new-tab-menu-agent"] {display:none!important;}';
  document.head.appendChild(style);
  function reconcile(){
    if(!document.body)return;
    const active=isNativeWorkspaceRoute(window.location.pathname,hostId,workspaceId)&&!!document.getElementById("lyra-native-sidebar");
    if(active)document.body.setAttribute(mark,"");
    else document.body.removeAttribute(mark);
  }
  const observer=new MutationObserver(reconcile);
  if(document.body)observer.observe(document.body,{subtree:true,childList:true});
  reconcile();
  return()=>{observer.disconnect();document.body?.removeAttribute(mark);style.remove();};
}

// Presentation only: only native footer controls inside the sidebar that contains relyra.
// Host/settings remain available and the default sidebar is unaffected after unmount.
export function bindSidebarChrome(){
  if(Platform.OS!=="web"||typeof document==="undefined"||!document.body||!document.head)return ()=>{};
  const attr="data-lyra-footer-hidden",seen=new Set<Element>();
  const style=document.createElement("style");style.textContent=`[${attr}]{display:none!important}`;document.head.appendChild(style);
  const ids=["sidebar-usage","sidebar-usage-skeleton","sidebar-add-project","sidebar-schedules","sidebar-archived","sidebar-help"];
  const selector=ids.map(id=>`[data-testid="${id}"]`).join(',');
  function sync(){
    const root=document.getElementById("lyra-native-sidebar");
    let parent=root?.parentElement,footer:Element|null=null;
    while(parent&&parent!==document.body){const found=parent.querySelectorAll('[data-testid="sidebar-footer"]');if(found.length===1){footer=found[0];break;}if(found.length>1)break;parent=parent.parentElement;}
    const next=new Set(footer?Array.from(footer.querySelectorAll(selector)):[]);
    for(const el of seen)if(!next.has(el)){el.removeAttribute(attr);seen.delete(el);}
    for(const el of next)if(!seen.has(el)){el.setAttribute(attr,"");seen.add(el);}
  }
  const observer=new MutationObserver(sync);observer.observe(document.body,{childList:true,subtree:true});sync();
  return ()=>{observer.disconnect();for(const el of seen)el.removeAttribute(attr);style.remove();};
}

function visible(el:Element){const r=el.getBoundingClientRect();return r.width>0&&r.height>0&&getComputedStyle(el).visibility!=="hidden"&&!el.closest('[aria-hidden="true"]');}
function exactChat(hostId:string,workspaceId:string,agentId:string){
 if(!isNativeWorkspaceRoute(window.location.pathname,hostId,workspaceId)||!document.getElementById('lyra-native-sidebar'))return false;
 const selected=Array.from(document.querySelectorAll('[data-testid^="workspace-tab-agent_"][aria-selected="true"]')).filter(visible);
 return selected.length===1&&nativeAgentId(selected[0])===agentId;
}

export function bindShellPermissions({hostId,workspaceId,agentId,vm,project,theme,paired,pair}:any){
 if(Platform.OS!=='web'||typeof document==='undefined'||!document.body)return null;
 const root=document.createElement('div'),toggle=document.createElement('button'),panel=document.createElement('div');
 root.dataset.lyraShellPermissions='manual';
 Object.assign(root.style,{position:'relative',display:'inline-flex',flexShrink:'0',marginLeft:'6px',font:'12px system-ui',color:theme.foreground});
 function style(b:HTMLButtonElement){
  b.type='button';
  Object.assign(b.style,{font:'inherit',color:theme.foreground,background:theme.surface2,border:'1px solid '+theme.border,borderRadius:'7px',cursor:'pointer',padding:'6px 9px',whiteSpace:'nowrap'});
 }
 style(toggle);
 toggle.setAttribute('aria-label','Разрешения Host Shell');
 toggle.setAttribute('aria-expanded','false');
 panel.hidden=true;
 Object.assign(panel.style,{position:'fixed',zIndex:'2147483640',width:'310px',maxWidth:'calc(100vw - 24px)',boxSizing:'border-box',borderRadius:'12px',boxShadow:'0 8px 32px #0005',background:theme.surface1,border:'1px solid '+theme.border,padding:'12px',font:'13px system-ui',color:theme.foreground});
 const title=document.createElement('strong'),note=document.createElement('div');
 title.textContent='Разрешения · Host Shell';
 note.textContent='Авто разрешает обычные команды этого чата на Mac без отдельного запроса, до смены чата. Команды с дополнительным toolchain подтверждаются вручную. Песочница остаётся включённой. Маунты дают доступ к файлам внутри VM, локальные инструменты работают через Host Shell. Нужна привязка Shell.';
 Object.assign(note.style,{fontSize:'12px',lineHeight:'1.45',color:theme.foregroundMuted,marginTop:'8px'});
 const scope=document.createElement('div');
 scope.textContent=vm+' · '+shellLiteral(project);
 Object.assign(scope.style,{fontSize:'12px',overflowWrap:'anywhere',marginTop:'6px'});
 const manual=document.createElement('button'),auto=document.createElement('button');
 for(const b of [manual,auto]){style(b);Object.assign(b.style,{width:'100%',marginTop:'8px',textAlign:'left',padding:'10px'});}
 const link=document.createElement('div'),code=document.createElement('input'),connect=document.createElement('button');
 const linkText=document.createElement('div');
 linkText.textContent='relyra → Paseo → Создать код подключения';
 code.type='password';code.autocomplete='off';code.maxLength=24;code.placeholder='Одноразовый код';
 code.setAttribute('aria-label',code.placeholder);
 Object.assign(code.style,{width:'145px',background:theme.surface2,color:theme.foreground,padding:'7px',borderRadius:'6px',border:'1px solid '+theme.border,marginRight:'6px'});
 Object.assign(link.style,{marginTop:'8px',fontSize:'12px'});
 style(connect);connect.textContent='Подключить';
 link.append(linkText,code,connect);
 panel.append(title,scope,manual,note,link,auto);root.append(toggle);
 function refresh(){
  link.hidden=paired();auto.disabled=!link.hidden;
  auto.style.opacity=auto.disabled?'0.5':'1';
 }
 connect.onclick=async e=>{
  if(!e.isTrusted||panel.hidden||!root.isConnected||toolbar()!==root.parentElement)return;
  const value=code.value.trim();code.value='';
  if(!/^[a-f0-9]{24}$/.test(value)){linkText.textContent='Проверьте код подключения';return;}
  connect.disabled=true;
  try{await pair(value);refresh();if(!paired())linkText.textContent='Создайте новый код в relyra → Paseo';}
  finally{connect.disabled=false;}
 };
 code.onkeydown=e=>e.stopPropagation();
 let enabled=false,disposed=false;
 const sent=new Set<string>();
 function close(){if(panel.hidden)return;code.value='';panel.hidden=true;toggle.setAttribute('aria-expanded','false');}
 function setMode(value:boolean){
  enabled=value;close();
  root.dataset.lyraShellPermissions=value?'auto':'manual';
  toggle.textContent=value?'Разрешать всё ▾':'Ручное ▾';
  toggle.title=value?'Host Shell · Авто · Разрешать всё':'Host Shell · Ручное';
  toggle.style.color=value?theme.statusWarning:theme.foreground;
  toggle.style.borderColor=value?theme.statusWarning:theme.border;
  manual.textContent=(value?'':'✓  ')+'Ручное · Спрашивать каждый раз';
  auto.textContent=(value?'✓  ':'')+'Авто · Разрешать всё';
  manual.setAttribute('aria-pressed',String(!value));auto.setAttribute('aria-pressed',String(value));
 }
 setMode(false);
 function toolbar(){
  if(disposed||!exactChat(hostId,workspaceId,agentId))return null;
  const bars=Array.from(document.querySelectorAll('[data-testid="agent-controls-toolbar"]')).filter(visible);
  return bars.length===1?bars[0]:null;
 }
 function sync(){
  const bar=toolbar();
  if(!bar){if(enabled)setMode(false);close();root.remove();return;}
  if(root.parentElement!==bar)bar.append(root);
 }
 toggle.onclick=e=>{
  e.stopPropagation();
  if(!panel.hidden){close();return;}
  if(!toolbar())return;
  refresh();const rect=toggle.getBoundingClientRect();
  panel.style.left=Math.max(12,Math.min(innerWidth-322,rect.left))+'px';
  panel.style.bottom=Math.max(8,innerHeight-rect.top+6)+'px';
  panel.style.maxHeight=Math.max(80,rect.top-16)+'px';panel.style.overflowY='auto';
  panel.hidden=false;toggle.setAttribute('aria-expanded','true');
 };
 manual.onclick=()=>setMode(false);
 auto.onclick=e=>{if(e.isTrusted&&paired()&&!panel.hidden&&toolbar()===root.parentElement&&root.isConnected)setMode(true);};
 function outside(e:Event){if(!panel.contains(e.target as Node)&&!root.contains(e.target as Node))close();}
 function escape(e:KeyboardEvent){if(e.key==='Escape')close();}
 document.body.append(panel);
 document.addEventListener('pointerdown',outside,true);document.addEventListener('keydown',escape,true);
 const observer=new MutationObserver(sync);
 observer.observe(document.body,{childList:true,subtree:true,attributes:true,attributeFilter:['aria-selected','aria-hidden','hidden']});
 window.addEventListener('resize',sync);sync();
 return {
  take(r:any){
   if(!enabled||disposed||!root.isConnected||toolbar()!==root.parentElement||r.kind!=='shell'||!ordinaryShellApprovalAvailable(r)||r.hostId!==hostId||r.vm!==vm||r.parent!==agentId||r.project!==project||!(r.expiresAt>Date.now())||sent.has(r.id))return false;
   sent.add(r.id);return true;
  },
  reset(){setMode(false);},
  dispose(){disposed=true;observer.disconnect();window.removeEventListener('resize',sync);document.removeEventListener('pointerdown',outside,true);document.removeEventListener('keydown',escape,true);panel.remove();root.remove();}
 };
}

// A host-trusted view of the exact pending request. Never insert into a split or
// nonmatching workspace, and never write model text as HTML. Manual approval requires a click.
export function bindDelegationCard({hostId,workspaceId,agentId,request,theme,busy,onPair,onPickToolchain,onCancelToolchain,onDecision,onMounted}:any){
 if(Platform.OS!=="web"||typeof document==="undefined"||!document.body)return ()=>{};
 let card:HTMLDivElement|null=null,frame:Element|null=null,layoutObserver:ResizeObserver|null=null,refreshLayout:(()=>void)|null=null,countdown:ReturnType<typeof setInterval>|null=null;
 function detach(){if(countdown!==null){clearInterval(countdown);countdown=null;}layoutObserver?.disconnect();layoutObserver=null;refreshLayout=null;if(card){card.remove();card=null;frame=null;onMounted(false);}}
 function cardNode(){
  let expanded=false;const collapsedHeight=52;
  const shell=isShell(request),link=request.kind==='shell-link',guestBuild=request.kind==='shell'&&!!request.guestBuildReason;
  const el=document.createElement('div');el.setAttribute('data-lyra-delegation-card',request.id);el.setAttribute('role','region');const isMcp=request.kind==='mcp',isPort=request.kind==='port',isApply=request.kind==='apply';el.setAttribute('aria-label',guestBuild?'Выбор среды сборки':shell?'Подтверждение Host Shell':isMcp?'Подтверждение MCP':isPort?'Подтверждение проброса порта':isApply?'Подтверждение применения изменений':request.kind==='child'?request.title:'Подтверждение запуска субагента');
  Object.assign(el.style,{boxSizing:'border-box',width:'100%',marginBottom:'8px',padding:'11px 12px',border:'1px solid '+theme.border,borderRadius:'10px',background:theme.surface1,color:theme.foreground,fontSize:'13px',fontFamily:'inherit',flexShrink:'0'});
  const title=document.createElement('div');Object.assign(title.style,{display:'flex',alignItems:'center',gap:'8px',fontWeight:'600'});
  const heading=document.createElement('span');heading.textContent=shell||isPort||isApply||request.kind==='child'?request.title:(isMcp?'Вызвать: ':'Запустить: ')+request.title;heading.style.flex='1';
  const remaining=document.createElement('span');Object.assign(remaining.style,{fontSize:'11px',fontWeight:'400',fontVariantNumeric:'tabular-nums',whiteSpace:'nowrap',minWidth:'34px',textAlign:'right',color:theme.foregroundMuted});title.append(heading);
  const meta=document.createElement('div');meta.textContent=shell?request.vm.replace(/^lyra-qemu-/,'')+(guestBuild?' • Ubuntu · выбор среды':' • Host Shell'):isMcp?request.vm.replace(/^lyra-qemu-/,'')+' • '+request.server+' / '+request.tool:isPort?request.vm.replace(/^lyra-qemu-/,'')+' • localhost':isApply?request.vm.replace(/^lyra-qemu-/,'')+' • Git':request.vm.replace(/^lyra-qemu-/,'')+' → '+request.target.replace(/^lyra-qemu-/,'')+' • '+request.provider;Object.assign(meta.style,{fontSize:'12px',color:theme.foregroundMuted,marginTop:'3px',overflowWrap:'anywhere'});
  const detail=document.createElement('div');detail.textContent=link?'В панели владельца открой Paseo → Создать код подключения. Введи код здесь, не в сообщении агенту. Подключение не разрешает запуск команды.':shell?'Проект: '+shellLiteral(request.project)+' · Каталог: '+shellLiteral(request.cwd)+'\n'+shellLiteral(request.command)+(guestBuild?'\nПричина: '+shellLiteral(request.guestBuildReason):''):(!isMcp&&!isPort&&!isApply&&request.kind!=='child'?(request.isolate?'Отдельный worktree от HEAD (без незакоммиченных изменений)':'Общая рабочая копия ведущего')+'\n':'')+request.task+(isMcp&&request.argumentsJson&&request.argumentsJson!==request.task?'\n'+request.argumentsJson:'');Object.assign(detail.style,{whiteSpace:'pre-wrap',overflowWrap:'anywhere',lineHeight:'1.45',fontSize:'12px',marginTop:'8px',maxHeight:collapsedHeight+'px',overflow:'hidden'});
  const buttons=document.createElement('div');Object.assign(buttons.style,{display:'flex',justifyContent:'flex-end',alignItems:'center',gap:'8px',flexWrap:'wrap',marginTop:'9px'});
  const button=(label:string,primary:boolean,run:()=>void,requireTrusted=false)=>{const b=document.createElement('button');b.type='button';b.textContent=label;Object.assign(b.style,{font:'inherit',border:'0',padding:'7px 10px',borderRadius:'7px',background:primary?theme.accent:theme.surface2,color:primary?theme.accentForeground:theme.foreground,cursor:'pointer'});b.disabled=busy;b.addEventListener('click',e=>{e.preventDefault();e.stopPropagation();if(!requireTrusted||e.isTrusted)run();});return b;};
  if(link){
    detail.style.maxHeight='none';
    const input=document.createElement('input');input.type='password';input.maxLength=24;input.autocomplete='off';input.placeholder='Одноразовый код';input.setAttribute('aria-label','Код подключения Host Shell');
    input.addEventListener('keydown',e=>e.stopPropagation());Object.assign(input.style,{padding:'6px',border:'1px solid '+theme.border,borderRadius:'5px',background:theme.surface2,color:theme.foreground});
    const pair=button('Подключить',true,()=>{if(!exactChat(hostId,workspaceId,agentId)||request.expiresAt<=Date.now()||!/^[a-f0-9]{24}$/.test(input.value))return;const code=input.value;input.value='';pair.disabled=true;void onPair(code);});
    const update=()=>{const left=Math.max(0,Math.ceil((request.expiresAt-Date.now())/1000));remaining.textContent=left?left+' с':'Истекло';pair.disabled=busy||!left||!/^[a-f0-9]{24}$/.test(input.value);};
    input.addEventListener('input',update);update();countdown=setInterval(update,1000);buttons.append(remaining,input,pair);el.append(title,meta,detail,buttons);return el;
  }
  const preflight=shellPreflightState(request),needsToolchain=preflight==='missing';
  const ordinaryBlocked=shell&&!guestBuild&&!ordinaryShellApprovalAvailable(request);
  const answer=(choice:string)=>{if((choice!=='allow'||!ordinaryBlocked)&&(!shell||exactChat(hostId,workspaceId,agentId)))onDecision(choice);};
  const allow=button(guestBuild?'Выбрать VM для этой сборки':'Разрешить',!ordinaryBlocked,()=>answer(guestBuild?'guest-build':'allow'),guestBuild);const deny=button('Отклонить',false,()=>answer('deny'));
  const always=isMcp?button('Разрешать всегда',false,()=>onDecision('always')):null;
  const pickState=request.toolchainPick?.state;
  const canPick=!request.toolchainPick||!!request.toolchainPick.executable||pickState==='picking';
  const pick=shell&&!guestBuild&&onPickToolchain&&canPick?button(pickState==='picking'?'Выбор каталога…':'Выбрать каталог toolchain',false,()=>{if(exactChat(hostId,workspaceId,agentId)&&request.expiresAt>Date.now())onPickToolchain();},true):null;
  const cancel=shell&&!guestBuild&&pickState==='picking'&&onCancelToolchain?button('Отменить выбор',false,()=>{if(exactChat(hostId,workspaceId,agentId)&&request.expiresAt>Date.now())onCancelToolchain();},true):null;
  const once=shell&&!guestBuild&&pickState==='ready'?button('Разрешить с каталогом один раз',needsToolchain,()=>answer('toolchain-once'),true):null;
  const save=shell&&!guestBuild&&pickState==='ready'?button('Добавить каталог и разрешить',false,()=>answer('toolchain-save'),true):null;
  if(shell&&request.activeToolchain){const scope=document.createElement('div');scope.textContent='Активный toolchain (только чтение): '+shellLiteral(request.activeToolchain.path);detail.append(document.createElement('br'),scope);}
  if(shell&&request.toolchainPick){const scope=document.createElement('div');scope.textContent=pickState==='ready'?(request.toolchainPick.executable?'Предложен каталог для '+shellLiteral(request.toolchainPick.executable)+' (чтение в Host Shell, не маунт VM): ':'Выбран каталог (чтение в Host Shell, не маунт VM): ')+shellLiteral(request.toolchainPick.path)+(needsToolchain?'. Подтвердите каталог отдельно. Это не гарантия запуска.':'. Обычное «Разрешить» не добавит этот каталог.'):pickState==='picking'?'Выбор в диалоге macOS: таймер подтверждения приостановлен. '+(needsToolchain?'Нужен каталог toolchain; можно отменить выбор или отклонить команду.':preflight==='checking'?'Проверяем PATH Host Shell; выбор можно отменить.':'Можно разрешить команду без нового каталога или отменить выбор.'):pickState==='cancelled'?'Выбор каталога отменён. '+(needsToolchain?'Нужен toolchain; запрос можно отклонить.':preflight==='checking'?'Дождитесь проверки PATH Host Shell.':'Можно разрешить обычную команду.'):'Каталог не выбран или недопустим. '+(needsToolchain?'Нужен toolchain; запрос можно отклонить.':preflight==='checking'?'Дождитесь проверки PATH Host Shell.':'Можно разрешить обычную команду.');detail.append(document.createElement('br'),scope);}
  if(always){always.title='Постоянное разрешение для '+request.server+' / '+request.tool+' во всех проектах';always.disabled=true;}
  const more=button('Раскрыть',false,()=>{expanded=!expanded;detail.style.maxHeight=expanded?'240px':collapsedHeight+'px';detail.style.overflow=expanded?'auto':'hidden';refreshLayout?.();});
  // Measure wrapped content at the actual composer width, not string length.
  // Do not enable Allow for collapsed, truncated text before layout is known.
  const hint=document.createElement('span');
  hint.textContent=shell?'Чтобы разрешить запуск, раскройте команду.':'Чтобы разрешить, раскройте детали.';
  Object.assign(hint.style,{fontSize:'12px',color:theme.foregroundMuted,marginRight:'auto'});
  hint.hidden=true;
  more.hidden=true;allow.disabled=true;
  const updateTimer=()=>{
    const seconds=Math.max(0,Math.ceil((request.expiresAt-Date.now())/1000));
    const label=seconds?(pickState==='picking'?`Выбор · ${seconds} с`:`${seconds} с`):'Истекло';
    if(remaining.textContent!==label){remaining.textContent=label;remaining.style.color=seconds<=10?theme.statusWarning:theme.foregroundMuted;}
    const clipped=detail.scrollHeight>collapsedHeight+1&&!expanded;
    const showHint=!!seconds&&!busy&&clipped;
    if(hint.hidden===showHint)hint.hidden=!showHint;
    deny.disabled=busy||!seconds;
    allow.disabled=busy||!seconds||clipped||ordinaryBlocked;
    if(pick)pick.disabled=busy||!seconds||pickState==='picking';
    if(cancel)cancel.disabled=busy||!seconds;
    if(once)once.disabled=busy||!seconds||clipped;
    if(save)save.disabled=busy||!seconds||clipped;
    allow.title=needsToolchain?'Нужен toolchain':preflight==='checking'?'Проверяем PATH Host Shell':showHint?hint.textContent||'':'';
    if(always)always.disabled=allow.disabled;
    for(const action of [allow,deny,always,pick,cancel,once,save]){
      if(!action)continue;
      action.style.opacity=action.disabled?'0.5':'1';
      action.style.cursor=action.disabled?'not-allowed':'pointer';
    }
    more.style.background=showHint?theme.accent:theme.surface2;
    more.style.color=showHint?theme.accentForeground:theme.foreground;
  };
  refreshLayout=()=>{
    const needsExpansion=detail.scrollHeight>collapsedHeight+1;
    if(!needsExpansion&&expanded){expanded=false;detail.style.maxHeight=collapsedHeight+'px';detail.style.overflow='hidden';}
    if(more.hidden===needsExpansion)more.hidden=!needsExpansion;
    const label=expanded?'Свернуть':'Раскрыть';if(more.textContent!==label)more.textContent=label;
    if(more.getAttribute('aria-expanded')!==String(expanded))more.setAttribute('aria-expanded',String(expanded));
    updateTimer();
  };
  countdown=setInterval(updateTimer,1000);
  buttons.append(hint,more,remaining,deny);if(always)buttons.append(always);if(pick)buttons.append(pick);if(cancel)buttons.append(cancel);if(once)buttons.append(once);if(save)buttons.append(save);buttons.append(allow);el.append(title,meta,detail);
  if(isMcp){const scope=document.createElement('div');scope.textContent='«Разрешать всегда» — для этого инструмента во всех проектах.';Object.assign(scope.style,{fontSize:'11px',color:theme.foregroundMuted,marginTop:'8px'});el.append(scope);}
  if(shell&&!guestBuild){const status=document.createElement('div');status.setAttribute('role','status');status.dataset.toolchainPreflight=preflight;
    const executable=preflight==='available'||preflight==='missing'?shellLiteral(request.toolchainPreflight.executable):'';
    status.textContent=preflight==='checking'?'Проверяем PATH Host Shell…':preflight==='missing'?'Нужен toolchain: '+executable+' не найден в текущем PATH Host Shell.':preflight==='available'?executable+' найден по метаданным PATH Host Shell. Успешный запуск не гарантирован.':'Доступность инструмента заранее не определена. Обычное разрешение не гарантирует запуск.';
    if(needsToolchain)status.textContent+=pickState==='ready'?' Подтвердите каталог для этой команды.':pickState==='picking'?' Дождитесь выбора каталога или отмените выбор.':!canPick?' Запрос можно отклонить.':' Выберите каталог toolchain.';
    Object.assign(status.style,{fontSize:'12px',color:needsToolchain?theme.statusWarning:theme.foregroundMuted,marginTop:'8px',overflowWrap:'anywhere'});el.append(status);
  }
  if(shell){const note=document.createElement('div');note.textContent=guestBuild?'Только выбор среды для одной офлайн-сборки или теста уже установленными инструментами. На Mac ничего не запустится. Разрешения, сеть и песочница не изменяются.':'Один запуск на Mac. Фильтры файлов VM не ограничивают команду. Агент получит фильтрованный вывод; в нём могут остаться секреты.';Object.assign(note.style,{fontSize:'11px',color:theme.foregroundMuted,marginTop:'7px'});el.append(note);}
  el.append(buttons);
  if(typeof ResizeObserver!=="undefined"){layoutObserver=new ResizeObserver(()=>refreshLayout?.());layoutObserver.observe(detail);}
  return el;
 }
 function sync(){
  if(!exactChat(hostId,workspaceId,agentId)){detach();return;}
  const toolbars=Array.from(document.querySelectorAll('[data-testid="agent-controls-toolbar"]')).filter(visible);
  if(toolbars.length!==1){detach();return;}
  let next:Element|null=toolbars[0];
  while(next&&next!==document.body){if(next.querySelector('[data-testid="agent-chat-scroll"]')){next=null;break;}if(next.querySelector('textarea,[contenteditable="true"]'))break;next=next.parentElement;}
  if(!next||next===document.body||!next.parentElement||!visible(next)){detach();return;}
  if(frame===next&&card?.isConnected){refreshLayout?.();return;}
  detach();frame=next;card=cardNode();next.parentElement.insertBefore(card,next);refreshLayout?.();onMounted(true);
 }
 const observer=new MutationObserver(sync);observer.observe(document.body,{childList:true,subtree:true,attributes:true,attributeFilter:['aria-selected','aria-hidden','hidden']});window.addEventListener('resize',sync);sync();
 return ()=>{observer.disconnect();window.removeEventListener('resize',sync);detach();};
}

// Paseo owns closing full plugin screens. Only use its existing close control
// on this exact catalog route, never an agent/tab close action.
export function closeModelCatalog():boolean {return closeLyraScreen("model-catalog");}
export function closeExtensionsCatalog():boolean {return closeLyraScreen("extensions");}
function closeLyraScreen(screen:"model-catalog"|"extensions"):boolean {
  if(Platform.OS!=="web"||typeof document==="undefined"||typeof window==="undefined")return false;
  if(!new RegExp("^/h/[^/]+/plugin/lyra-chat-preview/surface/"+screen+"/?$").test(window.location.pathname))return false;
  const buttons=Array.from(document.querySelectorAll('[data-testid="plugin-surface-close"]')).filter(el=>{
    const rect=el.getBoundingClientRect();return rect.width>0&&rect.height>0&&!el.closest('[aria-hidden="true"]');
  });
  if(buttons.length===1&&buttons[0] instanceof HTMLElement){buttons[0].click();return true;}
  return false;
}
