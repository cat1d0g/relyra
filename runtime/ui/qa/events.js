// Expose public callback props on the in-memory test host. Keep a detached
// button's original callback so replay tests can exercise stale tickets.
import * as jsxRuntime from "react/jsx-runtime";
import { flushSync } from "react-dom";
export const Fragment = jsxRuntime.Fragment;
function bind(build) {
  return (type, props, key) => {
    if (typeof type !== "string" || !["button", "input", "textarea", "select"].includes(type))
      return build(type, props, key);
    const ref = (node) => {
      if (props.ref) props.ref.current = node;
      if (!node) return;
      for (const [event, callback] of Object.entries({
        click: props.onClick,
        input: props.onInput,
        change: props.onChange ?? props.onBlur,
        paste: props.onPaste,
      })) {
        if (!callback) continue;
        node.handlers[event] = (extra = {}) => {
          let result;
          flushSync(() => {
            result = callback({ target: node, currentTarget: node, ...extra });
          });
          return Promise.resolve(result).finally(() => flushSync(() => {}));
        };
      }
    };
    return build(type, { ...props, ref }, key);
  };
}
export const jsx = bind(jsxRuntime.jsx),
  jsxs = bind(jsxRuntime.jsxs);
