import {
  createContext,
  useContext,
  useSyncExternalStore,
  createRef,
  Children,
  useRef,
  useLayoutEffect,
} from "react";
import { createPortal } from "react-dom";
import { Button, Icon, SegmentedControl } from "../relyra-design-system.jsx";

export const Runtime = createContext(null);
export const useRuntime = () => useContext(Runtime);
export const vmTitle = (vm) => (typeof vm === "string" ? vm : vm?.preferences?.display_name || vm?.name || "").replace(/^lyra-qemu-/, "");

// Each workflow owns its drafts and pending results. Updates to a result
// must not remount neighbouring fields or reset focus in an active editor.
export function store(initial) {
  let snapshot = initial;
  const listeners = new Set();
  return {
    subscribe(fn) {
      listeners.add(fn);
      return () => listeners.delete(fn);
    },
    read: () => snapshot,
    update(next) {
      snapshot = { ...snapshot, ...next };
      for (const fn of listeners) fn();
    },
  };
}
export function useSnapshot(source) {
  return useSyncExternalStore(source.subscribe, source.read);
}

let nextBinding = 0;
class Binding {
  id = ++nextBinding;
  constructor(Component, props) {
    this.state = store(props);
    this.element = <Component key={this.id} binding={this} />;
  }
  get disabled() {
    return this.state.read().disabled;
  }
  set disabled(disabled) {
    this.state.update({ disabled });
  }
  get hidden() {
    return this.state.read().hidden;
  }
  set hidden(hidden) {
    this.state.update({ hidden });
  }
}
export function present(part) {
  if (Array.isArray(part)) return Children.toArray(part.map(present));
  return part instanceof Binding ? part.element : part;
}

class Draft extends Binding {
  ref = createRef();
  handlers = {};
  constructor(tag, props, items) {
    const value = props.value ?? items[0]?.props.value ?? "";
    super(Editor, { ...props, tag, items, value: String(value) });
  }
  get value() {
    return this.ref.current?.value ?? this.state.read().value;
  }
  set value(value) {
    const next = String(value);
    if (this.ref.current) this.ref.current.value = next;
    this.state.update({ value: next });
  }
  get valueAsNumber() {
    return this.value === "" ? NaN : Number(this.value);
  }
  get checked() {
    return this.ref.current?.checked ?? this.state.read().checked;
  }
  set checked(checked) {
    if (this.ref.current) this.ref.current.checked = checked;
    this.state.update({ checked });
  }
  set readOnly(readOnly) {
    this.state.update({ readOnly });
  }
  set type(type) {
    this.state.update({ type });
  }
  get type() {
    return this.state.read().type;
  }
  set ["aria-label"](label) {
    this.state.update({ "aria-label": label });
  }
  select() {
    this.ref.current?.select();
  }
  set(...items) {
    this.state.update({ items, optionsRevision: (this.state.read().optionsRevision || 0) + 1 });
  }
  on(name, fn) {
    (this.handlers[name] ??= []).push(fn);
  }
  emit(name) {
    let result;
    for (const fn of this.handlers[name] || []) result = fn();
    return result;
  }
}
function Editor({ binding }) {
  const { tag: Tag, items, value, checked, optionsRevision, ...props } = useSnapshot(binding.state);
  function remember() {
    const node = binding.ref.current;
    if (node) binding.state.update({ value: node.value, checked: node.checked });
  }
  const discrete = Tag === "select" || props.type === "checkbox" || props.type === "range";
  const initial = useRef(value);
  const commit = () => {
    const edited = initial.current !== binding.value;
    if (discrete || edited) {
      remember();
      return binding.emit("change");
    }
  };
  const change = discrete ? { onChange: commit } : { onBlur: commit };
  const label = props["aria-label"] || undefined;
  return (
    <Tag
      onFocus={() => {
        initial.current = binding.value;
      }}
      key={optionsRevision}
      {...props}
      aria-label={label}
      ref={binding.ref}
      defaultValue={props.type === "checkbox" ? undefined : value}
      defaultChecked={checked}
      onInput={() => {
        remember();
        return binding.emit("input");
      }}
      {...change}
      children={Tag === "select" ? present(items) : undefined}
    />
  );
}
export const control = (tag, props, ...items) => new Draft(tag, props, items);
export const input = (placeholder = "", value = "") => control("input", { type: "text", placeholder, value });
export const number = (min, max, value) =>
  control("input", { type: "number", min, max, value, required: true });
