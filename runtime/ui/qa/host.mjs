// The contract suite mounts React against a small local host. No jsdom,
// network, test-only branches in app.js, or React private APIs.
import { build } from "esbuild";
import { fileURLToPath } from "node:url";
import { ownerFromLink } from "../app.js";
import { afterEach } from "node:test";
const dir = fileURLToPath(new URL(".", import.meta.url));
const {
  outputFiles: [compiled],
} = await build({
  entryPoints: [dir + "mount.jsx"],
  bundle: true,
  format: "esm",
  write: false,
  jsx: "automatic",
  jsxImportSource: "fixture",
  alias: { fixture: "react", "fixture/jsx-runtime": dir + "events.js" },
  define: { "process.env.NODE_ENV": '"production"' },
  logLevel: "silent",
});
const { renderFixture } = await import(
  "data:text/javascript;base64," +
    Buffer.from(compiled.text + "\n//# sourceURL=fixture.js").toString("base64")
);
const host = {
  nodeType: 9,
  addEventListener() {},
  removeEventListener() {},
  activeElement: null,
  createElement: (t) => new Element(t),
  createElementNS: (_, t) => new Element(t),
  createTextNode(value) {
    return { nodeType: 3, nodeValue: value, ownerDocument: host };
  },
};
export class Element {
  nodeType = 1;
  ownerDocument = host;
  style = {};
  attrs = {};
  handlers = {};
  nodes = [];
  value = "";
  checked = false;
  disabled = false;
  hidden = false;
  constructor(tag) {
    this.tag = tag;
    this.nodeName = this.tagName = tag.toUpperCase();
  }
  get children() {
    return this.nodes.map((n) => (n.nodeType === 3 ? n.nodeValue : n));
  }
  get words() {
    return this.children
      .map((n) => (typeof n === "string" ? n : n.words))
      .filter(Boolean)
      .join(" ");
  }
  *all() {
    yield this;
    for (const child of this.nodes) if (child instanceof Element) yield* child.all();
  }
  get firstChild() {
    return this.nodes[0] ?? null;
  }
  get lastChild() {
    return this.nodes.at(-1) ?? null;
  }
  get options() {
    return this.nodes;
  }
  set selected(on) {
    if (on && this.parentNode) this.parentNode.value = this.value;
  }
  set defaultValue(s) {
    if (this.tag === "textarea" && !this.value) this.value = s;
    this.initialValue = s;
  }
  get defaultValue() {
    return this.initialValue;
  }
  set textContent(s) {
    this.nodes = s ? [host.createTextNode(s)] : [];
  }
  get textContent() {
    return this.words;
  }
  appendChild(n) {
    this.insertBefore(n, null);
  }
  insertBefore(n, before) {
    n.parentNode?.removeChild(n);
    n.parentNode = this;
    this.nodes.splice(before ? this.nodes.indexOf(before) : this.nodes.length, 0, n);
  }
  removeChild(n) {
    this.nodes.splice(this.nodes.indexOf(n), 1);
    n.parentNode = null;
  }
  addEventListener() {}
  removeEventListener() {}
  setAttribute(k, v) {
    k = k === "readOnly" ? "readonly" : k;
    this.attrs[k] = String(v);
    if (["type", "title", "placeholder", "id", "value", "class"].includes(k))
      this[k === "class" ? "className" : k] = String(v);
    if (["disabled", "readonly", "hidden", "open"].includes(k))
      this[k === "readonly" ? "readOnly" : k] = true;
  }
  removeAttribute(k) {
    delete this.attrs[k];
    this[k === "readonly" ? "readOnly" : k] = false;
  }
  getAttribute(k) {
    return this.attrs[k] ?? null;
  }
  getBoundingClientRect() {
    return { height: 0 };
  }
}
let app;
export async function mountFixture() {
  Object.assign(window, { HTMLIFrameElement: class {}, addEventListener() {} });
  globalThis.ResizeObserver = class {
    observe() {}
    disconnect() {}
  };
  const token = document.querySelector("meta").content,
    owner = ownerFromLink(token, location, history);
  app?.unmount();
  app = await renderFixture(document.querySelector("#root"), token, owner, {
    send: fetch,
    confirm: (q) => window.confirm(q),
  });
  return import("../app.js");
}
afterEach(() => {
  if (app) {
    globalThis.window = { HTMLIFrameElement: class {} };
    app.unmount();
    app = null;
    delete globalThis.window;
  }
  delete globalThis.ResizeObserver;
});
