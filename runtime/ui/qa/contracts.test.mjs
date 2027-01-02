import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { test } from "node:test";
import { checkedHostPaseo, checkedSetup, client } from "../app.js";
import { refreshExternal, regionalTags } from "../src/privacy-addresses.js";

const eu=source=>({region:"EU",source}), ru=source=>({region:"RU",source});
test("four public IP slots change independently of local rules and each other",()=>{
  const local={source:"192.168.1.1",action:"hide"};
  const results=[eu("203.0.113.1"),ru("203.0.113.2"),eu("2001:db8::1"),ru("2001:db8::2")];
  const initial=refreshExternal([local],results,false);
  assert.equal(initial.added,4);
  assert.deepEqual(initial.rows.flatMap(regionalTags),["IPv4-EU","IPv4-RU","IPv6-EU","IPv6-RU"]);
  initial.rows[1].action="label";
  const updated=refreshExternal(initial.rows,[eu("203.0.113.3")],false);
  assert.equal(updated.changed,1);
  assert.deepEqual(updated.rows,[local,{...initial.rows[1],source:"203.0.113.3"},...initial.rows.slice(2)]);
  assert.deepEqual(refreshExternal(updated.rows,[],false).rows,updated.rows);
  const swap=refreshExternal(initial.rows,[eu("203.0.113.2"),ru("203.0.113.1")],false);
  assert.equal(swap.rows[1].action,"label");
  assert.equal(swap.rows[1].source,"203.0.113.2");
  assert.equal(swap.rows[2].source,"203.0.113.1");
});

test("shared public IPv4 can split, merge and preserve the missing route",()=>{
  const shared=refreshExternal([],[eu("203.0.113.5"),ru("203.0.113.5")],false);
  assert.equal(shared.rows.length,1);
  assert.deepEqual(regionalTags(shared.rows[0]),["IPv4-EU","IPv4-RU"]);
  Object.assign(shared.rows[0],{id:7,action:"replace",replacement:"192.0.2.1"});
  const split=refreshExternal(shared.rows,[ru("203.0.113.9")],false);
  assert.deepEqual(split.rows.map(r=>r.source),["203.0.113.5","203.0.113.9"]);
  assert.deepEqual(split.rows.map(r=>r.id),[7,undefined]);
  assert(split.rows.every(r=>r.replacement==="192.0.2.1"));
  const merged=refreshExternal(split.rows,[ru("203.0.113.5")],false);
  assert.deepEqual(merged.rows,shared.rows);
  Object.assign(split.rows[1],{action:"hide",replacement:""});
  const conflict=refreshExternal(split.rows,[ru("203.0.113.5")],false);
  assert(conflict.conflict);
  assert.equal(conflict.rows[0].action,"hide");
});

test("external metadata from 0.1.18 upgrades without guessing the region of local rules",()=>{
  const old={source:"203.0.113.1",external:true,action:"label",replacement:"",tag:"IP"};
  const local={source:"203.0.113.8",action:"hide",replacement:""};
  const rows=[old,local];
  assert.deepEqual(refreshExternal(rows,[eu(local.source)],false).rows,rows);
  assert.deepEqual(refreshExternal(rows,[eu(local.source)],true).rows,
    [{...local,external:true,tag:"IP",regions:["EU"]}]);
  const upgraded=refreshExternal(rows,[eu("203.0.113.6"),ru(old.source)],false);
  assert.deepEqual(upgraded.rows[0],{...old,regions:["RU"]});
  assert.equal(upgraded.rows[1],local);
  assert.deepEqual(regionalTags(upgraded.rows[2]),["IPv4-EU"]);
  assert.deepEqual(refreshExternal(rows,[eu("203.0.113.9")],false).rows,
    [{...old,source:"203.0.113.9",regions:["EU"]},local]);
  const partial=refreshExternal(rows,[ru("203.0.113.6")],false);
  const retry=refreshExternal(partial.rows,[ru(old.source)],false);
  assert.equal(retry.rows.filter(r=>r.source===old.source).length,1);
  assert.equal(retry.rows.find(r=>r.external).regions[0],"RU");
});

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
