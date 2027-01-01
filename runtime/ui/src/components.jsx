import {
  createContext,
  useContext,
  useSyncExternalStore,
  createRef,
  Children,
  useRef,
  useLayoutEffect,
} from "react";
import { Button, Icon } from "../relyra-design-system.jsx";

export const Runtime = createContext(null);
export const useRuntime = () => useContext(Runtime);
export const vmTitle = (name) => name.replace(/^lyra-qemu-/, "");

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
export const feedbackText = (value) => slot("p", { "aria-live": "polite" }, value);
export function Action({ run, primary = false, direct = false, children, ...props }) {
  const { act } = useRuntime();
  return (
    <Button
      variant={primary ? "primary" : "secondary"}
      onClick={() => (direct ? run() : act(run))}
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
export function Stack({ children }) {
  return <div className="stack">{children}</div>;
}
export function Card({ children, className = "" }) {
  return <section className={"card " + className}>{children}</section>;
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
export function DataTable({ children, ...props }) {
  return (
    <table {...props}>
      <caption className="sr">Правила обработки текста</caption>
      {children}
    </table>
  );
}
const paths = {
  setup:
    "M12 2v3m0 14v3M2 12h3m14 0h3M5 5l2 2m10 10 2 2M5 19l2-2M17 7l2-2M19 12a7 7 0 1 1-14 0 7 7 0 1 1 14 0M15 12a3 3 0 1 1-6 0 3 3 0 1 1 6 0",
  projects: "M3 7V5a1 1 0 0 1 1-1h5l3 3h8a1 1 0 0 1 1 1v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Zm0 3h18",
  vms: "M3 4h18v13H3zM12 17v4m-5 0h10",
  host: "M3 4h18v16H3zM7 9l3 3-3 3m6 0h4",
  approvals: "M12 2 4 5v6q0 7 8 11 8-4 8-11V5zM8 12l3 3 5-6",
  paseo: "M10 14a5 5 0 0 0 7 0l3-3a5 5 0 0 0-7-7l-2 2m3 4a5 5 0 0 0-7 0l-3 3a5 5 0 0 0 7 7l2-2",
  updates: "M12 3v12m-5-5 5 5 5-5M4 15v5h16v-5",
  refresh: "M20 5v5h-5M4 19v-5h5M5 9a8 8 0 0 1 15 1M4 14a8 8 0 0 0 15 1",
  "×": "M6 6l12 12M6 18 18 6",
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

export function Confirmation({ question, finish }) {
  const ref = useRef(null);
  useLayoutEffect(() => {
    const dialog = ref.current;
    dialog.showModal();
    return () => dialog.close();
  }, []);
  return (
    <dialog
      ref={ref}
      aria-labelledby="confirm-title"
      aria-describedby="confirm-detail"
      onCancel={(e) => {
        e.preventDefault();
        finish(false);
      }}
    >
      <h2 id="confirm-title">Подтвердите действие</h2>
      <p id="confirm-detail">{question}</p>
      <Actions>
        <Button variant="secondary" autoFocus onClick={() => finish(false)}>
          Отмена
        </Button>
        <Button onClick={() => finish(true)}>Подтвердить</Button>
      </Actions>
    </dialog>
  );
}
