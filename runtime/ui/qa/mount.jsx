import { flushSync } from "react-dom";
import { mountOwner } from "../src/root.jsx";
export async function renderFixture(root, token, owner, options) {
  let app;
  flushSync(() => {
    app = mountOwner(root, token, owner, options);
  });
  await app.ready;
  flushSync(() => {});
  return app;
}
