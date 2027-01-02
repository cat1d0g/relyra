import http from "node:http";
import { createRequire } from "node:module";
import { readFile, mkdir } from "node:fs/promises";
import { existsSync } from "node:fs";
import assert from "node:assert/strict";
import { once } from "node:events";
import { resolve } from "node:path";
import { catalog, replies, setup } from "./preview-fixture.mjs";
const { chromium } = createRequire(import.meta.url)("playwright");
const token = "a".repeat(64),
  owner = "b".repeat(64);
const root = new URL("../", import.meta.url);
const localPreview = [
  "onboarding-preview.html",
  "onboarding-preview.bundle.js",
  "onboarding-preview.css",
  "relyra-design-system.css",
  "paseo-preview-icon.png",
  "codex-preview-icon.png",
  "gemini-preview-icon.svg",
];
const preview = localPreview.every(file => existsSync(new URL(file, root))) ? localPreview : [];
const shipped = ["index.html", "style.css", "app.js", "xterm.css", "xterm.js", "addon-fit.js"];
const macByVm=new Map();
const errors = [],
  requests = [];
const server = http.createServer(async (req, res) => {
  const file = req.url === "/" ? "index.html" : req.url.slice(1);
  if (file === "favicon.ico") {
    res.writeHead(204);
    return res.end();
  }
  if (req.method !== "GET" || ![...shipped, ...preview].includes(file)) {
    errors.push("unexpected request " + file);
    res.writeHead(403);
    return res.end();
  }
  const ext = file.split(".").at(-1);
  const type = {
    html: "text/html",
    js: "text/javascript",
    css: "text/css",
    svg: "image/svg+xml",
    png: "image/png",
  }[ext];
  const bytes = await readFile(new URL((shipped.indexOf(file) >= 3 ? "vendor/" : "") + file, root));
  res.writeHead(200, { "content-type": type });
  res.end(file === "index.html" ? bytes.toString().replace("__RUNTIME_TOKEN__", token) : bytes);
});
server.listen(0, "127.0.0.1");
await once(server, "listening");
const origin = "http://127.0.0.1:" + server.address().port;
let browser;
try {
  browser = await chromium.launch({
    channel: process.env.CHROME_CHANNEL || "chrome",
    headless: true,
    args: [
      "--disable-background-networking",
      "--disable-sync",
      "--no-first-run",
      "--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE 127.0.0.1",
    ],
  });
  const page = await browser.newPage({
    viewport: { width: 1280, height: 880 },
    colorScheme: "light",
    serviceWorkers: "block",
  });
  page.setDefaultTimeout(4000);
  page.on("pageerror", (e) => {
    errors.push(e.message);
    console.error(e.message);
  });
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") {
      errors.push(m.text());
      console.error(m.text());
    }
  });
  await page.route("**/*", async (route) => {
    const req = route.request(),
      url = new URL(req.url());
    if (url.origin !== origin) {
      errors.push("egress");
      return route.abort();
    }
    if (url.pathname !== "/api/project") return route.continue();
    const data = req.postDataJSON();
    if (
      req.method() !== "POST" ||
      req.headers()["x-lyra-owner"] !== owner ||
      req.headers()["x-lyra-token"] !== token ||
      !Object.hasOwn(replies, data.operation)
    ) {
      errors.push("unexpected API " + data.operation);
      return route.abort();
    }
    requests.push(data);
    if(data.operation==="global-filter-probe-mac"&&data.confirm)macByVm.set(data.name,replies[data.operation].mac);
    if (data.operation === "project-common-remove") catalog.common_folders=catalog.common_folders.filter(f=>f.key!==data.key);
    if(data.operation==="global-filter-results"){
      const local=data.filter.rules.filter(r=>r.source==="192.168.10.2").map(r=>r.source);
      const estimated=data.filter.rules.some(r=>r.source==="02:00:00:00:00:01");
      return route.fulfill({json:{local_ip_sources:local,mac_status:estimated?"estimated":undefined,results:data.filter.rules.map(r=>({source:r.source,
        result:r.action==="hide"?"***":r.action==="keep"?r.source:r.source==="192.168.10.2"?"[LOCALIP4-1]":r.source==="02:00:00:00:00:01"?"02:00:00:00:00:02":"[HOST-1]"
      }))}});
    }
    if (data.operation === "global-filter-save") {
      catalog.qemu.global_filter=data.filter;
      return route.fulfill({json:{global_filter:data.filter}});
    }
    if (data.operation === "qemu-base-prepare") await new Promise((resolve) => setTimeout(resolve, 450));
    return route.fulfill({ json: replies[data.operation] });
  });
  const button = (name) => page.getByRole("button", { name, exact: true });
  const click = (name) => button(name).click();
  const nav = async (name) => {
    await page.locator("nav").getByRole("button", { name, exact: true }).click();
    await page.locator('nav [aria-current="page"]').filter({ hasText: name }).waitFor();
    await page.waitForTimeout(330);
  };
  catalog.qemu.capabilities={...catalog.qemu.capabilities,global_privacy:true,global_privacy_auto_hide:true,global_privacy_auto_actions:true,global_privacy_auto_off:true,global_privacy_tags:true,global_privacy_vm_preview:true,global_privacy_vm_values:true,global_privacy_local_ip:true,global_privacy_keep:true,global_privacy_local_discovery:true};
  catalog.qemu.global_filter={auto_hide_other:true,rules:[
    {source:"fixture-host",tag:"HOST",action:"label",replacement:""},
    {source:"192.168.10.2",tag:"IP",action:"label",replacement:""}
  ]};
  replies["global-filter-discover"]={values:["fixture-host","192.168.10.2"],items:[
    {source:"fixture-host",tag:"HOST",local_ip:false},
    {source:"192.168.10.2",tag:"IP",local_ip:true}
  ]};
  replies["global-filter-results"]={};
  replies["global-filter-save"]={};
  await page.goto(origin+"/index.html#owner="+owner);
  await page.getByText("Atlas",{exact:true}).waitFor();
  await nav("Приватность");
  await page.getByText("[LOCALIP4-1]",{exact:true}).waitFor();
  await click("Обновить мои данные");
  const choice=page.getByRole("combobox",{name:"Действие для локальных IP"});
  await choice.waitFor();
  assert.equal(await choice.inputValue(),"keep");
  assert(await choice.locator('option[value="auto"]').isDisabled());
  await page.getByRole("dialog").getByRole("button",{name:"Отмена"}).click();
  assert.equal(await page.getByRole("combobox",{name:"Действие 2"}).inputValue(),"label");
  await click("Обновить мои данные");
  await choice.selectOption("hide");
  await click("Подтвердить");
  await page.locator(".privacy-field-changed").waitFor();
  assert.equal(await page.getByRole("combobox",{name:"Действие 2"}).inputValue(),"hide");
  assert.equal(await page.getByRole("combobox",{name:"Действие 1"}).inputValue(),"label");
  await click("Обновить мои данные");
  await choice.selectOption("keep");
  await click("Подтвердить");
  assert.equal(await page.getByRole("combobox",{name:"Действие 2"}).inputValue(),"keep");
  assert.equal(await page.getByRole("combobox",{name:"Действие 1"}).inputValue(),"label");
  assert(!requests.some(r=>r.operation==="global-filter-save"));
  assert.deepEqual(errors,[]);
  console.log("PASS existing local IP popconfirm, cancellation, mask and keep; other rules and saved policy unchanged");
} finally {
  await browser?.close();
  server.close();
}