export const area = (props) => control("textarea", props);
export const options = (items, value) =>
  control(
    "select",
    { value },
    ...items.map(([v, label]) => (
      <option key={v} value={v}>
        {label}
      </option>
    )),
  );
export function Field({ label, model, hidden }) {
  return (
    <label className="field" hidden={hidden}>
      {label}
      {present(model)}
    </label>
  );
}
function BoundField({ binding }) {
  return <Field {...useSnapshot(binding.state)} />;
}
export const labelled = (label, model) => new Binding(BoundField, { label, model });
class SegmentDraft extends Binding {
  constructor(label, options, value, onChange) { super(BoundSegment,{label,options,value}); this.onChange=onChange; }
  get value(){ return this.state.read().value; }
  set value(value){
    if(this.state.read().options.some(([id])=>id===value)&&this.value!==value){this.state.update({value});this.onChange?.(value);}
  }
}
function BoundSegment({binding}) {
  return <SegmentedControl {...useSnapshot(binding.state)} onChange={value=>binding.value=value}/>;
}
export const segmentedField=(label, options, value,onChange)=>new SegmentDraft(label,options,value,onChange);


class Result extends Binding {
  get items() {
    return this.state.read().items;
  }
  set content(value) {
    this.set(value);
  }
  set(...items) {
    this.state.update({ items, revision: this.state.read().revision + 1 });
  }
  reconcile(...items) {
    this.state.update({ items });
  }
  extend(...items) {
    this.state.update({ items: [...this.items, ...items] });
  }
}
function Region({ binding }) {
  const { as: Tag, items, revision, ...props } = useSnapshot(binding.state);
  return (
    <Tag {...props} key={revision}>
      {present(items)}
    </Tag>
  );
}
export const slot = (as, props, ...items) => new Result(Region, { as, ...props, items, revision: 0 });
// A reusable native modal for editing drafts. The standard owner-confirmation
// dialog can open above it; cancel dismisses the draft, never executes a request.
function ModalRegion({ binding }) {
  const { title, items, hidden, className, onDismiss } = useSnapshot(binding.state);
  const ref = useRef(null);
  useLayoutEffect(() => {
    const node=ref.current;
    if(hidden || !node) return;
    if(!node.open) node.showModal?.();
    return () => { if(node.open) node.close?.(); };
  },[hidden]);
  return <dialog ref={ref} className={className} hidden={hidden} aria-label={title}
    onCancel={e=>{e.preventDefault();onDismiss?.()}}>
    <h2>{title}</h2>
    {present(items)}
  </dialog>;
}
export const modalSlot = (title, className, onDismiss) =>
  new Result(ModalRegion,{title,className,onDismiss,hidden:true,items:[],revision:0});

export const feedbackText = (value) => slot("p", { "aria-live": "polite" }, value);
export function Action({ run, primary = false, direct = false, children, ...props }) {
  const { act } = useRuntime();
  return (
    <Button
      variant={primary ? "primary" : "secondary"}
      onClick={(event) => (direct ? run() : act(run,event?.currentTarget))}
      {...props}
    >
      {children}
    </Button>
  );
}
function BoundAction({ binding }) {
  return <Action {...useSnapshot(binding.state)} />;
}
export const action = (children, run, disabled = false, primary = false, direct = false) =>
  new Binding(BoundAction, { children, run, disabled, primary, direct });
