import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { test } from "node:test";
import { checkedHostPaseo, checkedSetup, client } from "../app.js";

const folder = new URL("../reference/onboarding-approved/", import.meta.url);
test("the approved local prototype matches its archived digests", { skip: !existsSync(new URL("SHA256SUMS", folder)) && "Local design reference is not redistributed" }, async () => {
  const checks = (await readFile(new URL("SHA256SUMS", folder), "utf8")).trim().split("\n");
  assert.equal(checks.length, 10);
  checks.push((await readFile(new URL("SHA256SUMS.blur", folder), "utf8")).trim());
  for (const check of checks) {
    const [digest, name] = check.split(/\s+/);
    const bytes = await readFile(new URL(name, folder));
    assert.equal(createHash("sha256").update(bytes).digest("hex"), digest, name);
  }
});

test("production entry only references files served by Runtime", async () => {
  const html = await readFile(new URL("../index.html", import.meta.url), "utf8");
  assert.deepEqual(
    [...html.matchAll(/(?:src|href)="([^"]+)"/g)].map((m) => m[1]),
    ["/xterm.css", "/style.css", "/xterm.js", "/addon-fit.js", "/app.js"],
  );
  assert.equal((html.match(/__RUNTIME_TOKEN__/g) || []).length, 1);
});

test("setup observations cannot assert installation, fake progress, or invent capabilities", () => {
  const valid = {
    qemu: true,
    image_tool: true,
    ssh: false,
    curl: false,
    ubuntu: "missing",
    paseo: "unsupported",
  };
  assert.deepEqual(checkedSetup(valid), valid);
  for (const bad of [
    { installed: true },
    { progress: 100 },
    { qemu: 1 },
    { ubuntu: "installed" },
    { paseo: "connected" },
    { ssh: null },
  ]) {
    assert.equal(checkedSetup({ ...valid, ...bad }), null);
  }
});

test("Paseo file selection is never treated as proof of a connection", () => {
  const app = { kind: "npm-cli", path: "/example/paseo", version: "0.22.4" };
  const reply = {
    platform: "linux",
    selection_supported: true,
    selected: { state: "selected", ...app },
    candidates: [app],
    connection: "not-checked",
  };
  assert.deepEqual(checkedHostPaseo(reply), reply);
  for (const bad of [
    { connection: "ready" },
    { candidates: [app, app] },
    { selected: { ...reply.selected, path: "/example/../paseo" } },
    { selection_supported: false },
  ]) {
    assert.equal(checkedHostPaseo({ ...reply, ...bad }), null);
  }
});

test("failed decoding of a mutation does not trigger a retry", async () => {
  let count = 0;
  const api = client("a".repeat(64), "b".repeat(64), async () => {
    ++count;
    return new Response("not JSON", { status: 502 });
  });
  await assert.rejects(api("release-auto-configure", "", { enabled: false }), /JSON.*502/);
  assert.equal(count, 1);
});
