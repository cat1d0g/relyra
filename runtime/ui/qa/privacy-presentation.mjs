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
    {source:"192.168.10.2",tag:"IP",action:"keep"},
    {source:"2001:db8::4",external:true,regions:["RU"],tag:"IP",action:"label"},
    {source:"203.0.113.2",external:true,regions:["RU"],tag:"IP",action:"label"},
    {source:"2001:db8::5",tag:"IP",action:"label"},
    {source:"2001:db8::3",external:true,regions:["EU"],tag:"IP",action:"label"},
    {source:"02:00:00:00:00:01",tag:"MAC",action:"replace",replacement:""}
  ]};
  catalog.qemu.global_filter.rules=catalog.qemu.global_filter.rules.map(r=>({replacement:"",...r}));
  replies["global-filter-results"]={};
  catalog.qemu.capabilities.privacy_public_ip=true;
  replies["global-filter-public-ip"]={EU:{ipv4:"203.0.113.1",ipv6:null},RU:{ipv4:"203.0.113.2",ipv6:null}};
  replies["global-filter-discover"]={values:["192.168.10.2","new-fixture"],items:[
    {source:"192.168.10.2",tag:"IP",local_ip:true},
    {source:"new-fixture",tag:"HOST",local_ip:false}
  ]};
  await page.goto(origin+"/index.html#owner="+owner);
  await page.getByText("Atlas",{exact:true}).waitFor();
  await nav("Приватность");
  assert(await page.getByRole("heading",{name:"Проверка текста",exact:true}).isVisible());
  assert(await page.getByRole("button",{name:"Предпросмотр",exact:true}).isVisible());
  assert.equal(await page.locator("details.privacy-preview-fold").count(),0);
  await page.getByPlaceholder("Исходное значение").first().waitFor();
  assert.deepEqual(await page.locator(".privacy-tag").allTextContents(),["IPv4-RU","IPv6-EU","IPv6-RU","IPv4","IPv6","MAC"]);
  await page.locator(".privacy-mac-tag").waitFor();
  assert.equal(await page.locator(".privacy-mac-tag").textContent(),"Предварительный");
  assert.match(await page.locator(".privacy-mac-tag").getAttribute("title"),/Уточнится при запуске VM/);
  assert.equal(await page.getByText("Общая политика приватности сохранена.",{exact:true}).count(),0);
  assert.equal(await page.locator(".privacy-row-new,.privacy-field-changed").count(),0);
  assert(await page.getByRole("button",{name:"Быстрая настройка",exact:true}).isVisible());
  await click("Обновить мои данные");
  await page.getByRole("combobox",{name:"Действие для локальных IP"}).selectOption("hide");
  await click("Подтвердить");
  await page.locator(".privacy-row-new").waitFor();
  assert.equal(await page.locator(".privacy-row-new").count(),1);
  assert.equal(await page.locator(".privacy-row-new input").inputValue(),"new-fixture");
  assert.equal(await page.locator(".privacy-field-changed").count(),1);
  assert.equal(await page.locator("select.privacy-field-changed").inputValue(),"hide");
  assert.notEqual(await page.locator(".privacy-row-new").evaluate(e=>getComputedStyle(e).boxShadow),"none");
  assert.notEqual(await page.locator("select.privacy-field-changed").evaluate(e=>getComputedStyle(e).boxShadow),"none");
  assert.equal(await page.getByText(/^Новых значений:/).count(),0);
  await page.locator("main > header").getByRole("button",{name:"Отмена"}).click();
  assert.equal(await page.locator(".privacy-row-new,.privacy-field-changed").count(),0);
  await click("Проверить внешний IP");
  await click("Подтвердить");
  await page.waitForTimeout(300);
  assert(requests.some(r=>r.operation==="global-filter-public-ip"));
  assert.equal(await page.getByText(/IPv6-.*недоступен/).count(),0);
  assert.equal(await page.locator(".privacy-notice").count(),0);

  const publicAction=tag=>page.locator(".privacy-inventory-row").filter({hasText:tag}).locator("select").inputValue();
  assert.equal(await publicAction("IPv4-EU"),"auto");
  assert.equal(await publicAction("IPv4-RU"),"label");
  assert.deepEqual(errors,[]);
  console.log("PASS privacy presentation, field highlights, cancellation, quiet partial external check");
} finally {
  await browser?.close();
  server.close();
}