export function projectIcon(glyph, label, run, disabled = false, extra = "") {
  return (
    <Action
      className={"project-icon-button " + extra}
      title={label}
      aria-label={label}
      run={run}
      disabled={disabled}
    >
      <Glyph name={glyph} />
    </Action>
  );
}
export function Actions({ children }) {
  return <div className="actions">{children}</div>;
}
export function Stack({ children, ...props }) {
  return <div className="stack" {...props}>{children}</div>;
}
export function Card({ children, className = "", ...props }) {
  return <section className={"card " + className} {...props}>{children}</section>;
}
export function Fold({ title, children, open = false, id }) {
  return (
    <details className="fold" open={open} id={id}>
      <summary>
        {title}
        <Icon name="arrow" />
      </summary>
      <div className="stack">{children}</div>
    </details>
  );
}
// A persistent clipped frame animates natural content height without cloning
// interactive children (notably the terminal). It is inert as soon as closed.
export function SmoothPanel({open,children,className=""}){
  const frame=useRef(null),content=useRef(null);
  useLayoutEffect(()=>{
    const outer=frame.current,inner=content.current;
    if(!outer||!inner)return;
    const sync=()=>{
      const height=open?inner.offsetHeight:0;
      if(Number.isFinite(height)&&outer.style.height!==height+"px")outer.style.height=height+"px";
    };
    sync();
    const observer=typeof ResizeObserver==="function"?new ResizeObserver(sync):null;
    observer?.observe(inner);
    return ()=>observer?.disconnect();
  },[open]);
  return <div ref={frame} className={"smooth-panel-frame "+className} data-open={open?"true":"false"} inert={!open} aria-hidden={!open?true:undefined}>
    <div ref={content} className="smooth-panel-content">{children}</div>
  </div>;
}

// Keyed layout animation. Observe local disclosures as well as React catalog
// commits; animate only actual additions/removals/position changes, not redraws.
export function MotionList({items,empty,resize=false,className=""}) {
  const ref=useRef(null), frame=useRef(null), ghosts=useRef(null);
  const previous=useRef(new Map()), initialized=useRef(false), active=useRef(new WeakMap());
  function update(moves=true) {
    const list=ref.current, layer=ghosts.current;
    if(!list?.querySelectorAll||!layer)return;
    const reduce=window.matchMedia?.("(prefers-reduced-motion: reduce)")?.matches;
    const next=new Map();
    const nodes=[...list.querySelectorAll(":scope > [data-motion-key]:not([hidden])")];
    for(const node of nodes){
      const key=node.dataset.motionKey, top=node.offsetTop, left=node.offsetLeft;
      const before=previous.current.get(key), running=active.current.get(node);
      if(!reduce&&moves&&node.animate){
        if(before&&(before.top!==top||before.left!==left)){
          // Continue from the current visual offset if a second edit arrives.
          const transform=window.getComputedStyle?.(node)?.transform;
          const m=transform&&transform!=="none"&&typeof DOMMatrixReadOnly==="function"?new DOMMatrixReadOnly(transform):null;
          running?.cancel();
          active.current.set(node,node.animate([{transform:`translate(${before.left-left+(m?.m41||0)}px,${before.top-top+(m?.m42||0)}px)`},{transform:"translate(0,0)"}],{duration:240,easing:"cubic-bezier(.2,.8,.2,1)"}));
        }else if(!before&&initialized.current){
          active.current.set(node,node.animate([{opacity:0,transform:"translateY(-5px)"},{opacity:1,transform:"translateY(0)"}],{duration:200,easing:"ease-out"}));
        }
      }
      const copy=moves||!before?node.cloneNode(true):before.copy;
      copy.querySelectorAll?.("input[type=password],input.proxy-secret,input.proxy-username").forEach(n=>{n.value="";n.removeAttribute("value");});
      next.set(key,{top,left,width:node.offsetWidth,height:node.offsetHeight,copy});
    }
    if(!reduce&&moves)for(const [key,before] of previous.current){
      if(next.has(key)||!layer.appendChild)continue;
      const ghost=before.copy;
      ghost.inert=true;ghost.setAttribute("aria-hidden","true");ghost.removeAttribute("id");ghost.removeAttribute("data-motion-key");
      ghost.querySelectorAll?.("[id],[data-motion-key]").forEach(n=>{n.removeAttribute("id");n.removeAttribute("data-motion-key");});
      ghost.querySelectorAll?.(".motion-ghosts").forEach(n=>n.replaceChildren());
      Object.assign(ghost.style,{position:"absolute",top:before.top+"px",left:before.left+"px",width:before.width+"px",height:before.height+"px",pointerEvents:"none"});
      layer.appendChild(ghost);
      if(ghost.animate){const animation=ghost.animate([{opacity:1,transform:"translateY(0)"},{opacity:0,transform:"translateY(-5px)"}],{duration:180,easing:"ease-out",fill:"forwards"});animation.finished.then(()=>ghost.remove(),()=>ghost.remove());}else ghost.remove();
    }
    previous.current=next;
    initialized.current=true;
    if(resize&&frame.current?.style){
      const height=list.offsetHeight;
      // A natural-sized child lets the frame animate height without changing
      // the measurement, including when a draft replaces an empty state.
      if(Number.isFinite(height)&&frame.current.style.height!==height+"px")frame.current.style.height=height+"px";
    }
  }
  useLayoutEffect(()=>{update();});
  useLayoutEffect(()=>{
    const list=ref.current, layer=ghosts.current;
    if(!list||!layer)return;
    const mutations=typeof MutationObserver==="function"?new MutationObserver(records=>{
      if(records.some(r=>!layer.contains(r.target)&&!r.target.closest?.(".motion-ghosts")))update();
    }):null;
    mutations?.observe(list,{subtree:true,childList:true,attributes:true,attributeFilter:["hidden","aria-expanded"]});
    const observer=typeof ResizeObserver==="function"?new ResizeObserver(()=>update(false)):null;
    observer?.observe(list);
    return ()=>{mutations?.disconnect();observer?.disconnect();};
  },[resize]);
  const content=<div className={"motion-list "+className} ref={ref}>{items.length?present(items):empty}<div className="motion-ghosts" ref={ghosts} aria-hidden="true"/></div>;
  return resize?<div className="motion-list-frame" ref={frame}>{content}</div>:content;
}
export function DataTable({ children, ...props }) {
  return (
    <table {...props}>
      <caption className="sr">Правила обработки текста</caption>
      {children}
    </table>
  );
}
const paths = {
  adjust: "M4 7h4m4 0h8M10 4v6M4 17h8m4 0h4M14 14v6",
  network: "M3 9a15 15 0 0 1 18 0M6 13a10 10 0 0 1 12 0m-9 4a5 5 0 0 1 6 0m-3 3h0",
  language: "M3 5h12M9 3v2m3 0c-.5 5-4 9-9 11m3-8c1.3 2.4 3.2 4.1 6.4 6M13 21l4-10h.5l4 10m-7-3h6",
  clock: "M12 3a9 9 0 1 1 0 18 9 9 0 1 1 0-18m0 4v5l3 2",
  setup:
    "M12 2v3m0 14v3M2 12h3m14 0h3M5 5l2 2m10 10 2 2M5 19l2-2M17 7l2-2M19 12a7 7 0 1 1-14 0 7 7 0 1 1 14 0M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
  projects: "M3 7V5a1 1 0 0 1 1-1h5l3 3h8a1 1 0 0 1 1 1v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Zm0 3h18",
  vms: "M3 4h18v13H3zM12 17v4m-5 0h10",
  host: "M3 4h18v16H3zM7 9l3 3-3 3m6 0h4",
  terminal: "M4 5h16v14H4zM7 9l3 3-3 3m6 0h4",
  privacy: "M5 20V10a7 7 0 0 1 14 0v10l-3.5-2.5L12 20l-3.5-2.5L5 20zM9 10h0m6 0h0",
  diagnostic: "M3 12h4l3-6 4 12 3-6h4",
  approvals: "M12 2 4 5v6q0 7 8 11 8-4 8-11V5zM8 12l3 3 5-6",
  paseo: "M10 14a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-2 2m3 4a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l2-2",
  updates: "M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5",
  refresh: "M20 5v5h-5M4 19v-5h5M5 9a8 8 0 0 1 15 1M4 14a8 8 0 0 0 15 1",
  cpu: "M7 7h10v10H7zM10 10h4v4h-4zM9 3v4m6-4v4M9 17v4m6-4v4M3 9h4m-4 6h4m10-6h4m-4 6h4",
  memory: "M3 7h18v10H3zM6 17v3m4-3v3m4-3v3m4-3v3M7 10h3v4H7zm7 0h3v4h-3z",
  disk: "M5 3h14l2 10v7H3v-7zM3 13h18m-14 4h1m4 0h5",
  open: "M13 3h8v8m0-8-10 10M10 5H5v14h14v-5",
  git: "M12 2l10 10-10 10L2 12 12 2ZM8 6l8 8m-4-4v7m-1 0a1 1 0 1 0 2 0 1 1 0 1 0-2 0m4-3a1 1 0 1 0 2 0 1 1 0 1 0-2 0",
  copy: "M8 8h12v12H8zM4 16V4h12",
  "×": "M6 6l12 12M6 18 18 6",
  trash: "M3 6h18M9 6V3h6v3m4 0-1 14H6L5 6m5 4v6m4-6v6",
  "+": "M5 12h14M12 5v14",
  "⏻": "M12 2v10M7 5a9 9 0 1 0 10 0",
  "↑": "M12 20V4m-7 7 7-7 7 7",
  "↳": "M5 4v11h14m-5-5 5 5-5 5",
  "✎": "M4 20l5-1L21 7l-4-4L5 15zM14 6l4 4",
};
export function Glyph({ name }) {
  return (
    <svg
      width="18"
      height="18"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.75"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d={paths[name]} />
    </svg>
  );
}

export function Confirmation({ question, finish, anchor, choices }) {
  const ref = useRef(null), cancel = useRef(null), selection=useRef(null);
  const parent=anchor?.closest?.("dialog[open]") || document.body;
  useLayoutEffect(() => {
    const pop=ref.current;
    if(typeof pop?.showPopover==="function")pop.showPopover();
    const position=()=>{
      const viewport=document.documentElement;
      const r=anchor?.isConnected?anchor.getBoundingClientRect():null;
      const size=pop.getBoundingClientRect(), gap=10;
      let left=r?r.right-size.width:(viewport.clientWidth-size.width)/2;
      let top=r?(r.bottom+gap+size.height<=viewport.clientHeight-12?r.bottom+gap:r.top-gap-size.height):(viewport.clientHeight-size.height)/2;
      left=Math.max(12,Math.min(left,viewport.clientWidth-size.width-12));
      top=Math.max(12,Math.min(top,viewport.clientHeight-size.height-12));
      pop.style.left=left+"px";pop.style.top=top+"px";
    };
    position();cancel.current?.focus({preventScroll:true});
    function outside(e){if(!pop.contains(e.target)){e.preventDefault();e.stopPropagation();finish(false)}}
    function keyboard(e){
      if(e.key==="Escape"){e.preventDefault();e.stopImmediatePropagation();finish(false)}
      if(e.key==="Tab"){
        const buttons=[...pop.querySelectorAll("button:not(:disabled),select:not(:disabled)")];
        if(e.shiftKey&&document.activeElement===buttons[0]){e.preventDefault();buttons.at(-1)?.focus()}
        else if(!e.shiftKey&&document.activeElement===buttons.at(-1)){e.preventDefault();buttons[0]?.focus()}
      }
    }
    document.addEventListener("pointerdown",outside,true);
    document.addEventListener("keydown",keyboard,true);
    window.addEventListener("resize",position);
    window.addEventListener("scroll",position,true);
    return ()=>{
      document.removeEventListener("pointerdown",outside,true);
      document.removeEventListener("keydown",keyboard,true);
      window.removeEventListener("resize",position);
      window.removeEventListener("scroll",position,true);
      if(pop.matches?.(":popover-open"))pop.hidePopover?.();
      if(anchor?.isConnected&&!anchor.disabled)anchor.focus?.({preventScroll:true});
    };
  },[anchor,finish]);
  return createPortal(
    <div ref={ref} className="popconfirm" popover="manual" role="dialog" aria-label="Подтвердите действие" aria-describedby="confirm-detail">
      <p id="confirm-detail">{choices?<><strong className="popconfirm-choice-title">{question.split("\n")[0]}</strong><span className="popconfirm-choice-detail">{question.split("\n").slice(1).join("\n")}</span></>:question}</p>
      {choices&&<div className="field folder-access-select popconfirm-field">
        <select ref={selection} aria-label="Действие для локальных IP" defaultValue={choices[0].value}>
          {choices.map(item=><option key={item.value} value={item.value} disabled={item.disabled}>{item.label}</option>)}
        </select>
      </div>}
      <Actions>
        <Button variant="secondary" ref={cancel} onClick={()=>finish(false)}>Отмена</Button>
        <Button onClick={()=>finish(choices?selection.current?.value:true)}>Подтвердить</Button>
      </Actions>
    </div>,parent
  );
}
